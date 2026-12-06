//! SSH data types (RFC 4251 section 5) and base64.

use crate::{Error, Result};
use alloc::string::String;
use alloc::vec::Vec;

/// Builds a message.
#[derive(Default)]
pub struct Writer(pub Vec<u8>);

impl Writer {
    /// A message starting with its type byte.
    pub fn msg(t: u8) -> Writer {
        Writer(alloc::vec![t])
    }
    pub fn new() -> Writer {
        Writer(Vec::new())
    }
    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.0.push(v as u8);
        self
    }
    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    pub fn raw(&mut self, d: &[u8]) -> &mut Self {
        self.0.extend_from_slice(d);
        self
    }
    pub fn string(&mut self, d: &[u8]) -> &mut Self {
        self.u32(d.len() as u32);
        self.raw(d)
    }
    pub fn str(&mut self, s: &str) -> &mut Self {
        self.string(s.as_bytes())
    }
    pub fn name_list(&mut self, names: &[&str]) -> &mut Self {
        let mut s = String::new();
        for (i, n) in names.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str(n);
        }
        self.str(&s)
    }
    /// An unsigned big-endian integer as an mpint.
    pub fn mpint(&mut self, be: &[u8]) -> &mut Self {
        let mut i = 0;
        while i < be.len() && be[i] == 0 {
            i += 1;
        }
        let v = &be[i..];
        if !v.is_empty() && v[0] & 0x80 != 0 {
            self.u32(v.len() as u32 + 1);
            self.0.push(0);
            self.raw(v)
        } else {
            self.string(v)
        }
    }
    pub fn take(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.0)
    }
}

/// Reads a message.
pub struct Reader<'a> {
    d: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(d: &'a [u8]) -> Reader<'a> {
        Reader { d, pos: 0 }
    }
    pub fn u8(&mut self) -> Result<u8> {
        let v = *self.d.get(self.pos).ok_or(Error::Decode)?;
        self.pos += 1;
        Ok(v)
    }
    pub fn bool(&mut self) -> Result<bool> {
        Ok(self.u8()? != 0)
    }
    pub fn u32(&mut self) -> Result<u32> {
        let b = self.bytes(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.d.len() - self.pos < n {
            return Err(Error::Decode);
        }
        let v = &self.d[self.pos..self.pos + n];
        self.pos += n;
        Ok(v)
    }
    pub fn string(&mut self) -> Result<&'a [u8]> {
        let n = self.u32()? as usize;
        self.bytes(n)
    }
    pub fn str(&mut self) -> Result<&'a str> {
        core::str::from_utf8(self.string()?).map_err(|_| Error::Decode)
    }
    pub fn name_list(&mut self) -> Result<Vec<&'a str>> {
        let s = self.str()?;
        Ok(if s.is_empty() {
            Vec::new()
        } else {
            s.split(',').collect()
        })
    }
    /// An mpint as unsigned big-endian bytes without leading zeros.
    pub fn mpint(&mut self) -> Result<&'a [u8]> {
        let mut v = self.string()?;
        if v.first().is_some_and(|b| b & 0x80 != 0) {
            return Err(Error::Decode); // negative
        }
        while let [0, rest @ ..] = v {
            v = rest;
        }
        Ok(v)
    }
    pub fn rest(&mut self) -> &'a [u8] {
        let v = &self.d[self.pos..];
        self.pos = self.d.len();
        v
    }
    pub fn is_empty(&self) -> bool {
        self.pos >= self.d.len()
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(d: &[u8], pad: bool) -> String {
    let mut s = String::new();
    for c in d.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(B64[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else if pad {
                s.push('=');
            }
        }
    }
    s
}

/// Decodes base64, ignoring whitespace; None on other bad input.
pub fn base64_decode(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for &c in text {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}
