//! factor: print prime factors of numbers.
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

fn factors(mut n: u64) -> Vec<u64> {
    let mut v = Vec::new();
    let mut d = 2;
    while d * d <= n {
        while n.is_multiple_of(d) {
            v.push(d);
            n /= d;
        }
        d += if d == 2 { 1 } else { 2 };
    }
    if n > 1 {
        v.push(n);
    }
    v
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let nums: Vec<String> = if args.len() > 1 {
        args[1..].to_vec()
    } else {
        let d = io::read_to_end(0).unwrap_or_default();
        String::from_utf8_lossy(&d)
            .split_whitespace()
            .map(String::from)
            .collect()
    };
    let mut out = Out::new();
    let mut st = 0;
    for s in nums {
        match s.parse::<u64>() {
            Ok(n) => {
                let f: Vec<String> = factors(n).iter().map(|x| format!("{x}")).collect();
                out.line(&format!("{n}: {}", f.join(" ")));
            }
            Err(_) => {
                eprintln!("factor: '{s}' is not a valid positive integer");
                st = 1;
            }
        }
    }
    st
}
