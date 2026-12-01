//! DHCP (RFC 2131) messages, for the client (`dhcpc`) and for the
//! emulator's built-in server.

use crate::wire::{Ip, Mac};
use alloc::string::String;
use alloc::vec::Vec;

pub const CLIENT_PORT: u16 = 68;
pub const SERVER_PORT: u16 = 67;

pub const DISCOVER: u8 = 1;
pub const OFFER: u8 = 2;
pub const REQUEST: u8 = 3;
pub const DECLINE: u8 = 4;
pub const ACK: u8 = 5;
pub const NAK: u8 = 6;
pub const RELEASE: u8 = 7;

const MAGIC: [u8; 4] = [99, 130, 83, 99];

/// The fields of a DHCP message that Rux32 uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Msg {
    /// 1 for requests from a client, 2 for replies.
    pub op: u8,
    pub xid: u32,
    pub broadcast: bool,
    pub ciaddr: Ip,
    pub yiaddr: Ip,
    pub siaddr: Ip,
    pub chaddr: Mac,
    /// Option 53.
    pub kind: u8,
    /// Option 1, as a prefix length.
    pub prefix: Option<u8>,
    /// Option 3 (first router).
    pub router: Option<Ip>,
    /// Option 6.
    pub dns: Vec<Ip>,
    /// Option 12.
    pub hostname: Option<String>,
    /// Option 15.
    pub domain: Option<String>,
    /// Option 50.
    pub requested: Option<Ip>,
    /// Option 51, seconds.
    pub lease: Option<u32>,
    /// Option 54.
    pub server_id: Option<Ip>,
}

impl Msg {
    pub fn encode(&self) -> Vec<u8> {
        let mut m = alloc::vec![0u8; 236];
        m[0] = self.op;
        m[1] = 1; // Ethernet
        m[2] = 6;
        m[4..8].copy_from_slice(&self.xid.to_be_bytes());
        if self.broadcast {
            m[10] = 0x80;
        }
        m[12..16].copy_from_slice(&self.ciaddr);
        m[16..20].copy_from_slice(&self.yiaddr);
        m[20..24].copy_from_slice(&self.siaddr);
        m[28..34].copy_from_slice(&self.chaddr);
        m.extend_from_slice(&MAGIC);
        let mut opt = |code: u8, data: &[u8]| {
            m.push(code);
            m.push(data.len() as u8);
            m.extend_from_slice(data);
        };
        opt(53, &[self.kind]);
        if let Some(p) = self.prefix {
            opt(1, &crate::wire::mask_of(p));
        }
        if let Some(r) = self.router {
            opt(3, &r);
        }
        if !self.dns.is_empty() {
            let d: Vec<u8> = self.dns.iter().flatten().copied().collect();
            opt(6, &d);
        }
        if let Some(h) = &self.hostname {
            opt(12, &h.as_bytes()[..h.len().min(255)]);
        }
        if let Some(d) = &self.domain {
            opt(15, &d.as_bytes()[..d.len().min(255)]);
        }
        if let Some(r) = self.requested {
            opt(50, &r);
        }
        if let Some(l) = self.lease {
            opt(51, &l.to_be_bytes());
        }
        if let Some(s) = self.server_id {
            opt(54, &s);
        }
        if self.op == 1 {
            // Parameter request list: mask, router, DNS, host name,
            // domain, lease time, server id.
            opt(55, &[1, 3, 6, 12, 15, 51, 54]);
        }
        m.push(255);
        while m.len() < 300 {
            m.push(0);
        }
        m
    }

    pub fn decode(b: &[u8]) -> Option<Msg> {
        if b.len() < 240 || b[1] != 1 || b[2] != 6 || b[236..240] != MAGIC {
            return None;
        }
        let ip = |o: usize| [b[o], b[o + 1], b[o + 2], b[o + 3]];
        let mut m = Msg {
            op: b[0],
            xid: u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
            broadcast: b[10] & 0x80 != 0,
            ciaddr: ip(12),
            yiaddr: ip(16),
            siaddr: ip(20),
            ..Default::default()
        };
        m.chaddr.copy_from_slice(&b[28..34]);
        let mut k = 240;
        while k < b.len() {
            let code = b[k];
            if code == 255 {
                break;
            }
            if code == 0 {
                k += 1;
                continue;
            }
            let len = *b.get(k + 1)? as usize;
            let d = b.get(k + 2..k + 2 + len)?;
            let ip4 = || (d.len() >= 4).then(|| [d[0], d[1], d[2], d[3]]);
            match code {
                53 if len == 1 => m.kind = d[0],
                1 => m.prefix = ip4().map(crate::wire::prefix_of),
                3 => m.router = ip4(),
                6 => {
                    m.dns = d
                        .chunks_exact(4)
                        .map(|c| [c[0], c[1], c[2], c[3]])
                        .collect()
                }
                12 => m.hostname = Some(String::from_utf8_lossy(d).into_owned()),
                15 => m.domain = Some(String::from_utf8_lossy(d).into_owned()),
                50 => m.requested = ip4(),
                51 => m.lease = ip4().map(u32::from_be_bytes),
                54 => m.server_id = ip4(),
                _ => {}
            }
            k += 2 + len;
        }
        (m.kind != 0).then_some(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let m = Msg {
            op: 2,
            xid: 0xdead_beef,
            yiaddr: [10, 0, 2, 15],
            chaddr: [0x52, 0x54, 0, 0x12, 0x34, 0x56],
            kind: ACK,
            prefix: Some(24),
            router: Some([10, 0, 2, 2]),
            dns: alloc::vec![[10, 0, 2, 3], [1, 1, 1, 1]],
            lease: Some(86400),
            server_id: Some([10, 0, 2, 2]),
            domain: Some(String::from("example")),
            ..Default::default()
        };
        let b = m.encode();
        assert!(b.len() >= 300);
        assert_eq!(Msg::decode(&b), Some(m));
        assert!(Msg::decode(&b[..200]).is_none());
    }
}
