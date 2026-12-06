//! Time, system information and power.

use super::*;
use crate::timer;

pub fn nanosleep(req: usize, _rem: usize) -> KResult<usize> {
    let ts: abi::Timespec = read_user(req)?;
    if ts.sec < 0 || !(0..1_000_000_000).contains(&ts.nsec) {
        return Err(Errno::EINVAL);
    }
    let ns = ts.sec as u64 * 1_000_000_000 + ts.nsec as u64;
    let ticks = timer::ns_to_ticks(ns);
    if timer::sleep_ticks_interruptible(ticks, crate::proc::signal::has_pending) {
        Ok(0)
    } else {
        Err(Errno::EINTR)
    }
}

pub fn clock_gettime(clock: u32, tp: usize) -> KResult<usize> {
    let ns = match clock {
        abi::clock::REALTIME => crate::time::realtime_ns(),
        _ => timer::uptime_ns(),
    };
    let ts = abi::Timespec {
        sec: (ns / 1_000_000_000) as i64,
        nsec: (ns % 1_000_000_000) as i64,
    };
    write_user(tp, &ts)?;
    Ok(0)
}

pub fn clock_settime(clock: u32, tp: usize) -> KResult<usize> {
    if clock != abi::clock::REALTIME {
        return Err(Errno::EINVAL);
    }
    super::proc::root_required()?;
    let ts: abi::Timespec = read_user(tp)?;
    if ts.sec < 0 || !(0..1_000_000_000).contains(&ts.nsec) {
        return Err(Errno::EINVAL);
    }
    crate::time::set_realtime_ns(ts.sec as u64 * 1_000_000_000 + ts.nsec as u64);
    Ok(0)
}

pub fn gettimeofday(tv: usize) -> KResult<usize> {
    if tv != 0 {
        let ns = crate::time::realtime_ns();
        let t = abi::Timeval {
            sec: (ns / 1_000_000_000) as i64,
            usec: (ns % 1_000_000_000 / 1000) as i64,
        };
        write_user(tv, &t)?;
    }
    Ok(0)
}

pub fn times(buf: usize) -> KResult<usize> {
    let t = sched::current();
    let i = t.inner.lock();
    let tms = abi::Tms {
        utime: i.utime,
        stime: i.stime,
        cutime: i.cutime,
        cstime: i.cstime,
    };
    drop(i);
    if buf != 0 {
        write_user(buf, &tms)?;
    }
    Ok(timer::ticks() as usize)
}

fn field(s: &str) -> [u8; 65] {
    let mut f = [0u8; 65];
    let n = s.len().min(64);
    f[..n].copy_from_slice(&s.as_bytes()[..n]);
    f
}

pub fn uname(buf: usize) -> KResult<usize> {
    let u = abi::UtsName {
        sysname: field("Rux32"),
        nodename: field(&crate::hostname()),
        release: field(env!("CARGO_PKG_VERSION")),
        version: field("#1 SMP-less RISC-V"),
        machine: field("riscv32"),
        domainname: field("(none)"),
    };
    write_user(buf, &u)?;
    Ok(0)
}

pub fn sysinfo(buf: usize) -> KResult<usize> {
    let info = abi::SysInfo {
        uptime: (timer::uptime_ns() / 1_000_000_000) as u32,
        totalram: (crate::mm::frame::total_frames() * crate::mm::PAGE_SIZE) as u32,
        freeram: (crate::mm::frame::free_frames() * crate::mm::PAGE_SIZE) as u32,
        procs: crate::proc::task::processes().len() as u32,
        mem_unit: 1,
    };
    write_user(buf, &info)?;
    Ok(0)
}

pub fn reboot(m1: u32, m2: u32, cmd: u32) -> KResult<usize> {
    use abi::reboot::*;
    if m1 != MAGIC1 || m2 != MAGIC2 {
        return Err(Errno::EINVAL);
    }
    super::proc::root_required()?;
    crate::fs::sync_all();
    match cmd {
        CMD_POWER_OFF | CMD_HALT => {
            println!("rux32: power off");
            crate::sbi::shutdown(false)
        }
        CMD_RESTART => {
            println!("rux32: restarting");
            crate::sbi::reboot()
        }
        _ => Err(Errno::EINVAL),
    }
}

pub fn getrandom(buf: usize, len: usize, _flags: u32) -> KResult<usize> {
    let len = len.min(64 * 1024);
    let mut data = crate::error::try_zeroed(len)?;
    crate::fs::dev::fill_random(&mut data);
    copy_out(buf, &data)?;
    Ok(len)
}

pub fn sethostname(name: usize, len: usize) -> KResult<usize> {
    super::proc::root_required()?;
    if len > 64 {
        return Err(Errno::EINVAL);
    }
    let b = copy_in(name, len)?;
    let s = core::str::from_utf8(&b).map_err(|_| Errno::EINVAL)?;
    crate::set_hostname(s);
    Ok(0)
}

fn ticks_to_timeval(t: u32) -> abi::Timeval {
    let us = t as i64 * (1_000_000 / timer::HZ as i64);
    abi::Timeval {
        sec: us / 1_000_000,
        usec: us % 1_000_000,
    }
}

