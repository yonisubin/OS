//! head: first lines (-n N, -n -N all but the last N) or bytes (-c N).
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut n: i64 = 10;
    let mut bytes = false;
    let mut quiet = false;
    let mut verbose = false;
    let mut files = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a == "-n" || a == "-c" {
            bytes = a == "-c";
            n = args
                .get(i + 1)
                .and_then(|v| {
                    apps::parse_size(v.trim_start_matches('-')).map(|x| {
                        if v.starts_with('-') {
                            -(x as i64)
                        } else {
                            x as i64
                        }
                    })
                })
                .unwrap_or(10);
            i += 2;
            continue;
        }
        if let Some(v) = a.strip_prefix("-n").or_else(|| a.strip_prefix("-c")) {
            if !v.is_empty() {
                bytes = a.starts_with("-c");
                n = apps::parse_size(v.trim_start_matches('-'))
                    .map(|x| {
                        if v.starts_with('-') {
                            -(x as i64)
                        } else {
                            x as i64
                        }
                    })
                    .unwrap_or(10);
                i += 1;
                continue;
            }
        }
        match a.as_str() {
            "-q" => quiet = true,
            "-v" => verbose = true,
            s if s.len() > 1
                && s.starts_with('-')
                && s[1..].chars().all(|c| c.is_ascii_digit()) =>
            {
                n = s[1..].parse().unwrap_or(10)
            }
            _ => files.push(a.clone()),
        }
        i += 1;
    }
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut out = Out::new();
    let mut st = 0;
    let multi = files.len() > 1;
    for (k, f) in files.iter().enumerate() {
        if (multi && !quiet) || verbose {
            if k > 0 {
                out.line("");
            }
            out.line(&format!(
                "==> {} <==",
                if f == "-" { "standard input" } else { f }
            ));
        }
        if f == "-" && n >= 0 {
            // Stream standard input so `yes | head` ends early.
            let mut left = n;
            let mut buf = [0u8; 4096];
            while left > 0 {
                let r = match sys::read(0, &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(r) => r,
                };
                let end = if bytes {
                    let e = r.min(left as usize);
                    left -= e as i64;
                    e
                } else {
                    let mut end = 0;
                    while end < r && left > 0 {
                        if buf[end] == b'\n' {
                            left -= 1;
                        }
                        end += 1;
                    }
                    end
                };
                out.write(&buf[..end]);
            }
            continue;
        }
        let data = match apps::read_input(f) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("head: {f}: {e}");
                st = 1;
                continue;
            }
        };
        if bytes {
            let len = data.len() as i64;
            let end = if n >= 0 { n.min(len) } else { (len + n).max(0) };
            out.write(&data[..end as usize]);
        } else {
            let nl: Vec<usize> = data
                .iter()
                .enumerate()
                .filter(|(_, b)| **b == b'\n')
                .map(|(i, _)| i)
                .collect();
            let total = nl.len() + usize::from(!data.is_empty() && !data.ends_with(b"\n"));
            let keep = if n >= 0 {
                (n as usize).min(total)
            } else {
                total.saturating_sub((-n) as usize)
            };
            let end = if keep == 0 {
                0
            } else if keep <= nl.len() {
                nl[keep - 1] + 1
            } else {
                data.len()
            };
            out.write(&data[..end]);
        }
    }
    st
}
