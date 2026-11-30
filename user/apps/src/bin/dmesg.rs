//! dmesg: print the kernel log (-c read and clear, -C clear).
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let clear = args.iter().any(|a| a == "-c");
    if args.iter().any(|a| a == "-C") {
        if let Err(e) = sys::syslog_clear() {
            eprintln!("dmesg: {e}");
            return 1;
        }
        return 0;
    }
    match sys::syslog_read(clear) {
        Ok(d) => {
            let _ = io::write_all(1, &d);
            0
        }
        Err(e) => {
            eprintln!("dmesg: read kernel buffer failed: {e}");
            1
        }
    }
}
