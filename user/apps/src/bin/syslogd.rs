//! syslogd: collect log messages into /var/log/messages.
//!
//! Usage: syslogd [-f FILE] [-n]
//!
//! Receives messages on the Unix datagram socket /dev/log (see `logger`)
//! and appends them, time-stamped, to FILE (default /var/log/messages).
//! New lines of the kernel log are copied too, tagged `kernel:`, unless -n
//! is given. Normally started by init as a service.
#![no_std]
#![no_main]

use abi::poll::{PollFd, POLLIN};
use apps::syslog;
#[allow(unused_imports)]
use apps::*;
use ulib::net::{self, Addr};
use ulib::prelude::*;
use ulib::time;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn hostname() -> String {
    sys::uname()
        .ok()
        .map(|u| {
            let end = u.nodename.iter().position(|&b| b == 0).unwrap_or(65);
            String::from_utf8_lossy(&u.nodename[..end]).into_owned()
        })
        .unwrap_or_else(|| String::from("rux32"))
}

fn stamp() -> String {
    let (_, mon, day, h, m, s, _) = time::civil(time::now());
    format!(
        "{} {day:>2} {h:02}:{m:02}:{s:02}",
        MONTHS[(mon as usize).saturating_sub(1) % 12]
    )
}

fn append(path: &str, text: &str) {
    if let Ok(f) = fs::File::append(path) {
        let _ = f.write_all(text.as_bytes());
    }
}

/// Turns a received datagram (`<PRI>tag: message`) into a log line.
fn format_message(raw: &[u8], host: &str) -> String {
    let text = String::from_utf8_lossy(raw);
    let text = text.trim_end_matches(['\n', '\0']);
    let (pri, body) = match text.strip_prefix('<').and_then(|t| t.split_once('>')) {
        Some((p, b)) if p.len() <= 3 => {
            (p.parse::<u32>().unwrap_or(syslog::USER | syslog::NOTICE), b)
        }
        _ => (syslog::USER | syslog::NOTICE, text),
    };
    let sev = pri & 7;
    let level = if sev <= syslog::WARNING {
        format!(" [{}]", syslog::severity_name(sev))
    } else {
        String::new()
    };
    let mut out = String::new();
    for line in body.lines().filter(|l| !l.is_empty()) {
        out.push_str(&format!("{} {host}{level} {line}\n", stamp()));
    }
    out
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (opts, _) = match getopt(args, "f:n") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("syslogd: {e}");
            return 2;
        }
    };
    let file = opts
        .iter()
        .find(|o| o.0 == 'f')
        .map_or(String::from("/var/log/messages"), |o| o.1.clone());
    let kernel = !opts.iter().any(|o| o.0 == 'n');
    let _ = fs::mkdir("/var", 0o755);
    let _ = fs::mkdir("/var/log", 0o755);
    let fd = match net::socket(
        abi::net::AF_UNIX,
        abi::net::SOCK_DGRAM | abi::net::SOCK_CLOEXEC,
        0,
    ) {
        Ok(fd) => fd,
        Err(e) => {
            eprintln!("syslogd: socket: {e}");
            return 1;
        }
    };
    let _ = fs::remove_file(syslog::SOCKET);
    if let Err(e) = net::bind(fd, &Addr::Unix(String::from(syslog::SOCKET))) {
        eprintln!("syslogd: {}: {e}", syslog::SOCKET);
        return 1;
    }
    let _ = fs::chmod(syslog::SOCKET, 0o666);
    let host = hostname();
    append(&file, &format!("{} {host} syslogd: started\n", stamp()));
    // How much of the kernel log has been copied (it is a ring that only
    // grows until it wraps; a shrink means it was cleared or wrapped).
    let mut kernel_seen = 0usize;
    let mut buf = vec![0u8; 4096];
    loop {
        if kernel {
            if let Ok(k) = sys::syslog_read(false) {
                if k.len() < kernel_seen {
                    kernel_seen = 0;
                }
                if k.len() > kernel_seen {
                    let new = String::from_utf8_lossy(&k[kernel_seen..]).into_owned();
                    // Only whole lines; the rest waits for the next round.
                    if let Some(end) = new.rfind('\n') {
                        let mut out = String::new();
                        for l in new[..end].lines().filter(|l| !l.trim().is_empty()) {
                            out.push_str(&format!("{} {host} kernel: {l}\n", stamp()));
                        }
                        append(&file, &out);
                        kernel_seen += end + 1;
                    }
                }
            }
        }
        let mut p = [PollFd {
            fd,
            events: POLLIN,
            revents: 0,
        }];
        // New kernel lines are picked up at least every few seconds.
        if !matches!(sys::poll(&mut p, 5000), Ok(n) if n > 0) {
            continue;
        }
        let mut out = String::new();
        while let Ok((n, _)) = net::recv_from(fd, &mut buf, abi::net::MSG_DONTWAIT) {
            out.push_str(&format_message(&buf[..n], &host));
            if out.len() > 16384 {
                break;
            }
        }
        if !out.is_empty() {
            append(&file, &out);
        }
    }
}
