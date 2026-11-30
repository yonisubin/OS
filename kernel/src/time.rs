//! Wall-clock time from the Goldfish RTC.

use crate::sync::SpinLock;

/// Real time (ns since the epoch) at uptime zero.
static BOOT_REALTIME: SpinLock<u64> = SpinLock::new(0);

/// Reads the RTC at `base` (mapped) to set the wall clock.
///
/// # Safety
/// `base` must be the mapped address of a Goldfish RTC.
pub unsafe fn init_goldfish(base: usize) {
    // SAFETY: reading TIME_LOW latches TIME_HIGH (device contract).
    let ns = unsafe {
        let lo = core::ptr::read_volatile(base as *const u32) as u64;
        let hi = core::ptr::read_volatile((base + 4) as *const u32) as u64;
        (hi << 32) | lo
    };
    *BOOT_REALTIME.lock() = ns.saturating_sub(crate::timer::uptime_ns());
}

pub fn realtime_ns() -> u64 {
    *BOOT_REALTIME.lock() + crate::timer::uptime_ns()
}

/// Sets the wall clock (`clock_settime(CLOCK_REALTIME)`).
pub fn set_realtime_ns(ns: u64) {
    *BOOT_REALTIME.lock() = ns.saturating_sub(crate::timer::uptime_ns());
}
