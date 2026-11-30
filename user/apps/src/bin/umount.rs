//! umount: unmount a file system.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let Some(t) = env::args().get(1) else {
        eprintln!("usage: umount dir");
        return 1;
    };
    match sys::umount(&fs::cstr(t)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("umount: {t}: {e}");
            1
        }
    }
}
