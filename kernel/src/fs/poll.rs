//! `poll`/`select` support.
//!
//! Every pollable object reports its readiness through `Inode::poll`.
//! Objects whose state changes asynchronously (pipes, terminals, sockets)
//! call `notify` when it does; waiting pollers then re-scan their file
//! descriptors. Pollers with a timeout are also woken on every timer tick.

use crate::error::{Errno, KResult};
use crate::fs::File;
use crate::sync::WaitQueue;
use crate::timer;
use abi::poll::*;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU32, Ordering};

static POLLERS: WaitQueue = WaitQueue::new();
/// Number of pollers waiting with a deadline.
static TIMED: AtomicU32 = AtomicU32::new(0);

/// Wakes all pollers so they re-check readiness.
pub fn notify() {
    POLLERS.wake_all();
}

/// Called on every timer tick.
pub fn on_tick() {
    if TIMED.load(Ordering::Relaxed) > 0 {
        POLLERS.wake_all();
    }
}

/// One entry of a poll set.
pub struct Entry {
    pub file: Option<Arc<File>>,
    pub events: u16,
    pub revents: u16,
}

fn scan(set: &mut [Entry]) -> usize {
    let mut n = 0;
    for e in set.iter_mut() {
        e.revents = match &e.file {
            None => POLLNVAL,
            Some(f) => f.inode.poll() & (e.events | POLLERR | POLLHUP | POLLNVAL),
        };
        if e.revents != 0 {
            n += 1;
        }
    }
    n
}

/// Waits until at least one entry is ready, the timeout (in ticks, `None`
/// for infinite) passes, or a signal arrives. Returns the ready count.
pub fn wait(set: &mut [Entry], timeout_ticks: Option<u64>) -> KResult<usize> {
    let ready = scan(set);
    if ready > 0 || timeout_ticks == Some(0) {
        return Ok(ready);
    }
    let deadline = timeout_ticks.map(|t| timer::ticks() + t);
    if deadline.is_some() {
        TIMED.fetch_add(1, Ordering::Relaxed);
    }
    let mut count = 0;
    let ok = POLLERS.wait_until_or(
        || {
            count = scan(set);
            count > 0 || deadline.is_some_and(|d| timer::ticks() >= d)
        },
        crate::proc::signal::has_pending,
    );
    if deadline.is_some() {
        TIMED.fetch_sub(1, Ordering::Relaxed);
    }
    if !ok {
        return Err(Errno::EINTR);
    }
    Ok(count)
}
