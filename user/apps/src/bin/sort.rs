//! sort: sort lines of text.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (flags, mut files) = parse_flags(env::args());
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut lines: Vec<String> = Vec::new();
    for f in &files {
        match read_input(f) {
            Ok(d) => lines.extend(String::from_utf8_lossy(&d).lines().map(String::from)),
            Err(e) => {
                eprintln!("sort: {f}: {e}");
                return 2;
            }
        }
    }
    if flags.contains(&'n') {
        let key = |s: &String| {
            s.trim()
                .split(|c: char| !c.is_ascii_digit() && c != '-')
                .next()
                .and_then(|n| n.parse::<i64>().ok())
                .unwrap_or(0)
        };
        lines.sort_by_key(key);
    } else {
        lines.sort();
    }
    if flags.contains(&'r') {
        lines.reverse();
    }
    if flags.contains(&'u') {
        lines.dedup();
    }
    let mut out = String::new();
    for l in lines {
        out.push_str(&l);
        out.push('\n');
    }
    let _ = io::write_all(1, out.as_bytes());
    0
}
