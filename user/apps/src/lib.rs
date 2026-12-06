//! Shared helpers for the Rux32 user programs.

#![no_std]

extern crate alloc;

pub mod atspool;
pub mod cronspec;
pub mod http;
pub mod initctl;
pub mod lineedit;
pub mod shutil;
pub mod sshutil;
pub mod syslog;
pub mod textbuf;
pub mod users;

use alloc::string::String;
use alloc::vec::Vec;

/// Splits arguments into option flags (`-abc` → a, b, c) and operands.
/// A lone `-` and everything after `--` are operands.
pub fn parse_flags(args: &[String]) -> (Vec<char>, Vec<String>) {
    let mut flags = Vec::new();
    let mut rest = Vec::new();
    let mut only_operands = false;
    for a in args.iter().skip(1) {
        if only_operands {
            rest.push(a.clone());
        } else if a == "--" {
            only_operands = true;
        } else if a.len() > 1
            && a.starts_with('-')
            && !a[1..].starts_with(|c: char| c.is_ascii_digit())
        {
            flags.extend(a[1..].chars());
        } else {
            rest.push(a.clone());
        }
    }
    (flags, rest)
}

/// Reads a file, or standard input for `-`.
pub fn read_input(path: &str) -> ulib::SysResult<Vec<u8>> {
    if path == "-" {
        ulib::io::read_to_end(ulib::io::STDIN)
    } else {
        ulib::fs::read(path)
    }
}

/// Looks up a user name in /etc/passwd.
pub fn user_name(uid: u32) -> Option<String> {
    let text = ulib::fs::read_to_string("/etc/passwd").ok()?;
    text.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() > 2 && f[2].parse() == Ok(uid)).then(|| String::from(f[0]))
    })
}

/// Looks up a group name in /etc/group.
pub fn group_name(gid: u32) -> Option<String> {
    let text = ulib::fs::read_to_string("/etc/group").ok()?;
    text.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() > 2 && f[2].parse() == Ok(gid)).then(|| String::from(f[0]))
    })
}

/// POSIX-style option parsing. `spec` lists option letters; a letter
/// followed by `:` takes a value (`-n5`, `-n 5`). Long options (`--x`)
/// are returned with the letter `-` and the name as value. Stops at `--`
/// or the first operand. Unknown options produce an error message.
#[allow(clippy::type_complexity)]
pub fn getopt(args: &[String], spec: &str) -> Result<(Vec<(char, String)>, Vec<String>), String> {
    let mut opts = Vec::new();
    let mut rest = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            rest.extend_from_slice(&args[i + 1..]);
            break;
        }
        if let Some(long) = a.strip_prefix("--") {
            opts.push(('-', String::from(long)));
            i += 1;
            continue;
        }
        if a.len() < 2 || !a.starts_with('-') {
            rest.extend_from_slice(&args[i..]);
            break;
        }
        let chars: Vec<char> = a[1..].chars().collect();
        let mut k = 0;
        while k < chars.len() {
            let c = chars[k];
            let Some(pos) = spec.find(c) else {
                return Err(alloc::format!("invalid option -- '{c}'"));
            };
            if spec[pos + c.len_utf8()..].starts_with(':') {
                let v: String = chars[k + 1..].iter().collect();
                if !v.is_empty() {
                    opts.push((c, v));
                } else {
                    i += 1;
                    let Some(v) = args.get(i) else {
                        return Err(alloc::format!("option requires an argument -- '{c}'"));
                    };
                    opts.push((c, v.clone()));
                }
                break;
            }
            opts.push((c, String::new()));
            k += 1;
        }
        i += 1;
    }
    Ok((opts, rest))
}

/// Buffered standard output (flushed when full and when dropped).
pub struct Out {
    buf: Vec<u8>,
    fd: i32,
    /// Keep everything in memory (see `capture`/`take`).
    memory: bool,
}

impl Default for Out {
    fn default() -> Self {
        Self::new()
    }
}

impl Out {
    pub fn new() -> Out {
        Out {
            buf: Vec::with_capacity(16 * 1024),
            fd: 1,
            memory: false,
        }
    }

    /// An `Out` that collects output in memory instead of writing it.
    pub fn capture() -> Out {
        Out {
            buf: Vec::new(),
            fd: -1,
            memory: true,
        }
    }

    /// Output to another descriptor (e.g. 2).
    pub fn to_fd(fd: i32) -> Out {
        let mut o = Out::new();
        o.fd = fd;
        o
    }

