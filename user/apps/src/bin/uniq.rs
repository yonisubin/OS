//! uniq: drop repeated adjacent lines.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (flags, files) = parse_flags(env::args());
    let f = files.first().cloned().unwrap_or_else(|| String::from("-"));
    let data = match read_input(&f) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("uniq: {f}: {e}");
            return 1;
        }
    };
    let text = String::from_utf8_lossy(&data);
    let mut out = String::new();
    let mut prev: Option<&str> = None;
    let mut count = 0;
    let emit = |line: &str, n: usize, out: &mut String| {
        if flags.contains(&'c') {
            out.push_str(&format!("{n:>7} {line}\n"));
        } else if !flags.contains(&'d') || n > 1 {
            out.push_str(line);
            out.push('\n');
        }
    };
    for line in text.lines() {
        if Some(line) == prev {
            count += 1;
        } else {
            if let Some(p) = prev {
                emit(p, count, &mut out);
            }
            prev = Some(line);
            count = 1;
        }
    }
    if let Some(p) = prev {
        emit(p, count, &mut out);
    }
    let _ = io::write_all(1, out.as_bytes());
    0
}
