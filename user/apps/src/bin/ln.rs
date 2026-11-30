//! ln: make links.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (flags, paths) = parse_flags(env::args());
    if paths.len() != 2 {
        eprintln!("usage: ln [-s] target link");
        return 1;
    }
    let r = if flags.contains(&'s') {
        fs::symlink(&paths[0], &paths[1])
    } else {
        fs::hard_link(&paths[0], &paths[1])
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("ln: {}: {e}", paths[1]);
            1
        }
    }
}
