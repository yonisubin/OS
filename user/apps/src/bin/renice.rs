//! renice: change the niceness of running processes
//! (renice [-n] PRIO [-p] PID... | -g PGRP | -u USER).
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut i = 1;
    if args.get(1).is_some_and(|a| a == "-n") {
        i = 2;
    }
    let Some(prio) = args.get(i).and_then(|v| v.parse::<i32>().ok()) else {
        eprintln!("usage: renice [-n] PRIORITY [-p|-g|-u] ID...");
        return 1;
    };
    i += 1;
    let mut which = abi::prio::PROCESS;
    let mut st = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-p" => which = abi::prio::PROCESS,
            "-g" => which = abi::prio::PGRP,
            "-u" => which = abi::prio::USER,
            id => {
                let n: u32 = id
                    .parse()
                    .ok()
                    .or_else(|| {
                        fs::read_to_string("/etc/passwd")
                            .ok()?
                            .lines()
                            .find_map(|l| {
                                let f: Vec<&str> = l.split(':').collect();
                                (f[0] == id).then(|| f.get(2)?.parse().ok()).flatten()
                            })
                    })
                    .unwrap_or(u32::MAX);
                let old = sys::getpriority(which, n).unwrap_or(0);
                match sys::setpriority(which, n, prio) {
                    Ok(()) => println!("{id} (process ID) old priority {old}, new priority {prio}"),
                    Err(e) => {
                        eprintln!("renice: failed to set priority for {id}: {e}");
                        st = 1;
                    }
                }
            }
        }
        i += 1;
    }
    st
}