pub fn getrusage(who: i32, buf: usize) -> KResult<usize> {
    let t = sched::current();
    let (ut, st) = {
        let i = t.inner.lock();
        match who {
            abi::rusage::SELF => (i.utime, i.stime),
            abi::rusage::CHILDREN => (i.cutime, i.cstime),
            _ => return Err(Errno::EINVAL),
        }
    };
    let rss = if who == abi::rusage::SELF {
        t.mm.lock().as_mut().map_or(0, |m| m.resident_pages() * 4) as i32
    } else {
        0
    };
    let r = abi::Rusage {
        utime: ticks_to_timeval(ut),
        stime: ticks_to_timeval(st),
        maxrss: rss,
        ..Default::default()
    };
    write_user(buf, &r)?;
    Ok(0)
}

/// Resource limits are reported but not enforced (except the fixed
/// descriptor table size).
pub fn prlimit64(pid: u32, res: u32, new: usize, old: usize) -> KResult<usize> {
    use abi::rlimit::*;
    if pid != 0 && crate::proc::task::find(pid).is_none() {
        return Err(Errno::ESRCH);
    }
    if res >= NLIMITS {
        return Err(Errno::EINVAL);
    }
    let lim = match res {
        NOFILE => Rlimit64 {
            cur: crate::fs::file::MAX_FDS as u64,
            max: crate::fs::file::MAX_FDS as u64,
        },
        STACK => Rlimit64 {
            cur: 8 << 20,
            max: INFINITY,
        },
        CORE => Rlimit64 { cur: 0, max: 0 },
        _ => Rlimit64 {
            cur: INFINITY,
            max: INFINITY,
        },
    };
    if old != 0 {
        write_user(old, &lim)?;
    }
    if new != 0 {
        let n: Rlimit64 = read_user(new)?;
        if n.cur > n.max {
            return Err(Errno::EINVAL);
        }
        if n.max > lim.max {
            super::proc::root_required()?;
        }
    }
    Ok(0)
}

pub fn getgroups(size: usize, list: usize) -> KResult<usize> {
    let g = sched::current().inner.lock().groups.clone();
    if size == 0 {
        return Ok(g.len());
    }
    if size < g.len() {
        return Err(Errno::EINVAL);
    }
    for (i, x) in g.iter().enumerate() {
        write_user(list + i * 4, x)?;
    }
    Ok(g.len())
}

pub fn setgroups(size: usize, list: usize) -> KResult<usize> {
    super::proc::root_required()?;
    if size > 32 {
        return Err(Errno::EINVAL);
    }
    let g: Vec<u32> = (0..size)
        .map(|i| read_user::<u32>(list + i * 4))
        .collect::<KResult<_>>()?;
    sched::current().inner.lock().groups = g;
    Ok(0)
}

fn prio_targets(which: u32, who: u32) -> KResult<Vec<alloc::sync::Arc<crate::proc::task::Task>>> {
    use abi::prio::*;
    let me = sched::current();
    let all = crate::proc::task::all();
    let v: Vec<_> = match which {
        PROCESS if who == 0 => alloc::vec![me],
        PROCESS => all.into_iter().filter(|t| t.pid == who).collect(),
        PGRP => {
            let pg = if who == 0 { me.inner.lock().pgid } else { who };
            all.into_iter()
                .filter(|t| t.inner.lock().pgid == pg)
                .collect()
        }
        USER => {
            let u = if who == 0 { me.inner.lock().uid } else { who };
            all.into_iter()
                .filter(|t| t.inner.lock().uid == u)
                .collect()
        }
        _ => return Err(Errno::EINVAL),
    };
    if v.is_empty() {
        return Err(Errno::ESRCH);
    }
    Ok(v)
}

/// Returns `20 - nice` like the raw Linux system call (never negative).
pub fn getpriority(which: u32, who: u32) -> KResult<usize> {
    let best = prio_targets(which, who)?
        .iter()
        .map(|t| t.inner.lock().nice)
        .min()
        .unwrap_or(0);
    Ok((20 - best) as usize)
}

pub fn setpriority(which: u32, who: u32, nice: i32) -> KResult<usize> {
    let nice = nice.clamp(-20, 19);
    let me = sched::current();
    let (euid, root) = {
        let i = me.inner.lock();
        (i.euid, i.euid == 0)
    };
    for t in prio_targets(which, who)? {
        let mut i = t.inner.lock();
        if !root && i.uid != euid {
            return Err(Errno::EPERM);
        }
        if !root && nice < i.nice {
            return Err(Errno::EACCES);
        }
        i.nice = nice;
    }
    Ok(0)
}

pub fn syslog(kind: u32, buf: usize, len: usize) -> KResult<usize> {
    use abi::syslog::*;
    match kind {
        READ_ALL | READ_CLEAR => {
            let log = crate::console::log_contents();
            let skip = log.len().saturating_sub(len);
            copy_out(buf, &log[skip..])?;
            if kind == READ_CLEAR {
                super::proc::root_required()?;
                crate::console::log_clear();
            }
            Ok(log.len() - skip)
        }
        CLEAR => {
            super::proc::root_required()?;
            crate::console::log_clear();
            Ok(0)
        }
        SIZE_UNREAD => Ok(crate::console::log_contents().len()),
        SIZE_BUFFER => Ok(16 * 1024),
        _ => Err(Errno::EINVAL),
    }
}
