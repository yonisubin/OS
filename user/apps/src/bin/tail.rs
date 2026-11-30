//! tail: last lines (-n N, -n +N from line N) or bytes (-c N); -f follow.
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut spec = String::from("10");
    let mut bytes = false;
    let mut follow = false;
    let mut quiet = false;
    let mut files = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-n" | "-c" => {
                bytes = a == "-c";
                spec = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
                continue;
            }
            "-f" | "-F" => follow = true,
            "-q" => quiet = true,
            s if (s.starts_with("-n") || s.starts_with("-c")) && s.len() > 2 => {
                bytes = s.starts_with("-c");
                spec = String::from(&s[2..]);
            }
            s if s.len() > 1
                && s.starts_with('-')
                && s[1..].chars().all(|c| c.is_ascii_digit()) =>
            {
                spec = String::from(&s[1..])
            }
            s if s.starts_with('+') && s[1..].chars().all(|c| c.is_ascii_digit()) => {
                spec = String::from(s)
            }
            _ => files.push(a.clone()),
        }
        i += 1;
    }
    let from_start = spec.starts_with('+');
    let n = apps::parse_size(spec.trim_start_matches(['+', '-'])).unwrap_or(10) as usize;
    if files.is_empty() {
        files.push(String::from("-"));
    }
    let mut out = Out::new();
    let mut st = 0;
    let multi = files.len() > 1 && !quiet;
    for (k, f) in files.iter().enumerate() {
        if multi {
            if k > 0 {
                out.line("");
            }
            out.line(&format!("==> {f} <=="));
        }
        let data = match apps::read_input(f) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("tail: {f}: {e}");
                st = 1;
                continue;
            }
        };
        let start = if bytes {
            if from_start {
                n.saturating_sub(1).min(data.len())
            } else {
                data.len().saturating_sub(n)
            }
        } else {
            let mut starts = vec![0usize];
            for (i, b) in data.iter().enumerate() {
                if *b == b'\n' && i + 1 < data.len() {
                    starts.push(i + 1);
                }
            }
            if data.is_empty() {
                starts.clear();
            }
            if from_start {
                starts
                    .get(n.saturating_sub(1))
                    .copied()
                    .unwrap_or(data.len())
            } else if n == 0 {
                data.len()
            } else {
                starts
                    .get(starts.len().saturating_sub(n))
                    .copied()
                    .unwrap_or(0)
            }
        };
        out.write(&data[start..]);
        if follow && f != "-" && files.len() == 1 {
            out.flush();
            let mut pos = data.len() as u64;
            loop {
                let _ = ulib::time::sleep_ms(500);
                let Ok(st) = fs::stat(f) else { continue };
                if st.size < pos {
                    pos = 0; // truncated
                }
                if st.size > pos {
                    if let Ok(d) = fs::read(f) {
                        let _ = io::write_all(1, &d[pos as usize..]);
                        pos = d.len() as u64;
                    }
                }
            }
        }
    }
    st
}
