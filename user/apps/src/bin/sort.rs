//! sort: sort lines. -n numeric, -g general numeric, -h human sizes, -r
//! reverse, -u unique, -f fold case, -b ignore leading blanks, -d
//! dictionary order, -k POS1[,POS2] keys, -t SEP, -o FILE, -c check,
//! -s stable, -M months, -V versions.
#![no_std]
#![no_main]

use apps::{getopt, Out};
use core::cmp::Ordering;
use ulib::prelude::*;

#[derive(Clone, Default)]
struct Key {
    f1: usize,
    c1: usize,
    f2: usize, // 0 = end of line
    c2: usize,
    flags: String,
}

fn parse_key(s: &str) -> Option<Key> {
    let (a, b) = match s.split_once(',') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    let split = |p: &str| -> Option<(usize, usize, String)> {
        let flags: String = p.chars().filter(|c| c.is_ascii_alphabetic()).collect();
        let p: String = p.chars().filter(|c| !c.is_ascii_alphabetic()).collect();
        let (f, c) = match p.split_once('.') {
            Some((f, c)) => (f.parse().ok()?, c.parse().ok()?),
            None => (p.parse().ok()?, 0),
        };
        Some((f, c, flags))
    };
    let (f1, c1, mut flags) = split(a)?;
    let (f2, c2) = match b {
        Some(b) => {
            let (f, c, fl) = split(b)?;
            flags.push_str(&fl);
            (f, c)
        }
        None => (0, 0),
    };
    Some(Key {
        f1,
        c1: c1.max(1),
        f2,
        c2,
        flags,
    })
}

/// Field boundaries: with a separator, fields are split by it; otherwise
/// a field starts at the blanks preceding non-blanks.
fn fields(line: &str, sep: Option<char>) -> Vec<(usize, usize)> {
    let b = line.as_bytes();
    let mut v = Vec::new();
    match sep {
        Some(c) => {
            let mut start = 0;
            for (i, ch) in line.char_indices() {
                if ch == c {
                    v.push((start, i));
                    start = i + ch.len_utf8();
                }
            }
            v.push((start, line.len()));
        }
        None => {
            let mut i = 0;
            while i < b.len() {
                let s = i;
                while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
                    i += 1;
                }
                while i < b.len() && b[i] != b' ' && b[i] != b'\t' {
                    i += 1;
                }
                v.push((s, i));
            }
        }
    }
    v
}

fn key_text<'a>(line: &'a str, k: &Key, sep: Option<char>) -> &'a str {
    let f = fields(line, sep);
    if k.f1 == 0 || k.f1 > f.len() {
        return "";
    }
    let (fs, fe) = f[k.f1 - 1];
    let mut start = fs;
    if k.flags.contains('b') || sep.is_none() {
        while start < fe && matches!(line.as_bytes()[start], b' ' | b'\t') && k.flags.contains('b')
        {
            start += 1;
        }
    }
    start = (start + k.c1 - 1).min(fe.max(start));
    let end = if k.f2 == 0 || k.f2 > f.len() {
        line.len()
    } else {
        let (s2, e2) = f[k.f2 - 1];
        if k.c2 == 0 {
            e2
        } else {
            (s2 + k.c2).min(e2)
        }
    };
    if end <= start {
        ""
    } else {
        &line[start..end]
    }
}

fn num_prefix(s: &str) -> f64 {
    let t = s.trim_start();
    let mut end = 0;
    for (i, c) in t.char_indices() {
        if c.is_ascii_digit() || c == '.' || (i == 0 && (c == '-' || c == '+')) {
            end = i + 1;
        } else {
            break;
        }
    }
    t[..end].parse().unwrap_or(0.0)
}

fn human(s: &str) -> f64 {
    let t = s.trim();
    let n = num_prefix(t);
    let suffix = t.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-');
    let m = match suffix.chars().next() {
        Some('K') | Some('k') => 1e3,
        Some('M') => 1e6,
        Some('G') => 1e9,
        Some('T') => 1e12,
        _ => 1.0,
    };
    n * m
}

fn month(s: &str) -> usize {
    const M: [&str; 12] = [
        "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
    ];
    let t = s.trim().to_ascii_uppercase();
    M.iter().position(|m| t.starts_with(m)).map_or(0, |i| i + 1)
}

