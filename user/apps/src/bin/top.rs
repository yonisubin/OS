//! top: live view of processes and system load. Keys: q quit, k kill,
//! r renice, M sort by memory, P sort by CPU, N by PID, space refresh,
//! +/- change the interval. -n N iterations, -d SECS delay, -b batch.
#![no_std]
#![no_main]

use apps::{fmt_cpu, processes, ProcInfo};
use ulib::prelude::*;
use ulib::term::{self, Key};

fn read(p: &str) -> String {
    fs::read_to_string(p).unwrap_or_default()
}

fn meminfo() -> (u64, u64) {
    let m = read("/proc/meminfo");
    let get = |k: &str| {
        m.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    };
    (get("MemTotal"), get("MemFree"))
}

fn cpu_times() -> [u64; 3] {
    let s = read("/proc/stat");
    let f: Vec<u64> = s
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .skip(1)
        .filter_map(|x| x.parse().ok())
        .collect();
    [
        f.first().copied().unwrap_or(0),
        f.get(2).copied().unwrap_or(0),
        f.get(3).copied().unwrap_or(0),
    ]
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut delay_ms = 2000i32;
    let mut iterations = usize::MAX;
    let mut batch = !term::is_tty(1);
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-d" => {
                i += 1;
                delay_ms = args
                    .get(i)
                    .and_then(|v| v.parse::<f64>().ok())
                    .map_or(2000, |s| (s * 1000.0) as i32);
            }
            "-n" => {
                i += 1;
                iterations = args.get(i).and_then(|v| v.parse().ok()).unwrap_or(1);
            }
            "-b" => batch = true,
            _ => {}
        }
        i += 1;
    }
    let raw = if batch {
        None
    } else {
        term::RawMode::enable(0, false).ok()
    };
    if !batch {
        print!("{}{}", term::ansi::ALT_SCREEN, term::ansi::HIDE_CURSOR);
    }
    let mut sort = 'P';
    let mut prev: Vec<(u32, u32)> = Vec::new();
    let mut prev_cpu = cpu_times();
    let mut msg = String::new();
    let mut n = 0;
    loop {
        let (rows, cols) = term::size(1);
        let procs = processes();
        let cpu = cpu_times();
        let d: Vec<u64> = (0..3).map(|k| cpu[k].saturating_sub(prev_cpu[k])).collect();
        let dt = d.iter().sum::<u64>().max(1);
        prev_cpu = cpu;
        let mut list: Vec<(ProcInfo, u32)> = procs
            .into_iter()
            .map(|p| {
                let t = p.utime + p.stime;
                let old = prev
                    .iter()
                    .find(|(pid, _)| *pid == p.pid)
                    .map_or(t, |(_, o)| *o);
                let used = t.saturating_sub(old);
                (p, used)
            })
            .collect();
        prev = list
            .iter()
            .map(|(p, _)| (p.pid, p.utime + p.stime))
            .collect();
        match sort {
            'M' => list.sort_by_key(|a| core::cmp::Reverse(a.0.rss_pages)),
            'N' => list.sort_by_key(|a| a.0.pid),
            _ => list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.pid.cmp(&b.0.pid))),
        }
        let (total, free) = meminfo();
        let up = ulib::time::uptime_ms() / 1000;
        let load = read("/proc/loadavg");
        let lw: Vec<&str> = load.split_whitespace().collect();
        let mut s = String::new();
        if !batch {
            s.push_str(term::ansi::CLEAR);
        }
        let (_, _, _, h, m, sec, _) = ulib::time::civil(ulib::time::now());
        s.push_str(&format!(
            "top - {h:02}:{m:02}:{sec:02} up {}:{:02}, load average: {}, {}, {}\n",
            up / 3600,
            up / 60 % 60,
            lw.first().unwrap_or(&"0"),
            lw.get(1).unwrap_or(&"0"),
            lw.get(2).unwrap_or(&"0")
        ));
        let running = list.iter().filter(|(p, _)| p.state == 'R').count();
        s.push_str(&format!(
            "Tasks: {} total, {running} running, {} sleeping\n",
            list.len(),
            list.len() - running
        ));
        s.push_str(&format!(
            "%Cpu(s): {:.1} us, {:.1} sy, {:.1} id\n",
            d[0] as f64 * 100.0 / dt as f64,
            d[1] as f64 * 100.0 / dt as f64,
            d[2] as f64 * 100.0 / dt as f64
        ));
        s.push_str(&format!(
            "KiB Mem: {total} total, {free} free, {} used\n",
            total - free
        ));
        s.push_str(&format!("{msg}\n"));
        let head = "  PID USER     NI  RES THR S  %CPU %MEM     TIME COMMAND";
        if batch {
            s.push_str(head);
        } else {
            let h: String = head.chars().take(cols).collect();
            s.push_str(&format!("\x1b[7m{h:<cols$}\x1b[0m"));
        }
        s.push('\n');
        let interval = delay_ms.max(100) as u64 / 10;
        let max = if batch {
            list.len()
        } else {
            rows.saturating_sub(7)
        };
        for (p, used) in list.iter().take(max) {
            let cpu = *used as u64 * 100 / interval.max(1);
            let mem = p.rss_pages as u64 * 4 * 1000 / total.max(1);
            let user: String = apps::user_name(p.uid)
                .unwrap_or_else(|| format!("{}", p.uid))
                .chars()
                .take(8)
                .collect();
            let line = format!(
                "{:>5} {user:<8} {:>3} {:>4} {:>3} {} {:>5} {:>2}.{} {:>8} {}",
                p.pid,
                p.nice,
                p.rss_pages * 4,
                p.threads,
                p.state,
                cpu.min(100),
                mem / 10,
                mem % 10,
                fmt_cpu(p.utime + p.stime),
                p.comm
            );
            let line: String = line.chars().take(cols).collect();
            s.push_str(&line);
            s.push('\n');
        }
        // Cut every line to the terminal width (no wrapping).
        let s: String = if batch {
            s
        } else {
            s.split('\n')
                .map(|l| {
                    let mut vis = 0;
                    let mut out = String::new();
                    let mut esc = false;
                    for c in l.chars() {
                        if c == '\x1b' {
                            esc = true;
                        }
                        if !esc {
                            if vis >= cols {
                                continue;
                            }
                            vis += 1;
                        } else if c == 'm' || c == 'J' || c == 'H' {
                            esc = false;
                        }
                        out.push(c);
                    }
                    out
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let _ = io::write_all(1, s.as_bytes());
        msg.clear();
        n += 1;
        if n >= iterations {
            break;
        }
        if batch {
            let _ = ulib::time::sleep_ms(delay_ms as u64);
            continue;
        }
        if term::wait_input(0, delay_ms) {
            match term::read_key(0) {
                Key::Char('q') | Key::Ctrl('c') | Key::Esc => break,
                Key::Char(c @ ('M' | 'P' | 'N')) => sort = c,
                Key::Char('+') => delay_ms += 500,
                Key::Char('-') => delay_ms = (delay_ms - 500).max(500),
                Key::Char(c @ ('k' | 'r')) => {
                    let prompt = if c == 'k' {
                        "PID to kill: "
                    } else {
                        "PID to renice: "
                    };
                    let line = prompt_line(prompt, rows);
                    if let Ok(pid) = line.trim().parse::<u32>() {
                        if c == 'k' {
                            msg = match sys::kill(pid as i32, abi::signal::SIGTERM) {
                                Ok(()) => format!("sent SIGTERM to {pid}"),
                                Err(e) => format!("kill {pid}: {e}"),
                            };
                        } else {
                            let v = prompt_line("Nice value: ", rows);
                            if let Ok(nv) = v.trim().parse::<i32>() {
                                msg = match sys::setpriority(abi::prio::PROCESS, pid, nv) {
                                    Ok(()) => format!("pid {pid} nice {nv}"),
                                    Err(e) => format!("renice {pid}: {e}"),
                                };
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if !batch {
        print!("{}{}", term::ansi::SHOW_CURSOR, term::ansi::MAIN_SCREEN);
    }
    drop(raw);
    0
}

/// Reads a short line on row 5 of the screen (raw mode is active).
fn prompt_line(prompt: &str, _rows: usize) -> String {
    print!(
        "{}{}{prompt}{}",
        term::ansi::goto(4, 0),
        term::ansi::CLEAR_LINE,
        term::ansi::SHOW_CURSOR
    );
    let mut s = String::new();
    loop {
        match term::read_key(0) {
            Key::Enter => break,
            Key::Esc | Key::Ctrl('c') => {
                s.clear();
                break;
            }
            Key::Backspace => {
                if s.pop().is_some() {
                    print!("\x08 \x08");
                }
            }
            Key::Char(c) => {
                s.push(c);
                print!("{c}");
            }
            _ => {}
        }
    }
    print!("{}", term::ansi::HIDE_CURSOR);
    s
}
