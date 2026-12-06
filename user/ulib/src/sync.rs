//! Locks and other thread synchronization, built on futexes.
//!
//! `Mutex` is the classic three-state futex mutex (unlocked, locked,
//! locked with waiters); `Condvar` waits on a sequence counter.

use crate::sys;
use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// A lock that spins and yields: for very short critical sections (the
/// allocator) where a futex system call would cost more.
pub struct SpinLock(AtomicBool);

pub struct SpinGuard<'a>(&'a SpinLock);

impl SpinLock {
    pub const fn new() -> Self {
        SpinLock(AtomicBool::new(false))
    }

    pub fn lock(&self) -> SpinGuard<'_> {
        while self
            .0
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            sys::sched_yield();
        }
        SpinGuard(self)
    }
}

impl Default for SpinLock {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for SpinGuard<'_> {
    fn drop(&mut self) {
        self.0 .0.store(false, Ordering::Release);
    }
}

const UNLOCKED: u32 = 0;
const LOCKED: u32 = 1;
const CONTENDED: u32 = 2;

/// A mutual-exclusion lock protecting a `T`.
pub struct Mutex<T: ?Sized> {
    state: AtomicU32,
    value: UnsafeCell<T>,
}

// SAFETY: the lock gives exclusive access to the value.
unsafe impl<T: ?Sized + Send> Send for Mutex<T> {}
unsafe impl<T: ?Sized + Send> Sync for Mutex<T> {}

pub struct MutexGuard<'a, T: ?Sized> {
    lock: &'a Mutex<T>,
}

impl<T> Mutex<T> {
    pub const fn new(value: T) -> Self {
        Mutex {
            state: AtomicU32::new(UNLOCKED),
            value: UnsafeCell::new(value),
        }
    }

    pub fn into_inner(self) -> T {
        self.value.into_inner()
    }
}

impl<T: ?Sized> Mutex<T> {
    pub fn lock(&self) -> MutexGuard<'_, T> {
        if self
            .state
            .compare_exchange(UNLOCKED, LOCKED, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            self.lock_slow();
        }
        MutexGuard { lock: self }
    }

    pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        self.state
            .compare_exchange(UNLOCKED, LOCKED, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| MutexGuard { lock: self })
    }

    fn lock_slow(&self) {
        // Mark the lock contended, then sleep until we take it.
        while self.state.swap(CONTENDED, Ordering::Acquire) != UNLOCKED {
            let _ = sys::futex_wait(&self.state, CONTENDED, None);
        }
    }

    fn unlock(&self) {
        if self.state.swap(UNLOCKED, Ordering::Release) == CONTENDED {
            sys::futex_wake(&self.state, 1);
        }
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.value.get_mut()
    }
}

impl<T: Default> Default for Mutex<T> {
    fn default() -> Self {
        Mutex::new(T::default())
    }
}

impl<T: ?Sized> Deref for MutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: the guard holds the lock.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T: ?Sized> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: the guard holds the lock.
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T: ?Sized> Drop for MutexGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.unlock();
    }
}

/// A condition variable for use with `Mutex`.
#[derive(Default)]
pub struct Condvar {
    seq: AtomicU32,
}

impl Condvar {
    pub const fn new() -> Self {
        Condvar {
            seq: AtomicU32::new(0),
        }
    }

