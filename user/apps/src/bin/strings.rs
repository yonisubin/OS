//! strings: print printable character sequences (-n MIN, default 4).
#![no_std]
#![no_main]

use apps::{getopt, Out};
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, mut files) = match getopt(env::args(), "an:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("strings: {e}");
            return 1;
        }
    };
    let min: usize = opts
        .iter()
        .find(|(o, _)| *o == 'n')
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(4);
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut out = Out::new();
    for f in &files {
        let Ok(d) = apps::read_input(f) else { continue };
        let mut run = Vec::new();
        for &b in d.iter().chain(core::iter::once(&0u8)) {
            if (32..127).contains(&b) || b == b'\t' {
                run.push(b);
            } else {
                if run.len() >= min {
                    out.write(&run);
                    out.write(b"\n");
                }
                run.clear();
            }
        }
    }
    0
}
