//! split: split a file into pieces (-l LINES, default 1000; -b SIZE;
//! -a SUFFIX_LEN; -d numeric suffixes).
#![no_std]
#![no_main]

use apps::getopt;
use ulib::prelude::*;

fn suffix(mut n: usize, len: usize, numeric: bool) -> String {
    let base = if numeric { 10 } else { 26 };
    let mut s = Vec::new();
    for _ in 0..len {
        let d = n % base;
        s.push(if numeric {
            (b'0' + d as u8) as char
        } else {
            (b'a' + d as u8) as char
        });
        n /= base;
    }
    s.iter().rev().collect()
}

#[no_mangle]
pub fn main() -> i32 {
    let (opts, files) = match getopt(env::args(), "l:b:a:d") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("split: {e}");
            return 1;
        }
    };
    let get = |c| {
        opts.iter()
            .rev()
            .find(|(o, _)| *o == c)
            .map(|(_, v)| v.clone())
    };
    let lines: usize = get('l').and_then(|v| v.parse().ok()).unwrap_or(1000).max(1);
    let bytes = get('b')
        .and_then(|v| apps::parse_size(&v))
        .map(|b| b as usize);
    let slen: usize = get('a').and_then(|v| v.parse().ok()).unwrap_or(2);
    let numeric = opts.iter().any(|(o, _)| *o == 'd');
    let input = files.first().cloned().unwrap_or_else(|| String::from("-"));
    let prefix = files.get(1).cloned().unwrap_or_else(|| String::from("x"));
    let data = match apps::read_input(&input) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("split: {input}: {e}");
            return 1;
        }
    };
    let mut pieces: Vec<&[u8]> = Vec::new();
    match bytes {
        Some(b) => pieces.extend(data.chunks(b.max(1))),
        None => {
            let mut start = 0;
            let mut count = 0;
            for (i, &c) in data.iter().enumerate() {
                if c == b'\n' {
                    count += 1;
                    if count == lines {
                        pieces.push(&data[start..=i]);
                        start = i + 1;
                        count = 0;
                    }
                }
            }
            if start < data.len() {
                pieces.push(&data[start..]);
            }
        }
    }
    for (i, p) in pieces.iter().enumerate() {
        let name = format!("{prefix}{}", suffix(i, slen, numeric));
        if let Err(e) = fs::write(&name, p) {
            eprintln!("split: {name}: {e}");
            return 1;
        }
    }
    0
}
