//! Task (process) control block.

use super::switch::Context;
use crate::mm::{frame, phys_to_virt, virt_to_phys, PAGE_SIZE};
use crate::sync::{SpinLock, WaitQueue};
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering};

pub type Pid = u32;

/// Kernel stack: 16 KiB.
pub const KSTACK_ORDER: usize = 2;
pub const KSTACK_SIZE: usize = PAGE_SIZE << KSTACK_ORDER;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// On a run queue or running.
    Runnable,
    /// Blocked on a wait queue.
    Sleeping,
    /// Stopped by a signal (job control).
    Stopped,
    /// Exited; waiting to be reaped by the parent.
    Zombie,
}

pub struct KernelStack {
    base: usize, // virtual
}

impl KernelStack {
    fn new() -> Option<Self> {
        let pa = frame::alloc(KSTACK_ORDER)?;
        Some(KernelStack {
            base: phys_to_virt(pa),
        })
    }
    pub fn top(&self) -> usize {
        self.base + KSTACK_SIZE
    }
    pub fn bottom(&self) -> usize {
        self.base
    }
}

impl Drop for KernelStack {
    fn drop(&mut self) {
        frame::free(virt_to_phys(self.base), KSTACK_ORDER);
    }
}

/// Mutable per-task state protected by the task's lock.
pub struct Inner {
    pub state: State,
    pub exit_code: i32,
    pub parent: Option<Weak<Task>>,
    pub children: Vec<Arc<Task>>,
}

pub struct Task {
    pub pid: Pid,
    pub name: SpinLock<String>,
    pub inner: SpinLock<Inner>,
    /// Woken when a child of this task changes state (exits, stops).
    pub child_wait: WaitQueue,
    pub(super) ctx: UnsafeCell<Context>,
    pub kstack: KernelStack,
}

// SAFETY: `ctx` is only touched by the scheduler on the hart that is
// switching to/from this task, with interrupts disabled.
unsafe impl Sync for Task {}
unsafe impl Send for Task {}

static NEXT_PID: AtomicU32 = AtomicU32::new(1);

impl Task {
    /// Creates a task that will start in `entry(arg)` on its own kernel stack.
    pub fn new(name: &str, entry: extern "C" fn(usize) -> !, arg: usize) -> Option<Arc<Task>> {
        let kstack = KernelStack::new()?;
        let mut ctx = Context {
            ra: super::switch::task_trampoline as *const () as usize,
            sp: kstack.top(),
            ..Default::default()
        };
        ctx.s[0] = entry as *const () as usize;
        ctx.s[1] = arg;
        Some(Arc::new(Task {
            pid: NEXT_PID.fetch_add(1, Ordering::Relaxed),
            name: SpinLock::new(String::from(name)),
            inner: SpinLock::new(Inner {
                state: State::Runnable,
                exit_code: 0,
                parent: None,
                children: Vec::new(),
            }),
            child_wait: WaitQueue::new(),
            ctx: UnsafeCell::new(ctx),
            kstack,
        }))
    }

    pub fn state(&self) -> State {
        self.inner.lock().state
    }

    pub fn name(&self) -> String {
        self.name.lock().clone()
    }
}
