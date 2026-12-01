//! ping: send ICMP echo requests to a host and report the replies.
//!
//! Usage: ping [-c COUNT] [-i SECONDS] [-W SECONDS] [-s SIZE] [-q] HOST
//!
//! -c stops after COUNT replies or requests, -i sets the interval between
//! requests (default 1), -W the time to wait for the last reply, -s the
//! payload size (default 56), -q prints only the summary. Ctrl-C stops
//! and prints the statistics. Exits 0 if any reply arrived, 1 if none did.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use core::sync::atomic::{AtomicBool, Ordering};
use ulib::net;
use ulib::prelude::*;
use ulib::time;

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_int(_: u32) {
    STOP.store(true, Ordering::Relaxed);
}

fn checksum(d: &[u8]) -> u16 {
    let mut s: u32 = 0;
    for c in d.chunks(2) {
        s += u32::from(u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]));
    }
    while s >> 16 != 0 {
        s = (s & 0xffff) + (s >> 16);
    }
    !(s as u16)
}

fn secs_ms(s: &str) -> Option<u64> {
    let (i, f) = s.split_once('.').unwrap_or((s, ""));
    let i: u64 = if i.is_empty() { 0 } else { i.parse().ok()? };
    let mut ms = 0u64;
    for (k, c) in f.chars().take(3).enumerate() {
        ms += c.to_digit(10)? as u64 * [100, 10, 1][k];
    }
    Some(i * 1000 + ms)
}

fn fmt_ms(us: u64) -> String {
    format!("{}.{:03}", us / 1000, us % 1000)
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (opts, rest) = match getopt(args, "c:i:W:s:q") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("ping: {e}");
            return 2;
        }
    };
    let mut count: Option<u64> = None;
    let mut interval = 1000u64;
    let mut wait_last = 2000u64;
    let mut size = 56usize;
    let mut quiet = false;
    for (o, v) in opts {
        match o {
            'c' => count = v.parse().ok(),
            'i' => interval = secs_ms(&v).unwrap_or(1000).max(10),
            'W' => wait_last = secs_ms(&v).unwrap_or(2000),
            's' => size = v.parse().unwrap_or(56).min(65000),
            'q' => quiet = true,
            _ => {}
        }
    }
    let Some(host) = rest.first() else {
        eprintln!("usage: ping [-c count] [-i interval] [-W wait] [-s size] [-q] host");
        return 2;
    };
    let Some(ip) = net::resolve(host) else {
        eprintln!("ping: {host}: unknown host");
        return 2;
    };
    let fd = match net::socket(
        abi::net::AF_INET,
        abi::net::SOCK_DGRAM,
        abi::net::IPPROTO_ICMP,
    ) {
        Ok(fd) => fd,
        Err(e) => {
            eprintln!("ping: socket: {e}");
            return 2;
        }
    };
    let _ = ulib::signal::signal(abi::signal::SIGINT, ulib::signal::Handler::Func(on_int));
    let ips = net::ip_str(ip);
    println!("PING {host} ({ips}): {size} data bytes");
    let dest = net::Addr::Inet(ip, 0);
    let (mut sent, mut received) = (0u64, 0u64);
    let (mut min, mut max, mut sum) = (u64::MAX, 0u64, 0u64);
    let mut seq: u16 = 0;
    let mut sent_at = [0u64; 64];
    let mut buf = vec![0u8; size + 64];
    let start = time::uptime_ms();
    loop {
        if STOP.load(Ordering::Relaxed) || count.is_some_and(|c| sent >= c) {
            break;
        }
        seq = seq.wrapping_add(1);
        let mut msg = vec![8u8, 0, 0, 0, 0, 0];
        msg.extend_from_slice(&seq.to_be_bytes());
        msg.extend((0..size).map(|i| i as u8));
        let c = checksum(&msg);
        msg[2..4].copy_from_slice(&c.to_be_bytes());
        let now = time::uptime_us();
        sent_at[seq as usize % 64] = now;
        match net::send_to(fd, &msg, Some(&dest), 0) {
            Ok(_) => sent += 1,
            Err(e) => {
                eprintln!("ping: sendto: {e}");
                sent += 1;
            }
        }
        let last = count.is_some_and(|c| sent >= c);
        let deadline = time::uptime_ms() + if last { wait_last } else { interval };
        // Collect replies until the next request is due.
        loop {
            if STOP.load(Ordering::Relaxed) {
                break;
            }
            let left = deadline.saturating_sub(time::uptime_ms());
            if left == 0 || (last && received >= sent) {
                break;
            }
            let mut p = [abi::poll::PollFd {
                fd,
                events: abi::poll::POLLIN,
                revents: 0,
            }];
            if !matches!(sys::poll(&mut p, left as i32), Ok(n) if n > 0) {
                continue;
            }
            let Ok((n, from)) = net::recv_from(fd, &mut buf, abi::net::MSG_DONTWAIT) else {
                continue;
            };
            if n < 8 || buf[0] != 0 {
                continue;
            }
            let rseq = u16::from_be_bytes([buf[6], buf[7]]);
            let rtt = time::uptime_us().saturating_sub(sent_at[rseq as usize % 64]);
            received += 1;
            min = min.min(rtt);
            max = max.max(rtt);
            sum += rtt;
            if !quiet {
                let src = match from {
                    Some(net::Addr::Inet(a, _)) => net::ip_str(a),
                    _ => ips.clone(),
                };
                println!(
                    "{} bytes from {src}: icmp_seq={rseq} time={} ms",
                    n,
                    fmt_ms(rtt)
                );
            }
        }
    }
    let _ = sys::close(fd);
    let elapsed = time::uptime_ms() - start;
    println!("--- {host} ping statistics ---");
    let loss = ((sent - received.min(sent)) * 100)
        .checked_div(sent)
        .unwrap_or(0);
    println!(
        "{sent} packets transmitted, {received} received, {loss}% packet loss, time {elapsed}ms"
    );
    match sum.checked_div(received) {
        Some(avg) => {
            println!(
                "rtt min/avg/max = {}/{}/{} ms",
                fmt_ms(min),
                fmt_ms(avg),
                fmt_ms(max)
            );
            0
        }
        None => 1,
    }
}
