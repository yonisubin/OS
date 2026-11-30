//! time: run a command and report elapsed, user and system time.
#![no_std]
#![no_main]

use ulib::prelude::*;

fn fmt(ms: u64) -> String {
    format!("{}m{}.{:03}s", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut i = 1;
    let portable = args.get(1).is_some_and(|a| a == "-p");
    if portable {
        i = 2;
    }
    if args.len() <= i {
        eprintln!("usage: time [-p] COMMAND [ARG...]");
        return 1;
    }
    let rest: Vec<&str> = args[i..].iter().map(|s| s.as_str()).collect();
    let t0 = ulib::time::uptime_ms();
    let pid = match sys::fork() {
        Ok(0) => {
            let e = process::execvp(rest[0], &rest);
            eprintln!("time: {}: {e}", rest[0]);
            process::exit(127);
        }
        Ok(p) => p,
        Err(e) => {
            eprintln!("time: fork: {e}");
            return 1;
        }
    };
    let st = process::wait(pid).unwrap_or(0);
    let real = ulib::time::uptime_ms() - t0;
    let ru = sys::getrusage(abi::rusage::CHILDREN).unwrap_or_default();
    let ms = |t: abi::Timeval| (t.sec * 1000 + t.usec / 1000) as u64;
    if portable {
        eprintln!(
            "real {}.{:02}\nuser {}.{:02}\nsys {}.{:02}",
            real / 1000,
            real % 1000 / 10,
            ms(ru.utime) / 1000,
            ms(ru.utime) % 1000 / 10,
            ms(ru.stime) / 1000,
            ms(ru.stime) % 1000 / 10
        );
    } else {
        eprintln!(
            "\nreal\t{}\nuser\t{}\nsys\t{}",
            fmt(real),
            fmt(ms(ru.utime)),
            fmt(ms(ru.stime))
        );
    }
    process::status_code(st)
}
