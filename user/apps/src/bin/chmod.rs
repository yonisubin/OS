//! chmod: change file mode bits (octal modes, or [ugoa][+-=][rwx]).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn apply(spec: &str, old: u32) -> Option<u32> {
    if let Ok(m) = u32::from_str_radix(spec, 8) {
        return Some(m);
    }
    let mut mode = old & 0o7777;
    for clause in spec.split(',') {
        let op_pos = clause.find(['+', '-', '='])?;
        let who = &clause[..op_pos];
        let op = clause.as_bytes()[op_pos];
        let perms = &clause[op_pos + 1..];
        let mut mask = 0;
        for w in if who.is_empty() {
            "a".chars()
        } else {
            who.chars()
        } {
            mask |= match w {
                'u' => 0o700,
                'g' => 0o070,
                'o' => 0o007,
                'a' => 0o777,
                _ => return None,
            };
        }
        let mut bits = 0;
        for p in perms.chars() {
            bits |= match p {
                'r' => 0o444,
                'w' => 0o222,
                'x' => 0o111,
                _ => return None,
            };
        }
        let bits = bits & mask;
        mode = match op {
            b'+' => mode | bits,
            b'-' => mode & !bits,
            _ => (mode & !mask) | bits,
        };
    }
    Some(mode)
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    if args.len() < 3 {
        eprintln!("usage: chmod mode file...");
        return 1;
    }
    let mut st = 0;
    for f in &args[2..] {
        let old = fs::stat(f).map(|s| s.mode).unwrap_or(0);
        let Some(m) = apply(&args[1], old) else {
            eprintln!("chmod: invalid mode {}", args[1]);
            return 1;
        };
        if let Err(e) = fs::chmod(f, m) {
            eprintln!("chmod: {f}: {e}");
            st = 1;
        }
    }
    st
}
