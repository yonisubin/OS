//! printf: formatted output (POSIX conversions, flags, width, precision,
//! backslash escapes; the format is reused while arguments remain).
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let Some(fmt) = args.get(1) else {
        eprintln!("usage: printf format [args...]");
        return 1;
    };
    let (out, ok) = apps::shutil::printf(fmt, &args[2..], &mut |e| eprintln!("{e}"));
    let _ = io::write_all(1, out.as_bytes());
    if ok {
        0
    } else {
        1
    }
}
