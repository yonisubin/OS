//! Wait queues.

use super::SpinLock;
use crate::arch::riscv32 as arch;
use crate::proc::{sched, task::Task};
use alloc::collections::VecDeque;
use alloc::sync::Arc;

pub struct WaitQueue {
    waiters: SpinLock<VecDeque<Arc<Task>>>,
}

impl Default for WaitQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl WaitQueue {
    pub const fn new() -> Self {
        WaitQueue {
            waiters: SpinLock::new(VecDeque::new()),
        }
    }

    /// Sleeps until `cond()` returns true. `cond` is evaluated with
    /// interrupts disabled, so a wake-up between the check and going to
    /// sleep cannot be lost (single hart).
    pub fn wait_until(&self, mut cond: impl FnMut() -> bool) {
        loop {
            let was = arch::disable_interrupts();
            if cond() {
                arch::restore_interrupts(was);
                return;
            }
            self.waiters.lock().push_back(sched::current());
            sched::block_current();
            arch::restore_interrupts(was);
        }
    }

    /// Like `wait_until`, but gives up early when `interrupted()` becomes
    /// true (used for signal delivery). Returns false if interrupted.
    pub fn wait_until_or(
        &self,
        mut cond: impl FnMut() -> bool,
        mut interrupted: impl FnMut() -> bool,
    ) -> bool {
        let mut ok = true;
        self.wait_until(|| {
            if cond() {
                return true;
            }
            if interrupted() {
                ok = false;
                return true;
            }
            false
        });
        ok
    }

    pub fn wake_all(&self) {
        let woken: VecDeque<_> = core::mem::take(&mut *self.waiters.lock());
        for t in woken {
            sched::wake(&t);
        }
    }

    pub fn wake_one(&self) {
        let t = self.waiters.lock().pop_front();
        if let Some(t) = t {
            sched::wake(&t);
        }
    }
}
