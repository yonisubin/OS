//! df: report file system disk space usage.
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    println!(
        "{:<12} {:>9} {:>9} {:>9} {:>4} Mounted on",
        "Filesystem", "1K-blocks", "Used", "Available", "Use%"
    );
    for line in mounts.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 3 {
            continue;
        }
        let Ok(s) = sys::statfs(&fs::cstr(f[1])) else {
            continue;
        };
        if s.blocks == 0 {
            continue;
        }
        let k = s.block_size as u64 / 1024;
        let total = s.blocks as u64 * k;
        let free = s.free_blocks as u64 * k;
        let used = total - free;
        let pct = (used * 100).checked_div(total).unwrap_or(0);
        println!(
            "{:<12} {:>9} {:>9} {:>9} {:>3}% {}",
            f[0], total, used, free, pct, f[1]
        );
    }
    0
}
