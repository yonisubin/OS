//! A minimal DER reader (ITU-T X.690) for X.509 certificates.

pub const BOOLEAN: u8 = 0x01;
pub const INTEGER: u8 = 0x02;
pub const BIT_STRING: u8 = 0x03;
pub const OCTET_STRING: u8 = 0x04;
pub const NULL: u8 = 0x05;
pub const OID: u8 = 0x06;
pub const UTF8_STRING: u8 = 0x0c;
pub const PRINTABLE_STRING: u8 = 0x13;
pub const T61_STRING: u8 = 0x14;
pub const IA5_STRING: u8 = 0x16;
pub const UTC_TIME: u8 = 0x17;
pub const GENERALIZED_TIME: u8 = 0x18;
pub const BMP_STRING: u8 = 0x1e;
pub const SEQUENCE: u8 = 0x30;
pub const SET: u8 = 0x31;

/// A malformed or unexpected encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DerError;

pub type Result<T> = core::result::Result<T, DerError>;

/// Reads consecutive TLV elements from a byte slice.
#[derive(Clone, Copy)]
pub struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Reader<'a> {
        Reader { data }
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn peek_tag(&self) -> Option<u8> {
        self.data.first().copied()
    }

    /// The next element: (tag, contents, the whole encoding).
    pub fn element_full(&mut self) -> Result<(u8, &'a [u8], &'a [u8])> {
        let d = self.data;
        if d.len() < 2 {
            return Err(DerError);
        }
        let tag = d[0];
        if tag & 0x1f == 0x1f {
            return Err(DerError); // multi-byte tags are not used here
        }
        let (len, hdr) = match d[1] {
            n if n < 0x80 => (n as usize, 2),
            0x81..=0x84 => {
                let k = (d[1] & 0x7f) as usize;
                if d.len() < 2 + k {
                    return Err(DerError);
                }
                let mut len = 0usize;
                for &b in &d[2..2 + k] {
                    len = len.checked_mul(256).ok_or(DerError)? + b as usize;
                }
                (len, 2 + k)
            }
            _ => return Err(DerError),
        };
        let end = hdr.checked_add(len).ok_or(DerError)?;
        if end > d.len() {
            return Err(DerError);
        }
        self.data = &d[end..];
        Ok((tag, &d[hdr..end], &d[..end]))
    }

    pub fn element(&mut self) -> Result<(u8, &'a [u8])> {
        self.element_full().map(|(t, c, _)| (t, c))
    }

    /// The next element, which must have tag `tag`; returns its contents.
    pub fn expect(&mut self, tag: u8) -> Result<&'a [u8]> {
        match self.element()? {
            (t, c) if t == tag => Ok(c),
            _ => Err(DerError),
        }
    }

    /// Like `expect`, but returns the whole encoding too.
    pub fn expect_full(&mut self, tag: u8) -> Result<(&'a [u8], &'a [u8])> {
        match self.element_full()? {
            (t, c, full) if t == tag => Ok((c, full)),
            _ => Err(DerError),
        }
    }

    /// The contents of the next element if it has tag `tag`.
    pub fn optional(&mut self, tag: u8) -> Result<Option<&'a [u8]>> {
        if self.peek_tag() == Some(tag) {
            self.expect(tag).map(Some)
        } else {
            Ok(None)
        }
    }

    /// A sequence's contents as a new reader.
    pub fn sequence(&mut self) -> Result<Reader<'a>> {
        self.expect(SEQUENCE).map(Reader::new)
    }
}

/// An INTEGER's magnitude, without leading zero bytes.
pub fn uint(c: &[u8]) -> &[u8] {
    let i = c.iter().position(|&b| b != 0).unwrap_or(c.len());
    &c[i..]
}

/// A BIT STRING's bytes (only whole-byte strings are accepted).
pub fn bits(c: &[u8]) -> Result<&[u8]> {
    match c.split_first() {
        Some((0, rest)) => Ok(rest),
        _ => Err(DerError),
    }
}

fn digits(s: &[u8]) -> Result<i64> {
    let mut v = 0i64;
    for &b in s {
        if !b.is_ascii_digit() {
            return Err(DerError);
        }
        v = v * 10 + (b - b'0') as i64;
    }
    Ok(v)
}

/// Days from 1970-01-01 to the given civil date (proleptic Gregorian).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// A UTCTime or GeneralizedTime (`...Z`) as Unix seconds.
pub fn time(tag: u8, c: &[u8]) -> Result<i64> {
    let (year, rest) = match tag {
        UTC_TIME if c.len() == 13 => {
            let y = digits(&c[..2])?;
            (if y < 50 { 2000 + y } else { 1900 + y }, &c[2..])
        }
        GENERALIZED_TIME if c.len() == 15 => (digits(&c[..4])?, &c[4..]),
        _ => return Err(DerError),
    };
    if rest[10] != b'Z' {
        return Err(DerError);
    }
    let f = |i: usize| digits(&rest[i..i + 2]);
    let (mo, d, h, mi, s) = (f(0)?, f(2)?, f(4)?, f(6)?, f(8)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return Err(DerError);
    }
    Ok(days_from_civil(year, mo, d) * 86400 + h * 3600 + mi * 60 + s)
}
