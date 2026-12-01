//! killall: signal processes by exact name (-SIGNAL or -s SIGNAL, -q, -v).
#![no_std]
#![no_main]

use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut sig = abi::signal::SIGTERM;
    let (mut quiet, mut verbose) = (false, false);
    let mut names = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-q" => quiet = true,
            "-v" => verbose = true,
            "-s" => {
                i += 1;
                sig = args
                    .get(i)
                    .and_then(|s| abi::signal::from_name(s))
                    .unwrap_or(sig);
            }
            "-l" => {
                let v: Vec<&str> = abi::signal::ABBREV.iter().map(|(_, n)| *n).collect();
                println!("{}", v.join(" "));
                return 0;
            }
            s if s.starts_with('-') => match abi::signal::from_name(&s[1..]) {
                Some(n) => sig = n,
                None => {
                    eprintln!("killall: unknown signal {s}");
                    return 1;
                }
            },
            _ => names.push(a.clone()),
        }
        i += 1;
    }
    let me = sys::getpid();
    let mut st = 0;
    for n in &names {
        let mut any = false;
        for p in apps::processes() {
            if p.pid != me && p.comm == *n {
                any = true;
                match sys::kill(p.pid as i32, sig) {
                    Ok(()) if verbose => println!("Killed {}({}) with signal {sig}", p.comm, p.pid),
                    Ok(()) => {}
                    Err(e) => {
                        eprintln!("killall: {}({}): {e}", p.comm, p.pid);
                        st = 1;
                    }
                }
            }
        }
        if !any {
            if !quiet {
                eprintln!("{n}: no process found");
            }
            st = 1;
        }
    }
    st
}
