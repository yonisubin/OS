//! touch: update file times or create files (-c no create, -d DATE,
//! -t [[CC]YY]MMDDhhmm[.ss], -r FILE reference, -m/-a accepted).
#![no_std]
#![no_main]

use ulib::prelude::*;

fn parse_t(s: &str) -> Option<i64> {
    let (main, secs) = match s.split_once('.') {
        Some((m, s)) => (m, s.parse::<i64>().ok()?),
        None => (s, 0),
    };
    let n = main.len();
    if n < 8 || !main.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let p = |a: usize, b: usize| main[a..b].parse::<i64>().ok();
    let (year, rest) = match n {
        12 => (p(0, 4)?, 4),
        10 => (2000 + p(0, 2)?, 2),
        _ => (ulib::time::civil(ulib::time::now()).0, 0),
    };
    let (mo, d, h, mi) = (
        p(rest, rest + 2)?,
        p(rest + 2, rest + 4)?,
        p(rest + 4, rest + 6)?,
        p(rest + 6, rest + 8)?,
    );
    let y = if mo <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let days = era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468;
    Some(days * 86400 + h * 3600 + mi * 60 + secs)
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut no_create = false;
    let mut when: Option<i64> = None;
    let mut files = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-c" | "--no-create" => no_create = true,
            "-a" | "-m" => {}
            "-d" => {
                i += 1;
                let s = args.get(i).cloned().unwrap_or_default();
                when = if let Some(n) = s.strip_prefix('@') {
                    n.parse().ok()
                } else {
                    parse_t(&s.replace(['-', ':', ' ', 'T'], ""))
                };
                if when.is_none() {
                    eprintln!("touch: invalid date format '{s}'");
                    return 1;
                }
            }
            "-t" => {
                i += 1;
                when = args.get(i).and_then(|s| parse_t(s));
                if when.is_none() {
                    eprintln!("touch: invalid date format");
                    return 1;
                }
            }
            "-r" => {
                i += 1;
                match args.get(i).map(|f| fs::stat(f)) {
                    Some(Ok(s)) => when = Some(s.mtime),
                    _ => {
                        eprintln!("touch: cannot stat reference file");
                        return 1;
                    }
                }
            }
            _ => files.push(a.clone()),
        }
        i += 1;
    }
    if files.is_empty() {
        eprintln!("touch: missing file operand");
        return 1;
    }
    let mut st = 0;
    for f in &files {
        if !fs::exists(f) {
            if no_create {
                continue;
            }
            if let Err(e) =
                fs::File::open_with(f, abi::fcntl::O_WRONLY | abi::fcntl::O_CREAT, 0o644)
            {
                eprintln!("touch: cannot touch '{f}': {e}");
                st = 1;
                continue;
            }
        }
        if let Err(e) = sys::utimensat(abi::fcntl::AT_FDCWD, &fs::cstr(f), when) {
            eprintln!("touch: setting times of '{f}': {e}");
            st = 1;
        }
    }
    st
}
