//! threadtest: start threads that do some work, for trying out thread
//! support. `threadtest [-n THREADS] [-s SECONDS]` runs THREADS threads
//! (default 4) that each sleep SECONDS (default 0) and then count to a
//! million; it prints one line per finished thread.
#![no_std]
#![no_main]

use apps::getopt;
use ulib::prelude::*;
use ulib::thread;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, _) = match getopt(env::args(), "n:s:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("threadtest: {e}");
            return 2;
        }
    };
    let (mut n, mut secs) = (4u32, 0u64);
    for (o, v) in &opts {
        match (o, v.parse::<u64>()) {
            ('n', Ok(x)) if (1..=64).contains(&x) => n = x as u32,
            ('s', Ok(x)) => secs = x,
            _ => {
                eprintln!("threadtest: bad -{o} value");
                return 2;
            }
        }
    }
    let mut handles = Vec::new();
    for i in 0..n {
        let h = thread::spawn(move || {
            thread::sleep_ms(secs * 1000);
            let mut x = 0u32;
            for k in 0..1_000_000u32 {
                x = x.wrapping_add(k ^ i);
                core::hint::black_box(x);
            }
            (i, sys::gettid())
        });
        match h {
            Ok(h) => handles.push(h),
            Err(e) => {
                eprintln!("threadtest: cannot start a thread: {e}");
                return 1;
            }
        }
    }
    for h in handles {
        if let Some((i, tid)) = h.join() {
            println!("thread {i} (tid {tid}) done");
        }
    }
    0
}
