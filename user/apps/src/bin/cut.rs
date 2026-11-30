//! cut: select bytes (-b), characters (-c) or fields (-f, -d DELIM, -s
//! only delimited lines, --output-delimiter=S, --complement).
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

fn parse_list(s: &str) -> Option<Vec<(usize, usize)>> {
    let mut v = Vec::new();
    for part in s.split(',') {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (
                if a.is_empty() { 1 } else { a.parse().ok()? },
                if b.is_empty() {
                    usize::MAX
                } else {
                    b.parse().ok()?
                },
            ),
            None => {
                let n = part.parse().ok()?;
                (n, n)
            }
        };
        if a == 0 {
            return None;
        }
        v.push((a, b));
    }
    Some(v)
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (mut mode, mut list, mut delim, mut only, mut outd, mut complement) =
        (' ', None, '\t', false, None::<String>, false);
    let mut files = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        let take = |i: &mut usize, flag: &str| -> String {
            if a.len() > flag.len() {
                String::from(&a[flag.len()..])
            } else {
                *i += 1;
                args.get(*i).cloned().unwrap_or_default()
            }
        };
        if a.starts_with("-b") || a.starts_with("-c") || a.starts_with("-f") {
            mode = a.chars().nth(1).unwrap();
            list = parse_list(&take(&mut i, &a[..2]));
        } else if a.starts_with("-d") {
            delim = take(&mut i, "-d").chars().next().unwrap_or('\t');
        } else if a == "-s" {
            only = true;
        } else if let Some(d) = a.strip_prefix("--output-delimiter=") {
            outd = Some(String::from(d));
        } else if a == "--complement" {
            complement = true;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    let Some(list) = list else {
        eprintln!("cut: you must specify a list of bytes, characters, or fields");
        return 1;
    };
    let sel = |n: usize| list.iter().any(|&(a, b)| n >= a && n <= b) != complement;
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut out = Out::new();
    for f in &files {
        let data = match apps::read_input(f) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("cut: {f}: {e}");
                continue;
            }
        };
        for line in apps::lines(&data) {
            let l = String::from_utf8_lossy(line);
            match mode {
                'f' => {
                    if !l.contains(delim) {
                        if !only {
                            out.line(&l);
                        }
                        continue;
                    }
                    let d = outd.clone().unwrap_or_else(|| String::from(delim));
                    let parts: Vec<&str> = l
                        .split(delim)
                        .enumerate()
                        .filter(|(i, _)| sel(i + 1))
                        .map(|(_, p)| p)
                        .collect();
                    out.line(&parts.join(&d));
                }
                'b' => {
                    let v: Vec<u8> = line
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| sel(i + 1))
                        .map(|(_, b)| *b)
                        .collect();
                    out.write(&v);
                    out.write(b"\n");
                }
                _ => {
                    let v: String = l
                        .chars()
                        .enumerate()
                        .filter(|(i, _)| sel(i + 1))
                        .map(|(_, c)| c)
                        .collect();
                    out.line(&v);
                }
            }
        }
    }
    0
}
