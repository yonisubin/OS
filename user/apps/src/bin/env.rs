//! env: print the environment or run a command with changes.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut i = 1;
    while i < args.len() {
        if let Some((k, v)) = args[i].split_once('=') {
            env::set_var(k, v);
            i += 1;
        } else {
            break;
        }
    }
    if i < args.len() {
        let rest: Vec<&str> = args[i..].iter().map(|s| s.as_str()).collect();
        let e = process::execvp(rest[0], &rest);
        eprintln!("env: {}: {e}", rest[0]);
        return 127;
    }
    for (k, v) in env::vars() {
        println!("{k}={v}");
    }
    0
}
