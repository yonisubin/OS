//! Periodic timer tick, driven through the SBI TIME extension.

use crate::arch::riscv32::csr;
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
