//! tftp: copy a file to or from a TFTP server.
//!
//! Usage: tftp -g -r REMOTE [-l LOCAL] HOST [PORT]
//!        tftp -p -l LOCAL [-r REMOTE] HOST [PORT]
//!
//! -g gets REMOTE (saved as LOCAL, default the remote name's last part;
//! `-l -` writes to standard output), -p puts LOCAL. Uses octet mode with
//! 512-byte blocks; each packet is retried five times, one second apart.
#![no_std]
#![no_main]

use abi::net::*;
#[allow(unused_imports)]
use apps::*;
use ulib::net::{self, Addr};
use ulib::prelude::*;

const RRQ: u16 = 1;
const WRQ: u16 = 2;
const DATA: u16 = 3;
const ACK: u16 = 4;
const ERROR: u16 = 5;

fn request(op: u16, name: &str) -> Vec<u8> {
    let mut p = op.to_be_bytes().to_vec();
    p.extend_from_slice(name.as_bytes());
    p.push(0);
    p.extend_from_slice(b"octet\0");
    p
}

fn packet(op: u16, block: u16, data: &[u8]) -> Vec<u8> {
    let mut p = op.to_be_bytes().to_vec();
    p.extend_from_slice(&block.to_be_bytes());
    p.extend_from_slice(data);
    p
}

fn error_text(p: &[u8]) -> String {
    let msg = p.get(4..).unwrap_or(&[]);
    let end = msg.iter().position(|&b| b == 0).unwrap_or(msg.len());
    String::from_utf8_lossy(&msg[..end]).into_owned()
}

/// Sends `pkt` to `to` and waits for a reply accepted by `want`; returns
/// the reply and its sender.
fn transact(
    fd: i32,
    pkt: &[u8],
    to: &Addr,
    want: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<(Vec<u8>, Addr), String> {
    let mut buf = vec![0u8; 600];
    for _ in 0..5 {
        net::send_to(fd, pkt, Some(to), 0).map_err(|e| format!("send: {e}"))?;
        loop {
            match net::recv_from(fd, &mut buf, 0) {
                Ok((n, Some(from))) => {
                    let p = &buf[..n];
                    if p.len() >= 4 && u16::from_be_bytes([p[0], p[1]]) == ERROR {
                        return Err(format!("server error: {}", error_text(p)));
                    }
                    if want(p) {
                        return Ok((p.to_vec(), from));
                    }
                }
                Ok(_) => {}
                Err(e) if e.0 == abi::errno::EAGAIN => break,
                Err(e) => return Err(format!("receive: {e}")),
            }
        }
    }
    Err(String::from("timed out"))
}

fn get(fd: i32, server: Addr, remote: &str, local: &str) -> Result<usize, String> {
    let mut out: Vec<u8> = Vec::new();
    let mut block: u16 = 1;
    let mut pkt = request(RRQ, remote);
    let mut to = server;
    loop {
        let b = block;
        let (p, from) = transact(fd, &pkt, &to, &mut |p| {
            u16::from_be_bytes([p[0], p[1]]) == DATA && u16::from_be_bytes([p[2], p[3]]) == b
        })?;
        // Later packets go to the server's transfer port.
        to = from;
        let data = &p[4..];
        out.extend_from_slice(data);
        pkt = packet(ACK, block, &[]);
        if data.len() < 512 {
            let _ = net::send_to(fd, &pkt, Some(&to), 0);
            break;
        }
        block = block.wrapping_add(1);
    }
    if local == "-" {
        io::write_all(1, &out).map_err(|e| format!("{e}"))?;
    } else {
        fs::write(local, &out).map_err(|e| format!("{local}: {e}"))?;
    }
    Ok(out.len())
}

fn put(fd: i32, server: Addr, local: &str, remote: &str) -> Result<usize, String> {
    let data = read_input(local).map_err(|e| format!("{local}: {e}"))?;
    let (_, mut to) = transact(fd, &request(WRQ, remote), &server, &mut |p| {
        u16::from_be_bytes([p[0], p[1]]) == ACK && u16::from_be_bytes([p[2], p[3]]) == 0
    })?;
    let mut block: u16 = 1;
    let mut off = 0;
    loop {
        let chunk = &data[off..(off + 512).min(data.len())];
        let b = block;
        let (_, from) = transact(fd, &packet(DATA, block, chunk), &to, &mut |p| {
            u16::from_be_bytes([p[0], p[1]]) == ACK && u16::from_be_bytes([p[2], p[3]]) == b
        })?;
        to = from;
        off += chunk.len();
        if chunk.len() < 512 {
            return Ok(data.len());
        }
        block = block.wrapping_add(1);
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (opts, rest) = match getopt(args, "gpr:l:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("tftp: {e}");
            return 2;
        }
    };
    let has = |c: char| opts.iter().any(|o| o.0 == c);
    let val = |c: char| opts.iter().find(|o| o.0 == c).map(|o| o.1.clone());
    let Some(host) = rest.first() else {
        eprintln!("usage: tftp -g|-p [-r remote] [-l local] host [port]");
        return 2;
    };
    let port: u16 = rest.get(1).and_then(|p| p.parse().ok()).unwrap_or(69);
    let Some(ip) = net::resolve(host) else {
        eprintln!("tftp: {host}: unknown host");
        return 1;
    };
    let fd = match net::socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0) {
        Ok(fd) => fd,
        Err(e) => {
            eprintln!("tftp: socket: {e}");
            return 1;
        }
    };
    let _ = net::set_recv_timeout(fd, 1000);
    let server = Addr::Inet(ip, port);
    let r = if has('g') {
        let Some(remote) = val('r') else {
            eprintln!("tftp: -g needs -r REMOTE");
            return 2;
        };
        let local = val('l').unwrap_or_else(|| String::from(fs::basename(&remote)));
        get(fd, server, &remote, &local)
    } else if has('p') {
        let Some(local) = val('l') else {
            eprintln!("tftp: -p needs -l LOCAL");
            return 2;
        };
        let remote = val('r').unwrap_or_else(|| String::from(fs::basename(&local)));
        put(fd, server, &local, &remote)
    } else {
        eprintln!("tftp: say -g (get) or -p (put)");
        return 2;
    };
    let _ = sys::close(fd);
    match r {
        Ok(_) => 0,
        Err(e) => {
            eprintln!("tftp: {e}");
            1
        }
    }
}
