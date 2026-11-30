//! seq: print a sequence of numbers.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let a: Vec<i64> = env::args()[1..]
        .iter()
        .filter_map(|s| s.parse().ok())
        .collect();
    let (first, step, last) = match a.len() {
        1 => (1, 1, a[0]),
        2 => (a[0], 1, a[1]),
        3 => (a[0], a[1], a[2]),
        _ => {
            eprintln!("usage: seq [first [step]] last");
            return 1;
        }
    };
    if step == 0 {
        return 1;
    }
    let mut out = String::new();
    let mut i = first;
    while (step > 0 && i <= last) || (step < 0 && i >= last) {
        out.push_str(&format!("{i}\n"));
        i += step;
    }
    let _ = io::write_all(1, out.as_bytes());
    0
}
