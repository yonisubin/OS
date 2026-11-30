//! echo: print arguments (-n: no newline, -e: interpret escapes).
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let out = apps::shutil::echo(env::args());
    let _ = io::write_all(io::STDOUT, out.as_bytes());
    0
}
