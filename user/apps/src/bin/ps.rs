//! ps: report processes. Default: PID TTY TIME CMD. -e/-A all, -f full,
//! -l long, aux (BSD style), -o pid,ppid,user,stat,ni,rss,time,comm,args,
//! -p PID list, -u USER, -L one line per thread (LWP and NLWP columns).
#![no_std]
#![no_main]

use apps::{fmt_cpu, processes, Out, ProcInfo};
use ulib::prelude::*;

fn field(p: &ProcInfo, f: &str, total_kb: u64) -> String {
    match f {
        "pid" => format!("{}", p.pid),
        "ppid" => format!("{}", p.ppid),
        "pgid" | "pgrp" => format!("{}", p.pgid),
        "sid" | "sess" => format!("{}", p.sid),
        "uid" => format!("{}", p.uid),
        "nlwp" | "thcount" => format!("{}", p.threads),
        "lwp" | "tid" | "spid" => format!("{}", p.tid),
        "user" | "uname" => apps::user_name(p.uid).unwrap_or_else(|| format!("{}", p.uid)),
        "stat" | "s" | "state" => String::from(p.state),
        "ni" | "nice" => format!("{}", p.nice),
        "rss" => format!("{}", p.rss_pages * 4),
        "vsz" => format!("{}", p.rss_pages * 4),
        "%mem" => {
            let kb = p.rss_pages as u64 * 4;
            format!(
                "{}.{}",
                kb * 100 / total_kb.max(1),
                kb * 1000 / total_kb.max(1) % 10
            )
        }
        "%cpu" => {
            let up = ulib::time::uptime_ms() / 10;
            let age = (up as u32).saturating_sub(p.start_tick).max(1);
            let pct = (p.utime + p.stime) as u64 * 1000 / age as u64;
            format!("{}.{}", pct / 10, pct % 10)
        }
        "time" | "cputime" => fmt_cpu(p.utime + p.stime),
        "tty" | "tt" => String::from("console"),
        "comm" | "ucomm" => p.comm.clone(),
        "args" | "cmd" | "command" => p.cmdline.clone(),
        "start" | "stime" => {
            let boot = ulib::time::now() - (ulib::time::uptime_ms() / 1000) as i64;
            let t = boot + (p.start_tick / 100) as i64;
            let (_, _, _, h, m, _, _) = ulib::time::civil(t);
            format!("{h:02}:{m:02}")
        }
        _ => String::from("?"),
    }
}

