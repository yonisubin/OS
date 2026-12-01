//! whoami: print the effective user name.
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let u = sys::geteuid();
    println!("{}", apps::user_name(u).unwrap_or_else(|| format!("{u}")));
    0
}
