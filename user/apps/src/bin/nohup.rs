//! nohup: run a command immune to hangups, with output to nohup.out if
//! standard output is a terminal.
#![no_std]
#![no_main]

use ulib::prelude::*;
use ulib::signal::{self as sig, Handler};

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    if args.len() < 2 {
        eprintln!("usage: nohup COMMAND [ARG...]");
        return 125;
    }
    let _ = sig::signal(abi::signal::SIGHUP, Handler::Ignore);
    if ulib::term::is_tty(1) {
        use abi::fcntl::*;
        match sys::openat(
            AT_FDCWD,
            &fs::cstr("nohup.out"),
            O_WRONLY | O_CREAT | O_APPEND,
            0o600,
        ) {
            Ok(fd) => {
                eprintln!("nohup: ignoring input and appending output to 'nohup.out'");
                let _ = sys::dup2(fd, 1);
                let _ = sys::close(fd);
            }
            Err(e) => eprintln!("nohup: nohup.out: {e}"),
        }
    }
    if ulib::term::is_tty(2) {
        let _ = sys::dup2(1, 2);
    }
    let rest: Vec<&str> = args[1..].iter().map(|s| s.as_str()).collect();
    let e = process::execvp(rest[0], &rest);
    eprintln!("nohup: {}: {e}", rest[0]);
    127
}
