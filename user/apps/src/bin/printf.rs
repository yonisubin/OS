//! printf: formatted output (%s, %d, %x, %c, %%, and backslash escapes).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let Some(fmt) = args.get(1) else {
        eprintln!("usage: printf format [args...]");
        return 1;
    };
    let mut vals = args[2..].iter();
    let mut out = String::new();
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('e') => out.push('\x1b'),
                Some('\\') => out.push('\\'),
                Some(o) => {
                    out.push('\\');
                    out.push(o);
                }
                None => out.push('\\'),
            },
            '%' => {
                let mut width = String::new();
                while let Some(&d) = chars.peek() {
                    if d.is_ascii_digit() || d == '-' {
                        width.push(d);
                        chars.next();
                    } else {
                        break;
                    }
                }
                let w: i64 = width.parse().unwrap_or(0);
                let pad = |s: String| {
                    let n = w.unsigned_abs() as usize;
                    if s.len() >= n {
                        s
                    } else if w < 0 {
                        format!("{s:<n$}")
                    } else {
                        format!("{s:>n$}")
                    }
                };
                match chars.next() {
                    Some('s') => out.push_str(&pad(vals.next().cloned().unwrap_or_default())),
                    Some('d') | Some('i') => out.push_str(&pad(format!(
                        "{}",
                        vals.next().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0)
                    ))),
                    Some('x') => out.push_str(&pad(format!(
                        "{:x}",
                        vals.next().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0)
                    ))),
                    Some('c') => {
                        out.push(vals.next().and_then(|v| v.chars().next()).unwrap_or(' '))
                    }
                    Some('%') => out.push('%'),
                    Some(o) => {
                        out.push('%');
                        out.push(o);
                    }
                    None => out.push('%'),
                }
            }
            c => out.push(c),
        }
    }
    let _ = io::write_all(1, out.as_bytes());
    0
}
