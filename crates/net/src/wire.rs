//! Packet formats: Ethernet, ARP, IPv4, ICMP, UDP and TCP headers, and
//! the Internet checksum.

use alloc::vec::Vec;

pub type Mac = [u8; 6];
pub type Ip = [u8; 4];

pub const BROADCAST_MAC: Mac = [0xff; 6];
pub const ETH_IPV4: u16 = 0x0800;
pub const ETH_ARP: u16 = 0x0806;
pub const PROTO_ICMP: u8 = 1;
pub const PROTO_TCP: u8 = 6;
pub const PROTO_UDP: u8 = 17;

fn be16(b: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([b[i], b[i + 1]])
}

fn be32(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// One's-complement sum of 16-bit words (not yet folded).
pub fn sum(data: &[u8], mut acc: u32) -> u32 {
    let mut i = 0;
    while i + 1 < data.len() {
        acc += be16(data, i) as u32;
        i += 2;
    }
    if i < data.len() {
        acc += (data[i] as u32) << 8;
    }
    acc
}

pub fn fold(mut acc: u32) -> u16 {
    while acc >> 16 != 0 {
        acc = (acc & 0xffff) + (acc >> 16);
    }
    !(acc as u16)
}

pub fn checksum(data: &[u8]) -> u16 {
    fold(sum(data, 0))
}

/// Checksum over the IPv4 pseudo-header plus `seg` (UDP/TCP).
pub fn pseudo_checksum(src: Ip, dst: Ip, proto: u8, seg: &[u8]) -> u16 {
    let mut acc = sum(&src, 0);
    acc = sum(&dst, acc);
    acc += proto as u32;
    acc += seg.len() as u32;
    fold(sum(seg, acc))
}

// ---- Ethernet ----

pub struct Eth<'a> {
    pub dst: Mac,
    pub src: Mac,
    pub ethertype: u16,
    pub payload: &'a [u8],
}

pub fn parse_eth(f: &[u8]) -> Option<Eth<'_>> {
    if f.len() < 14 {
        return None;
    }
    Some(Eth {
        dst: f[0..6].try_into().ok()?,
        src: f[6..12].try_into().ok()?,
        ethertype: be16(f, 12),
        payload: &f[14..],
    })
}

pub fn build_eth(dst: Mac, src: Mac, ethertype: u16, payload: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(14 + payload.len().max(46));
    f.extend_from_slice(&dst);
    f.extend_from_slice(&src);
    f.extend_from_slice(&ethertype.to_be_bytes());
    f.extend_from_slice(payload);
    while f.len() < 60 {
        f.push(0);
    }
    f
}

// ---- ARP ----

pub struct Arp {
    pub op: u16,
    pub sha: Mac,
    pub spa: Ip,
    pub tha: Mac,
    pub tpa: Ip,
}

pub const ARP_REQUEST: u16 = 1;
pub const ARP_REPLY: u16 = 2;

pub fn parse_arp(p: &[u8]) -> Option<Arp> {
    if p.len() < 28 || be16(p, 0) != 1 || be16(p, 2) != ETH_IPV4 || p[4] != 6 || p[5] != 4 {
        return None;
    }
    Some(Arp {
        op: be16(p, 6),
        sha: p[8..14].try_into().ok()?,
        spa: p[14..18].try_into().ok()?,
        tha: p[18..24].try_into().ok()?,
        tpa: p[24..28].try_into().ok()?,
    })
}

pub fn build_arp(a: &Arp) -> Vec<u8> {
    let mut p = Vec::with_capacity(28);
    p.extend_from_slice(&1u16.to_be_bytes());
    p.extend_from_slice(&ETH_IPV4.to_be_bytes());
    p.push(6);
    p.push(4);
    p.extend_from_slice(&a.op.to_be_bytes());
    p.extend_from_slice(&a.sha);
    p.extend_from_slice(&a.spa);
    p.extend_from_slice(&a.tha);
    p.extend_from_slice(&a.tpa);
    p
}

// ---- IPv4 ----

#[derive(Clone, Debug)]
pub struct Ipv4<'a> {
    pub src: Ip,
    pub dst: Ip,
    pub proto: u8,
    pub ttl: u8,
    pub id: u16,
    /// More-fragments flag and fragment offset in bytes.
    pub more_frags: bool,
    pub frag_off: usize,
    pub payload: &'a [u8],
}

pub fn parse_ipv4(p: &[u8]) -> Option<Ipv4<'_>> {
    if p.len() < 20 || p[0] >> 4 != 4 {
        return None;
    }
    let ihl = (p[0] & 15) as usize * 4;
    let total = be16(p, 2) as usize;
    if ihl < 20 || total < ihl || total > p.len() || checksum(&p[..ihl]) != 0 {
        return None;
    }
    let flags = be16(p, 6);
    Some(Ipv4 {
        src: p[12..16].try_into().ok()?,
        dst: p[16..20].try_into().ok()?,
        proto: p[9],
        ttl: p[8],
        id: be16(p, 4),
        more_frags: flags & 0x2000 != 0,
        frag_off: (flags & 0x1fff) as usize * 8,
        payload: &p[ihl..total],
    })
}

