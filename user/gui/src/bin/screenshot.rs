//! screenshot: saves the screen (or the focused window) as a PPM picture.
//!
//!   screenshot [-w] [FILE]
//!
//! Without FILE it goes to ~/Pictures/Screenshot-DATE-TIME.ppm. Print
//! Screen does the same (Alt+Print Screen for the focused window). Only
//! the session's user and root may take screenshots.
#![no_std]
#![no_main]

extern crate alloc;

use gui::{Display, Msg};
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let window = args.iter().any(|a| a == "-w");
    let path = args[1..]
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(|p| {
            if p.starts_with('/') {
                p.clone()
            } else {
                fs::join(&fs::getcwd().unwrap_or_default(), p)
            }
        })
        .unwrap_or_default();
    let Ok(mut d) = Display::connect() else {
        eprintln!("screenshot: no window server");
        return 1;
    };
    if let Err(e) = d.send(&Msg::Capture { path, window }) {
        eprintln!("screenshot: {e}");
        return 1;
    }
    loop {
        d.wait(&[], 10_000);
        if d.closed() {
            eprintln!("screenshot: the window server went away");
            return 1;
        }
        while let Some(m) = d.next_event() {
            if let Msg::CaptureDone { ok, text } = m {
                if ok {
                    println!("{text}");
                    return 0;
                }
                eprintln!("screenshot: {text}");
                return 1;
            }
        }
    }
}
