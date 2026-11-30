//! cksum: POSIX CRC checksum and byte count.
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let mut files: Vec<String> = env::args()[1..].to_vec();
    let named = !files.is_empty();
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut st = 0;
    for f in &files {
        match apps::read_input(f) {
            Ok(d) => {
                let c = textkit::hash::posix_cksum(&d);
                if named {
                    println!("{c} {} {f}", d.len());
                } else {
                    println!("{c} {}", d.len());
                }
            }
            Err(e) => {
                eprintln!("cksum: {f}: {e}");
                st = 1;
            }
        }
    }
    st
}
