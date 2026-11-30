//! `cargo xtask rxc-test`: the rxc golden suite. Each tests/rxc/*.rs is a
//! valid Rust program; it is compiled with the host `rustc` (expected
//! output) and with rxc (run on the rux-emu user-mode runner), and the
//! stdout and exit code must match.

use crate::{fail, root};
use std::path::Path;
use std::process::Command;

pub struct Outcome {
    pub stdout: Vec<u8>,
    pub code: i32,
}

fn expected(src: &Path, tmp: &Path) -> Outcome {
    let exe = tmp.join(src.file_stem().unwrap());
    let st = Command::new("rustc")
        .args([
            "--edition",
            "2021",
            "-O",
            "-C",
            "overflow-checks=off",
            "--cap-lints",
            "allow",
            "-o",
        ])
        .arg(&exe)
        .arg(src)
        .status()
        .unwrap_or_else(|e| fail(&format!("rustc: {e}")));
    if !st.success() {
        fail(&format!(
            "{}: rustc rejected the program (golden programs must be valid Rust)",
            src.display()
        ));
    }
    let out = Command::new(&exe).output().unwrap();
    Outcome {
        stdout: out.stdout,
        code: out.status.code().unwrap_or(-1),
    }
}

pub fn compile_rxc(src: &Path) -> Result<Vec<u8>, String> {
    let text = std::fs::read_to_string(src).unwrap();
    let dir = src.parent().unwrap().to_path_buf();
    let mut loader = |rel: &str| std::fs::read_to_string(dir.join(format!("{rel}.rs"))).ok();
    rxc::compile(
        &src.file_name().unwrap().to_string_lossy(),
        &text,
        &mut loader,
    )
}

pub fn run() {
    let dir = root().join("tests/rxc");
    let tmp = root().join("target/rxc-test");
    std::fs::create_dir_all(&tmp).unwrap();
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "rs"))
        .collect();
    files.sort();
    if let Ok(only) = std::env::var("RXC_TEST") {
        files.retain(|f| f.to_string_lossy().contains(&only));
    }
    let mut failed = Vec::new();
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        let want = expected(f, &tmp);
        let elf = match compile_rxc(f) {
            Ok(e) => e,
            Err(e) => {
                println!("rxc {name}: COMPILE ERROR\n  {e}");
                failed.push(name);
                continue;
            }
        };
        std::fs::write(
            tmp.join(format!("{}.rux", f.file_stem().unwrap().to_string_lossy())),
            &elf,
        )
        .unwrap();
        let r = rux_emu_core::user::run_user_program(&elf, &[&name], &[], 500_000_000);
        let ok = r.error.is_none() && r.stdout == want.stdout && r.exit_code == want.code;
        if ok {
            println!("rxc {name}: ok ({} instructions)", r.instructions);
        } else {
            println!("rxc {name}: FAILED");
            if let Some(e) = &r.error {
                println!("  emulator: {e}");
            }
            if r.exit_code != want.code {
                println!("  exit code {} (expected {})", r.exit_code, want.code);
            }
            if r.stdout != want.stdout {
                let got = String::from_utf8_lossy(&r.stdout);
                let exp = String::from_utf8_lossy(&want.stdout);
                for (i, (g, e)) in got.lines().zip(exp.lines()).enumerate() {
                    if g != e {
                        println!("  line {}: got {g:?}\n          expected {e:?}", i + 1);
                        break;
                    }
                }
                if got.lines().count() != exp.lines().count() {
                    println!(
                        "  {} lines (expected {})",
                        got.lines().count(),
                        exp.lines().count()
                    );
                }
            }
            if !r.stderr.is_empty() {
                println!(
                    "  stderr: {}",
                    String::from_utf8_lossy(&r.stderr).trim_end()
                );
            }
            failed.push(name);
        }
    }
    if !failed.is_empty() {
        fail(&format!(
            "{} of {} rxc golden tests failed: {}",
            failed.len(),
            files.len(),
            failed.join(", ")
        ));
    }
    println!("all {} rxc golden tests passed", files.len());
}
