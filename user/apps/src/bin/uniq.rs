//! uniq: report or omit repeated adjacent lines. -c count, -d only
//! duplicated, -u only unique, -i ignore case, -f N skip fields, -s N
//! skip chars, -w N compare at most N chars.
#![no_std]
#![no_main]

use apps::{getopt, Out};
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let (opts, files) = match getopt(env::args(), "cduif:s:w:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("uniq: {e}");
            return 1;
        }
    };
    let has = |c| opts.iter().any(|(o, _)| *o == c);
    let num = |c| {
        opts.iter()
            .rev()
            .find(|(o, _)| *o == c)
            .and_then(|(_, v)| v.parse::<usize>().ok())
    };
    let (skip_f, skip_c, width) = (num('f').unwrap_or(0), num('s').unwrap_or(0), num('w'));
    let input = files.first().cloned().unwrap_or_else(|| String::from("-"));
    let data = match apps::read_input(&input) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("uniq: {input}: {e}");
            return 1;
        }
    };
    let key = |l: &str| -> String {
        let mut s = l;
        for _ in 0..skip_f {
            s = s.trim_start_matches([' ', '\t']);
            s = s.trim_start_matches(|c: char| c != ' ' && c != '\t');
        }
        let mut k: String = s.chars().skip(skip_c).collect();
        if let Some(w) = width {
            k = k.chars().take(w).collect();
        }
        if has('i') {
            k = k.to_lowercase();
        }
        k
    };
    let lines: Vec<String> = apps::lines(&data)
        .iter()
        .map(|l| String::from_utf8_lossy(l).into_owned())
        .collect();
    let mut out = Out::new();
    let mut i = 0;
    while i < lines.len() {
        let k = key(&lines[i]);
        let mut j = i + 1;
        while j < lines.len() && key(&lines[j]) == k {
            j += 1;
        }
        let n = j - i;
        let show = (!has('d') || n > 1) && (!has('u') || n == 1);
        if show {
            if has('c') {
                out.line(&format!("{n:>7} {}", lines[i]));
            } else {
                out.line(&lines[i]);
            }
        }
        i = j;
    }
    if let Some(o) = files.get(1) {
        let text = out.take();
        let _ = fs::write(o, &text);
    }
    0
}
