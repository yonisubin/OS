//! Time and sleeping.

use crate::sys;

pub fn sleep_ms(ms: u64) -> sys::SysResult<()> {
    let ts = abi::Timespec {
        sec: (ms / 1000) as i64,
        nsec: ((ms % 1000) * 1_000_000) as i64,
    };
    sys::nanosleep(&ts)
}

/// Milliseconds since boot.
pub fn uptime_ms() -> u64 {
    match sys::clock_gettime(abi::clock::MONOTONIC) {
        Ok(ts) => ts.sec as u64 * 1000 + ts.nsec as u64 / 1_000_000,
        Err(_) => 0,
    }
}

/// Microseconds since boot.
pub fn uptime_us() -> u64 {
    match sys::clock_gettime(abi::clock::MONOTONIC) {
        Ok(ts) => ts.sec as u64 * 1_000_000 + ts.nsec as u64 / 1000,
        Err(_) => 0,
    }
}

/// Seconds since the Unix epoch.
pub fn now() -> i64 {
    sys::clock_gettime(abi::clock::REALTIME)
        .map(|t| t.sec)
        .unwrap_or(0)
}

/// Broken-down UTC time: (year, month 1-12, day, hour, min, sec, weekday 0=Sun).
pub fn civil(t: i64) -> (i64, u32, u32, u32, u32, u32, u32) {
    let days = t.div_euclid(86400);
    let secs = t.rem_euclid(86400);
    let weekday = ((days + 4).rem_euclid(7)) as u32;
    // Howard Hinnant's days-to-civil algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (
        y,
        m,
        d,
        (secs / 3600) as u32,
        (secs % 3600 / 60) as u32,
        (secs % 60) as u32,
        weekday,
    )
}

/// Sets the wall clock (root only).
pub fn set_time(secs: i64) -> sys::SysResult<()> {
    let ts = abi::Timespec { sec: secs, nsec: 0 };
    sys::clock_settime(abi::clock::REALTIME, &ts)
}
