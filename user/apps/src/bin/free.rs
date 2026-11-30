//! free: show memory usage.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let s = sys::sysinfo().unwrap();
    let k = |b: u32| b / 1024;
    println!("{:>14} {:>10} {:>10}", "total", "used", "free");
    println!(
        "Mem: {:>9}K {:>9}K {:>9}K",
        k(s.totalram),
        k(s.totalram - s.freeram),
        k(s.freeram)
    );
    0
}
