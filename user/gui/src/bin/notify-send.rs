//! notify-send: shows a desktop notification.
//!
//!   notify-send [-u low|normal|critical] [-t MS] [-a APP] TITLE [BODY]
//!
//! `-t 0` keeps it until clicked. The window server shows it in the
//! top-right corner (unless "do not disturb" is on) and the panel keeps
//! it in its history.
#![no_std]
#![no_main]

extern crate alloc;

use gui::notify::{urgency, DEFAULT_MS};
use gui::{Display, Msg};
use ulib::prelude::*;

fn usage() -> i32 {
    eprintln!("usage: notify-send [-u low|normal|critical] [-t MS] [-a APP] TITLE [BODY]");
    2
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (mut urg, mut timeout, mut app) = (urgency::NORMAL, DEFAULT_MS, String::new());
    let mut rest = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        let val = |i: usize| args.get(i + 1).cloned();
        match a {
            "-u" | "-t" | "-a" => {
                let Some(v) = val(i) else { return usage() };
                match a {
                    "-u" => {
                        urg = match v.as_str() {
                            "low" => urgency::LOW,
                            "normal" => urgency::NORMAL,
                            "critical" => urgency::CRITICAL,
                            _ => return usage(),
                        }
                    }
                    "-t" => match v.parse() {
                        Ok(t) => timeout = t,
                        Err(_) => return usage(),
                    },
                    _ => app = v,
                }
                i += 2;
            }
            "-h" | "--help" => return usage(),
            _ => {
                rest.push(args[i].clone());
                i += 1;
            }
        }
    }
    let Some(title) = rest.first().cloned() else {
        return usage();
    };
    let body = rest[1..].join(" ");
    let Ok(d) = Display::connect() else {
        eprintln!("notify-send: no window server");
        return 1;
    };
    let m = Msg::Notify {
        app,
        title,
        body,
        urgency: urg,
        timeout_ms: timeout,
    };
    if let Err(e) = d.send(&m) {
        eprintln!("notify-send: {e}");
        return 1;
    }
    0
}
