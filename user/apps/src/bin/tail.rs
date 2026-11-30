//! tail: output the last lines of files.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut n = 10usize;
    let mut files = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a == "-n" && i + 1 < args.len() {
            n = args[i + 1].parse().unwrap_or(10);
            i += 1;
        } else if let Some(v) = a
            .strip_prefix('-')
            .filter(|v| v.chars().all(|c| c.is_ascii_digit()) && !v.is_empty())
        {
            n = v.parse().unwrap_or(10);
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut st = 0;
    for f in &files {
        match read_input(f) {
            Ok(d) => {
                let lines: Vec<&[u8]> = d.split_inclusive(|&b| b == b'\n').collect();
                let start = lines.len().saturating_sub(n);
                let mut out = Vec::new();
                for l in &lines[start..] {
                    out.extend_from_slice(l);
                }
                let _ = io::write_all(1, &out);
            }
            Err(e) => {
                eprintln!("tail: {f}: {e}");
                st = 1;
            }
        }
    }
    st
}
