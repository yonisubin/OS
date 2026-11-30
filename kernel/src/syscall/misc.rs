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
        procs: crate::proc::task::all().len() as u32,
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
