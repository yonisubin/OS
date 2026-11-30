//! ps: list processes (from /proc).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let mut pids: Vec<u32> = fs::read_dir("/proc")
        .unwrap_or_default()
        .iter()
        .filter_map(|e| e.name.parse().ok())
        .collect();
    pids.sort();
    println!("  PID  PPID  PGID S  TIME CMD");
    for pid in pids {
        let Ok(stat) = fs::read_to_string(&format!("/proc/{pid}/stat")) else {
            continue;
        };
        // pid (name) state ppid pgid sid utime stime
        let (Some(l), Some(r)) = (stat.find('('), stat.rfind(')')) else {
            continue;
        };
        let name = &stat[l + 1..r];
        let f: Vec<&str> = stat[r + 2..].split_whitespace().collect();
        if f.len() < 6 {
            continue;
        }
        let ticks: u32 = f[4].parse::<u32>().unwrap_or(0) + f[5].parse::<u32>().unwrap_or(0);
        let secs = ticks / 100;
        println!(
            "{pid:>5} {:>5} {:>5} {} {:>2}:{:02} {name}",
            f[1],
            f[2],
            f[0],
            secs / 60,
            secs % 60
        );
    }
    0
}
