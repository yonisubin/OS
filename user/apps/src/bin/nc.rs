//! nc: netcat, read and write TCP or UDP connections.
//!
//! Usage: nc [-u] [-v] [-n] [-w SECS] [-q SECS] HOST PORT
//!        nc -l [-u] [-k] [-v] [-p PORT] [HOST] [PORT]
//!        nc -z [-v] [-w SECS] HOST PORT[-LAST]
//!
//! Connects to HOST:PORT and copies standard input to the connection and
//! the connection to standard output. At the end of standard input the
//! sending side is shut down (-q SECS closes SECS seconds later instead;
//! -q 0 closes at once). -l listens for one connection (-k: keep
//! accepting, one after another). -u uses UDP. -z only checks which ports
//! accept connections. -w gives up connecting (or, for -u and -l, waiting
//! for data) after SECS seconds. -v reports what happens on standard error.
#![no_std]
#![no_main]

use abi::net::*;
use abi::poll::{PollFd, POLLERR, POLLHUP, POLLIN};
#[allow(unused_imports)]
use apps::*;
use ulib::net::{self, Addr};
use ulib::prelude::*;

struct Cfg {
    udp: bool,
    verbose: bool,
    wait_ms: Option<u64>,
    quit_after: Option<u64>,
}

fn resolve(host: &str) -> Option<[u8; 4]> {
    net::resolve(host)
}

/// Copies between standard input/output and `fd` until the peer closes.
/// For UDP, `peer` is the default destination (None: learn it from the
/// first datagram).
fn relay(fd: i32, cfg: &Cfg, mut peer: Option<Addr>) -> i32 {
    let mut stdin_open = true;
    let mut buf = vec![0u8; 16384];
    let mut eof_at: Option<u64> = None;
    loop {
        if let (Some(t), Some(q)) = (eof_at, cfg.quit_after) {
            if ulib::time::uptime_ms() >= t + q * 1000 {
                return 0;
            }
        }
        let mut fds = [
            PollFd {
                fd,
                events: POLLIN,
                revents: 0,
            },
            PollFd {
                fd: 0,
                events: if stdin_open { POLLIN } else { 0 },
                revents: 0,
            },
        ];
        let n = if stdin_open { 2 } else { 1 };
        let timeout = match (eof_at, cfg.wait_ms) {
            (Some(_), _) if cfg.quit_after.is_some() => 100,
            (_, Some(w)) if cfg.udp || !stdin_open => w as i32,
            _ => -1,
        };
        match sys::poll(&mut fds[..n], timeout) {
            Ok(0) => {
                if eof_at.is_some() && cfg.quit_after.is_some() {
                    continue;
                }
                return 0; // -w idle timeout
            }
            Ok(_) => {}
            Err(e) if e.0 == abi::errno::EINTR => continue,
            Err(e) => {
                eprintln!("nc: poll: {e}");
                return 1;
            }
        }
        if fds[0].revents & (POLLIN | POLLHUP | POLLERR) != 0 {
            match net::recv_from(fd, &mut buf, 0) {
                Ok((0, _)) if !cfg.udp => {
                    // The peer finished sending; pass on input that is
                    // already waiting (it may only have shut down its
                    // sending side), then stop.
                    if stdin_open {
                        flush_ready_input(fd, &mut buf);
                    }
                    return 0;
                }
                Ok((k, from)) => {
                    if cfg.udp && peer.is_none() {
                        if let Some(f) = &from {
                            let _ = net::connect(fd, f);
                        }
                        peer = from;
                    }
                    if io::write_all(1, &buf[..k]).is_err() {
                        return 1;
                    }
                }
                Err(e) if e.0 == abi::errno::EAGAIN => {}
                Err(e) => {
                    if cfg.verbose || e.0 != abi::errno::ECONNRESET {
                        eprintln!("nc: {e}");
                    }
                    return 1;
                }
            }
        }
        if n == 2 && fds[1].revents & (POLLIN | POLLHUP | POLLERR) != 0 {
            match sys::read(0, &mut buf) {
                Ok(0) | Err(_) => {
                    stdin_open = false;
                    eof_at = Some(ulib::time::uptime_ms());
                    if cfg.quit_after == Some(0) {
                        return 0;
                    }
                    if !cfg.udp {
                        let _ = net::shutdown(fd, SHUT_WR);
                    } else if cfg.quit_after.is_none() && cfg.wait_ms.is_none() {
                        return 0;
                    }
                }
                Ok(k) => {
                    let r = if cfg.udp {
                        match &peer {
                            Some(_) => net::send_to(fd, &buf[..k], None, 0).map(|_| ()),
                            None => Ok(()),
                        }
                    } else {
                        io::write_all(fd, &buf[..k])
                    };
                    if let Err(e) = r {
                        eprintln!("nc: {e}");
                        return 1;
                    }
                }
            }
        }
    }
}

