//! at: run commands once at a later time (also `atq`, `atrm`).
//!
//! Usage: at TIME          (commands from standard input)
//!        atq              (list your pending jobs; root sees all)
//!        atrm ID...       (remove jobs)
//!
//! TIME is `now`, `now + N minutes|hours|days`, `HH:MM` (today, or
//! tomorrow if that has passed), `noon` or `midnight`; times are UTC. Jobs
//! run with /bin/sh as you, in the current directory, through `cron`.
#![no_std]
#![no_main]

use apps::atspool::{self, fmt_time};
#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;
use ulib::time;

fn parse_time(words: &[String], now: i64) -> Result<i64, String> {
    let s = words.join(" ").to_ascii_lowercase();
    let s = s.trim();
    if let Some(rest) = s.strip_prefix("now") {
        let rest = rest.trim();
        if rest.is_empty() {
            return Ok(now);
        }
        let rest = rest
            .strip_prefix('+')
            .ok_or("expected 'now + N units'")?
            .trim();
        let (n, unit) = rest.split_at(
            rest.find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len()),
        );
        let n: i64 = n.parse().map_err(|_| "expected a number after '+'")?;
        let mult = match unit.trim().trim_end_matches('s') {
            "min" | "minute" => 60,
            "hour" => 3600,
            "day" => 86400,
            "week" => 7 * 86400,
            u => return Err(format!("unknown unit '{u}'")),
        };
        return Ok(now + n * mult);
    }
    let (h, m) = match s {
        "noon" => (12, 0),
        "midnight" => (0, 0),
        _ => {
            let (h, m) = s
                .split_once(':')
                .ok_or("bad time (try HH:MM or 'now + 5 minutes')")?;
            let h: i64 = h.parse().map_err(|_| "bad hour")?;
            let m: i64 = m.parse().map_err(|_| "bad minute")?;
            if h > 23 || m > 59 {
                return Err(String::from("bad time"));
            }
            (h, m)
        }
    };
    let day = now.div_euclid(86400) * 86400;
    let mut t = day + h * 3600 + m * 60;
    if t <= now {
        t += 86400;
    }
    Ok(t)
}

fn atq(uid: u32) -> i32 {
    let me = user_name(uid).unwrap_or_default();
    for j in atspool::jobs() {
        if uid == 0 || j.user == me {
            println!("{}\t{}\t{}", j.id, fmt_time(j.time), j.user);
        }
    }
    0
}

fn atrm(uid: u32, ids: &[String]) -> i32 {
    let me = user_name(uid).unwrap_or_default();
    let mut status = 0;
    for id in ids {
        match atspool::jobs()
            .into_iter()
            .find(|j| j.id.to_string() == *id)
        {
            Some(j) if uid == 0 || j.user == me => {
                let _ = fs::remove_file(&j.path);
            }
            Some(_) => {
                eprintln!("atrm: {id}: not your job");
                status = 1;
            }
            None => {
                eprintln!("atrm: {id}: no such job");
                status = 1;
            }
        }
    }
    status
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let uid = sys::getuid();
    match fs::basename(&args[0]) {
        "atq" => return atq(uid),
        "atrm" => return atrm(uid, &args[1..]),
        _ => {}
    }
    if args.len() < 2 {
        eprintln!("usage: at TIME (commands on standard input)");
        return 2;
    }
    if args[1] == "-l" {
        return atq(uid);
    }
    if args[1] == "-r" || args[1] == "-d" {
        return atrm(uid, &args[2..]);
    }
    let when = match parse_time(&args[1..], time::now()) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("at: {e}");
            return 1;
        }
    };
    let Some(user) = user_name(uid) else {
        eprintln!("at: unknown user");
        return 1;
    };
    let cmds = String::from_utf8_lossy(&read_input("-").unwrap_or_default()).into_owned();
    let cwd = fs::getcwd().unwrap_or_else(|_| String::from("/"));
    let script = format!("cd '{}' || exit 1\n{cmds}", cwd.replace('\'', "'\\''"));
    let _ = fs::mkdir("/var/spool", 0o755);
    let _ = fs::mkdir(atspool::DIR, 0o700);
    let id = atspool::jobs().iter().map(|j| j.id).max().unwrap_or(0) + 1;
    let path = format!("{}/{id}.{when}.{user}", atspool::DIR);
    if let Err(e) = fs::write(&path, script.as_bytes()) {
        eprintln!("at: {path}: {e}");
        return 1;
    }
    let _ = fs::chmod(&path, 0o600);
    eprintln!("job {id} at {}", fmt_time(when));
    0
}
