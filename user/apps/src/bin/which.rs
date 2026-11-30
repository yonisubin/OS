//! which: locate a command in $PATH.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let mut st = 0;
    for a in &env::args()[1..] {
        match process::find_in_path(a) {
            Some(p) => println!("{p}"),
            None => st = 1,
        }
    }
    st
}