/// Sends standard input that can be read without waiting.
fn flush_ready_input(fd: i32, buf: &mut [u8]) {
    loop {
        let mut p = [PollFd {
            fd: 0,
            events: POLLIN,
            revents: 0,
        }];
        if !matches!(sys::poll(&mut p, 0), Ok(1)) {
            return;
        }
        match sys::read(0, buf) {
            Ok(0) | Err(_) => return,
            Ok(k) => {
                if io::write_all(fd, &buf[..k]).is_err() {
                    return;
                }
            }
        }
    }
}

fn connect_tcp(ip: [u8; 4], port: u16, wait_ms: Option<u64>) -> Result<i32, Errno> {
    let fd = net::socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0)?;
    let r = match wait_ms {
        None => net::connect(fd, &Addr::Inet(ip, port)),
        Some(w) => {
            // Non-blocking connect, then wait for writability.
            let fl = sys::fcntl(fd, abi::fcntl::F_GETFL, 0).unwrap_or(0);
            let _ = sys::fcntl(
                fd,
                abi::fcntl::F_SETFL,
                fl | abi::fcntl::O_NONBLOCK as usize,
            );
            let r = match net::connect(fd, &Addr::Inet(ip, port)) {
                Err(e) if e.0 == abi::errno::EINPROGRESS => {
                    let mut p = [PollFd {
                        fd,
                        events: abi::poll::POLLOUT,
                        revents: 0,
                    }];
                    match sys::poll(&mut p, w as i32) {
                        Ok(0) => Err(Errno(abi::errno::ETIMEDOUT)),
                        Ok(_) => match net::get_opt_int(fd, SOL_SOCKET, SO_ERROR) {
                            Ok(0) => Ok(()),
                            Ok(e) => Err(Errno(e)),
                            Err(e) => Err(e),
                        },
                        Err(e) => Err(e),
                    }
                }
                r => r,
            };
            let _ = sys::fcntl(fd, abi::fcntl::F_SETFL, fl);
            r
        }
    };
    match r {
        Ok(()) => Ok(fd),
        Err(e) => {
            let _ = sys::close(fd);
            Err(e)
        }
    }
}

