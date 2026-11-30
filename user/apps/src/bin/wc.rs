//! wc: count lines, words and bytes.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (flags, mut files) = parse_flags(env::args());
    let all = flags.is_empty();
    let (l, w, c) = (
        all || flags.contains(&'l'),
        all || flags.contains(&'w'),
        all || flags.contains(&'c'),
    );
    let named = !files.is_empty();
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut tot = (0, 0, 0);
    let mut st = 0;
    for f in &files {
        let data = match read_input(f) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("wc: {f}: {e}");
                st = 1;
                continue;
            }
        };
        let lines = data.iter().filter(|&&b| b == b'\n').count();
        let words = data
            .split(|b| b.is_ascii_whitespace())
            .filter(|w| !w.is_empty())
            .count();
        tot = (tot.0 + lines, tot.1 + words, tot.2 + data.len());
        let mut out = String::new();
        if l {
            out.push_str(&format!("{lines:>7} "));
        }
        if w {
            out.push_str(&format!("{words:>7} "));
        }
        if c {
            out.push_str(&format!("{:>7} ", data.len()));
        }
        if named {
            out.push_str(f);
        }
        println!("{}", out.trim_end());
    }
    if files.len() > 1 {
        println!("{:>7} {:>7} {:>7} total", tot.0, tot.1, tot.2);
    }
    st
}
