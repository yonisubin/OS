//! dirname: strip the last path component.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let Some(p) = env::args().get(1) else {
        return 1;
    };
    println!("{}", fs::dirname(p));
    0
}
