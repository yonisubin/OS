//! free: show memory usage (from /proc/meminfo).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn field(info: &str, name: &str) -> u64 {
    info.lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
        .and_then(|v| v.split_whitespace().next()?.parse().ok())
        .unwrap_or(0)
}

#[no_mangle]
pub fn main() -> i32 {
    let human = env::args().iter().skip(1).any(|a| a == "-h");
    let info = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let total = field(&info, "MemTotal");
    let free = field(&info, "MemFree");
    let cached = field(&info, "Cached");
    let avail = field(&info, "MemAvailable");
    let used = total.saturating_sub(free + cached);
    let show = |kb: u64| -> String {
        if human && kb >= 1024 {
            format!("{}.{}M", kb / 1024, kb % 1024 * 10 / 1024)
        } else {
            format!("{kb}K")
        }
    };
    println!(
        "{:>14} {:>10} {:>10} {:>10} {:>10}",
        "total", "used", "free", "cache", "available"
    );
    println!(
        "Mem: {:>9} {:>10} {:>10} {:>10} {:>10}",
        show(total),
        show(used),
        show(free),
        show(cached),
        show(avail)
    );
    0
}
