//! ntpdate: set the clock from an NTP server (SNTP).
//!
//! Usage: ntpdate [-q] [-p PORT] SERVER...
//!
//! Asks each SERVER for the time and steps the system clock by the
//! measured offset (root only). -q only prints the offset and delay.
//! Exits 1 when no server answered.
#![no_std]
#![no_main]

use abi::net::*;
#[allow(unused_imports)]
use apps::*;
use ulib::net::{self, Addr};
use ulib::prelude::*;
use ulib::time;

/// Seconds from 1900 (NTP's epoch) to 1970.
const NTP_UNIX: u64 = 2_208_988_800;

/// The current time as an NTP timestamp (32.32 fixed point).
fn now_ntp() -> u64 {
    let t = sys::clock_gettime(abi::clock::REALTIME).unwrap_or_default();
    let secs = t.sec as u64 + NTP_UNIX;
    let frac = ((t.nsec as u64) << 32) / 1_000_000_000;
    (secs << 32) | frac
}

/// Signed difference `a - b` of two NTP timestamps, in microseconds.
fn diff_us(a: u64, b: u64) -> i64 {
    let d = a.wrapping_sub(b) as i64;
    // 32.32 fixed point to microseconds.
    ((d as i128 * 1_000_000) >> 32) as i64
}

fn ts(p: &[u8], o: usize) -> u64 {
    u64::from_be_bytes([
        p[o],
        p[o + 1],
        p[o + 2],
        p[o + 3],
        p[o + 4],
        p[o + 5],
        p[o + 6],
        p[o + 7],
    ])
}

fn fmt_s(us: i64) -> String {
    let sign = if us < 0 { "-" } else { "+" };
    let a = us.unsigned_abs();
    format!("{sign}{}.{:06}", a / 1_000_000, a % 1_000_000)
}

/// Queries one server: (offset µs, delay µs, stratum).
fn query(ip: [u8; 4], port: u16) -> Result<(i64, i64, u8), String> {
    let fd = net::socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0).map_err(|e| format!("{e}"))?;
    let r = (|| {
        net::connect(fd, &Addr::Inet(ip, port)).map_err(|e| format!("{e}"))?;
        net::set_recv_timeout(fd, 2000).map_err(|e| format!("{e}"))?;
        let mut buf = [0u8; 128];
        for _ in 0..2 {
            let mut req = [0u8; 48];
            req[0] = 0x1b; // version 3, client
            let t1 = now_ntp();
            req[40..48].copy_from_slice(&t1.to_be_bytes());
            net::send_to(fd, &req, None, 0).map_err(|e| format!("{e}"))?;
            match net::recv_from(fd, &mut buf, 0) {
                Ok((n, _)) if n >= 48 => {
                    let t4 = now_ntp();
                    let p = &buf[..n];
                    let mode = p[0] & 7;
                    if (mode != 4 && mode != 5) || ts(p, 24) != t1 {
                        continue;
                    }
                    let stratum = p[1];
                    if stratum == 0 {
                        return Err(String::from("server is not synchronised (kiss of death)"));
                    }
                    let (t2, t3) = (ts(p, 32), ts(p, 40));
                    let offset = (diff_us(t2, t1) + diff_us(t3, t4)) / 2;
                    let delay = diff_us(t4, t1) - diff_us(t3, t2);
                    return Ok((offset, delay, stratum));
                }
                Ok(_) => continue,
                Err(e) if e.0 == abi::errno::EAGAIN => continue,
                Err(e) => return Err(format!("{e}")),
            }
        }
        Err(String::from("no response"))
    })();
    let _ = sys::close(fd);
    r
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (opts, servers) = match getopt(args, "qp:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ntpdate: {e}");
            return 2;
        }
    };
    let query_only = opts.iter().any(|o| o.0 == 'q');
    let port = opts
        .iter()
        .find(|o| o.0 == 'p')
        .and_then(|o| o.1.parse().ok())
        .unwrap_or(123u16);
    if servers.is_empty() {
        eprintln!("usage: ntpdate [-q] [-p port] server...");
        return 2;
    }
    let mut best: Option<(i64, i64, String)> = None;
    for s in &servers {
        let Some(ip) = net::resolve(s) else {
            eprintln!("ntpdate: {s}: unknown host");
            continue;
        };
        match query(ip, port) {
            Ok((off, delay, stratum)) => {
                println!(
                    "server {}, stratum {stratum}, offset {}, delay {}",
                    net::ip_str(ip),
                    fmt_s(off),
                    fmt_s(delay)
                );
                if best.as_ref().is_none_or(|b| delay < b.1) {
                    best = Some((off, delay, net::ip_str(ip)));
                }
            }
            Err(e) => eprintln!("ntpdate: {s}: {e}"),
        }
    }
    let Some((off, _, from)) = best else {
        eprintln!("ntpdate: no server suitable for synchronization found");
        return 1;
    };
    if query_only {
        return 0;
    }
    let now = time::now();
    let secs = (off + if off >= 0 { 500_000 } else { -500_000 }) / 1_000_000;
    if let Err(e) = time::set_time(now + secs) {
        eprintln!("ntpdate: setting the clock: {e}");
        return 1;
    }
    println!("ntpdate: step time server {from} offset {} sec", fmt_s(off));
    0
}
