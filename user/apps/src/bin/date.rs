//! date: print or set the date. +FORMAT (%Y %m %d %H %M %S %j %a %A %b %B
//! %y %e %p %I %Z %z %s %F %T %D %R %c %x %X %u %w %n %t %%), -u UTC,
//! -d STRING (@SECS, YYYY-MM-DD [HH:MM[:SS]]), -s STRING set (root),
//! -R RFC 2822, -I[date|seconds] ISO 8601, -r FILE.
#![no_std]
#![no_main]

use ulib::prelude::*;

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Days since 1970-01-01 for a civil date.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn parse_date(s: &str) -> Option<i64> {
    let s = s.trim();
    if let Some(n) = s.strip_prefix('@') {
        return n.parse().ok();
    }
    match s {
        "now" => return Some(ulib::time::now()),
        "today" => return Some(ulib::time::now() / 86400 * 86400),
        "yesterday" => return Some(ulib::time::now() - 86400),
        "tomorrow" => return Some(ulib::time::now() + 86400),
        _ => {}
    }
    let (d, t) = match s.split_once([' ', 'T']) {
        Some((d, t)) => (d, Some(t)),
        None => (s, None),
    };
    let dp: Vec<i64> = d
        .split('-')
        .map(|x| x.parse().ok())
        .collect::<Option<_>>()?;
    if dp.len() != 3 {
        return None;
    }
    let mut secs = days_from_civil(dp[0], dp[1] as u32, dp[2] as u32) * 86400;
    if let Some(t) = t {
        let tp: Vec<i64> = t
            .trim_end_matches('Z')
            .split(':')
            .map(|x| x.parse().ok())
            .collect::<Option<_>>()?;
        secs += tp.first().copied().unwrap_or(0) * 3600
            + tp.get(1).copied().unwrap_or(0) * 60
            + tp.get(2).copied().unwrap_or(0);
    }
    Some(secs)
}

fn format(fmt: &str, t: i64) -> String {
    let (y, mo, d, h, mi, s, wd) = ulib::time::civil(t);
    let yday = days_from_civil(y, mo, d) - days_from_civil(y, 1, 1) + 1;
    let mut out = String::new();
    let mut it = fmt.chars();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let Some(k) = it.next() else {
            out.push('%');
            break;
        };
        let h12 = if h % 12 == 0 { 12 } else { h % 12 };
        let piece = match k {
            'Y' => format!("{y}"),
            'C' => format!("{:02}", y / 100),
            'y' => format!("{:02}", y % 100),
            'm' => format!("{mo:02}"),
            'd' => format!("{d:02}"),
            'e' => format!("{d:>2}"),
            'H' => format!("{h:02}"),
            'k' => format!("{h:>2}"),
            'I' => format!("{h12:02}"),
            'l' => format!("{h12:>2}"),
            'M' => format!("{mi:02}"),
            'S' => format!("{s:02}"),
            'p' => String::from(if h < 12 { "AM" } else { "PM" }),
            'P' => String::from(if h < 12 { "am" } else { "pm" }),
            'j' => format!("{yday:03}"),
            'a' => String::from(&DAYS[wd as usize][..3]),
            'A' => String::from(DAYS[wd as usize]),
            'b' | 'h' => String::from(&MONTHS[mo as usize - 1][..3]),
            'B' => String::from(MONTHS[mo as usize - 1]),
            'u' => format!("{}", if wd == 0 { 7 } else { wd }),
            'w' => format!("{wd}"),
            's' => format!("{t}"),
            'Z' => String::from("UTC"),
            'z' => String::from("+0000"),
            'F' => format!("{y}-{mo:02}-{d:02}"),
            'T' => format!("{h:02}:{mi:02}:{s:02}"),
            'R' => format!("{h:02}:{mi:02}"),
            'D' => format!("{mo:02}/{d:02}/{:02}", y % 100),
            'x' => format!("{mo:02}/{d:02}/{:02}", y % 100),
            'X' => format!("{h:02}:{mi:02}:{s:02}"),
            'c' => format!(
                "{} {} {d:>2} {h:02}:{mi:02}:{s:02} {y}",
                &DAYS[wd as usize][..3],
                &MONTHS[mo as usize - 1][..3]
            ),
            'n' => String::from("\n"),
            't' => String::from("\t"),
            '%' => String::from("%"),
            o => format!("%{o}"),
        };
        out.push_str(&piece);
    }
    out
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut t = ulib::time::now();
    let mut fmt = String::from("%a %b %e %H:%M:%S %Z %Y");
    let mut set: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if let Some(f) = a.strip_prefix('+') {
            fmt = String::from(f);
        } else if a == "-u" || a == "--utc" {
        } else if a == "-d" || a == "--date" {
            i += 1;
            match args.get(i).and_then(|s| parse_date(s)) {
                Some(v) => t = v,
                None => {
                    eprintln!(
                        "date: invalid date '{}'",
                        args.get(i).map_or("", |s| s.as_str())
                    );
                    return 1;
                }
            }
        } else if let Some(d) = a.strip_prefix("--date=") {
            match parse_date(d) {
                Some(v) => t = v,
                None => {
                    eprintln!("date: invalid date '{d}'");
                    return 1;
                }
            }
        } else if a == "-s" || a == "--set" {
            i += 1;
            set = args.get(i).cloned();
        } else if a == "-R" {
            fmt = String::from("%a, %d %b %Y %H:%M:%S +0000");
        } else if a.starts_with("-I") {
            fmt = String::from(if a.contains("sec") {
                "%Y-%m-%dT%H:%M:%S+00:00"
            } else {
                "%Y-%m-%d"
            });
        } else if a == "-r" {
            i += 1;
            match args.get(i).map(|f| fs::stat(f)) {
                Some(Ok(s)) => t = s.mtime,
                _ => {
                    eprintln!("date: cannot stat file");
                    return 1;
                }
            }
        } else {
            eprintln!("date: invalid argument '{a}'");
            return 1;
        }
        i += 1;
    }
    if let Some(s) = set {
        let Some(v) = parse_date(&s) else {
            eprintln!("date: invalid date '{s}'");
            return 1;
        };
        if let Err(e) = ulib::time::set_time(v) {
            eprintln!("date: cannot set date: {e}");
            return 1;
        }
        t = v;
    }
    println!("{}", format(&fmt, t));
    0
}
