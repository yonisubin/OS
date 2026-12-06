//! Futexes: user-space words that threads wait on and wake.
//!
//! A futex is named by (address space, user address). Waiters sleep on one
//! global queue and re-check their futex's wake counter, so a wake-up can
//! be spurious (callers re-check their word, as with any futex).

use super::task::Shared;
use crate::error::{Errno, KResult};
use crate::mm::aspace::AddressSpace;
use crate::sync::{SpinLock, WaitQueue};
use crate::timer;
use alloc::collections::BTreeMap;
use core::sync::atomic::{AtomicU32, Ordering};

/// (address space, address) -> (wake counter, waiters).
static FUTEXES: SpinLock<BTreeMap<(usize, usize), (u32, u32)>> = SpinLock::new(BTreeMap::new());
static WAITERS: WaitQueue = WaitQueue::new();
/// Waiters with a timeout (the tick re-checks them).
static TIMED: AtomicU32 = AtomicU32::new(0);

fn key(mm: &Shared<Option<AddressSpace>>, addr: usize) -> (usize, usize) {
    (alloc::sync::Arc::as_ptr(mm) as usize, addr)
}

/// Timer hook: lets timed waiters notice their deadline.
pub fn on_tick() {
    if TIMED.load(Ordering::Relaxed) > 0 {
        WAITERS.wake_all();
    }
}

/// `FUTEX_WAIT`: sleeps while the word at `addr` equals `val`, until woken,
/// a signal arrives (`EINTR`) or `timeout_ns` passes (`ETIMEDOUT`).
pub fn wait(
    mm: &Shared<Option<AddressSpace>>,
    addr: usize,
    val: u32,
    timeout_ns: Option<u64>,
) -> KResult<usize> {
    if !addr.is_multiple_of(4) {
        return Err(Errno::EINVAL);
    }
    let k = key(mm, addr);
    let was = crate::arch::riscv32::disable_interrupts();
    let mut word = [0u8; 4];
    let read = mm
        .lock()
        .as_mut()
        .ok_or(Errno::EFAULT)
        .and_then(|m| m.copy_in(addr, &mut word));
    if let Err(e) = read {
        crate::arch::riscv32::restore_interrupts(was);
        return Err(e);
    }
    if u32::from_le_bytes(word) != val {
        crate::arch::riscv32::restore_interrupts(was);
        return Err(Errno::EAGAIN);
    }
    let seq = {
        let mut f = FUTEXES.lock();
        let e = f.entry(k).or_insert((0, 0));
        e.1 += 1;
        e.0
    };
    crate::arch::riscv32::restore_interrupts(was);
    let deadline = timeout_ns.map(|ns| timer::ticks() + timer::ns_to_ticks(ns).max(1));
    if deadline.is_some() {
        TIMED.fetch_add(1, Ordering::Relaxed);
    }
    let mut timed_out = false;
    let ok = WAITERS.wait_until_or(
        || {
            if FUTEXES.lock().get(&k).is_some_and(|e| e.0 != seq) {
                return true;
            }
            if deadline.is_some_and(|d| timer::ticks() >= d) {
                timed_out = true;
                return true;
            }
            false
        },
        super::signal::has_pending,
    );
    if deadline.is_some() {
        TIMED.fetch_sub(1, Ordering::Relaxed);
    }
    {
        let mut f = FUTEXES.lock();
        if let Some(e) = f.get_mut(&k) {
            e.1 -= 1;
            if e.1 == 0 {
                f.remove(&k);
            }
        }
    }
    if !ok {
        Err(Errno::EINTR)
    } else if timed_out {
        Err(Errno::ETIMEDOUT)
    } else {
        Ok(0)
    }
}

/// `FUTEX_WAKE`: wakes up to `n` waiters on `addr`. Returns how many
/// waiters there were (at most `n`).
pub fn wake(mm: &Shared<Option<AddressSpace>>, addr: usize, n: u32) -> usize {
    let k = key(mm, addr);
    let woken = {
        let mut f = FUTEXES.lock();
        match f.get_mut(&k) {
            Some(e) if e.1 > 0 => {
                e.0 = e.0.wrapping_add(1);
                e.1.min(n)
            }
            _ => 0,
        }
    };
    if woken > 0 {
        WAITERS.wake_all();
    }
    woken as usize
}

#[cfg(feature = "ktest")]
pub mod tests {
    use super::*;

    pub fn keys_are_per_address_space() {
        let a: Shared<Option<AddressSpace>> = alloc::sync::Arc::new(SpinLock::new(None));
        let b: Shared<Option<AddressSpace>> = alloc::sync::Arc::new(SpinLock::new(None));
        assert_ne!(key(&a, 0x1000), key(&b, 0x1000));
        assert_eq!(key(&a, 0x1000), key(&a.clone(), 0x1000));
        // Nobody waits: wake reports 0 and leaves no entry behind.
        assert_eq!(wake(&a, 0x1000, 1), 0);
        assert!(FUTEXES.lock().is_empty());
    }
}
