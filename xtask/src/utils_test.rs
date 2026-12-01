//! `cargo xtask utils-test`: golden tests for Rux32 programs, run on the
//! rux-emu user-mode runner (standard input in, standard output out).
//!
//! Each tests/utils/*.t file holds cases:
//! ```text
//! $ sed -n 's/a/b/p'     command line (shell-style quoting)
//! < input line           standard input (repeatable)
//! > expected line        expected standard output (repeatable)
//! ? 1                    expected exit status (default 0)
//! ```

use crate::{fail, out_dir, root};

struct Case {
    line: usize,
    argv: Vec<String>,
    stdin: String,
    stdout: String,
    code: i32,
}

fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut have = false;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' => {
                if have {
                    out.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            '\'' => {
                have = true;
                for c in it.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    cur.push(c);
                }
            }
            '"' => {
                have = true;
                while let Some(c) = it.next() {
                    match c {
                        '"' => break,
                        '\\' => {
                            if let Some(n) = it.next() {
                                if !matches!(n, '"' | '\\' | '$') {
                                    cur.push('\\');
                                }
                                cur.push(n);
                            }
                        }
                        _ => cur.push(c),
                    }
                }
            }
            '\\' => {
                have = true;
                if let Some(n) = it.next() {
                    cur.push(n);
                }
            }
            _ => {
                have = true;
                cur.push(c);
            }
        }
    }
    if have {
        out.push(cur);
    }
    out
}

fn parse(text: &str) -> Vec<Case> {
    let mut cases: Vec<Case> = Vec::new();
    for (i, l) in text.lines().enumerate() {
        if let Some(cmd) = l.strip_prefix("$ ") {
            cases.push(Case {
                line: i + 1,
                argv: split_args(cmd),
                stdin: String::new(),
                stdout: String::new(),
                code: 0,
            });
            continue;
        }
        let Some(c) = cases.last_mut() else { continue };
        if let Some(t) = l.strip_prefix("< ").or_else(|| (l == "<").then_some("")) {
            c.stdin.push_str(t);
            c.stdin.push('\n');
        } else if let Some(t) = l.strip_prefix("> ").or_else(|| (l == ">").then_some("")) {
            c.stdout.push_str(t);
            c.stdout.push('\n');
        } else if let Some(t) = l.strip_prefix("? ") {
            c.code = t.trim().parse().unwrap_or(0);
        }
    }
    cases
}

pub fn run() {
    let dir = root().join("tests/utils");
    let bins = out_dir().join("bin");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "t"))
        .collect();
    files.sort();
    if let Ok(only) = std::env::var("UTILS_TEST") {
        files.retain(|f| f.to_string_lossy().contains(&only));
    }
    let mut total = 0;
    let mut failed = 0;
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        for c in parse(&std::fs::read_to_string(f).unwrap()) {
            total += 1;
            let prog = bins.join(&c.argv[0]);
            let elf = std::fs::read(&prog)
                .unwrap_or_else(|e| fail(&format!("{name}:{}: {}: {e}", c.line, prog.display())));
            let args: Vec<&str> = c.argv.iter().map(|s| s.as_str()).collect();
            let r = rux_emu_core::user::run_user_program(
                &elf,
                &args,
                c.stdin.as_bytes(),
                2_000_000_000,
            );
            let got = String::from_utf8_lossy(&r.stdout).to_string();
            if got != c.stdout || r.exit_code != c.code {
                failed += 1;
                eprintln!("FAIL {name}:{}: {}", c.line, c.argv.join(" "));
                eprintln!("  expected (status {}):\n{}", c.code, indent(&c.stdout));
                eprintln!("  got (status {}):\n{}", r.exit_code, indent(&got));
                if !r.stderr.is_empty() {
                    eprintln!("  stderr:\n{}", indent(&String::from_utf8_lossy(&r.stderr)));
                }
            }
        }
    }
    if failed > 0 {
        fail(&format!("{failed} of {total} utility tests failed"));
    }
    println!("all {total} utility tests passed");
}

fn indent(s: &str) -> String {
    s.lines()
        .map(|l| format!("    |{l}"))
        .collect::<Vec<_>>()
        .join("\n")
}
