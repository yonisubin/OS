//! Sending messages to the system log (`syslogd` on /dev/log).

use alloc::format;
use alloc::string::String;
use ulib::net::{self, Addr};

pub const SOCKET: &str = "/dev/log";

/// Severities.
pub const ERR: u32 = 3;
pub const WARNING: u32 = 4;
pub const NOTICE: u32 = 5;
pub const INFO: u32 = 6;
pub const DEBUG: u32 = 7;
/// Facilities (already shifted).
pub const USER: u32 = 1 << 3;
pub const DAEMON: u32 = 3 << 3;
pub const AUTH: u32 = 4 << 3;
pub const CRON: u32 = 9 << 3;

/// Sends `msg` with `tag` and priority (facility | severity). Errors are
/// ignored: logging must never stop a program.
pub fn log(pri: u32, tag: &str, msg: &str) {
    let Ok(fd) = net::socket(
        abi::net::AF_UNIX,
        abi::net::SOCK_DGRAM | abi::net::SOCK_CLOEXEC,
        0,
    ) else {
        return;
    };
    let line = format!("<{pri}>{tag}: {msg}");
    let _ = net::send_to(
        fd,
        line.as_bytes(),
        Some(&Addr::Unix(String::from(SOCKET))),
        0,
    );
    let _ = ulib::sys::close(fd);
}

pub fn severity_name(s: u32) -> &'static str {
    [
        "emerg", "alert", "crit", "err", "warning", "notice", "info", "debug",
    ][(s & 7) as usize]
}

/// Parses a priority name like `user.info` or `err` into a number.
pub fn parse_priority(s: &str) -> Option<u32> {
    let facilities = [
        ("kern", 0),
        ("user", 1),
        ("mail", 2),
        ("daemon", 3),
        ("auth", 4),
        ("syslog", 5),
        ("lpr", 6),
        ("news", 7),
        ("cron", 9),
        ("local0", 16),
        ("local7", 23),
    ];
    let sev = |n: &str| {
        [
            "emerg", "alert", "crit", "err", "warning", "notice", "info", "debug",
        ]
        .iter()
        .position(|x| *x == n || (n == "error" && *x == "err") || (n == "warn" && *x == "warning"))
        .map(|i| i as u32)
    };
    match s.split_once('.') {
        Some((f, l)) => {
            let fac = facilities.iter().find(|x| x.0 == f)?.1;
            Some((fac << 3) | sev(l)?)
        }
        None => Some(USER | sev(s)?),
    }
}
