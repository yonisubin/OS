//! uptime: how long the system has been running.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let s = sys::sysinfo().unwrap();
    let t = s.uptime;
    println!(
        "up {}:{:02}:{:02}, {} processes",
        t / 3600,
        t / 60 % 60,
        t % 60,
        s.procs
    );
    0
}
