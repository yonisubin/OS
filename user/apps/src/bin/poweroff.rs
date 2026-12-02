//! poweroff: turn the machine off.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    // Ask init first, so services are stopped cleanly; fall back to the
    // kernel when init does not answer (or for `-f`).
    let force = env::args().iter().any(|a| a == "-f");
    if !force {
        match apps::initctl::request("poweroff") {
            Ok((apps::initctl::Status::Ok, _)) => loop {
                let _ = ulib::time::sleep_ms(1000);
            },
            Ok((_, msg)) => {
                eprint!("poweroff: {msg}");
                return 1;
            }
            Err(_) => {}
        }
    }
    sys::sync();
    match sys::reboot(abi::reboot::CMD_POWER_OFF) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("poweroff: {e}");
            1
        }
    }
}