    /// The collected output of a capturing `Out`.
    pub fn take(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.buf)
    }

    pub fn write(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
        if !self.memory && self.buf.len() >= 16 * 1024 {
            self.flush();
        }
    }

    pub fn str(&mut self, s: &str) {
        self.write(s.as_bytes());
    }

    pub fn line(&mut self, s: &str) {
        self.write(s.as_bytes());
        self.write(b"\n");
    }

    pub fn flush(&mut self) {
        if !self.memory && !self.buf.is_empty() {
            let _ = ulib::io::write_all(self.fd, &self.buf);
            self.buf.clear();
        }
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        self.flush();
    }
}

impl core::fmt::Write for Out {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.str(s);
        Ok(())
    }
}

/// Splits data into lines (without the trailing newline of the last one).
pub fn lines(data: &[u8]) -> Vec<&[u8]> {
    let mut v: Vec<&[u8]> = data.split(|&b| b == b'\n').collect();
    if data.ends_with(b"\n") {
        v.pop();
    }
    v
}

/// Reports an error as `prog: msg` on standard error.
pub fn warn(msg: &str) {
    ulib::eprintln!("{}: {msg}", ulib::env::program_name());
}

/// Parses a size like `10`, `4k`, `2M`.
pub fn parse_size(s: &str) -> Option<u64> {
    let (num, mult) = match s.char_indices().last()? {
        (i, 'k') | (i, 'K') => (&s[..i], 1024),
        (i, 'm') | (i, 'M') => (&s[..i], 1024 * 1024),
        (i, 'g') | (i, 'G') => (&s[..i], 1024 * 1024 * 1024),
        (i, 'b') => (&s[..i], 512),
        _ => (s, 1),
    };
    num.parse::<u64>().ok().map(|n| n * mult)
}

/// Human-readable size (`1.5K`, `20M`).
pub fn human_size(n: u64) -> String {
    const U: [&str; 5] = ["", "K", "M", "G", "T"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < 4 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        alloc::format!("{n}")
    } else if v < 10.0 {
        alloc::format!("{:.1}{}", v, U[i])
    } else {
        alloc::format!("{:.0}{}", v, U[i])
    }
}

/// A process, as read from /proc.
#[derive(Clone, Debug, Default)]
pub struct ProcInfo {
    pub pid: u32,
    pub comm: String,
    pub state: char,
    pub ppid: u32,
    pub pgid: u32,
    pub sid: u32,
    pub utime: u32,
    pub stime: u32,
    pub nice: i32,
    pub start_tick: u32,
    pub rss_pages: u32,
    pub uid: u32,
    /// Number of threads.
    pub threads: u32,
    /// Thread id (the pid, except in per-thread listings).
    pub tid: u32,
    /// Command line (arguments joined by spaces), or `[comm]`.
    pub cmdline: String,
}

/// All processes (from /proc/PID/stat and cmdline).
pub fn processes() -> Vec<ProcInfo> {
    let mut v = Vec::new();
    let Ok(ents) = ulib::fs::read_dir("/proc") else {
        return v;
    };
    for e in ents {
        let Ok(pid) = e.name.parse::<u32>() else {
            continue;
        };
        let Ok(stat) = ulib::fs::read_to_string(&alloc::format!("/proc/{pid}/stat")) else {
            continue;
        };
        let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else {
            continue;
        };
        let comm = String::from(&stat[open + 1..close]);
        let f: Vec<&str> = stat[close + 1..].split_whitespace().collect();
        let n = |i: usize| f.get(i).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        let cmd = ulib::fs::read(&alloc::format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let cmdline = if cmd.is_empty() {
            alloc::format!("[{comm}]")
        } else {
            String::from_utf8_lossy(&cmd)
                .trim_end_matches('\0')
                .replace('\0', " ")
        };
        v.push(ProcInfo {
            pid,
            comm,
            state: f.first().and_then(|s| s.chars().next()).unwrap_or('?'),
            ppid: n(1) as u32,
            pgid: n(2) as u32,
            sid: n(3) as u32,
            utime: n(4) as u32,
            stime: n(5) as u32,
            nice: n(6) as i32,
            start_tick: n(7) as u32,
            rss_pages: n(8) as u32,
            uid: n(9) as u32,
            threads: (n(10) as u32).max(1),
            tid: pid,
            cmdline,
        });
    }
    v.sort_by_key(|p| p.pid);
    v
}

/// The thread ids of process `pid` (from /proc/PID/task).
pub fn thread_ids(pid: u32) -> Vec<u32> {
    let mut v: Vec<u32> = ulib::fs::read_dir(&alloc::format!("/proc/{pid}/task"))
        .map(|ents| ents.iter().filter_map(|e| e.name.parse().ok()).collect())
        .unwrap_or_default();
    v.sort_unstable();
    if v.is_empty() {
        v.push(pid);
    }
    v
}

/// Formats ticks (1/100 s) as `M:SS`.
pub fn fmt_cpu(ticks: u32) -> String {
    let s = ticks / 100;
    alloc::format!("{}:{:02}", s / 60, s % 60)
}
