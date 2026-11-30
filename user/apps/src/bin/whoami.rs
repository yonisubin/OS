//! whoami: print the effective user name.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let uid = sys::geteuid();
    let name = fs::read_to_string("/etc/passwd")
        .ok()
        .and_then(|p| {
            p.lines()
                .map(|l| l.split(':').collect::<Vec<_>>())
                .find(|f| f.len() > 2 && f[2].parse() == Ok(uid))
                .map(|f| String::from(f[0]))
        })
        .unwrap_or_else(|| format!("{uid}"));
    println!("{name}");
    0
}
