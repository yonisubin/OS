//! shuf: shuffle lines (-n COUNT, -i LO-HI ranges, -e ARGS).
#![no_std]
#![no_main]

use apps::{getopt, Out};
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, rest) = match getopt(env::args(), "en:i:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("shuf: {e}");
            return 1;
        }
    };
    let get = |c| {
        opts.iter()
            .rev()
            .find(|(o, _)| *o == c)
            .map(|(_, v)| v.clone())
    };
    let mut items: Vec<String> = if opts.iter().any(|(o, _)| *o == 'e') {
        rest.clone()
    } else if let Some(r) = get('i') {
        let (a, b) = r.split_once('-').unwrap_or(("1", "0"));
        let (a, b): (i64, i64) = (a.parse().unwrap_or(1), b.parse().unwrap_or(0));
        (a..=b).map(|n| format!("{n}")).collect()
    } else {
        let f = rest.first().cloned().unwrap_or_else(|| String::from("-"));
        match apps::read_input(&f) {
            Ok(d) => apps::lines(&d)
                .iter()
                .map(|l| String::from_utf8_lossy(l).into_owned())
                .collect(),
            Err(e) => {
                eprintln!("shuf: {f}: {e}");
                return 1;
            }
        }
    };
    let mut rnd = [0u8; 8];
    let _ = sys::getrandom(&mut rnd);
    let mut x = u64::from_le_bytes(rnd) | 1;
    for i in (1..items.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        items.swap(i, (x % (i as u64 + 1)) as usize);
    }
    let n = get('n').and_then(|v| v.parse().ok()).unwrap_or(items.len());
    let mut out = Out::new();
    for it in items.iter().take(n) {
        out.line(it);
    }
    0
}