    /// Releases the lock, sleeps until notified (or spuriously), and
    /// takes the lock again.
    pub fn wait<'a, T: ?Sized>(&self, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
        self.wait_inner(guard, None).0
    }

    /// Like `wait`, but gives up after `ms` milliseconds. The flag is true
    /// when the wait timed out.
    pub fn wait_timeout_ms<'a, T: ?Sized>(
        &self,
        guard: MutexGuard<'a, T>,
        ms: u64,
    ) -> (MutexGuard<'a, T>, bool) {
        let ts = abi::Timespec {
            sec: (ms / 1000) as i64,
            nsec: ((ms % 1000) * 1_000_000) as i64,
        };
        self.wait_inner(guard, Some(&ts))
    }

    fn wait_inner<'a, T: ?Sized>(
        &self,
        guard: MutexGuard<'a, T>,
        ts: Option<&abi::Timespec>,
    ) -> (MutexGuard<'a, T>, bool) {
        let seq = self.seq.load(Ordering::Relaxed);
        let lock = guard.lock;
        drop(guard);
        let r = sys::futex_wait(&self.seq, seq, ts);
        (lock.lock(), r == Err(sys::Errno(abi::errno::ETIMEDOUT)))
    }

    /// Sleeps until `cond` is false.
    pub fn wait_while<'a, T: ?Sized>(
        &self,
        mut guard: MutexGuard<'a, T>,
        mut cond: impl FnMut(&mut T) -> bool,
    ) -> MutexGuard<'a, T> {
        while cond(&mut guard) {
            guard = self.wait(guard);
        }
        guard
    }

    pub fn notify_one(&self) {
        self.seq.fetch_add(1, Ordering::Release);
        sys::futex_wake(&self.seq, 1);
    }

    pub fn notify_all(&self) {
        self.seq.fetch_add(1, Ordering::Release);
        sys::futex_wake(&self.seq, u32::MAX);
    }
}

/// Runs an initializer exactly once.
pub struct Once {
    state: Mutex<bool>,
}

impl Once {
    pub const fn new() -> Self {
        Once {
            state: Mutex::new(false),
        }
    }

    pub fn call_once(&self, f: impl FnOnce()) {
        let mut done = self.state.lock();
        if !*done {
            f();
            *done = true;
        }
    }
}

impl Default for Once {
    fn default() -> Self {
        Self::new()
    }
}

struct Chan<T> {
    queue: Mutex<ChanState<T>>,
    ready: Condvar,
}

struct ChanState<T> {
    items: VecDeque<T>,
    senders: usize,
    receiver: bool,
}

/// The sending half of a channel (cloneable).
pub struct Sender<T> {
    chan: Arc<Chan<T>>,
}

/// The receiving half of a channel.
pub struct Receiver<T> {
    chan: Arc<Chan<T>>,
}

/// An unbounded multi-producer, single-consumer channel.
pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let chan = Arc::new(Chan {
        queue: Mutex::new(ChanState {
            items: VecDeque::new(),
            senders: 1,
            receiver: true,
        }),
        ready: Condvar::new(),
    });
    (Sender { chan: chan.clone() }, Receiver { chan })
}

impl<T> Sender<T> {
    /// Queues a value. Fails (giving it back) when the receiver is gone.
    pub fn send(&self, v: T) -> Result<(), T> {
        let mut q = self.chan.queue.lock();
        if !q.receiver {
            return Err(v);
        }
        q.items.push_back(v);
        drop(q);
        self.chan.ready.notify_one();
        Ok(())
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        self.chan.queue.lock().senders += 1;
        Sender {
            chan: self.chan.clone(),
        }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let mut q = self.chan.queue.lock();
        q.senders -= 1;
        let last = q.senders == 0;
        drop(q);
        if last {
            self.chan.ready.notify_all();
        }
    }
}

impl<T> Receiver<T> {
    /// Waits for a value; `None` once every sender is gone and the queue
    /// is empty.
    pub fn recv(&self) -> Option<T> {
        let mut q = self.chan.queue.lock();
        loop {
            if let Some(v) = q.items.pop_front() {
                return Some(v);
            }
            if q.senders == 0 {
                return None;
            }
            q = self.chan.ready.wait(q);
        }
    }

    /// A value if one is queued.
    pub fn try_recv(&self) -> Option<T> {
        self.chan.queue.lock().items.pop_front()
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.chan.queue.lock().receiver = false;
    }
}

impl<T> Iterator for Receiver<T> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        self.recv()
    }
}
