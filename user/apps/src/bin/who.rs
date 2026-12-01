//! who / last: list logged-in users (/var/run/utmp) or the login history
//! (/var/log/wtmp, newest first).
#![no_std]
#![no_main]

use ulib::prelude::*;

fn when(t: i64) -> String {
    let (y, mo, d, h, mi, _, _) = ulib::time::civil(t);
    format!("{y}-{mo:02}-{d:02} {h:02}:{mi:02}")
}

#[no_mangle]
pub fn main() -> i32 {
    let last = env::program_name() == "last";
    let file = if last {
        "/var/log/wtmp"
    } else {
        "/var/run/utmp"
    };
    let text = fs::read_to_string(file).unwrap_or_default();
    let mut rows: Vec<(String, String, i64, u32)> = text
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            Some((
                String::from(*f.first()?),
                String::from(*f.get(1)?),
                f.get(2)?.parse().ok()?,
                f.get(3)?.parse().ok()?,
            ))
        })
        .collect();
    if last {
        rows.reverse();
        for (u, tty, t, pid) in &rows {
            let alive = fs::exists(&format!("/proc/{pid}"));
            println!(
                "{u:<10} {tty:<10} {}   {}",
                when(*t),
                if alive { "still logged in" } else { "gone" }
            );
        }
        println!("\nwtmp: {} logins", rows.len());
    } else {
        for (u, tty, t, pid) in &rows {
            if fs::exists(&format!("/proc/{pid}")) {
                println!("{u:<10} {tty:<10} {}", when(*t));
            }
        }
    }
    0
}
