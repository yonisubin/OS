//! tr: translate or delete characters (ranges like a-z supported).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn expand(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if i + 2 < b.len() && b[i + 1] == b'-' {
            for c in b[i]..=b[i + 2] {
                out.push(c);
            }
            i += 3;
        } else if b[i] == b'\\' && i + 1 < b.len() {
            out.push(match b[i + 1] {
                b'n' => b'\n',
                b't' => b'\t',
                c => c,
            });
            i += 2;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

#[no_mangle]
pub fn main() -> i32 {
    let (flags, sets) = parse_flags(env::args());
    let data = io::read_to_end(0).unwrap_or_default();
    let Some(s1) = sets.first().map(|s| expand(s)) else {
        eprintln!("usage: tr [-d] set1 [set2]");
        return 1;
    };
    let out: Vec<u8> = if flags.contains(&'d') {
        data.into_iter().filter(|c| !s1.contains(c)).collect()
    } else {
        let Some(s2) = sets.get(1).map(|s| expand(s)) else {
            eprintln!("tr: missing set2");
            return 1;
        };
        data.into_iter()
            .map(|c| match s1.iter().position(|&x| x == c) {
                Some(i) => *s2.get(i).or(s2.last()).unwrap_or(&c),
                None => c,
            })
            .collect()
    };
    let _ = io::write_all(1, &out);
    0
}