fn header(f: &str) -> String {
    match f {
        "args" | "cmd" | "command" => String::from("COMMAND"),
        "comm" | "ucomm" => String::from("CMD"),
        "stat" | "s" | "state" => String::from("S"),
        "start" | "stime" => String::from("STIME"),
        "tty" | "tt" => String::from("TTY"),
        o => o.to_uppercase(),
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut all = false;
    let mut cols: Vec<String> = ["pid", "tty", "time", "comm"]
        .iter()
        .map(|s| String::from(*s))
        .collect();
    let mut pids: Vec<u32> = Vec::new();
    let mut user: Option<u32> = None;
    let mut threads = false;
    let mut custom = false;
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "aux" | "-aux" | "axu" => {
                all = true;
                cols = [
                    "user", "pid", "%cpu", "%mem", "vsz", "rss", "tty", "stat", "start", "time",
                    "args",
                ]
                .iter()
                .map(|s| String::from(*s))
                .collect();
            }
            "ax" | "-ax" => {
                all = true;
                cols = ["pid", "tty", "stat", "time", "args"]
                    .iter()
                    .map(|s| String::from(*s))
                    .collect();
            }
            "-o" | "o" => {
                custom = true;
                i += 1;
                cols = args
                    .get(i)
                    .map(|s| s.split(',').map(String::from).collect())
                    .unwrap_or_default();
            }
            "-p" | "p" => {
                i += 1;
                pids.extend(
                    args.get(i)
                        .map(|s| {
                            s.split(',')
                                .filter_map(|x| x.parse().ok())
                                .collect::<Vec<u32>>()
                        })
                        .unwrap_or_default(),
                );
            }
            "-u" | "U" => {
                i += 1;
                let n = args.get(i).cloned().unwrap_or_default();
                user = n.parse().ok().or_else(|| {
                    fs::read_to_string("/etc/passwd")
                        .ok()?
                        .lines()
                        .find_map(|l| {
                            let f: Vec<&str> = l.split(':').collect();
                            (f[0] == n).then(|| f.get(2)?.parse().ok()).flatten()
                        })
                });
                all = true;
            }
            s if s.starts_with('-') => {
                for c in s[1..].chars() {
                    match c {
                        'e' | 'A' => all = true,
                        'L' | 'T' => threads = true,
                        'f' => {
                            cols = [
                                "user", "pid", "ppid", "%cpu", "start", "tty", "time", "args",
                            ]
                            .iter()
                            .map(|s| String::from(*s))
                            .collect()
                        }
                        'l' => {
                            cols = [
                                "s", "uid", "pid", "ppid", "ni", "rss", "tty", "time", "comm",
                            ]
                            .iter()
                            .map(|s| String::from(*s))
                            .collect()
                        }
                        'j' => {
                            cols = ["pid", "pgid", "sid", "tty", "time", "comm"]
                                .iter()
                                .map(|s| String::from(*s))
                                .collect()
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    let total_kb = fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|m| {
            m.lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        })
        .unwrap_or(65536);
    let me = sys::getpid();
    let mysid = sys::getsid(0).unwrap_or(0);
    let procs: Vec<ProcInfo> = processes()
        .into_iter()
        .filter(|p| {
            if !pids.is_empty() {
                return pids.contains(&p.pid);
            }
            if let Some(u) = user {
                return p.uid == u;
            }
            all || p.sid == mysid || p.pid == me
        })
        .collect();
    let procs = if threads {
        // One row per thread; LWP and NLWP follow the PID column unless
        // -o chose the columns.
        if !custom {
            let at = cols.iter().position(|c| c == "pid").map_or(0, |p| p + 1);
            cols.insert(at, String::from("lwp"));
            cols.insert(at + 1, String::from("nlwp"));
        }
        let mut v = Vec::new();
        for p in procs {
            for tid in apps::thread_ids(p.pid) {
                let mut t = p.clone();
                t.tid = tid;
                v.push(t);
            }
        }
        v
    } else {
        procs
    };
    let rows: Vec<Vec<String>> = procs
        .iter()
        .map(|p| cols.iter().map(|c| field(p, c, total_kb)).collect())
        .collect();
    let heads: Vec<String> = cols.iter().map(|c| header(c)).collect();
    let mut widths: Vec<usize> = heads.iter().map(|h| h.len()).collect();
    for r in &rows {
        for (k, v) in r.iter().enumerate() {
            widths[k] = widths[k].max(v.chars().count());
        }
    }
    let numeric = |c: &str| {
        matches!(
            c,
            "pid"
                | "ppid"
                | "pgid"
                | "sid"
                | "uid"
                | "ni"
                | "rss"
                | "vsz"
                | "%cpu"
                | "%mem"
                | "time"
        )
    };
    let mut out = Out::new();
    let fmt_row = |vals: &[String]| -> String {
        let mut s = String::new();
        for (k, v) in vals.iter().enumerate() {
            let w = widths[k];
            if k + 1 == vals.len() {
                s.push_str(v);
            } else if numeric(&cols[k]) {
                s.push_str(&format!("{v:>w$} "));
            } else {
                s.push_str(&format!("{v:<w$} "));
            }
        }
        s
    };
    out.line(fmt_row(&heads).trim_end());
    for r in &rows {
        out.line(&fmt_row(r));
    }
    0
}
