//! xxd: hex dump (-c COLS, -g GROUP, -p plain, -r reverse plain/standard).
#![no_std]
#![no_main]

use apps::{getopt, Out};
use ulib::prelude::*;

fn unhex(s: &str) -> Vec<u8> {
    let digits: Vec<u8> = s
        .bytes()
        .filter(|b| b.is_ascii_hexdigit())
        .map(|b| (b as char).to_digit(16).unwrap() as u8)
        .collect();
    digits
        .chunks(2)
        .filter(|c| c.len() == 2)
        .map(|c| c[0] << 4 | c[1])
        .collect()
}

#[no_mangle]
pub fn main() -> i32 {
    let (opts, files) = match getopt(env::args(), "prc:g:l:s:u") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("xxd: {e}");
            return 1;
        }
    };
    let has = |c| opts.iter().any(|(o, _)| *o == c);
    let num = |c, d: usize| {
        opts.iter()
            .rev()
            .find(|(o, _)| *o == c)
            .and_then(|(_, v)| v.parse().ok())
            .unwrap_or(d)
    };
    let input = files.first().cloned().unwrap_or_else(|| String::from("-"));
    let data = match apps::read_input(&input) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("xxd: {input}: {e}");
            return 1;
        }
    };
    let mut out = Out::new();
    if has('r') {
        let text = String::from_utf8_lossy(&data);
        let mut bytes = Vec::new();
        for l in text.lines() {
            if has('p') {
                bytes.extend(unhex(l));
            } else if let Some((_, rest)) = l.split_once(": ") {
                let hex = rest.split("  ").next().unwrap_or("");
                bytes.extend(unhex(hex));
            }
        }
        out.write(&bytes);
        return 0;
    }
    let plain = has('p');
    let cols = num('c', if plain { 30 } else { 16 }).max(1);
    let group = num('g', 2);
    let skip = num('s', 0).min(data.len());
    let data = &data[skip..];
    let data = &data[..num('l', data.len()).min(data.len())];
    let upper = has('u');
    for (row, chunk) in data.chunks(cols).enumerate() {
        let hex = |b: &u8| {
            if upper {
                format!("{b:02X}")
            } else {
                format!("{b:02x}")
            }
        };
        if plain {
            out.line(&chunk.iter().map(hex).collect::<String>());
            continue;
        }
        let mut line = format!("{:08x}: ", skip + row * cols);
        let mut hexpart = String::new();
        for (i, b) in chunk.iter().enumerate() {
            hexpart.push_str(&hex(b));
            if group > 0 && (i + 1) % group == 0 && i + 1 < cols {
                hexpart.push(' ');
            }
        }
        let width = cols * 2 + (cols - 1).checked_div(group).unwrap_or(0);
        line.push_str(&format!("{hexpart:<width$}  "));
        for b in chunk {
            line.push(if (32..127).contains(b) {
                *b as char
            } else {
                '.'
            });
        }
        out.line(&line);
    }
    0
}
