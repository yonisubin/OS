//! tty: print the terminal name of standard input (-s silent).
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let silent = env::args().iter().any(|a| a == "-s");
    if ulib::term::is_tty(0) {
        if !silent {
            let name =
                fs::read_link("/proc/self/fd/0").unwrap_or_else(|_| String::from("/dev/console"));
            println!("{name}");
        }
        0
    } else {
        if !silent {
            println!("not a tty");
        }
        1
    }
}
