//! sort: sort lines. -n numeric, -g general numeric, -h human sizes, -r
//! reverse, -u unique, -f fold case, -b ignore leading blanks, -d
//! dictionary order, -k POS1[,POS2] keys, -t SEP, -o FILE, -c check,
//! -s stable, -M months, -V versions.
#![no_std]
#![no_main]

extern crate alloc;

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

/// The ordering options.
struct Cfg {
    keys: Vec<Key>,
    global: String,
    sep: Option<char>,
    stable: bool,
    unique: bool,
}

impl Cfg {
    fn cmp(&self, a: &str, b: &str) -> Ordering {
        if self.keys.is_empty() {
            return compare(a, b, &self.global);
        }
        for k in &self.keys {
            let fl = if k.flags.is_empty() {
                self.global.as_str()
            } else {
                k.flags.as_str()
            };
            let o = compare(key_text(a, k, self.sep), key_text(b, k, self.sep), fl);
            if o != Ordering::Equal {
                return o;
            }
        }
        Ordering::Equal
    }

    fn full(&self, a: &str, b: &str) -> Ordering {
        let o = self.cmp(a, b);
        if o != Ordering::Equal || self.stable || self.unique {
            return o;
        }
        // Last resort: whole-line byte comparison.
        let r = a.cmp(b);
        if self.global.contains('r') {
            r.reverse()
        } else {
            r
        }
    }
}

/// Sorts in `n` threads: each sorts a slice, then the sorted runs are
/// merged (ties go to the earlier run, so the result equals a stable
/// sort of the whole input).
fn parallel_sort(lines: Vec<String>, cfg: &alloc::sync::Arc<Cfg>, n: usize) -> Vec<String> {
    let per = lines.len().div_ceil(n).max(1);
    let mut chunks: Vec<Vec<String>> = Vec::new();
    let mut it = lines.into_iter();
    loop {
        let c: Vec<String> = it.by_ref().take(per).collect();
        if c.is_empty() {
            break;
        }
        chunks.push(c);
    }
    let mut handles = Vec::new();
    let mut runs: Vec<Vec<String>> = Vec::new();
    for mut c in chunks {
        let cfg = cfg.clone();
        let job = move || {
            c.sort_by(|a, b| cfg.full(a, b));
            c
        };
        match ulib::thread::spawn(job) {
            Ok(h) => handles.push(h),
            Err(e) => {
                eprintln!("sort: cannot start a thread: {e}");
                return Vec::new();
            }
        }
    }
    for h in handles {
        runs.push(h.join().unwrap_or_default());
    }
    let total = runs.iter().map(|r| r.len()).sum();
    let mut out = Vec::with_capacity(total);
    let mut runs: Vec<alloc::collections::VecDeque<String>> =
        runs.into_iter().map(|r| r.into()).collect();
    while out.len() < total {
        let mut best: Option<usize> = None;
        for (i, r) in runs.iter().enumerate() {
            let Some(x) = r.front() else { continue };
            match best {
                Some(b) if cfg.full(x, runs[b].front().unwrap()) != Ordering::Less => {}
                _ => best = Some(i),
            }
        }
        let b = best.expect("runs not empty");
        out.push(runs[b].pop_front().unwrap());
    }
    out
}

#[no_mangle]
pub fn main() -> i32 {
    // --parallel=N (or --parallel N): sort with N threads.
    let mut args: Vec<String> = Vec::new();
    let mut parallel = 1usize;
    let mut it = env::args().iter().cloned();
    while let Some(a) = it.next() {
        let v = if let Some(v) = a.strip_prefix("--parallel=") {
            Some(String::from(v))
        } else if a == "--parallel" {
            it.next()
        } else {
            args.push(a);
            continue;
        };
        match v.and_then(|v| v.parse::<usize>().ok()) {
            Some(n) if n >= 1 => parallel = n.min(64),
            _ => {
                eprintln!("sort: invalid --parallel value");
                return 2;
            }
        }
    }
    let (opts, files) = match getopt(&args, "nghrufbdcsMVzk:t:o:") {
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
    let cfg = alloc::sync::Arc::new(Cfg {
        keys,
        global,
        sep,
        stable,
        unique,
    });
    let cmp = |a: &String, b: &String| cfg.cmp(a, b);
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
    let mut lines = if parallel > 1 && lines.len() > 1 {
        parallel_sort(lines, &cfg, parallel)
    } else {
        lines.sort_by(|a, b| cfg.full(a, b));
        lines
    };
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
