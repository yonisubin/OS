//! The `at` job queue: one file per job in /var/spool/at named
//! `ID.TIME.USER`, holding the job's shell commands.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use ulib::fs;

pub const DIR: &str = "/var/spool/at";

#[derive(Clone, Debug)]
pub struct AtJob {
    pub id: u32,
    /// When to run (seconds since the epoch).
    pub time: i64,
    pub user: String,
    pub path: String,
}

pub fn jobs() -> Vec<AtJob> {
    let mut v: Vec<AtJob> = fs::read_dir(DIR)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|e| {
            let mut p = e.name.splitn(3, '.');
            Some(AtJob {
                id: p.next()?.parse().ok()?,
                time: p.next()?.parse().ok()?,
                user: String::from(p.next()?),
                path: format!("{DIR}/{}", e.name),
            })
        })
        .collect();
    v.sort_by_key(|j| (j.time, j.id));
    v
}

/// Formats a time as `YYYY-MM-DD HH:MM` (UTC).
pub fn fmt_time(t: i64) -> String {
    let (y, mo, d, h, mi, _, _) = ulib::time::civil(t);
    format!("{y}-{mo:02}-{d:02} {h:02}:{mi:02}")
}
