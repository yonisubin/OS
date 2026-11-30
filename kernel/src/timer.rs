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
