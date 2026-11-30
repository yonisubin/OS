//! yes: repeatedly print a line.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let line = if args.len() > 1 {
        args[1..].join(" ")
    } else {
        String::from("y")
    };
    let mut block = String::new();
    while block.len() < 1024 {
        block.push_str(&line);
        block.push('\n');
    }
    while io::write_all(1, block.as_bytes()).is_ok() {}
    0
}
