//! Rux32 build orchestrator: `cargo xtask <command>`.

mod bundle;
mod gui_test;
mod hostnet;
mod rxc_test;
mod scenario;
mod utils_test;
mod web;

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
const INIT_TEST_MARKER: &str = "[init] all tests passed";
const BOOT_TIMEOUT: Duration = Duration::from_secs(120);

const USAGE: &str = "\
Usage: cargo xtask <command> [options]

Commands:
  build       Build user programs, the initrd and the kernel  [--release]
  run         Build and boot from target/rux32/disk.img (created when missing
              or out of date)  [--release] [--gdb] [--fresh] [--ram] [--emu] [--gui]
              [--share DIR] (the folder appears in Rux32 at /mnt/host)
  image       (Re)create target/rux32/disk.img
  test        Host tests, in-kernel tests, boot self-tests and
              shell scenarios                          [--release] [--emu]

  --emu       Use the built-in emulator (rux-emu) instead of QEMU
  --gui       Add a display, keyboard and tablet (virtio GPU and input);
              QEMU opens a window, the serial console stays in the terminal
  scenarios   Run only the shell scenarios (RUX32_SCENARIO=name to filter)
  gui-test    Run only the graphical desktop test (rux-emu with a display)
  web [serve] [test]  Build the browser version into target/web; `serve`
              hosts it on http://127.0.0.1:8032, `test` runs the headless
              browser test (desktop and phone)
  utils-test  Golden tests of user programs on the user-mode emulator
  ca-bundle   Regenerate user/rootfs/etc/ssl/certs/ca-bundle.pem from the
              host's Mozilla roots (/usr/share/ca-certificates/mozilla)
  bundle      Build the release bundle for this platform
              (target/bundle/rux32-<platform>.tar.gz or .zip)
  rxc-test    Golden tests of the rxc compiler (vs rustc)  (RXC_TEST=name)
  addr2line <addr>...  Map kernel addresses to function names
  help        Show this message

Inside QEMU, press Ctrl-A then X to quit.";

pub struct Opts {
    pub emu: bool,
    pub release: bool,
    pub gdb: bool,
    pub fresh: bool,
    pub ram: bool,
    pub gui: bool,
    /// A host folder to share with the guest (`run --share DIR`).
    pub share: Option<PathBuf>,
}

/// Size of the generated disk image.
const DISK_MB: u64 = 64;

fn main() {
    let mut args = env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| "help".into());
    let mut opts = Opts {
        emu: false,
        release: false,
        gdb: false,
        fresh: false,
        ram: false,
        gui: false,
        share: None,
    };
    let mut free = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--release" => opts.release = true,
            "--gdb" => opts.gdb = true,
            "--fresh" => opts.fresh = true,
            "--ram" => opts.ram = true,
            "--emu" => opts.emu = true,
            "--gui" => opts.gui = true,
            "--share" => {
                opts.share = Some(PathBuf::from(
                    args.next()
                        .unwrap_or_else(|| fail("--share needs a directory")),
                ))
            }
            other if other.starts_with("--") => {
                fail(&format!("unknown option `{other}`\n\n{USAGE}"))
            }
            other => free.push(other.to_string()),
        }
    }
    match cmd.as_str() {
        "build" => {
            let k = build_all(&opts, &[], "kernel");
            println!("kernel: {}", k.display());
        }
        "run" => run(&opts),
        "image" => {
            let (_, files) = build_all_files(&opts);
            let img = out_dir().join("disk.img");
            make_image(&img, &files);
            println!("disk image: {}", img.display());
        }
        "test" => test(&opts),
        "gui-test" => {
            let (kernel, files) = build_all_files(&opts);
            gui_test::run(&kernel, &files);
        }
        "scenarios" => {
            if opts.emu {
                use_emu();
            }
            let (kernel, files) = build_all_files(&opts);
            let img = out_dir().join("test-disk.img");
            make_image(&img, &files);
            scenario::run_all_with(&kernel, Some(&img), &root().join("tests/scenarios"));
        }
        "addr2line" => addr2line(&opts, &free),
        "web" => web::web(&opts, &free),
        "rxc-test" => rxc_test::run(),
        "utils-test" => {
            build_rootfs();
            utils_test::run()
        }
        "bundle" => {
            bundle::bundle(&opts);
        }
        "ca-bundle" => ca_bundle(),
        "help" | "-h" | "--help" => println!("{USAGE}"),
        other => fail(&format!("unknown command `{other}`\n\n{USAGE}")),
    }
}

