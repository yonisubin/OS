//! A DNS stub resolver: queries over UDP (falling back to TCP for
//! truncated answers) to the servers in /etc/resolv.conf. Message
//! encoding lives in the `net` crate.

use crate::net::{self, Addr};
use crate::sys::{self, Errno, SysResult};
use abi::net::*;
use alloc::vec;
use alloc::vec::Vec;
pub use netproto::dns::*;

/// Name servers from /etc/resolv.conf.
pub fn nameservers() -> Vec<[u8; 4]> {
    crate::fs::read_to_string("/etc/resolv.conf")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            (f.next() == Some("nameserver"))
                .then(|| f.next().and_then(net::parse_ip))
                .flatten()
        })
        .collect()
}

fn random_id() -> u16 {
    let mut b = [0u8; 2];
    let _ = sys::getrandom(&mut b);
    u16::from_le_bytes(b)
}

fn query_udp(server: Addr, q: &[u8], id: u16, timeout_ms: u64) -> SysResult<Answer> {
    let fd = net::socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0)?;
    let r = (|| {
        net::connect(fd, &server)?;
        net::set_recv_timeout(fd, timeout_ms)?;
        let mut buf = vec![0u8; 4096];
        for _attempt in 0..2 {
            net::send_to(fd, q, None, 0)?;
            loop {
                match net::recv_from(fd, &mut buf, 0) {
                    Ok((n, _)) => {
                        if let Some(a) = parse_response(&buf[..n], id) {
                            return Ok(a);
                        }
                    }
                    Err(e) if e.0 == abi::errno::EAGAIN => break,
                    Err(e) => return Err(e),
                }
            }
        }
        Err(Errno(abi::errno::ETIMEDOUT))
    })();
    let _ = sys::close(fd);
    r
}

fn query_tcp(server: Addr, q: &[u8], id: u16, timeout_ms: u64) -> SysResult<Answer> {
    let s = net::Stream::connect(&server)?;
    net::set_recv_timeout(s.0, timeout_ms)?;
    let mut msg = (q.len() as u16).to_be_bytes().to_vec();
    msg.extend_from_slice(q);
    s.write_all(&msg)?;
    let mut data = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        if data.len() >= 2 {
            let need = u16::from_be_bytes([data[0], data[1]]) as usize + 2;
            if data.len() >= need {
                return parse_response(&data[2..need], id).ok_or(Errno(abi::errno::EIO));
            }
        }
        let n = s.read(&mut buf)?;
        if n == 0 {
            return Err(Errno(abi::errno::EIO));
        }
        data.extend_from_slice(&buf[..n]);
    }
}

/// Sends one query to `server` (port 53 unless given in the `Addr`).
pub fn query(server: Addr, name: &str, qtype: u16) -> SysResult<Answer> {
    let id = random_id();
    let q = build_query(id, name, qtype).ok_or(Errno(abi::errno::EINVAL))?;
    let a = query_udp(server.clone(), &q, id, 2000)?;
    if a.truncated {
        return query_tcp(server, &q, id, 3000);
    }
    Ok(a)
}

/// Queries the configured name servers in turn.
pub fn lookup(name: &str, qtype: u16) -> SysResult<Answer> {
    let mut last = Errno(abi::errno::ENETUNREACH);
    for ns in nameservers() {
        match query(Addr::Inet(ns, 53), name, qtype) {
            Ok(a) => return Ok(a),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// IPv4 addresses of `name` from DNS (following CNAMEs in the answer).
pub fn resolve_a(name: &str) -> SysResult<Vec<[u8; 4]>> {
    let a = lookup(name, TYPE_A)?;
    Ok(a.answers
        .iter()
        .filter_map(|r| match r.data {
            Data::A(ip) => Some(ip),
            _ => None,
        })
        .collect())
}
