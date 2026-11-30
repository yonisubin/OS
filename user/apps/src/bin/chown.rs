//! chown: change file owner and group (numeric ids).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    if args.len() < 3 {
        eprintln!("usage: chown uid[:gid] file...");
        return 1;
    }
    let (u, g) = args[1].split_once(':').unwrap_or((args[1].as_str(), ""));
    let uid = if u.is_empty() {
        u32::MAX
    } else {
        u.parse().unwrap_or(u32::MAX)
    };
    let gid = if g.is_empty() {
        u32::MAX
    } else {
        g.parse().unwrap_or(u32::MAX)
    };
    let mut st = 0;
    for f in &args[2..] {
        if let Err(e) = fs::chown(f, uid, gid) {
            eprintln!("chown: {f}: {e}");
            st = 1;
        }
    }
    st
}
