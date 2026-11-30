//! nice: run a command with adjusted niceness (-n N, default 10); with
//! no command, print the current niceness.
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut adj = 10;
    let mut i = 1;
    if args.get(1).is_some_and(|a| a == "-n") {
        adj = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(10);
        i = 3;
    } else if let Some(v) = args
        .get(1)
        .and_then(|a| a.strip_prefix('-'))
        .and_then(|v| v.parse::<i32>().ok())
    {
        adj = v;
        i = 2;
    }
    let cur = sys::getpriority(abi::prio::PROCESS, 0).unwrap_or(0);
    if i >= args.len() {
        println!("{cur}");
        return 0;
    }
    if let Err(e) = sys::setpriority(abi::prio::PROCESS, 0, cur + adj) {
        eprintln!("nice: cannot set niceness: {e}");
    }
    let rest: Vec<&str> = args[i..].iter().map(|s| s.as_str()).collect();
    let e = process::execvp(rest[0], &rest);
    eprintln!("nice: {}: {e}", rest[0]);
    127
}
