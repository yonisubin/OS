//! Periodic timer tick, driven through the SBI TIME extension.

use crate::arch::riscv32::csr;
use crate::sync::WaitQueue;
use core::sync::atomic::{AtomicU32, Ordering};

/// Scheduler tick frequency.
pub const HZ: u64 = 100;

// RV32 has no 64-bit atomics; 32-bit tick counts last 497 days at 100 Hz.
static TIMEBASE: AtomicU32 = AtomicU32::new(10_000_000);
static TICKS: AtomicU32 = AtomicU32::new(0);
static INTERVAL: AtomicU32 = AtomicU32::new(0);

/// Starts the periodic timer. `timebase` is the `time` CSR frequency in Hz.
pub fn init(timebase: u64) {
    TIMEBASE.store(timebase as u32, Ordering::Relaxed);
    INTERVAL.store((timebase / HZ) as u32, Ordering::Relaxed);
    program_next();
    csr::sie::set(csr::SIE_STIE);
}

fn program_next() {
    let next = csr::time() + INTERVAL.load(Ordering::Relaxed) as u64;
    crate::sbi::set_timer(next);
}

/// Called from the trap handler on a supervisor timer interrupt.
pub fn on_interrupt() {
    TICKS.fetch_add(1, Ordering::Relaxed);
    program_next();
    TICK_QUEUE.wake_all();
    crate::fs::poll::on_tick();
    crate::proc::futex::on_tick();
    crate::net::inet::on_tick();
    if TICKS.load(Ordering::Relaxed).is_multiple_of(5 * HZ as u32) {
        update_loadavg();
    }
}

// ---- CPU accounting and load average ----

pub const CPU_USER: usize = 0;
pub const CPU_SYS: usize = 1;
pub const CPU_IDLE: usize = 2;
static CPU_TIMES: [AtomicU32; 3] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

pub fn account(kind: usize) {
    CPU_TIMES[kind].fetch_add(1, Ordering::Relaxed);
}

/// Ticks spent in user mode, kernel mode and idle.
pub fn cpu_times() -> [u32; 3] {
    [0, 1, 2].map(|i| CPU_TIMES[i].load(Ordering::Relaxed))
}

/// Load averages over 1, 5 and 15 minutes, fixed point with 11 bits.
static LOADAVG: [AtomicU32; 3] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];
const FSHIFT: u32 = 11;
const FIXED_1: u32 = 1 << FSHIFT;
/// exp(-5s/1min), exp(-5s/5min), exp(-5s/15min) in fixed point.
const EXP: [u32; 3] = [1884, 2014, 2037];

fn update_loadavg() {
    let active = crate::proc::sched::nr_running() as u32 * FIXED_1;
    for (i, e) in EXP.iter().enumerate() {
        let old = LOADAVG[i].load(Ordering::Relaxed);
        let new = (old * e + active * (FIXED_1 - e)) >> FSHIFT;
        LOADAVG[i].store(new, Ordering::Relaxed);
    }
}

/// Load averages in hundredths.
pub fn loadavg() -> [u32; 3] {
    [0, 1, 2].map(|i| LOADAVG[i].load(Ordering::Relaxed) * 100 / FIXED_1)
}

/// Tasks sleeping on the tick (re-check their deadline on every tick).
static TICK_QUEUE: WaitQueue = WaitQueue::new();

/// Blocks the current task for at least `n` ticks.
pub fn sleep_ticks(n: u64) {
    let deadline = ticks() + n;
    TICK_QUEUE.wait_until(|| ticks() >= deadline);
}

/// Like `sleep_ticks`, but returns false early if `interrupted()` becomes
/// true (checked on every tick).
pub fn sleep_ticks_interruptible(n: u64, interrupted: impl FnMut() -> bool) -> bool {
    let deadline = ticks() + n;
    TICK_QUEUE.wait_until_or(|| ticks() >= deadline, interrupted)
}

/// Converts nanoseconds to ticks, rounding up and adding one tick so a
/// sleep lasts at least `ns` even when it starts mid-tick.
pub fn ns_to_ticks(ns: u64) -> u64 {
    let per_tick = 1_000_000_000 / HZ;
    if ns == 0 {
        0
    } else {
        ns.div_ceil(per_tick) + 1
    }
}

/// Ticks since the timer was started.
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed) as u64
}

/// Nanoseconds since boot, from the `time` CSR.
pub fn uptime_ns() -> u64 {
    let tb = TIMEBASE.load(Ordering::Relaxed) as u64;
    let t = csr::time();
    (t / tb) * 1_000_000_000 + (t % tb) * 1_000_000_000 / tb
}
