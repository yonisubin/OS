//! basename: strip directory (and suffix) from a path.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let a = env::args();
    let Some(p) = a.get(1) else { return 1 };
    let mut b = String::from(fs::basename(p));
    if let Some(suf) = a.get(2) {
        if b.ends_with(suf.as_str()) && b != *suf {
            b.truncate(b.len() - suf.len());
        }
    }
    println!("{b}");
    0
}