fn version_cmp(a: &str, b: &str) -> Ordering {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let si = i;
            while i < ab.len() && ab[i].is_ascii_digit() {
                i += 1;
            }
            let sj = j;
            while j < bb.len() && bb[j].is_ascii_digit() {
                j += 1;
            }
            let x: u64 = a[si..i].parse().unwrap_or(0);
            let y: u64 = b[sj..j].parse().unwrap_or(0);
            if x != y {
                return x.cmp(&y);
            }
        } else {
            if ab[i] != bb[j] {
                return ab[i].cmp(&bb[j]);
            }
            i += 1;
            j += 1;
        }
    }
    (ab.len() - i).cmp(&(bb.len() - j))
}

fn compare(a: &str, b: &str, flags: &str) -> Ordering {
    let prep = |s: &str| -> String {
        let mut t: String = if flags.contains('b') {
            String::from(s.trim_start())
        } else {
            String::from(s)
        };
        if flags.contains('d') {
            t = t
                .chars()
                .filter(|c| c.is_alphanumeric() || c.is_whitespace())
                .collect();
        }
        if flags.contains('i') {
            t = t.chars().filter(|c| !c.is_control()).collect();
        }
        if flags.contains('f') {
            t = t.to_uppercase();
        }
        t
    };
    let o = if flags.contains('n') || flags.contains('g') {
        num_prefix(a)
            .partial_cmp(&num_prefix(b))
            .unwrap_or(Ordering::Equal)
    } else if flags.contains('h') {
        human(a).partial_cmp(&human(b)).unwrap_or(Ordering::Equal)
    } else if flags.contains('M') {
        month(a).cmp(&month(b))
    } else if flags.contains('V') {
        version_cmp(a, b)
    } else {
        prep(a).cmp(&prep(b))
    };
    if flags.contains('r') {
        o.reverse()
    } else {
        o
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let (opts, files) = match getopt(env::args(), "nghrufbdcsMVzk:t:o:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("sort: {e}");
            return 2;
        }
    };
    let mut global = String::new();
    let mut keys: Vec<Key> = Vec::new();
    let mut sep = None;
    let mut output = None;
    let (mut unique, mut check, mut stable) = (false, false, false);
    for (o, v) in &opts {
        match o {
            'k' => match parse_key(v) {
                Some(k) => keys.push(k),
                None => {
                    eprintln!("sort: invalid key: {v}");
                    return 2;
                }
            },
            't' => sep = v.chars().next(),
            'o' => output = Some(v.clone()),
            'u' => unique = true,
            'c' => check = true,
            's' => stable = true,
            'z' => {}
            c => global.push(*c),
        }
    }
    let mut lines: Vec<String> = Vec::new();
    let inputs = if files.is_empty() {
        vec![String::from("-")]
    } else {
        files
    };
    for f in &inputs {
        match apps::read_input(f) {
            Ok(d) => lines.extend(
                apps::lines(&d)
                    .iter()
                    .map(|l| String::from_utf8_lossy(l).into_owned()),
            ),
            Err(e) => {
                eprintln!("sort: {f}: {e}");
                return 2;
            }
        }
    }
    let cmp = |a: &String, b: &String| -> Ordering {
        if keys.is_empty() {
            return compare(a, b, &global);
        }
        for k in &keys {
            let fl = if k.flags.is_empty() {
                global.as_str()
            } else {
                k.flags.as_str()
            };
            let o = compare(key_text(a, k, sep), key_text(b, k, sep), fl);
            if o != Ordering::Equal {
                return o;
            }
        }
        Ordering::Equal
    };
    let full = |a: &String, b: &String| -> Ordering {
        let o = cmp(a, b);
        if o != Ordering::Equal || stable || unique {
            return o;
        }
        // Last resort: whole-line byte comparison.
        let r = a.cmp(b);
        if global.contains('r') {
            r.reverse()
        } else {
            r
        }
    };
    if check {
        for (i, w) in lines.windows(2).enumerate() {
            let o = cmp(&w[0], &w[1]);
            if o == Ordering::Greater || (unique && o == Ordering::Equal) {
                eprintln!("sort: -:{}: disorder: {}", i + 2, w[1]);
                return 1;
            }
        }
        return 0;
    }
    lines.sort_by(full);
    if unique {
        lines.dedup_by(|a, b| cmp(a, b) == Ordering::Equal);
    }
    let mut out = Out::new();
    if let Some(o) = output {
        let mut s = lines.join("\n");
        if !lines.is_empty() {
            s.push('\n');
        }
        if let Err(e) = fs::write(&o, s.as_bytes()) {
            eprintln!("sort: {o}: {e}");
            return 2;
        }
        return 0;
    }
    for l in &lines {
        out.line(l);
    }
    0
}
