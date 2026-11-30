//! rmdir: remove empty directories.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (_, dirs) = parse_flags(env::args());
    let mut st = 0;
    for d in &dirs {
        if let Err(e) = fs::remove_dir(d) {
            eprintln!("rmdir: {d}: {e}");
            st = 1;
        }
    }
    st
}
