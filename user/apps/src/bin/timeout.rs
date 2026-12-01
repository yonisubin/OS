//! timeout: run a command with a time limit (timeout [-s SIG] [-k KILL]
//! DURATION COMMAND...). Exit status 124 when the limit is reached.
#![no_std]
#![no_main]

use ulib::prelude::*;

fn secs(s: &str) -> Option<u64> {
    let (n, m) = match s.chars().last()? {
        's' => (&s[..s.len() - 1], 1000.0),
        'm' => (&s[..s.len() - 1], 60_000.0),
        'h' => (&s[..s.len() - 1], 3_600_000.0),
        'd' => (&s[..s.len() - 1], 86_400_000.0),
        _ => (s, 1000.0),
    };
    n.parse::<f64>().ok().map(|v| (v * m) as u64)
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut sig = abi::signal::SIGTERM;
    let mut kill_after: Option<u64> = None;
    let mut i = 1;
    while i < args.len() && args[i].starts_with('-') {
        match args[i].as_str() {
            "-s" => {
                i += 1;
                sig = args
                    .get(i)
                    .and_then(|s| abi::signal::from_name(s))
                    .unwrap_or(sig);
            }
            "-k" => {
                i += 1;
                kill_after = args.get(i).and_then(|s| secs(s));
            }
            "--preserve-status" | "--foreground" => {}
            _ => {}
        }
        i += 1;
    }
    let (Some(limit), true) = (args.get(i).and_then(|s| secs(s)), args.len() > i + 1) else {
        eprintln!("usage: timeout [-s SIGNAL] [-k DURATION] DURATION COMMAND [ARG...]");
        return 125;
    };
    let rest: Vec<&str> = args[i + 1..].iter().map(|s| s.as_str()).collect();
    let pid = match sys::fork() {
        Ok(0) => {
            let e = process::execvp(rest[0], &rest);
            eprintln!("timeout: {}: {e}", rest[0]);
            process::exit(127);
        }
        Ok(p) => p,
        Err(e) => {
            eprintln!("timeout: fork: {e}");
            return 125;
        }
    };
    let start = ulib::time::uptime_ms();
    let mut signalled = false;
    loop {
        if let Ok((p, st)) = sys::wait4(pid as i32, abi::wait::WNOHANG) {
            if p == pid {
                return if signalled {
                    124
                } else {
                    process::status_code(st)
                };
            }
        }
        let el = ulib::time::uptime_ms() - start;
        if !signalled && el >= limit {
            let _ = sys::kill(pid as i32, sig);
            signalled = true;
        }
        if signalled {
            if let Some(k) = kill_after {
                if el >= limit + k {
                    let _ = sys::kill(pid as i32, abi::signal::SIGKILL);
                }
            }
        }
        let _ = ulib::time::sleep_ms(20);
    }
}
