//! Rux32 build orchestrator: `cargo xtask <command>`.

use std::env;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const TARGET: &str = "riscv32imac-unknown-none-elf";
const BOOT_OK_MARKER: &str = "[rux32] boot ok";
const PANIC_MARKER: &str = "KERNEL PANIC";
const KTEST_MARKER: &str = "[ktest] all passed";
const BOOT_TIMEOUT: Duration = Duration::from_secs(30);

const USAGE: &str = "\
Usage: cargo xtask <command> [options]

Commands:
  build   Build the kernel                       [--release]
  run     Build and boot the kernel in QEMU       [--release] [--gdb]
  test    Run host tests and the QEMU boot test   [--release]
  addr2line <addr>...  Map kernel addresses to function names [--release]
  help    Show this message

Inside QEMU, press Ctrl-A then X to quit.";

struct Opts {
    release: bool,
    gdb: bool,
}

fn main() {
    let mut args = env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| "help".into());
    let mut opts = Opts {
        release: false,
        gdb: false,
    };
    let mut free = Vec::new();
    for a in args {
        match a.as_str() {
            "--release" => opts.release = true,
            "--gdb" => opts.gdb = true,
            other if other.starts_with("--") => {
                fail(&format!("unknown option `{other}`\n\n{USAGE}"))
            }
            other => free.push(other.to_string()),
        }
    }
    match cmd.as_str() {
        "build" => {
            let k = build_kernel(&opts);
            println!("kernel: {}", k.display());
        }
        "run" => run(&opts),
        "test" => test(&opts),
        "addr2line" => addr2line(&opts, &free),
        "help" | "-h" | "--help" => println!("{USAGE}"),
        other => fail(&format!("unknown command `{other}`\n\n{USAGE}")),
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("xtask: {msg}");
    exit(1);
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn cargo() -> Command {
    let mut c = Command::new(env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    c.current_dir(root());
    c
}

fn check(status: std::io::Result<std::process::ExitStatus>, what: &str) {
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => fail(&format!("{what} failed ({s})")),
        Err(e) => fail(&format!("could not start {what}: {e}")),
    }
}

fn build_kernel(opts: &Opts) -> PathBuf {
    build_kernel_with(opts, &[], "kernel")
}

/// Builds the kernel with extra cargo features and copies the ELF to
/// `target/rux32/<name>` (so differently-featured builds can coexist).
fn build_kernel_with(opts: &Opts, features: &[&str], name: &str) -> PathBuf {
    let mut c = cargo();
    c.args(["build", "--package", "kernel", "--target", TARGET]);
    if opts.release {
        c.arg("--release");
    }
    if !features.is_empty() {
        c.args(["--features", &features.join(",")]);
    }
    check(c.status(), "kernel build");
    let profile = if opts.release { "release" } else { "debug" };
    let built = root()
        .join("target")
        .join(TARGET)
        .join(profile)
        .join("kernel");
    let out_dir = root().join("target").join("rux32");
    std::fs::create_dir_all(&out_dir).unwrap();
    let out = out_dir.join(name);
    std::fs::copy(&built, &out).unwrap_or_else(|e| fail(&format!("copy kernel: {e}")));
    out
}

/// Known install locations of the 32-bit OpenSBI firmware. Some QEMU
/// packages (e.g. Debian/Ubuntu) do not bundle it; there it comes from the
/// separate `opensbi` package. Override with `RUX32_BIOS=/path/fw_dynamic.bin`.
const OPENSBI_PATHS: &[&str] = &[
    "/usr/lib/riscv32-linux-gnu/opensbi/generic/fw_dynamic.bin",
    "/usr/share/opensbi/ilp32/generic/firmware/fw_dynamic.bin",
    "/usr/share/qemu/opensbi-riscv32-generic-fw_dynamic.bin",
];

fn bios() -> String {
    if let Ok(p) = env::var("RUX32_BIOS") {
        return p;
    }
    OPENSBI_PATHS
        .iter()
        .find(|p| Path::new(p).exists())
        .map(|p| p.to_string())
        .unwrap_or_else(|| "default".into())
}

fn qemu(kernel: &Path) -> Command {
    let mut c = Command::new("qemu-system-riscv32");
    c.args(["-machine", "virt", "-m", "128M", "-smp", "1"])
        .args(["-bios", &bios()])
        .args(["-nographic", "-kernel"])
        .arg(kernel);
    c
}

fn run(opts: &Opts) {
    let kernel = build_kernel(opts);
    let mut c = qemu(&kernel);
    if opts.gdb {
        c.args(["-s", "-S"]);
        println!("QEMU is waiting for GDB on localhost:1234");
    }
    check(c.status(), "qemu-system-riscv32 (is QEMU installed?)");
}

fn test(opts: &Opts) {
    println!("==> host unit tests");
    check(
        cargo()
            .args(["test", "--workspace", "--exclude", "kernel"])
            .status(),
        "host tests",
    );

    println!("==> in-kernel tests (ktest)");
    let kernel = build_kernel_with(opts, &["ktest"], "kernel-ktest");
    expect_output("ktest", &kernel, KTEST_MARKER);

    println!("==> QEMU boot test");
    let kernel = build_kernel(opts);
    expect_output("boot test", &kernel, BOOT_OK_MARKER);
    println!("\n==> all tests passed");
}

/// Boots `kernel` headless and fails unless `marker` appears without a panic.
fn expect_output(what: &str, kernel: &Path, marker: &str) {
    let output = boot_and_capture(kernel);
    let log = root().join("target").join("serial.log");
    let _ = std::fs::write(&log, &output);
    let shown: String = output
        .lines()
        .skip_while(|l| !l.starts_with("Rux32"))
        .map(|l| format!("{l}\n"))
        .collect();
    print!("{shown}");
    if output.contains(PANIC_MARKER) {
        fail(&format!("{what}: kernel panicked (log: {})", log.display()));
    }
    if !output.contains(marker) {
        fail(&format!(
            "{what}: `{marker}` not seen within {BOOT_TIMEOUT:?} (log: {})",
            log.display()
        ));
    }
}

/// Boots the kernel headless and returns its serial output. QEMU is killed
/// if it has not powered off by itself within `BOOT_TIMEOUT`.
fn boot_and_capture(kernel: &Path) -> String {
    let mut child = qemu(kernel)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap_or_else(|e| fail(&format!("could not start qemu-system-riscv32: {e}")));
    let mut stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let start = Instant::now();
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        if start.elapsed() > BOOT_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let buf = rx.recv_timeout(Duration::from_secs(5)).unwrap_or_default();
    String::from_utf8_lossy(&buf).replace('\r', "")
}

/// Directory holding the `llvm-tools` binaries of the active toolchain.
fn llvm_tool(name: &str) -> PathBuf {
    let out = Command::new("rustc")
        .current_dir(root())
        .args(["--print", "sysroot"])
        .output()
        .unwrap_or_else(|e| fail(&format!("rustc: {e}")));
    let sysroot = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let host = Command::new("rustc")
        .current_dir(root())
        .arg("-vV")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let host = host
        .lines()
        .find_map(|l| l.strip_prefix("host: "))
        .unwrap_or("x86_64-unknown-linux-gnu")
        .to_string();
    Path::new(&sysroot)
        .join("lib/rustlib")
        .join(host)
        .join("bin")
        .join(name)
}

fn addr2line(opts: &Opts, addrs: &[String]) {
    if addrs.is_empty() {
        fail("addr2line: give one or more addresses");
    }
    let kernel = build_kernel(opts);
    // llvm-tools ships no symbolizer, so map addresses to the nearest
    // preceding function symbol from `llvm-nm`.
    let out = Command::new(llvm_tool("llvm-nm"))
        .args(["-n", "-C", "--defined-only"])
        .arg(&kernel)
        .output()
        .unwrap_or_else(|e| fail(&format!("llvm-nm: {e}")));
    let mut syms: Vec<(u64, String)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, ' ');
            let addr = u64::from_str_radix(it.next()?, 16).ok()?;
            let kind = it.next()?;
            let name = it.next()?.to_string();
            matches!(kind, "t" | "T").then_some((addr, name))
        })
        .collect();
    syms.sort();
    for a in addrs {
        let addr = u64::from_str_radix(a.trim_start_matches("0x"), 16)
            .unwrap_or_else(|_| fail(&format!("bad address `{a}`")));
        match syms.iter().rev().find(|(s, _)| *s <= addr) {
            Some((s, name)) => println!("{addr:#010x}  {name}+{:#x}", addr - s),
            None => println!("{addr:#010x}  ??"),
        }
    }
}
