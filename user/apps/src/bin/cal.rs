//! cal: display a calendar (cal, cal YEAR, cal MONTH YEAR).
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

fn leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in(m: u32, y: i64) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if leap(y) {
                29
            } else {
                28
            }
        }
    }
}

/// Day of week of the first day of the month (0 = Sunday), Zeller-style.
fn weekday(y: i64, m: u32, d: u32) -> u32 {
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    ((y + y / 4 - y / 100 + y / 400 + t[m as usize - 1] + d as i64).rem_euclid(7)) as u32
}

const NAMES: [&str; 12] = [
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

fn month_lines(m: u32, y: i64, with_year: bool, today: Option<u32>) -> Vec<String> {
    let title = if with_year {
        format!("{} {y}", NAMES[m as usize - 1])
    } else {
        String::from(NAMES[m as usize - 1])
    };
    let mut v = vec![format!("{title:^20}"), String::from("Su Mo Tu We Th Fr Sa")];
    let first = weekday(y, m, 1);
    let mut line = String::new();
    for _ in 0..first {
        line.push_str("   ");
    }
    for d in 1..=days_in(m, y) {
        if today == Some(d) {
            line.push_str(&format!("\x1b[7m{d:>2}\x1b[0m "));
        } else {
            line.push_str(&format!("{d:>2} "));
        }
        if (first + d).is_multiple_of(7) {
            v.push(String::from(line.trim_end()));
            line.clear();
        }
    }
    if !line.is_empty() {
        v.push(String::from(line.trim_end()));
    }
    while v.len() < 8 {
        v.push(String::new());
    }
    v
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (cy, cm, cd, ..) = ulib::time::civil(ulib::time::now());
    let tty = ulib::term::is_tty(1);
    let mut out = Out::new();
    match args.len() {
        1 => {
            for l in month_lines(cm, cy, true, tty.then_some(cd)) {
                out.line(l.trim_end());
            }
        }
        2 => {
            let Ok(y) = args[1].parse::<i64>() else {
                eprintln!("cal: invalid year");
                return 1;
            };
            out.line(&format!("{:^64}", y));
            out.line("");
            for row in 0..4 {
                let ms: Vec<Vec<String>> = (1..=3)
                    .map(|k| month_lines(row * 3 + k, y, false, None))
                    .collect();
                for ((a, b), c) in ms[0].iter().zip(&ms[1]).zip(&ms[2]) {
                    let l = format!("{a:<20}  {b:<20}  {c:<20}");
                    out.line(l.trim_end());
                }
            }
        }
        _ => {
            let (Ok(m), Ok(y)) = (args[1].parse::<u32>(), args[2].parse::<i64>()) else {
                eprintln!("usage: cal [[MONTH] YEAR]");
                return 1;
            };
            if !(1..=12).contains(&m) {
                eprintln!("cal: invalid month");
                return 1;
            }
            for l in month_lines(m, y, true, None) {
                out.line(l.trim_end());
            }
        }
    }
    0
}
