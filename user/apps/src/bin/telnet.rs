//! telnet: talk to a remote host over TCP (the TELNET protocol).
//!
//! Usage: telnet HOST [PORT]
//!
//! Connects to PORT (default 23) and relays lines typed at the terminal.
//! Option negotiation from the server is refused politely, so plain
//! text services (and telnet servers in line mode) work. Type a line
//! containing only Ctrl-] (shown as ^]) to close the connection.
#![no_std]
#![no_main]

use abi::net::*;
use abi::poll::{PollFd, POLLERR, POLLHUP, POLLIN};
#[allow(unused_imports)]
use apps::*;
use ulib::net::{self, Addr};
use ulib::prelude::*;

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;

/// Strips TELNET commands from `data`, queueing refusals in `reply`.
/// `state` carries a command split across reads.
fn filter(data: &[u8], state: &mut Vec<u8>, reply: &mut Vec<u8>) -> Vec<u8> {
    let mut out = Vec::new();
    for &b in data {
        if state.is_empty() {
            if b == IAC {
                state.push(b);
            } else {
                out.push(b);
            }
            continue;
        }
        state.push(b);
        match state.as_slice() {
            [IAC, IAC] => {
                out.push(IAC);
                state.clear();
            }
            [IAC, c] if *c >= WILL && *c <= DONT => {}
            [IAC, c, opt] if *c >= WILL => {
                let answer = if *c == DO || *c == DONT { WONT } else { DONT };
                reply.extend_from_slice(&[IAC, answer, *opt]);
                state.clear();
            }
            [IAC, SB, ..] => {
                if state.ends_with(&[IAC, SE]) || state.len() > 256 {
                    state.clear();
                }
            }
            _ => state.clear(),
        }
    }
    out
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let Some(host) = args.get(1) else {
        eprintln!("usage: telnet host [port]");
        return 2;
    };
    let port: u16 = match args.get(2).map(|p| p.parse()) {
        None => 23,
        Some(Ok(p)) => p,
        Some(Err(_)) => {
            eprintln!("telnet: {}: bad port", args[2]);
            return 2;
        }
    };
    let Some(ip) = net::resolve(host) else {
        eprintln!("telnet: {host}: unknown host");
        return 1;
    };
    println!("Trying {}...", net::ip_str(ip));
    let s = match net::Stream::connect(&Addr::Inet(ip, port)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("telnet: Unable to connect to remote host: {e}");
            return 1;
        }
    };
    println!("Connected to {host}.");
    println!("Escape character is '^]'.");
    let mut state = Vec::new();
    let mut buf = vec![0u8; 8192];
    let mut stdin_open = true;
    loop {
        let mut fds = [
            PollFd {
                fd: s.0,
                events: POLLIN,
                revents: 0,
            },
            PollFd {
                fd: 0,
                events: POLLIN,
                revents: 0,
            },
        ];
        let n = if stdin_open { 2 } else { 1 };
        if sys::poll(&mut fds[..n], -1).is_err() {
            continue;
        }
        if fds[0].revents & (POLLIN | POLLHUP | POLLERR) != 0 {
            match s.read(&mut buf) {
                Ok(0) | Err(_) => {
                    println!("Connection closed by foreign host.");
                    return 0;
                }
                Ok(k) => {
                    let mut reply = Vec::new();
                    let text = filter(&buf[..k], &mut state, &mut reply);
                    let _ = io::write_all(1, &text);
                    if !reply.is_empty() {
                        let _ = s.write_all(&reply);
                    }
                }
            }
        }
        if n == 2 && fds[1].revents & (POLLIN | POLLHUP | POLLERR) != 0 {
            match sys::read(0, &mut buf) {
                Ok(0) | Err(_) => {
                    stdin_open = false;
                    let _ = net::shutdown(s.0, SHUT_WR);
                }
                Ok(k) => {
                    let line = &buf[..k];
                    if line.first() == Some(&0x1d) {
                        println!("Connection closed.");
                        return 0;
                    }
                    // Lines end in CR LF on the wire; IAC bytes are doubled.
                    let mut out = Vec::with_capacity(k + 2);
                    for &b in line {
                        match b {
                            b'\n' => out.extend_from_slice(b"\r\n"),
                            IAC => out.extend_from_slice(&[IAC, IAC]),
                            b => out.push(b),
                        }
                    }
                    if s.write_all(&out).is_err() {
                        println!("Connection closed by foreign host.");
                        return 1;
                    }
                }
            }
        }
    }
}
