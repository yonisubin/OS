//! expand / unexpand: convert tabs to spaces (-t N) and back (-a all
//! blanks, default only leading).
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let un = env::program_name() == "unexpand";
    let mut tab = 8usize;
    let mut all = false;
    let mut files = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a == "-t" {
            tab = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(8);
            i += 1;
            if un {
                all = true;
            }
        } else if let Some(v) = a.strip_prefix("-t") {
            tab = v.parse().unwrap_or(8);
            if un {
                all = true;
            }
        } else if a == "-a" {
            all = true;
        } else {
            files.push(a.clone());
        }
        i += 1;
    }
    let tab = tab.max(1);
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut out = Out::new();
    for f in &files {
        let Ok(data) = apps::read_input(f) else {
            continue;
        };
        for l in apps::lines(&data) {
            let l = String::from_utf8_lossy(l);
            let mut col = 0;
            let mut s = String::new();
            // Expand first, then optionally re-tab.
            for c in l.chars() {
                if c == '\t' {
                    let n = tab - col % tab;
                    for _ in 0..n {
                        s.push(' ');
                    }
                    col += n;
                } else {
                    s.push(c);
                    col += 1;
                }
            }
            if un {
                let chars: Vec<char> = s.chars().collect();
                let mut r = String::new();
                let mut k = 0;
                let mut leading = true;
                while k < chars.len() {
                    let stop = (k / tab + 1) * tab;
                    if (leading || all)
                        && stop <= chars.len()
                        && chars[k..stop].iter().all(|&c| c == ' ')
                        && stop - k > 1
                    {
                        r.push('\t');
                        k = stop;
                        continue;
                    }
                    if chars[k] != ' ' {
                        leading = false;
                    }
                    r.push(chars[k]);
                    k += 1;
                }
                s = r;
            }
            out.line(&s);
        }
    }
    0
}
