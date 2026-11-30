//! grep: print lines matching a pattern (substring, or simple regex with
//! ^, $, . and *).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn match_here(p: &[u8], s: &[u8], icase: bool) -> bool {
    if p.is_empty() {
        return true;
    }
    if p.len() >= 2 && p[1] == b'*' {
        let mut i = 0;
        loop {
            if match_here(&p[2..], &s[i..], icase) {
                return true;
            }
            if i < s.len() && (p[0] == b'.' || eq(p[0], s[i], icase)) {
                i += 1;
            } else {
                return false;
            }
        }
    }
    if p[0] == b'$' && p.len() == 1 {
        return s.is_empty();
    }
    !s.is_empty() && (p[0] == b'.' || eq(p[0], s[0], icase)) && match_here(&p[1..], &s[1..], icase)
}

fn eq(a: u8, b: u8, icase: bool) -> bool {
    if icase {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

fn matches(p: &[u8], s: &[u8], icase: bool) -> bool {
    if let Some(rest) = p.strip_prefix(b"^") {
        return match_here(rest, s, icase);
    }
    (0..=s.len()).any(|i| match_here(p, &s[i..], icase))
}

#[no_mangle]
pub fn main() -> i32 {
    let (flags, args) = parse_flags(env::args());
    let Some(pat) = args.first() else {
        eprintln!("usage: grep [-ivcn] pattern [file...]");
        return 2;
    };
    let (icase, invert, count, number) = (
        flags.contains(&'i'),
        flags.contains(&'v'),
        flags.contains(&'c'),
        flags.contains(&'n'),
    );
    let mut files: Vec<String> = args[1..].to_vec();
    let show_name = files.len() > 1;
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut found = false;
    for f in &files {
        let data = match read_input(f) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("grep: {f}: {e}");
                continue;
            }
        };
        let mut n = 0;
        for (ln, line) in data.split(|&b| b == b'\n').enumerate() {
            if ln > 0 && line.is_empty() && ln == data.split(|&b| b == b'\n').count() - 1 {
                break;
            }
            if matches(pat.as_bytes(), line, icase) != invert {
                n += 1;
                found = true;
                if !count {
                    let mut out = String::new();
                    if show_name {
                        out.push_str(f);
                        out.push(':');
                    }
                    if number {
                        out.push_str(&format!("{}:", ln + 1));
                    }
                    out.push_str(&String::from_utf8_lossy(line));
                    println!("{out}");
                }
            }
        }
        if count {
            if show_name {
                println!("{f}:{n}");
            } else {
                println!("{n}");
            }
        }
    }
    if found {
        0
    } else {
        1
    }
}
