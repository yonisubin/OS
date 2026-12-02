//! logger: add a message to the system log.
//!
//! Usage: logger [-t TAG] [-p PRIORITY] [-s] [MESSAGE...]
//!
//! Sends MESSAGE (or each line of standard input) to syslogd. TAG defaults
//! to the user name; PRIORITY is like `user.notice` or `err`. -s also
//! prints the message on standard error.
#![no_std]
#![no_main]

use apps::syslog;
#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (opts, words) = match getopt(args, "t:p:s") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("logger: {e}");
            return 2;
        }
    };
    let tag = opts
        .iter()
        .find(|o| o.0 == 't')
        .map(|o| o.1.clone())
        .or_else(|| user_name(sys::getuid()))
        .unwrap_or_else(|| String::from("logger"));
    let pri = match opts.iter().find(|o| o.0 == 'p') {
        Some((_, p)) => match syslog::parse_priority(p) {
            Some(v) => v,
            None => {
                eprintln!("logger: unknown priority '{p}'");
                return 2;
            }
        },
        None => syslog::USER | syslog::NOTICE,
    };
    let echo = opts.iter().any(|o| o.0 == 's');
    if !fs::exists(syslog::SOCKET) {
        eprintln!("logger: {} not found (is syslogd running?)", syslog::SOCKET);
        return 1;
    }
    let send = |m: &str| {
        syslog::log(pri, &tag, m);
        if echo {
            eprintln!("{tag}: {m}");
        }
    };
    if words.is_empty() {
        let data = read_input("-").unwrap_or_default();
        for l in String::from_utf8_lossy(&data)
            .lines()
            .filter(|l| !l.is_empty())
        {
            send(l);
        }
    } else {
        send(&words.join(" "));
    }
    0
}
