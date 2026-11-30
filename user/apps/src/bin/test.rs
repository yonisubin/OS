//! test / [: evaluate conditional expressions.
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    apps::shutil::test_main(env::args(), &mut |e| eprintln!("{e}"))
}
