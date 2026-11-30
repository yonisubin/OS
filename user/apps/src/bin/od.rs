//! od: dump files in octal (default), hex (-x), characters (-c),
//! decimal (-d) or bytes (-t x1|o1|d1|c); -A d|o|x|n address base.
#![no_std]
#![no_main]

use apps::{getopt, Out};
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, mut files) = match getopt(env::args(), "bcdoxvA:t:N:j:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("od: {e}");
            return 1;
        }
    };
    let mut kind = String::from("o2");
    let mut abase = 'o';
    let mut limit = usize::MAX;
    let mut skip = 0usize;
    for (o, v) in &opts {
        match o {
            'b' => kind = String::from("o1"),
            'c' => kind = String::from("c"),
            'd' => kind = String::from("u2"),
            'o' => kind = String::from("o2"),
            'x' => kind = String::from("x2"),
            't' => kind = v.clone(),
            'A' => abase = v.chars().next().unwrap_or('o'),
            'N' => limit = apps::parse_size(v).unwrap_or(0) as usize,
            'j' => skip = apps::parse_size(v).unwrap_or(0) as usize,
            _ => {}
        }
    }
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut data = Vec::new();
    for f in &files {
        match apps::read_input(f) {
            Ok(d) => data.extend(d),
            Err(e) => {
                eprintln!("od: {f}: {e}");
                return 1;
            }
        }
    }
    let data: Vec<u8> = data.into_iter().skip(skip).take(limit).collect();
    let addr = |n: usize| -> String {
        match abase {
            'd' => format!("{n:07}"),
            'x' => format!("{n:06x}"),
            'n' => String::new(),
            _ => format!("{n:07o}"),
        }
    };
    let size: usize = kind
        .chars()
        .skip(1)
        .collect::<String>()
        .parse()
        .unwrap_or(if kind == "c" { 1 } else { 2 });
    let ty = kind.chars().next().unwrap_or('o');
    let size = if ty == 'c' || ty == 'a' {
        1
    } else {
        size.clamp(1, 8)
    };
    let mut out = Out::new();
    for (row, chunk) in data.chunks(16).enumerate() {
        let mut line = addr(skip + row * 16);
        for item in chunk.chunks(size) {
            let mut v: u64 = 0;
            for (k, b) in item.iter().enumerate() {
                v |= (*b as u64) << (8 * k);
            }
            let s = match ty {
                'c' | 'a' => {
                    let b = item[0];
                    match b {
                        0 => String::from("  \\0"),
                        7 => String::from("  \\a"),
                        8 => String::from("  \\b"),
                        9 => String::from("  \\t"),
                        10 => String::from("  \\n"),
                        11 => String::from("  \\v"),
                        12 => String::from("  \\f"),
                        13 => String::from("  \\r"),
                        32..=126 => format!("   {}", b as char),
                        _ => format!(" {b:03o}"),
                    }
                }
                'x' => format!(" {:0w$x}", v, w = size * 2),
                'd' => {
                    let bits = size * 8;
                    let sv = if bits < 64 && v >> (bits - 1) & 1 == 1 {
                        v as i64 - (1i64 << bits)
                    } else {
                        v as i64
                    };
                    format!(" {:>w$}", sv, w = size * 3 + 1)
                }
                'u' => format!(" {:>w$}", v, w = size * 3 + 1),
                _ => format!(" {:0w$o}", v, w = (size * 8).div_ceil(3)),
            };
            line.push_str(&s);
        }
        out.line(&line);
    }
    if abase != 'n' {
        out.line(&addr(skip + data.len()));
    }
    0
}
