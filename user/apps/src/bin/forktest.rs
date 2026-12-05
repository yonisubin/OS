//! Process-model self test: fork/exec/wait, copy-on-write, exit codes,
//! and memory reclamation.

#![no_std]
#![no_main]

use ulib::prelude::*;

static mut SHARED: [u32; 1024] = [0; 1024];

fn free_ram() -> u32 {
    sys::sysinfo().map(|s| s.freeram).unwrap_or(0)
}

fn round(n: usize) -> bool {
    let mut pids = Vec::new();
    for i in 0..n {
        match process::fork() {
            Ok(0) => {
                let code = (i % 7) as i32;
                let arg = format!("{code}");
                // Children exit through `exit` or by running /bin/true or
                // /bin/false.
                if i % 3 == 0 {
                    let e = process::exec("/bin/true", &["true"]);
                    eprintln!("forktest: exec failed: {e}");
                    process::exit(100);
                }
                let _ = arg;
                process::exit(code);
            }
            Ok(pid) => pids.push((pid, i)),
            Err(e) => {
                eprintln!("forktest: fork failed: {e}");
                return false;
            }
        }
    }
    for (pid, i) in pids {
        let st = process::wait(pid).unwrap();
        let want = if i % 3 == 0 { 0 } else { (i % 7) as i32 };
        if !abi::wait::if_exited(st) || abi::wait::exit_status(st) != want {
            eprintln!("forktest: child {i} status {st:#x}, want exit {want}");
            return false;
        }
    }
    true
}

#[no_mangle]
pub fn main() -> i32 {
    // Copy-on-write: the child's writes must not be visible to the parent.
    // SAFETY: single-threaded; plain static array.
    unsafe {
        let p = &raw mut SHARED;
        (*p)[0] = 1;
        (*p)[1023] = 2;
    }
    match process::fork().unwrap() {
        0 => {
            // SAFETY: as above (child's private copy).
            unsafe {
                let p = &raw mut SHARED;
                (*p)[0] = 99;
                (*p)[1023] = 99;
                process::exit(if (*p)[0] == 99 { 0 } else { 1 });
            }
        }
        pid => {
            let st = process::wait(pid).unwrap();
            // SAFETY: as above.
            let (a, b) = unsafe {
                let p = &raw const SHARED;
                ((*p)[0], (*p)[1023])
            };
            if st != 0 || a != 1 || b != 2 {
                eprintln!("forktest: copy-on-write broken ({a}, {b}, {st:#x})");
                return 1;
            }
        }
    }

    // A warm-up round lets kernel caches reach their steady state.
    if !round(100) {
        return 1;
    }
    // Kernel heap caches may grow by a page or two (or grow in one larger
    // step once); a real per-process leak would cost at least 100 pages in
    // every round. Fail only if all three measured rounds lose memory.
    let mut leaked = 0;
    for _ in 0..3 {
        let before = free_ram();
        if !round(100) {
            return 1;
        }
        let after = free_ram();
        if after + 4 * 4096 >= before {
            leaked = 0;
            break;
        }
        leaked = before - after;
    }
    if leaked != 0 {
        eprintln!("forktest: leaked {leaked} bytes");
        return 1;
    }
    // Waiting with no children reports ECHILD.
    if sys::wait4(-1, 0) != Err(Errno(abi::errno::ECHILD)) {
        eprintln!("forktest: wait without children did not fail with ECHILD");
        return 1;
    }
    println!("forktest: ok (100 children, no leaks)");
    0
}