pub fn build_ipv4(src: Ip, dst: Ip, proto: u8, id: u16, ttl: u8, payload: &[u8]) -> Vec<u8> {
    let total = 20 + payload.len();
    let mut p = Vec::with_capacity(total);
    p.push(0x45);
    p.push(0);
    p.extend_from_slice(&(total as u16).to_be_bytes());
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&0x4000u16.to_be_bytes()); // don't fragment
    p.push(ttl);
    p.push(proto);
    p.extend_from_slice(&[0, 0]);
    p.extend_from_slice(&src);
    p.extend_from_slice(&dst);
    let c = checksum(&p[..20]);
    p[10..12].copy_from_slice(&c.to_be_bytes());
    p.extend_from_slice(payload);
    p
}

// ---- ICMP ----

pub const ICMP_ECHO_REPLY: u8 = 0;
pub const ICMP_UNREACHABLE: u8 = 3;
pub const ICMP_ECHO_REQUEST: u8 = 8;
pub const ICMP_TIME_EXCEEDED: u8 = 11;

pub struct Icmp<'a> {
    pub kind: u8,
    pub code: u8,
    /// Identifier and sequence (echo messages).
    pub id: u16,
    pub seq: u16,
    pub payload: &'a [u8],
}

pub fn parse_icmp(p: &[u8]) -> Option<Icmp<'_>> {
    if p.len() < 8 || checksum(p) != 0 {
        return None;
    }
    Some(Icmp {
        kind: p[0],
        code: p[1],
        id: be16(p, 4),
        seq: be16(p, 6),
        payload: &p[8..],
    })
}

pub fn build_icmp(kind: u8, code: u8, id: u16, seq: u16, payload: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(8 + payload.len());
    p.push(kind);
    p.push(code);
    p.extend_from_slice(&[0, 0]);
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(payload);
    let c = checksum(&p);
    p[2..4].copy_from_slice(&c.to_be_bytes());
    p
}

// ---- UDP ----

pub struct Udp<'a> {
    pub src_port: u16,
    pub dst_port: u16,
    pub payload: &'a [u8],
}

pub fn parse_udp(src: Ip, dst: Ip, p: &[u8]) -> Option<Udp<'_>> {
    if p.len() < 8 {
        return None;
    }
    let len = be16(p, 4) as usize;
    if len < 8 || len > p.len() {
        return None;
    }
    if be16(p, 6) != 0 && pseudo_checksum(src, dst, PROTO_UDP, &p[..len]) != 0 {
        return None;
    }
    Some(Udp {
        src_port: be16(p, 0),
        dst_port: be16(p, 2),
        payload: &p[8..len],
    })
}

pub fn build_udp(src: Ip, dst: Ip, sport: u16, dport: u16, payload: &[u8]) -> Vec<u8> {
    let len = 8 + payload.len();
    let mut p = Vec::with_capacity(len);
    p.extend_from_slice(&sport.to_be_bytes());
    p.extend_from_slice(&dport.to_be_bytes());
    p.extend_from_slice(&(len as u16).to_be_bytes());
    p.extend_from_slice(&[0, 0]);
    p.extend_from_slice(payload);
    let mut c = pseudo_checksum(src, dst, PROTO_UDP, &p);
    if c == 0 {
        c = 0xffff;
    }
    p[6..8].copy_from_slice(&c.to_be_bytes());
    p
}

// ---- TCP ----

pub const TCP_FIN: u8 = 0x01;
pub const TCP_SYN: u8 = 0x02;
pub const TCP_RST: u8 = 0x04;
pub const TCP_PSH: u8 = 0x08;
pub const TCP_ACK: u8 = 0x10;

#[derive(Clone, Debug, Default)]
pub struct TcpHdr {
    pub src_port: u16,
    pub dst_port: u16,
    pub seq: u32,
    pub ack: u32,
    pub flags: u8,
    pub window: u16,
    pub mss: Option<u16>,
    pub wscale: Option<u8>,
}

pub fn parse_tcp(src: Ip, dst: Ip, p: &[u8]) -> Option<(TcpHdr, &[u8])> {
    if p.len() < 20 || pseudo_checksum(src, dst, PROTO_TCP, p) != 0 {
        return None;
    }
    let off = (p[12] >> 4) as usize * 4;
    if off < 20 || off > p.len() {
        return None;
    }
    let mut h = TcpHdr {
        src_port: be16(p, 0),
        dst_port: be16(p, 2),
        seq: be32(p, 4),
        ack: be32(p, 8),
        flags: p[13],
        window: be16(p, 14),
        mss: None,
        wscale: None,
    };
    let mut i = 20;
    while i < off {
        match p[i] {
            0 => break,
            1 => i += 1,
            k => {
                let len = *p.get(i + 1)? as usize;
                if len < 2 || i + len > off {
                    break;
                }
                if k == 2 && len == 4 {
                    h.mss = Some(be16(p, i + 2));
                } else if k == 3 && len == 3 {
                    h.wscale = Some(p[i + 2].min(14));
                }
                i += len;
            }
        }
    }
    Some((h, &p[off..]))
}

