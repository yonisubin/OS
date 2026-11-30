//! clear: clear the terminal screen.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    print!("\x1b[H\x1b[2J");
    0
}