/// Writes the guest's trusted roots from the host's Mozilla set. Only that
/// directory is read: /etc/ssl/certs may also hold local (proxy) CAs.
fn ca_bundle() {
    let src = Path::new("/usr/share/ca-certificates/mozilla");
    let mut names: Vec<PathBuf> = std::fs::read_dir(src)
        .unwrap_or_else(|e| fail(&format!("{}: {e}", src.display())))
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "crt"))
        .collect();
    names.sort();
    let date = Command::new("date")
        .args(["-u", "+%Y-%m-%d"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let mut out = format!(
        "# Trusted root certificates for Rux32 ({} roots).\n\
         # The Mozilla root program set, from the host's ca-certificates\n\
         # package ({}), on {date}.\n\
         # Regenerate with: cargo xtask ca-bundle\n",
        names.len(),
        src.display()
    );
    for p in &names {
        let pem = std::fs::read_to_string(p).unwrap();
        let name = p.file_stem().unwrap().to_string_lossy().replace('_', " ");
        out.push_str(&format!("\n# {name}\n{}", pem.trim_end()));
        out.push('\n');
    }
    let dst = root().join("user/rootfs/etc/ssl/certs/ca-bundle.pem");
    std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
    std::fs::write(&dst, out).unwrap();
    println!("{}: {} roots", dst.display(), names.len());
}

pub fn fail(msg: &str) -> ! {
    eprintln!("xtask: {msg}");
    exit(1);
}

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

pub fn out_dir() -> PathBuf {
    let d = root().join("target").join("rux32");
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub fn cargo() -> Command {
    let mut c = Command::new(env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    c.current_dir(root());
    c
}

pub fn check(status: std::io::Result<std::process::ExitStatus>, what: &str) {
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => fail(&format!("{what} failed ({s})")),
        Err(e) => fail(&format!("could not start {what}: {e}")),
    }
}

// ---------------------------------------------------------------------------
// Building

/// Names of the user programs (`user/apps/src/bin/*.rs`).
/// Packages with user programs (each `src/bin/*.rs` is installed).
const USER_PACKAGES: &[(&str, &str)] = &[("apps", "user/apps"), ("gui", "user/gui")];

fn user_programs() -> Vec<String> {
    let mut v: Vec<String> = USER_PACKAGES
        .iter()
        .flat_map(|(_, dir)| std::fs::read_dir(root().join(dir).join("src/bin")).unwrap())
        .filter_map(|e| {
            let p = e.ok()?.path();
            (p.extension()? == "rs").then(|| p.file_stem().unwrap().to_string_lossy().to_string())
        })
        .collect();
    v.sort();
    v
}

/// Builds the user programs (always optimized) and returns
/// (path in the file system, mode, contents) for each file of the root
/// Programs installed set-user-ID root.
const SETUID_PROGRAMS: &[&str] = &["su", "sudo", "passwd", "crontab", "at"];

/// Default accounts: (name, password). Hashes are generated at build time.
const DEFAULT_PASSWORDS: &[(&str, &str)] = &[("root", "rux32"), ("user", "user")];

/// Extra names for programs (symbolic links in /bin).
const ALIASES: &[(&str, &str)] = &[
    ("[", "test"),
    ("ss", "netstat"),
    ("atq", "at"),
    ("atrm", "at"),
    ("egrep", "grep"),
    ("fgrep", "grep"),
    ("unexpand", "expand"),
    ("gunzip", "gzip"),
    ("zcat", "gzip"),
    ("md5sum", "hashsum"),
    ("sha1sum", "hashsum"),
    ("sha224sum", "hashsum"),
    ("sha256sum", "hashsum"),
    ("sha384sum", "hashsum"),
    ("sha512sum", "hashsum"),
    ("more", "less"),
    ("pkill", "pgrep"),
    ("pidof", "pgrep"),
    ("view", "vi"),
    ("nano", "edit"),
    ("dir", "ls"),
    ("realpath", "readlink"),
    ("apropos", "man"),
];

/// file system: programs plus everything under `user/rootfs`.
fn build_rootfs() -> Vec<(String, u16, Vec<u8>)> {
    check(
        cargo()
            .args(["build", "--package", "apps", "--package", "gui"])
            .args(["--target", TARGET, "--release"])
            .status(),
        "user programs build",
    );
    let bin_dir = root().join("target").join(TARGET).join("release");
    let strip = llvm_tool("llvm-strip");
    let stage = out_dir().join("bin");
    std::fs::create_dir_all(&stage).unwrap();
    let mut files = Vec::new();
    for name in user_programs() {
        let src = bin_dir.join(&name);
        let dst = stage.join(&name);
        check(
            Command::new(&strip)
                .args(["--strip-all", "-o"])
                .arg(&dst)
                .arg(&src)
                .status(),
            "llvm-strip",
        );
        let data = std::fs::read(&dst).unwrap();
        let dir = if name == "init" { "sbin" } else { "bin" };
        // Programs that switch users run set-user-ID root.
        let mode = if SETUID_PROGRAMS.contains(&name.as_str()) {
            0o104755u16
        } else {
            0o100755u16
        };
        files.push((format!("{dir}/{name}"), mode, data));
    }
    // Manual pages generated from each program's documentation comment.
    let src_dir = root().join("user/apps/src/bin");
    for name in user_programs() {
        if let Ok(src) = std::fs::read_to_string(src_dir.join(format!("{name}.rs"))) {
            let sec = if name == "init" { "8" } else { "1" };
            if let Some(page) = man_page(&name, sec, &src) {
                files.push((
                    format!("usr/share/man/man{sec}/{name}.{sec}"),
                    0o100644u16,
                    page.into_bytes(),
                ));
            }
        }
    }
    // Programs that are installed under several names.
    for (alias, target) in ALIASES {
        files.push((
            format!("bin/{alias}"),
            0o120777u16,
            target.as_bytes().to_vec(),
        ));
    }
    let extra = root().join("user/rootfs");
    if extra.exists() {
        collect_tree(&extra, &extra, &mut files);
    }
    // /etc/shadow with SHA-256 crypt hashes (fixed salts keep the image
    // reproducible). Readable by root only.
    let mut shadow = String::new();
    for (i, (name, pw)) in DEFAULT_PASSWORDS.iter().enumerate() {
        let salt = format!("rux32default{i}");
        let hash = textkit::crypt::sha256_crypt(pw, &salt, 1000);
        shadow.push_str(&format!("{name}:{hash}:19000:0:99999:7:::\n"));
    }
    files.push((String::from("etc/shadow"), 0o100600, shadow.into_bytes()));
    files
}

/// Builds a roff manual page from a program's leading `//!` comment:
/// the first line is the NAME line, the rest the description.
fn man_page(name: &str, sec: &str, src: &str) -> Option<String> {
    let doc: Vec<&str> = src
        .lines()
        .take_while(|l| l.starts_with("//!"))
        .map(|l| l.trim_start_matches("//!").trim())
        .collect();
    if doc.is_empty() {
        return None;
    }
    let esc = |s: &str| s.replace('\\', "\\e").replace('-', "\\-");
    let first = doc[0];
    let summary = first.split_once(": ").map_or(first, |(_, d)| d);
    let mut page = format!(
        ".TH {} {sec} \"Rux32\" \"Rux32 manual\"\n",
        name.to_uppercase()
    );
    page.push_str(&format!(".SH NAME\n{} \\- {}\n", esc(name), esc(summary)));
    page.push_str(&format!(".SH DESCRIPTION\n{}\n", esc(summary)));
    let mut rest: Vec<&str> = doc[1..].to_vec();
    while rest.first().is_some_and(|l| l.is_empty()) {
        rest.remove(0);
    }
    if !rest.is_empty() {
        page.push_str(".PP\n");
        for l in rest {
            if l.is_empty() {
                page.push_str(".PP\n");
            } else {
                page.push_str(&esc(l));
                page.push('\n');
            }
        }
    }
    page.push_str(".SH SEE ALSO\n.BR intro (1)\n");
    Some(page)
}

fn collect_tree(base: &Path, dir: &Path, out: &mut Vec<(String, u16, Vec<u8>)>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
    entries.sort_by_key(|e| e.path());
    for e in entries {
        let p = e.path();
        let rel = p
            .strip_prefix(base)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if p.is_dir() {
            out.push((rel.clone(), 0o040755, Vec::new()));
            collect_tree(base, &p, out);
        } else {
            let data = std::fs::read(&p).unwrap();
            let exec = is_executable(&p);
            out.push((rel, if exec { 0o100755 } else { 0o100644 }, data));
        }
    }
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p)
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(_: &Path) -> bool {
    false
}

/// Packs files into the initrd format read by `kernel/src/initrd.rs`.
fn pack_initrd(files: &[(String, u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"RUXARCH1");
    out.extend_from_slice(&(files.len() as u32).to_le_bytes());
    for (path, mode, data) in files {
        out.extend_from_slice(&(path.len() as u16).to_le_bytes());
        out.extend_from_slice(&mode.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(path.as_bytes());
        out.extend_from_slice(data);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    out
}

/// Builds the kernel with extra cargo features and copies the ELF to
/// `target/rux32/<name>`.
fn build_kernel_with(opts: &Opts, features: &[&str], name: &str, initrd: Option<&Path>) -> PathBuf {
    let mut c = cargo();
    c.args(["build", "--package", "kernel", "--target", TARGET]);
    if opts.release {
        c.arg("--release");
    }
    if !features.is_empty() {
        c.args(["--features", &features.join(",")]);
    }
    match initrd {
        Some(p) => c.env("RUX32_INITRD", p),
        None => c.env("RUX32_INITRD", ""),
    };
    check(c.status(), "kernel build");
    let profile = if opts.release { "release" } else { "debug" };
    let built = root()
        .join("target")
        .join(TARGET)
        .join(profile)
        .join("kernel");
    let out = out_dir().join(name);
    std::fs::copy(&built, &out).unwrap_or_else(|e| fail(&format!("copy kernel: {e}")));
    out
}

/// Builds user programs, the initrd and a kernel embedding it.
fn build_all(opts: &Opts, features: &[&str], name: &str) -> PathBuf {
    build_all_with(opts, features, name).0
}

pub fn build_all_files(opts: &Opts) -> (PathBuf, Vec<(String, u16, Vec<u8>)>) {
    build_all_with(opts, &[], "kernel")
}

/// Writes an ext2 disk image containing the root file system.
pub fn make_image(path: &Path, files: &[(String, u16, Vec<u8>)]) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0);
    let img =
        mkfs_rux::build_image(DISK_MB, files, now).unwrap_or_else(|e| fail(&format!("mkfs: {e}")));
    std::fs::write(path, img).unwrap();
}

fn build_all_with(
    opts: &Opts,
    features: &[&str],
    name: &str,
) -> (PathBuf, Vec<(String, u16, Vec<u8>)>) {
    let files = build_rootfs();
    let initrd = out_dir().join("initrd.bin");
    let packed = pack_initrd(&files);
    // Only rewrite when changed, so cargo does not rebuild needlessly.
    if std::fs::read(&initrd).ok().as_deref() != Some(&packed[..]) {
        std::fs::write(&initrd, &packed).unwrap();
    }
    (
        build_kernel_with(opts, features, name, Some(&initrd)),
        files,
    )
}

// ---------------------------------------------------------------------------
// Running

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

pub struct Machine<'a> {
    pub kernel: &'a Path,
    pub disk: Option<&'a Path>,
    pub append: &'a str,
    /// Extra QEMU `-netdev user` options (`hostfwd=...`, `tftp=...`).
    pub net_opts: &'a [String],
    /// A host folder shared with the guest (9P mount tag `host`).
    pub share: Option<&'a Path>,
}

static USE_EMU: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether machines get a display and input devices (`--gui`).
static GUI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Display size used with `--gui` on rux-emu.
const GUI_SIZE: &str = "800x600";

/// Whether machines run on rux-emu instead of QEMU.
pub fn using_emu() -> bool {
    USE_EMU.load(std::sync::atomic::Ordering::Relaxed)
}

/// Builds the rux-emu emulator and selects it instead of QEMU.
fn use_emu() {
    check(
        cargo()
            .args(["build", "--package", "rux-emu", "--release"])
            .status(),
        "rux-emu build",
    );
    USE_EMU.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Command that boots a machine: QEMU, or rux-emu after `use_emu()`.
pub fn qemu(m: &Machine) -> Command {
    if USE_EMU.load(std::sync::atomic::Ordering::Relaxed) {
        let exe = if cfg!(windows) {
            "rux-emu.exe"
        } else {
            "rux-emu"
        };
        let mut c = Command::new(root().join("target/release").join(exe));
        if let Some(d) = m.disk {
            c.arg("--disk").arg(d);
        }
        if !m.append.is_empty() {
            c.args(["--append", m.append]);
        }
        for o in m.net_opts {
            if let Some(f) = o.strip_prefix("hostfwd=") {
                c.args(["--hostfwd", f]);
            }
        }
        if let Some(dir) = m.share {
            c.arg("--share").arg(dir);
        }
        if GUI.load(std::sync::atomic::Ordering::Relaxed) {
            c.args(["--display", GUI_SIZE]);
        }
        c.arg(m.kernel);
        return c;
    }
    qemu_command(m)
}

fn qemu_command(m: &Machine) -> Command {
    let mut c = Command::new("qemu-system-riscv32");
    c.args(["-machine", "virt", "-m", "128M", "-smp", "1"])
        .args(["-bios", &bios()])
        // Modern (version 2) virtio-mmio, which the kernel requires.
        .args(["-global", "virtio-mmio.force-legacy=false"]);
    if let Some(dir) = m.share {
        c.arg("-fsdev")
            .arg(format!(
                "local,id=fs0,path={},security_model=none",
                dir.display()
            ))
            .args(["-device", "virtio-9p-device,fsdev=fs0,mount_tag=host"]);
    }
    if GUI.load(std::sync::atomic::Ordering::Relaxed) {
        c.args(["-serial", "mon:stdio"])
            .args(["-device", "virtio-gpu-device"])
            .args(["-device", "virtio-keyboard-device"])
            .args(["-device", "virtio-tablet-device"]);
    } else {
        c.arg("-nographic");
    }
    c.arg("-kernel").arg(m.kernel);
    if !m.append.is_empty() {
        c.args(["-append", m.append]);
    }
    c.args(["-global", "virtio-mmio.force-legacy=false"]);
    if let Some(d) = m.disk {
        c.arg("-drive")
            .arg(format!("file={},format=raw,id=hd0,if=none", d.display()))
            .args(["-device", "virtio-blk-device,drive=hd0"]);
    }
    // User-mode networking: the guest is 10.0.2.15, the host 10.0.2.2.
    let mut netdev = String::from("user,id=n0");
    for o in m.net_opts {
        netdev.push(',');
        netdev.push_str(o);
    }
    c.args(["-netdev", &netdev])
        .args(["-device", "virtio-net-device,netdev=n0"]);
    c
}

fn run(opts: &Opts) {
    if opts.emu {
        use_emu();
    }
    if opts.gui {
        GUI.store(true, std::sync::atomic::Ordering::Relaxed);
        if opts.emu {
            println!(
                "note: rux-emu has no window yet; the display ({GUI_SIZE}) is only \
                 visible in the web version or with `rux-emu --screenshot`"
            );
        }
    }
    let (kernel, files) = build_all_files(opts);
    let img = out_dir().join("disk.img");
    let stale = match (
        std::fs::metadata(&img),
        std::fs::metadata(out_dir().join("initrd.bin")),
    ) {
        (Ok(d), Ok(i)) => d.modified().ok() < i.modified().ok(),
        _ => true,
    };
    if !opts.ram && (opts.fresh || stale) {
        println!("creating {} ({DISK_MB} MiB ext2)", img.display());
        make_image(&img, &files);
    }
    // SSH from the host: `ssh -p 2222 user@localhost` (RUX32_SSH_PORT
    // changes the port, 0 turns the forward off).
    let ssh_port: u16 = env::var("RUX32_SSH_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(2222);
    let mut net_opts = Vec::new();
    if ssh_port != 0 {
        if std::net::TcpListener::bind(("127.0.0.1", ssh_port)).is_ok() {
            net_opts.push(format!("hostfwd=tcp:127.0.0.1:{ssh_port}-:22"));
            println!("ssh into Rux32 with: ssh -p {ssh_port} user@localhost");
        } else {
            println!("note: port {ssh_port} is busy, so there is no SSH forward");
        }
    }
    let mut c = qemu(&Machine {
        kernel: &kernel,
        disk: (!opts.ram).then_some(img.as_path()),
        append: "init.autologin=root",
        net_opts: &net_opts,
        share: opts.share.as_deref(),
    });
    if opts.gdb {
        c.args(["-s", "-S"]);
        println!("QEMU is waiting for GDB on localhost:1234");
    }
    check(c.status(), "qemu-system-riscv32 (is QEMU installed?)");
}

// ---------------------------------------------------------------------------
// Testing

fn test(opts: &Opts) {
    if opts.emu {
        use_emu();
    }
    println!("==> host unit tests");
    check(
        cargo()
            .args([
                "test",
                "--workspace",
                "--exclude",
                "kernel",
                "--exclude",
                "ulib",
                "--exclude",
                "apps",
                "--exclude",
                "gui",
            ])
            .status(),
        "host tests",
    );

    println!("==> rxc golden tests (rxc vs rustc)");
    rxc_test::run();
    println!("==> utility golden tests (rux-emu user mode)");
    // The tests run the built programs (a fresh checkout has none yet).
    build_rootfs();
    utils_test::run();

    println!("==> in-kernel tests (ktest)");
    let kernel = build_kernel_with(opts, &["ktest"], "kernel-ktest", None);
    expect_output("ktest", &kernel, "", KTEST_MARKER);

    println!("==> boot self-tests (init.test=1)");
    let (kernel, files) = build_all_files(opts);
    expect_output("boot self-tests", &kernel, "init.test=1", INIT_TEST_MARKER);

    let scen_dir = root().join("tests/scenarios");
    if scen_dir.exists() {
        println!("==> shell scenarios (root on ext2 disk)");
        let img = out_dir().join("test-disk.img");
        make_image(&img, &files);
        scenario::run_all_with(&kernel, Some(&img), &scen_dir);
        // The disk written by Rux32 must still be readable on the host.
        let marker = mkfs_rux::cat(std::fs::read(&img).unwrap(), "/root/persist.txt")
            .unwrap_or_else(|e| fail(&format!("reading the test disk on the host: {e}")));
        if marker != b"persistent data\n" {
            fail("test disk: /root/persist.txt has unexpected contents");
        }
        println!("host check: /root/persist.txt readable from the image");
    }
    println!("==> graphical desktop (rux-emu with a display)");
    gui_test::run(&kernel, &files);
    println!("\n==> all tests passed");
}

/// Boots `kernel` headless and fails unless `marker` appears without a panic.
fn expect_output(what: &str, kernel: &Path, append: &str, marker: &str) {
    let output = boot_and_capture(kernel, append);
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
    let _ = BOOT_OK_MARKER;
}

/// Boots the kernel headless and returns its serial output. QEMU is killed
/// if it has not powered off by itself within `BOOT_TIMEOUT`.
fn boot_and_capture(kernel: &Path, append: &str) -> String {
    let mut child = qemu(&Machine {
        kernel,
        disk: None,
        append,
        net_opts: &[],
        share: None,
    })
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

// ---------------------------------------------------------------------------
// Tools

/// Path of an `llvm-tools` binary of the active toolchain.
pub fn llvm_tool(name: &str) -> PathBuf {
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
    let exe = if cfg!(windows) { ".exe" } else { "" };
    Path::new(&sysroot)
        .join("lib/rustlib")
        .join(host)
        .join("bin")
        .join(format!("{name}{exe}"))
}

fn addr2line(opts: &Opts, addrs: &[String]) {
    if addrs.is_empty() {
        fail("addr2line: give one or more addresses");
    }
    let kernel = out_dir().join("kernel");
    let kernel = if kernel.exists() {
        kernel
    } else {
        build_all(opts, &[], "kernel")
    };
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
