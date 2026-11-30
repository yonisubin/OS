//! PID 1: runs boot self-tests or the login shell, and reaps orphans.

#![no_std]
#![no_main]

use ulib::prelude::*;

const TEST_PASS_MARKER: &str = "[init] all tests passed";

fn efault_check() -> bool {
    // A bad pointer must be rejected without harming the kernel.
    let r = unsafe { sys::syscall6(abi::nr::WRITE, [1, 0x10, 16, 0, 0, 0]) };
    r == -(abi::errno::EFAULT as isize)
}

fn run_tests() -> bool {
    let mut ok = true;
    if efault_check() {
        println!("init: EFAULT check ok");
    } else {
        println!("init: EFAULT check FAILED");
        ok = false;
    }
    for t in ["/bin/forktest"] {
        match process::run(t, &[t]) {
            Ok(0) => {}
            Ok(code) => {
                println!("init: {t} failed with status {code}");
                ok = false;
            }
            Err(e) => {
                println!("init: cannot run {t}: {e}");
                ok = false;
            }
        }
    }
    ok
}

#[no_mangle]
pub fn main() -> i32 {
    println!("init: hello from user space (pid {})", sys::getpid());
    let test_mode = env::args().iter().any(|a| a == "test=1" || a == "test");
    if test_mode {
        if run_tests() {
            println!("{TEST_PASS_MARKER}");
        } else {
            println!("[init] tests FAILED");
        }
        let _ = sys::reboot(abi::reboot::CMD_POWER_OFF);
        return 0;
    }
    println!("init: no shell yet; powering off");
    let _ = sys::reboot(abi::reboot::CMD_POWER_OFF);
    0
}
