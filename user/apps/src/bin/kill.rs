//! kill: send a signal to processes.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn parse_sig(s: &str) -> Option<u32> {
    if let Ok(n) = s.parse() {
        return Some(n);
    }
    let s = s.trim_start_matches("SIG");
    Some(match s {
        "HUP" => 1,
        "INT" => 2,
        "QUIT" => 3,
        "KILL" => 9,
        "USR1" => 10,
        "SEGV" => 11,
        "USR2" => 12,
        "PIPE" => 13,
        "ALRM" => 14,
        "TERM" => 15,
        "CHLD" => 17,
        "CONT" => 18,
        "STOP" => 19,
        "TSTP" => 20,
        _ => return None,
    })
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut sig = abi::signal::SIGTERM;
    let mut targets = &args[1..];
    if let Some(first) = targets.first() {
        if first == "-l" {
            for s in 1..32 {
                println!("{s:>2} {}", abi::signal::name(s));
            }
            return 0;
        }
        if let Some(s) = first.strip_prefix('-') {
            match parse_sig(s.trim_start_matches("s ")) {
                Some(n) => sig = n,
                None => {
                    eprintln!("kill: bad signal {s}");
                    return 1;
                }
            }
            targets = &targets[1..];
        }
    }
    if targets.is_empty() {
        eprintln!("usage: kill [-SIG] pid...");
        return 1;
    }
    let mut st = 0;
    for t in targets {
        match t.parse::<i32>() {
            Ok(pid) => {
                if let Err(e) = sys::kill(pid, sig) {
                    eprintln!("kill: {pid}: {e}");
                    st = 1;
                }
            }
            Err(_) => {
                eprintln!("kill: {t}: not a pid");
                st = 1;
            }
        }
    }
    st
}