pub fn build_tcp(src: Ip, dst: Ip, h: &TcpHdr, payload: &[u8]) -> Vec<u8> {
    let mut opts = Vec::new();
    if let Some(m) = h.mss {
        opts.extend_from_slice(&[2, 4]);
        opts.extend_from_slice(&m.to_be_bytes());
    }
    if let Some(w) = h.wscale {
        opts.extend_from_slice(&[1, 3, 3, w]);
    }
    while opts.len() % 4 != 0 {
        opts.push(0);
    }
    let off = 20 + opts.len();
    let mut p = Vec::with_capacity(off + payload.len());
    p.extend_from_slice(&h.src_port.to_be_bytes());
    p.extend_from_slice(&h.dst_port.to_be_bytes());
    p.extend_from_slice(&h.seq.to_be_bytes());
    p.extend_from_slice(&h.ack.to_be_bytes());
    p.push(((off / 4) as u8) << 4);
    p.push(h.flags);
    p.extend_from_slice(&h.window.to_be_bytes());
    p.extend_from_slice(&[0, 0, 0, 0]);
    p.extend_from_slice(&opts);
    p.extend_from_slice(payload);
    let c = pseudo_checksum(src, dst, PROTO_TCP, &p);
    p[16..18].copy_from_slice(&c.to_be_bytes());
    p
}

/// Formats an address as dotted decimal.
pub fn ip_str(ip: Ip) -> alloc::string::String {
    alloc::format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
}

/// Parses dotted decimal.
pub fn parse_ip(s: &str) -> Option<Ip> {
    let mut ip = [0u8; 4];
    let mut n = 0;
    for part in s.split('.') {
        if n == 4 {
            return None;
        }
        ip[n] = part.parse().ok()?;
        n += 1;
    }
    (n == 4).then_some(ip)
}

pub fn mask_of(prefix: u8) -> Ip {
    let m: u32 = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix.min(32))
    };
    m.to_be_bytes()
}

pub fn prefix_of(mask: Ip) -> u8 {
    u32::from_be_bytes(mask).leading_ones() as u8
}

pub fn same_net(a: Ip, b: Ip, prefix: u8) -> bool {
    let m = u32::from_be_bytes(mask_of(prefix));
    u32::from_be_bytes(a) & m == u32::from_be_bytes(b) & m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_and_round_trips() {
        // Example IPv4 header from RFC 1071 discussions.
        let ip = build_ipv4(
            [192, 168, 0, 1],
            [192, 168, 0, 199],
            PROTO_UDP,
            0x1c46,
            64,
            b"hello",
        );
        let p = parse_ipv4(&ip).unwrap();
        assert_eq!(p.src, [192, 168, 0, 1]);
        assert_eq!(p.payload, b"hello");
        let mut bad = ip.clone();
        bad[8] ^= 1;
        assert!(parse_ipv4(&bad).is_none());
        let u = build_udp([10, 0, 0, 1], [10, 0, 0, 2], 1234, 53, b"query");
        let pu = parse_udp([10, 0, 0, 1], [10, 0, 0, 2], &u).unwrap();
        assert_eq!(
            (pu.src_port, pu.dst_port, pu.payload),
            (1234, 53, &b"query"[..])
        );
        assert!(parse_udp([10, 0, 0, 9], [10, 0, 0, 2], &u).is_none());
        let i = build_icmp(ICMP_ECHO_REQUEST, 0, 7, 9, b"abc");
        let pi = parse_icmp(&i).unwrap();
        assert_eq!((pi.kind, pi.id, pi.seq), (ICMP_ECHO_REQUEST, 7, 9));
        let h = TcpHdr {
            src_port: 1,
            dst_port: 2,
            seq: 100,
            ack: 0,
            flags: TCP_SYN,
            window: 1000,
            mss: Some(1460),
            wscale: Some(7),
        };
        let t = build_tcp([1, 1, 1, 1], [2, 2, 2, 2], &h, b"x");
        let (ph, data) = parse_tcp([1, 1, 1, 1], [2, 2, 2, 2], &t).unwrap();
        assert_eq!(
            (ph.seq, ph.mss, ph.wscale, data),
            (100, Some(1460), Some(7), &b"x"[..])
        );
        let a = Arp {
            op: ARP_REQUEST,
            sha: [1; 6],
            spa: [10, 0, 2, 15],
            tha: [0; 6],
            tpa: [10, 0, 2, 2],
        };
        let pa = parse_arp(&build_arp(&a)).unwrap();
        assert_eq!((pa.op, pa.tpa), (ARP_REQUEST, [10, 0, 2, 2]));
        assert_eq!(parse_ip("10.0.2.15"), Some([10, 0, 2, 15]));
        assert_eq!(mask_of(24), [255, 255, 255, 0]);
        assert_eq!(prefix_of([255, 255, 240, 0]), 20);
        assert!(same_net([10, 0, 2, 15], [10, 0, 2, 2], 24));
    }
}
