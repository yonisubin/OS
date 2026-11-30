//! poweroff: turn the machine off.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    sys::sync();
    match sys::reboot(abi::reboot::CMD_POWER_OFF) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("poweroff: {e}");
            1
        }
    }
}
