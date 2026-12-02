//! Cron schedules: the five time fields of a crontab line (minute, hour,
//! day of month, month, day of week) with `*`, lists, ranges, steps and
//! names, plus the `@hourly`-style shortcuts.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// A parsed schedule: one bit per allowed value of each field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    minute: u64,
    hour: u32,
    dom: u32,
    month: u16,
    dow: u8,
    dom_star: bool,
    dow_star: bool,
    /// `@reboot`: run once when cron starts.
    pub reboot: bool,
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

fn value(s: &str, names: &[&str], base: u32) -> Option<u32> {
    if let Ok(n) = s.parse() {
        return Some(n);
    }
    let l = s.to_ascii_lowercase();
    names.iter().position(|n| *n == l).map(|i| i as u32 + base)
}

/// Parses one field into a bit set over `lo..=hi`.
fn field(s: &str, lo: u32, hi: u32, names: &[&str], base: u32) -> Result<u64, String> {
    let mut bits = 0u64;
    for part in s.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, st)) => (
                r,
                st.parse::<u32>()
                    .ok()
                    .filter(|&x| x > 0)
                    .ok_or_else(|| format!("bad step in '{part}'"))?,
            ),
            None => (part, 1),
        };
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((x, y)) = range.split_once('-') {
            let a = value(x, names, base).ok_or_else(|| format!("bad value '{x}'"))?;
            let b = value(y, names, base).ok_or_else(|| format!("bad value '{y}'"))?;
            (a, b)
        } else {
            let a = value(range, names, base).ok_or_else(|| format!("bad value '{range}'"))?;
            (a, if part.contains('/') { hi } else { a })
        };
        if a < lo || b > hi || a > b {
            return Err(format!("'{part}' is out of range {lo}-{hi}"));
        }
        let mut v = a;
        while v <= b {
            bits |= 1 << v;
            v += step;
        }
    }
    Ok(bits)
}

impl Spec {
    /// Parses the schedule at the start of `line`; returns it and the rest
    /// of the line (the command, or user and command for /etc/crontab).
    pub fn parse(line: &str) -> Result<(Spec, &str), String> {
        let line = line.trim_start();
        if let Some(rest) = line.strip_prefix('@') {
            let (word, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let five = match word {
                "reboot" => {
                    let mut s = Spec::parse_fields(["0", "0", "1", "1", "0"])?;
                    s.reboot = true;
                    return Ok((s, tail.trim_start()));
                }
                "yearly" | "annually" => ["0", "0", "1", "1", "*"],
                "monthly" => ["0", "0", "1", "*", "*"],
                "weekly" => ["0", "0", "*", "*", "0"],
                "daily" | "midnight" => ["0", "0", "*", "*", "*"],
                "hourly" => ["0", "*", "*", "*", "*"],
                _ => return Err(format!("unknown shortcut '@{word}'")),
            };
            return Ok((Spec::parse_fields(five)?, tail.trim_start()));
        }
        let mut rest = line;
        let mut f = [""; 5];
        for slot in &mut f {
            rest = rest.trim_start();
            let end = rest.find(char::is_whitespace).ok_or("too few fields")?;
            *slot = &rest[..end];
            rest = &rest[end..];
        }
        Ok((Spec::parse_fields(f)?, rest.trim_start()))
    }

    fn parse_fields(f: [&str; 5]) -> Result<Spec, String> {
        let dow = field(f[4], 0, 7, &DAYS, 0)?;
        Ok(Spec {
            minute: field(f[0], 0, 59, &[], 0)?,
            hour: field(f[1], 0, 23, &[], 0)? as u32,
            dom: field(f[2], 1, 31, &[], 0)? as u32,
            month: field(f[3], 1, 12, &MONTHS, 1)? as u16,
            // 7 is Sunday too.
            dow: ((dow | (dow >> 7)) & 0x7f) as u8,
            dom_star: f[2] == "*",
            dow_star: f[4] == "*",
            reboot: false,
        })
    }

    /// Whether the schedule includes the minute starting at `t` (seconds
    /// since the epoch, UTC).
    pub fn matches(&self, t: i64) -> bool {
        if self.reboot {
            return false;
        }
        let (_, mon, day, hour, min, _, wd) = ulib::time::civil(t);
        let dom_ok = self.dom & (1 << day) != 0;
        let dow_ok = self.dow & (1 << wd) != 0;
        // As in classic cron: when both day fields are restricted, either
        // may match.
        let day_ok = match (self.dom_star, self.dow_star) {
            (false, false) => dom_ok || dow_ok,
            _ => dom_ok && dow_ok,
        };
        self.minute & (1 << min) != 0
            && self.hour & (1 << hour) != 0
            && self.month & (1 << mon) != 0
            && day_ok
    }
}

/// One job from a crontab.
#[derive(Clone, Debug)]
pub struct Job {
    pub spec: Spec,
    pub user: String,
    pub command: String,
}

/// Parses a crontab. `user` is None for /etc/crontab (which names the
/// user on each line). Returns the jobs, variable assignments and errors
/// (line number, message).
#[allow(clippy::type_complexity)]
pub fn parse_crontab(
    text: &str,
    user: Option<&str>,
) -> (Vec<Job>, Vec<(String, String)>, Vec<(usize, String)>) {
    let (mut jobs, mut vars, mut errs) = (Vec::new(), Vec::new(), Vec::new());
    for (n, line) in text.lines().enumerate() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let first = l.split_whitespace().next().unwrap_or("");
        if let Some((k, v)) = l.split_once('=') {
            if !first.starts_with('@')
                && k.trim()
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                vars.push((
                    String::from(k.trim()),
                    String::from(v.trim().trim_matches('"')),
                ));
                continue;
            }
        }
        match Spec::parse(l) {
            Ok((spec, rest)) => {
                let (who, cmd) = match user {
                    Some(u) => (String::from(u), rest),
                    None => match rest.split_once(char::is_whitespace) {
                        Some((u, c)) => (String::from(u), c.trim_start()),
                        None => {
                            errs.push((n + 1, String::from("missing user or command")));
                            continue;
                        }
                    },
                };
                if cmd.is_empty() {
                    errs.push((n + 1, String::from("missing command")));
                    continue;
                }
                jobs.push(Job {
                    spec,
                    user: who,
                    command: String::from(cmd),
                });
            }
            Err(e) => errs.push((n + 1, e)),
        }
    }
    (jobs, vars, errs)
}
