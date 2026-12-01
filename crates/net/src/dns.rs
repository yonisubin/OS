//! DNS messages: building queries and parsing responses.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub const TYPE_A: u16 = 1;
pub const TYPE_NS: u16 = 2;
pub const TYPE_CNAME: u16 = 5;
pub const TYPE_PTR: u16 = 12;
pub const TYPE_MX: u16 = 15;
pub const TYPE_TXT: u16 = 16;

/// Response codes.
pub const NXDOMAIN: u8 = 3;

/// One resource record of an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    A([u8; 4]),
    Name(String),
    Mx(u16, String),
    Txt(String),
    Other(Vec<u8>),
}

#[derive(Clone, Debug)]
pub struct Record {
    pub name: String,
    pub kind: u16,
    pub ttl: u32,
    pub data: Data,
}

#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub rcode: u8,
    pub truncated: bool,
    pub authoritative: bool,
    pub answers: Vec<Record>,
}

pub fn type_name(t: u16) -> String {
    match t {
        TYPE_A => String::from("A"),
        TYPE_NS => String::from("NS"),
        TYPE_CNAME => String::from("CNAME"),
        TYPE_PTR => String::from("PTR"),
        TYPE_MX => String::from("MX"),
        TYPE_TXT => String::from("TXT"),
        n => format!("TYPE{n}"),
    }
}

pub fn type_by_name(s: &str) -> Option<u16> {
    Some(match s.to_ascii_uppercase().as_str() {
        "A" => TYPE_A,
        "NS" => TYPE_NS,
        "CNAME" => TYPE_CNAME,
        "PTR" => TYPE_PTR,
        "MX" => TYPE_MX,
        "TXT" => TYPE_TXT,
        _ => return None,
    })
}

/// The name for a reverse (PTR) lookup of `ip`.
pub fn reverse_name(ip: [u8; 4]) -> String {
    format!("{}.{}.{}.{}.in-addr.arpa", ip[3], ip[2], ip[1], ip[0])
}

/// Builds a recursive query for `name`.
pub fn build_query(id: u16, name: &str, qtype: u16) -> Option<Vec<u8>> {
    let mut m = Vec::with_capacity(32 + name.len());
    m.extend_from_slice(&id.to_be_bytes());
    m.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        m.push(label.len() as u8);
        m.extend_from_slice(label.as_bytes());
    }
    m.push(0);
    m.extend_from_slice(&qtype.to_be_bytes());
    m.extend_from_slice(&1u16.to_be_bytes());
    (m.len() <= 512).then_some(m)
}

/// Parses a query: (id, name, type).
pub fn parse_query(m: &[u8]) -> Option<(u16, String, u16)> {
    if m.len() < 12 || m[2] & 0x80 != 0 || u16::from_be_bytes([m[4], m[5]]) == 0 {
        return None;
    }
    let (name, p) = read_name(m, 12)?;
    let t = m.get(p..p + 2)?;
    Some((
        u16::from_be_bytes([m[0], m[1]]),
        name,
        u16::from_be_bytes([t[0], t[1]]),
    ))
}

/// Builds the response to `query` with these IPv4 addresses (A records;
/// none for other types) and response code.
pub fn build_response(query: &[u8], addrs: &[[u8; 4]], rcode: u8) -> Option<Vec<u8>> {
    let (_, _, qtype) = parse_query(query)?;
    let (_, end) = read_name(query, 12)?;
    let mut r = query.get(..end + 4)?.to_vec();
    r[2] = 0x81 | (query[2] & 0x01);
    r[3] = 0x80 | (rcode & 0x0f);
    r[4..6].copy_from_slice(&1u16.to_be_bytes());
    let addrs = if qtype == TYPE_A { addrs } else { &[] };
    r[6..8].copy_from_slice(&(addrs.len() as u16).to_be_bytes());
    r[8..12].fill(0);
    for a in addrs {
        r.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        r.extend_from_slice(a);
    }
    Some(r)
}

