//! id: print user and group ids.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (u, g) = (sys::getuid(), sys::getgid());
    let name = |id: u32| if id == 0 { "root" } else { "user" };
    if env::args().get(1).map(|s| s.as_str()) == Some("-u") {
        println!("{}", sys::geteuid());
    } else {
        println!("uid={u}({}) gid={g}({})", name(u), name(g));
    }
    0
}
