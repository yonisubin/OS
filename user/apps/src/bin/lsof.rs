//! lsof: list open files of processes (-p PID).
#![no_std]
#![no_main]

use apps::Out;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let only: Option<u32> = args
        .iter()
        .position(|a| a == "-p")
        .and_then(|i| args.get(i + 1))
        .and_then(|p| p.parse().ok());
    let filter: Vec<&String> = args[1..]
        .iter()
        .filter(|a| !a.starts_with('-') && a.parse::<u32>().is_err())
        .collect();
    let mut out = Out::new();
    out.line("COMMAND    PID USER       FD   NAME");
    for p in apps::processes() {
        if only.is_some_and(|o| o != p.pid) {
            continue;
        }
        let user = apps::user_name(p.uid).unwrap_or_else(|| format!("{}", p.uid));
        let dir = format!("/proc/{}/fd", p.pid);
        let mut fds: Vec<u32> = fs::read_dir(&dir)
            .unwrap_or_default()
            .iter()
            .filter_map(|e| e.name.parse().ok())
            .collect();
        fds.sort();
        let mut rows = Vec::new();
        if let Ok(c) = fs::read_link(&format!("/proc/{}/cwd", p.pid)) {
            rows.push((String::from("cwd"), c));
        }
        for fd in fds {
            let target = fs::read_link(&format!("{dir}/{fd}")).unwrap_or_default();
            rows.push((format!("{fd}"), target));
        }
        for (fd, name) in rows {
            if !filter.is_empty() && !filter.iter().any(|f| **f == name) {
                continue;
            }
            let comm: String = p.comm.chars().take(9).collect();
            out.line(&format!("{comm:<9} {:>5} {user:<10} {fd:<4} {name}", p.pid));
        }
    }
    0
}
