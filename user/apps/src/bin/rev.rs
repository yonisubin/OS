//! rev: reverse the characters of each line.
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let mut files: Vec<String> = env::args()[1..].to_vec();
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut out = Out::new();
    for f in &files {
        match apps::read_input(f) {
            Ok(d) => {
                for l in apps::lines(&d) {
                    let s: String = String::from_utf8_lossy(l).chars().rev().collect();
                    out.line(&s);
                }
            }
            Err(e) => eprintln!("rev: {f}: {e}"),
        }
    }
    0
}
