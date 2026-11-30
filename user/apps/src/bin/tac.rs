//! tac: print lines in reverse order.
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let mut files: Vec<String> = env::args()[1..].to_vec();
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut out = Out::new();
    for f in &files {
        match apps::read_input(f) {
            Ok(d) => {
                for l in apps::lines(&d).iter().rev() {
                    out.write(l);
                    out.write(b"\n");
                }
            }
            Err(e) => eprintln!("tac: {f}: {e}"),
        }
    }
    0
}
