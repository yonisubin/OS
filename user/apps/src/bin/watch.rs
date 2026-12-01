//! watch: run a command repeatedly, showing its output full-screen
//! (-n SECS interval, -t no title). Press q or Ctrl-C to quit.
#![no_std]
#![no_main]

use ulib::prelude::*;
use ulib::term::{self, Key};

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut interval = 2000i32;
    let mut title = true;
    let mut i = 1;
    while i < args.len() && args[i].starts_with('-') {
        match args[i].as_str() {
            "-n" => {
                i += 1;
                interval = args
                    .get(i)
                    .and_then(|v| v.parse::<f64>().ok())
                    .map_or(2000, |s| (s * 1000.0) as i32)
                    .max(100);
            }
            "-t" => title = false,
            _ => {}
        }
        i += 1;
    }
    if i >= args.len() {
        eprintln!("usage: watch [-n SECS] [-t] COMMAND");
        return 1;
    }
    let cmd = args[i..].join(" ");
    let raw = term::RawMode::enable(0, false).ok();
    print!("{}", term::ansi::ALT_SCREEN);
    loop {
        let out = run(&cmd);
        let (rows, cols) = term::size(1);
        let mut s = String::from(term::ansi::CLEAR);
        let mut used = 0;
        if title {
            let (_, _, _, h, m, sec, _) = ulib::time::civil(ulib::time::now());
            let left = format!(
                "Every {}.{}s: {cmd}",
                interval / 1000,
                interval % 1000 / 100
            );
            let right = format!("{h:02}:{m:02}:{sec:02}");
            let pad = cols.saturating_sub(left.chars().count() + right.len());
            s.push_str(&format!("{left}{:pad$}{right}\n\n", ""));
            used = 2;
        }
        for l in out.lines().take(rows.saturating_sub(used + 1)) {
            let l: String = l.chars().take(cols).collect();
            s.push_str(&l);
            s.push_str("\r\n");
        }
        let _ = io::write_all(1, s.replace("\r\n", "\n").as_bytes());
        if term::wait_input(0, interval) {
            if let Key::Char('q') | Key::Ctrl('c') = term::read_key(0) {
                break;
            }
        }
    }
    print!("{}", term::ansi::MAIN_SCREEN);
    drop(raw);
    0
}

fn run(cmd: &str) -> String {
    let Ok([r, w]) = sys::pipe() else {
        return String::new();
    };
    match sys::fork() {
        Ok(0) => {
            let _ = sys::close(r);
            let _ = sys::dup2(w, 1);
            let _ = sys::dup2(w, 2);
            let _ = sys::close(w);
            let e = process::exec("/bin/sh", &["sh", "-c", cmd]);
            eprintln!("watch: {e}");
            process::exit(127);
        }
        Ok(pid) => {
            let _ = sys::close(w);
            let d = io::read_to_end(r).unwrap_or_default();
            let _ = sys::close(r);
            let _ = process::wait(pid);
            String::from_utf8_lossy(&d).into_owned()
        }
        Err(_) => String::new(),
    }
}