fn parse_port(s: &str) -> Option<u16> {
    s.parse().ok().filter(|&p| p != 0)
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (opts, rest) = match getopt(args, "lukvnzw:q:p:s:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("nc: {e}");
            return 2;
        }
    };
    let has = |c: char| opts.iter().any(|o| o.0 == c);
    let val = |c: char| opts.iter().rev().find(|o| o.0 == c).map(|o| o.1.clone());
    let cfg = Cfg {
        udp: has('u'),
        verbose: has('v'),
        wait_ms: val('w')
            .and_then(|w| w.parse::<u64>().ok())
            .map(|w| w * 1000),
        quit_after: val('q').and_then(|q| q.parse().ok()),
    };
    if has('l') {
        // nc -l [-p port] [host] [port]
        let (mut host, mut port) = (None, val('p').and_then(|p| parse_port(&p)));
        match rest.len() {
            0 => {}
            1 => {
                if port.is_none() {
                    port = parse_port(&rest[0]);
                } else {
                    host = Some(rest[0].clone());
                }
            }
            _ => {
                host = Some(rest[0].clone());
                port = parse_port(&rest[1]);
            }
        }
        let Some(port) = port else {
            eprintln!("nc: -l needs a port");
            return 2;
        };
        let ip = match host.as_deref().or(val('s').as_deref()) {
            Some(h) => match resolve(h) {
                Some(ip) => ip,
                None => {
                    eprintln!("nc: {h}: unknown host");
                    return 1;
                }
            },
            None => [0; 4],
        };
        let ty = if cfg.udp { SOCK_DGRAM } else { SOCK_STREAM };
        let fd = match net::socket(AF_INET, ty | SOCK_CLOEXEC, 0) {
            Ok(fd) => fd,
            Err(e) => {
                eprintln!("nc: socket: {e}");
                return 1;
            }
        };
        let _ = net::set_opt_int(fd, SOL_SOCKET, SO_REUSEADDR, 1);
        if let Err(e) = net::bind(fd, &Addr::Inet(ip, port)) {
            eprintln!("nc: bind {}:{port}: {e}", net::ip_str(ip));
            return 1;
        }
        if cfg.udp {
            if cfg.verbose {
                eprintln!("Listening on {} {port} (udp)", net::ip_str(ip));
            }
            return relay(fd, &cfg, None);
        }
        if let Err(e) = net::listen(fd, 8) {
            eprintln!("nc: listen: {e}");
            return 1;
        }
        if cfg.verbose {
            eprintln!("Listening on {} {port}", net::ip_str(ip));
        }
        loop {
            let (c, from) = match net::accept(fd, SOCK_CLOEXEC) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("nc: accept: {e}");
                    return 1;
                }
            };
            if cfg.verbose {
                if let Some(Addr::Inet(a, p)) = from {
                    eprintln!("Connection received on {} {p}", net::ip_str(a));
                }
            }
            let r = relay(c, &cfg, None);
            let _ = sys::close(c);
            if !has('k') {
                return r;
            }
        }
    }
    let (Some(host), Some(ports)) = (rest.first(), rest.get(1)) else {
        eprintln!("usage: nc [-uvz] [-w secs] host port | nc -l [-uk] [-p port] [host] [port]");
        return 2;
    };
    let Some(ip) = resolve(host) else {
        eprintln!("nc: {host}: unknown host");
        return 1;
    };
    if has('z') {
        let (lo, hi) = match ports.split_once('-') {
            Some((a, b)) => (parse_port(a), parse_port(b)),
            None => (parse_port(ports), parse_port(ports)),
        };
        let (Some(lo), Some(hi)) = (lo, hi) else {
            eprintln!("nc: {ports}: bad port range");
            return 2;
        };
        let mut any = false;
        for p in lo..=hi {
            match connect_tcp(ip, p, cfg.wait_ms.or(Some(3000))) {
                Ok(fd) => {
                    any = true;
                    let _ = sys::close(fd);
                    if cfg.verbose {
                        eprintln!("Connection to {host} {p} port [tcp/*] succeeded!");
                    }
                }
                Err(e) => {
                    if cfg.verbose {
                        eprintln!("nc: connect to {host} port {p} (tcp) failed: {e}");
                    }
                }
            }
        }
        return if any { 0 } else { 1 };
    }
    let Some(port) = parse_port(ports) else {
        eprintln!("nc: {ports}: bad port");
        return 2;
    };
    if cfg.udp {
        let fd = match net::socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0) {
            Ok(fd) => fd,
            Err(e) => {
                eprintln!("nc: socket: {e}");
                return 1;
            }
        };
        let to = Addr::Inet(ip, port);
        if let Err(e) = net::connect(fd, &to) {
            eprintln!("nc: connect: {e}");
            return 1;
        }
        return relay(fd, &cfg, Some(to));
    }
    let fd = match connect_tcp(ip, port, cfg.wait_ms) {
        Ok(fd) => fd,
        Err(e) => {
            eprintln!("nc: connect to {host} port {port} (tcp) failed: {e}");
            return 1;
        }
    };
    if cfg.verbose {
        eprintln!("Connection to {host} {port} port [tcp/*] succeeded!");
    }
    relay(fd, &cfg, None)
}
