//! tr: translate, squeeze (-s) or delete (-d) characters; -c complement.
//! Sets support ranges, escapes, [:class:], and [c*n] repeats.
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

fn class(name: &str) -> Option<Vec<char>> {
    let all = (0u32..128).filter_map(char::from_u32);
    Some(match name {
        "alpha" => all.filter(|c| c.is_ascii_alphabetic()).collect(),
        "digit" => all.filter(|c| c.is_ascii_digit()).collect(),
        "alnum" => all.filter(|c| c.is_ascii_alphanumeric()).collect(),
        "upper" => all.filter(|c| c.is_ascii_uppercase()).collect(),
        "lower" => all.filter(|c| c.is_ascii_lowercase()).collect(),
        "space" => all
            .filter(|c| c.is_ascii_whitespace() || *c == '\x0b')
            .collect(),
        "blank" => vec![' ', '\t'],
        "punct" => all.filter(|c| c.is_ascii_punctuation()).collect(),
        "cntrl" => all.filter(|c| c.is_ascii_control()).collect(),
        "print" => all.filter(|c| !c.is_ascii_control()).collect(),
        "graph" => all.filter(|c| c.is_ascii_graphic()).collect(),
        "xdigit" => all.filter(|c| c.is_ascii_hexdigit()).collect(),
        _ => return None,
    })
}

fn expand(s: &str, fill_to: usize) -> Vec<char> {
    let (text, _) = apps::shutil::unescape(s, false);
    let c: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if c[i] == '[' && c.get(i + 1) == Some(&':') {
            let rest: String = c[i + 2..].iter().collect();
            if let Some(end) = rest.find(":]") {
                if let Some(v) = class(&rest[..end]) {
                    out.extend(v);
                    i += 2 + rest[..end].chars().count() + 2;
                    continue;
                }
            }
        }
        if c[i] == '[' && c.get(i + 2) == Some(&'*') {
            let rest: String = c[i + 3..].iter().collect();
            if let Some(end) = rest.find(']') {
                let n: usize = rest[..end].parse().unwrap_or(0);
                let ch = c[i + 1];
                let count = if n == 0 {
                    fill_to.saturating_sub(out.len())
                } else {
                    n
                };
                for _ in 0..count {
                    out.push(ch);
                }
                i += 3 + end + 1;
                continue;
            }
        }
        if i + 2 < c.len() && c[i + 1] == '-' {
            let (a, b) = (c[i] as u32, c[i + 2] as u32);
            for x in a..=b {
                if let Some(ch) = char::from_u32(x) {
                    out.push(ch);
                }
            }
            i += 3;
            continue;
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (mut del, mut squeeze, mut comp) = (false, false, false);
    let mut sets = Vec::new();
    for a in &args[1..] {
        if a.len() > 1 && a.starts_with('-') && a[1..].chars().all(|c| "dscC".contains(c)) {
            for c in a[1..].chars() {
                match c {
                    'd' => del = true,
                    's' => squeeze = true,
                    _ => comp = true,
                }
            }
        } else {
            sets.push(a.clone());
        }
    }
    if sets.is_empty() {
        eprintln!("usage: tr [-cds] SET1 [SET2]");
        return 1;
    }
    let s1 = expand(&sets[0], 0);
    let in1 = |c: char| s1.contains(&c) != comp;
    let s2 = sets.get(1).map(|s| expand(s, s1.len())).unwrap_or_default();
    let data = io::read_to_end(0).unwrap_or_default();
    let text = String::from_utf8_lossy(&data);
    let mut out = String::new();
    let mut last: Option<char> = None;
    let squeeze_set: &Vec<char> = if del || s2.is_empty() { &s1 } else { &s2 };
    for c in text.chars() {
        let mut ch = c;
        if del && in1(c) {
            continue;
        }
        if !del && !s2.is_empty() && in1(c) {
            ch = if comp {
                *s2.last().unwrap()
            } else {
                let i = s1.iter().rposition(|&x| x == c).unwrap();
                *s2.get(i).unwrap_or_else(|| s2.last().unwrap())
            };
        }
        let sq = if del && sets.len() > 1 {
            s2.contains(&ch)
        } else if s2.is_empty() || del {
            in1(ch) && squeeze_set.contains(&ch) || (comp && in1(ch))
        } else {
            s2.contains(&ch)
        };
        if squeeze && sq && last == Some(ch) {
            continue;
        }
        out.push(ch);
        last = Some(ch);
    }
    let mut o = Out::new();
    o.str(&out);
    0
}
