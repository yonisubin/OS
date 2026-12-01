//! pgrep / pkill / pidof: find or signal processes by name.
//! -f match full command line, -x exact, -u USER, -l list names,
//! -n newest, -o oldest, -SIGNAL (pkill), -s for pidof.
#![no_std]
#![no_main]

use textkit::regex::Regex;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let prog = env::program_name();
    let pidof = prog == "pidof";
    let kill = prog == "pkill";
    let (mut full, mut exact, mut list, mut newest, mut oldest) =
        (false, false, false, false, false);
    let mut user: Option<String> = None;
    let mut sig = abi::signal::SIGTERM;
    let mut pats = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-f" => full = true,
            "-x" => exact = true,
            "-l" => list = true,
            "-n" => newest = true,
            "-o" => oldest = true,
            "-s" if pidof => {}
            "-u" => {
                i += 1;
                user = args.get(i).cloned();
            }
            s if s.starts_with('-') && kill => match abi::signal::from_name(&s[1..]) {
                Some(n) => sig = n,
                None => {
                    eprintln!("{prog}: invalid signal {s}");
                    return 2;
                }
            },
            _ => pats.push(a.clone()),
        }
        i += 1;
    }
    if pats.is_empty() {
        eprintln!("usage: {prog} [options] PATTERN");
        return 2;
    }
    let uid = user.and_then(|u| {
        u.parse().ok().or_else(|| {
            fs::read_to_string("/etc/passwd")
                .ok()?
                .lines()
                .find_map(|l| {
                    let f: Vec<&str> = l.split(':').collect();
                    (f[0] == u).then(|| f.get(2)?.parse().ok()).flatten()
                })
        })
    });
    let me = sys::getpid();
    let mut found: Vec<apps::ProcInfo> = Vec::new();
    for p in apps::processes() {
        if p.pid == me || uid.is_some_and(|u| p.uid != u) {
            continue;
        }
        let hit = pats.iter().any(|pat| {
            if pidof {
                return p.comm == *pat
                    || p.cmdline.split(' ').next().map(fs::basename) == Some(pat.as_str());
            }
            let text = if full {
                p.cmdline.as_str()
            } else {
                p.comm.as_str()
            };
            if exact {
                text == pat
            } else {
                Regex::new(pat, true, false).is_ok_and(|r| r.is_match(text))
            }
        });
        if hit {
            found.push(p);
        }
    }
    if newest {
        found = found
            .into_iter()
            .max_by_key(|p| p.start_tick)
            .into_iter()
            .collect();
    } else if oldest {
        found = found
            .into_iter()
            .min_by_key(|p| p.start_tick)
            .into_iter()
            .collect();
    }
    if found.is_empty() {
        return 1;
    }
    if pidof {
        let v: Vec<String> = found.iter().rev().map(|p| format!("{}", p.pid)).collect();
        println!("{}", v.join(" "));
        return 0;
    }
    let mut st = 0;
    for p in &found {
        if kill {
            if let Err(e) = sys::kill(p.pid as i32, sig) {
                eprintln!("pkill: killing pid {} failed: {e}", p.pid);
                st = 1;
            }
        } else if list {
            println!("{} {}", p.pid, if full { &p.cmdline } else { &p.comm });
        } else {
            println!("{}", p.pid);
        }
    }
    st
}
