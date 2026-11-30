//! hostname: print the system's host name.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let u = sys::uname().unwrap();
    let end = u.nodename.iter().position(|&b| b == 0).unwrap_or(65);
    println!("{}", String::from_utf8_lossy(&u.nodename[..end]));
    0
}
