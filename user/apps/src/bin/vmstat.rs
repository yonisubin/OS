//! vmstat: report processes, memory and CPU activity
//! (vmstat [DELAY [COUNT]]).
#![no_std]
#![no_main]

use ulib::prelude::*;

fn snapshot() -> (u64, u64, [u64; 3], u64, usize) {
    let mem = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| {
        mem.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0u64)
    };
    let st = fs::read_to_string("/proc/stat").unwrap_or_default();
    let cpu: Vec<u64> = st
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .skip(1)
        .filter_map(|x| x.parse().ok())
        .collect();
    let ctxt = st
        .lines()
        .find(|l| l.starts_with("ctxt"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let running = st
        .lines()
        .find(|l| l.starts_with("procs_running"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    (
        get("MemTotal"),
        get("MemFree"),
        [
            cpu.first().copied().unwrap_or(0),
            cpu.get(2).copied().unwrap_or(0),
            cpu.get(3).copied().unwrap_or(0),
        ],
        ctxt,
        running,
    )
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let delay: u64 = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
    let count: u64 = args
        .get(2)
        .and_then(|v| v.parse().ok())
        .unwrap_or(if delay > 0 { u64::MAX } else { 1 });
    println!("procs -----memory----- ---system--- ----cpu----");
    println!(" r  b     free    used     cs   us sy id");
    let mut prev = snapshot();
    let since_boot = true;
    for n in 0..count {
        if n > 0 {
            let _ = ulib::time::sleep_ms(delay * 1000);
        }
        let cur = snapshot();
        let (base, ctx) = if n == 0 && since_boot {
            ([0u64; 3], 0)
        } else {
            (prev.2, prev.3)
        };
        let d: Vec<u64> = (0..3).map(|k| cur.2[k].saturating_sub(base[k])).collect();
        let tot = d.iter().sum::<u64>().max(1);
        println!(
            "{:>2} {:>2} {:>8} {:>7} {:>6}   {:>2} {:>2} {:>2}",
            cur.4,
            0,
            cur.1,
            cur.0 - cur.1,
            cur.3 - ctx,
            d[0] * 100 / tot,
            d[1] * 100 / tot,
            d[2] * 100 / tot
        );
        prev = cur;
    }
    0
}
