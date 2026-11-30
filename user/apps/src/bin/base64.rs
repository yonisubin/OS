//! base64: encode or decode (-d) base64; -w COLS wraps encoded lines.
#![no_std]
#![no_main]

use apps::{getopt, Out};
use ulib::prelude::*;

const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

#[no_mangle]
pub fn main() -> i32 {
    let (opts, files) = match getopt(env::args(), "diw:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("base64: {e}");
            return 1;
        }
    };
    let decode = opts.iter().any(|(o, _)| *o == 'd');
    let wrap: usize = opts
        .iter()
        .find(|(o, _)| *o == 'w')
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(76);
    let input = files.first().cloned().unwrap_or_else(|| String::from("-"));
    let data = match apps::read_input(&input) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("base64: {input}: {e}");
            return 1;
        }
    };
    let mut out = Out::new();
    if decode {
        let mut acc = 0u32;
        let mut bits = 0;
        let mut res = Vec::new();
        for &c in &data {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' | b'-' => 62,
                b'/' | b'_' => 63,
                b'=' => break,
                b'\n' | b'\r' | b' ' => continue,
                _ => {
                    eprintln!("base64: invalid input");
                    return 1;
                }
            };
            acc = acc << 6 | v as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                res.push((acc >> bits) as u8);
            }
        }
        out.write(&res);
        return 0;
    }
    let mut s = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= c.len() {
                s.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    if wrap == 0 {
        out.line(&s);
    } else {
        let b = s.as_bytes();
        for chunk in b.chunks(wrap) {
            out.write(chunk);
            out.write(b"\n");
        }
    }
    0
}
