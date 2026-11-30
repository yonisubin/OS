//! truncate: set file sizes (-s [+-<>]SIZE, -c no create, -r REF).
#![no_std]
#![no_main]

use apps::getopt;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, files) = match getopt(env::args(), "cs:r:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("truncate: {e}");
            return 1;
        }
    };
    let no_create = opts.iter().any(|(o, _)| *o == 'c');
    let spec = opts.iter().find(|(o, _)| *o == 's').map(|(_, v)| v.clone());
    let reff = opts.iter().find(|(o, _)| *o == 'r').map(|(_, v)| v.clone());
    let mut st = 0;
    for f in &files {
        let cur = fs::stat(f).map(|s| s.size).unwrap_or(0);
        let size = if let Some(r) = &reff {
            fs::stat(r).map(|s| s.size).unwrap_or(0)
        } else if let Some(s) = &spec {
            let (op, n) = match s.chars().next() {
                Some(c @ ('+' | '-' | '<' | '>')) => (c, &s[1..]),
                _ => ('=', s.as_str()),
            };
            let n = apps::parse_size(n).unwrap_or(0);
            match op {
                '+' => cur + n,
                '-' => cur.saturating_sub(n),
                '<' => cur.min(n),
                '>' => cur.max(n),
                _ => n,
            }
        } else {
            eprintln!("truncate: you must specify -s or -r");
            return 1;
        };
        if !fs::exists(f) && no_create {
            continue;
        }
        use abi::fcntl::*;
        match sys::openat(AT_FDCWD, &fs::cstr(f), O_WRONLY | O_CREAT, 0o644) {
            Ok(fd) => {
                if let Err(e) = sys::ftruncate(fd, size) {
                    eprintln!("truncate: {f}: {e}");
                    st = 1;
                }
                let _ = sys::close(fd);
            }
            Err(e) => {
                eprintln!("truncate: {f}: {e}");
                st = 1;
            }
        }
    }
    st
}
