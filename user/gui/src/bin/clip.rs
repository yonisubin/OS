//! clip: the desktop clipboard from the shell.
//!
//!   clip [-p] [-t TYPE]       copy standard input to the clipboard
//!   clip -o [-p]              print the clipboard
//!
//! `-p` uses the primary selection (the last text selected with the
//! mouse) instead of the clipboard; `-t` sets the data type (default
//! text/plain).
#![no_std]
#![no_main]

extern crate alloc;

use gui::{mime, selection, Display};
use ulib::prelude::*;

fn usage() -> i32 {
    eprintln!("usage: clip [-p] [-t TYPE]   (copy standard input)\n       clip -o [-p]          (print the clipboard)");
    2
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (mut out, mut sel, mut ty) = (false, selection::CLIPBOARD, String::from(mime::TEXT));
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-o" => out = true,
            "-p" => sel = selection::PRIMARY,
            "-t" if i + 1 < args.len() => {
                i += 1;
                ty = args[i].clone();
            }
            "-h" | "--help" => {
                usage();
                return 0;
            }
            _ => return usage(),
        }
        i += 1;
    }
    let mut d = match Display::connect() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("clip: no window server: {e}");
            return 1;
        }
    };
    if out {
        return match d.read_selection(sel) {
            Ok((_, data)) => {
                if io::write_all(1, &data).is_err() {
                    return 1;
                }
                0
            }
            Err(e) => {
                eprintln!("clip: {e}");
                1
            }
        };
    }
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match sys::read(0, &mut buf) {
            Ok(0) => break,
            Ok(n) => data.extend_from_slice(&buf[..n]),
            Err(Errno(abi::errno::EINTR)) => continue,
            Err(e) => {
                eprintln!("clip: {e}");
                return 1;
            }
        }
        if data.len() > wsproto::MAX_TRANSFER {
            eprintln!("clip: input too large");
            return 1;
        }
    }
    if let Err(e) = d.set_selection(sel, &ty, &data) {
        eprintln!("clip: {e}");
        return 1;
    }
    // Make sure the server has it before we go: a round trip.
    let _ = d.read_selection(sel);
    0
}