/// Reads a possibly compressed name at `pos`; returns it and the
/// position after it.
fn read_name(m: &[u8], mut pos: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut end = None;
    for _ in 0..64 {
        let len = *m.get(pos)? as usize;
        if len == 0 {
            return Some((out, end.unwrap_or(pos + 1)));
        }
        if len & 0xc0 == 0xc0 {
            let ptr = ((len & 0x3f) << 8) | *m.get(pos + 1)? as usize;
            end.get_or_insert(pos + 2);
            pos = ptr;
            continue;
        }
        let label = m.get(pos + 1..pos + 1 + len)?;
        if !out.is_empty() {
            out.push('.');
        }
        out.push_str(&String::from_utf8_lossy(label));
        pos += 1 + len;
    }
    None
}

/// Parses a response to the query with identifier `id`.
pub fn parse_response(m: &[u8], id: u16) -> Option<Answer> {
    if m.len() < 12 || u16::from_be_bytes([m[0], m[1]]) != id || m[2] & 0x80 == 0 {
        return None;
    }
    let qd = u16::from_be_bytes([m[4], m[5]]);
    let an = u16::from_be_bytes([m[6], m[7]]);
    let mut a = Answer {
        rcode: m[3] & 0x0f,
        truncated: m[2] & 0x02 != 0,
        authoritative: m[2] & 0x04 != 0,
        answers: Vec::new(),
    };
    let mut pos = 12;
    for _ in 0..qd {
        pos = read_name(m, pos)?.1 + 4;
    }
    for _ in 0..an {
        let (name, p) = read_name(m, pos)?;
        let h = m.get(p..p + 10)?;
        let kind = u16::from_be_bytes([h[0], h[1]]);
        let ttl = u32::from_be_bytes([h[4], h[5], h[6], h[7]]);
        let len = u16::from_be_bytes([h[8], h[9]]) as usize;
        let start = p + 10;
        let rd = m.get(start..start + len)?;
        let data = match kind {
            TYPE_A if len == 4 => Data::A([rd[0], rd[1], rd[2], rd[3]]),
            TYPE_CNAME | TYPE_PTR | TYPE_NS => Data::Name(read_name(m, start)?.0),
            TYPE_MX if len > 2 => Data::Mx(
                u16::from_be_bytes([rd[0], rd[1]]),
                read_name(m, start + 2)?.0,
            ),
            TYPE_TXT => {
                let mut t = String::new();
                let mut k = 0;
                while k < rd.len() {
                    let l = rd[k] as usize;
                    t.push_str(&String::from_utf8_lossy(rd.get(k + 1..k + 1 + l)?));
                    k += 1 + l;
                }
                Data::Txt(t)
            }
            _ => Data::Other(rd.to_vec()),
        };
        a.answers.push(Record {
            name,
            kind,
            ttl,
            data,
        });
        pos = start + len;
    }
    Some(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let q = build_query(0x1234, "www.example.com", TYPE_A).unwrap();
        // A response: the question echoed, a CNAME, then an A record using
        // compression pointers.
        let mut r = q.clone();
        r[2] = 0x81;
        r[3] = 0x80;
        r[7] = 2;
        r.extend_from_slice(&[0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 6]);
        r.extend_from_slice(&[3, b'w', b'e', b'b', 0xc0, 16]);
        let cname_at = q.len() + 12;
        r.extend_from_slice(&[
            0xc0,
            cname_at as u8,
            0,
            1,
            0,
            1,
            0,
            0,
            1,
            0,
            0,
            4,
            93,
            184,
            216,
            34,
        ]);
        let a = parse_response(&r, 0x1234).unwrap();
        assert_eq!(a.answers.len(), 2);
        assert_eq!(
            a.answers[0].data,
            Data::Name(String::from("web.example.com"))
        );
        assert_eq!(a.answers[1].name, "web.example.com");
        assert_eq!(a.answers[1].data, Data::A([93, 184, 216, 34]));
        assert!(parse_response(&r, 0x9999).is_none());
    }

    #[test]
    fn server_side() {
        let q = build_query(7, "host.example", TYPE_A).unwrap();
        assert_eq!(
            parse_query(&q),
            Some((7, String::from("host.example"), TYPE_A))
        );
        let r = build_response(&q, &[[1, 2, 3, 4], [5, 6, 7, 8]], 0).unwrap();
        let a = parse_response(&r, 7).unwrap();
        assert_eq!(a.answers.len(), 2);
        assert_eq!(a.answers[1].data, Data::A([5, 6, 7, 8]));
        let nx = build_response(&q, &[], NXDOMAIN).unwrap();
        assert_eq!(parse_response(&nx, 7).unwrap().rcode, NXDOMAIN);
    }
}
