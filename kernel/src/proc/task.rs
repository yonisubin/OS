//! Task (process) control block.

use super::switch::Context;
use crate::arch::riscv32::trap::{TrapFrame, TRAP_FRAME_SIZE};
use crate::fs::FdTable;
use crate::mm::aspace::AddressSpace;
use crate::mm::{frame, phys_to_virt, virt_to_phys, PAGE_SIZE};
use crate::sync::{SpinLock, WaitQueue};
use alloc::collections::BTreeMap;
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
}

impl Drop for KernelStack {
    fn drop(&mut self) {
        frame::free(virt_to_phys(self.base), KSTACK_ORDER);
    }
}

/// Mutable per-task state protected by the task's lock.
pub struct Inner {
    pub state: State,
    /// Raw wait status reported to the parent (see `abi::wait`).
    pub exit_status: i32,
    pub exit_code: i32,
    pub parent: Option<Weak<Task>>,
    pub children: Vec<Arc<Task>>,
    pub pgid: Pid,
    pub sid: Pid,
    pub uid: u32,
    pub gid: u32,
    pub euid: u32,
    pub egid: u32,
    pub umask: u32,
    /// Supplementary group ids.
    pub groups: Vec<u32>,
    /// Scheduling niceness (-20..19).
    pub nice: i32,
    /// Ticks spent running in user / kernel mode.
    pub utime: u32,
    pub stime: u32,
    /// Accumulated times of reaped children.
    pub cutime: u32,
    pub cstime: u32,
    /// A stop/continue event not yet reported through `wait4`.
    pub report_stop: Option<u32>,
    pub report_continue: bool,
}

pub struct Task {
    pub pid: Pid,
    pub name: SpinLock<String>,
    /// Arguments of the running program, NUL-separated (/proc/PID/cmdline).
    pub cmdline: SpinLock<String>,
    /// Tick at which the task was created.
    pub start_tick: u32,
    pub inner: SpinLock<Inner>,
    /// Woken when a child of this task changes state (exits, stops).
    pub child_wait: WaitQueue,
    pub(super) ctx: UnsafeCell<Context>,
    pub kstack: KernelStack,
    /// User address space (`None` for kernel threads).
    pub mm: SpinLock<Option<AddressSpace>>,
    pub files: SpinLock<FdTable>,
    pub fs: SpinLock<crate::fs::FsContext>,
    pub signals: SpinLock<super::signal::SignalState>,
}

// SAFETY: `ctx` is only touched by the scheduler on the hart that is
// switching to/from this task, with interrupts disabled.
unsafe impl Sync for Task {}
unsafe impl Send for Task {}

static NEXT_PID: AtomicU32 = AtomicU32::new(1);

/// All tasks by pid. This table owns every task until it is reaped
/// (`wait4`), so a sleeping task never disappears even if nothing else
/// refers to it.
pub static TASKS: SpinLock<BTreeMap<Pid, Arc<Task>>> = SpinLock::new(BTreeMap::new());

impl Task {
    /// Creates a task that will start in `entry(arg)` on its own kernel stack.
    pub fn new(name: &str, entry: extern "C" fn(usize) -> !, arg: usize) -> Option<Arc<Task>> {
        let kstack = KernelStack::new()?;
        let mut ctx = Context {
            ra: super::switch::task_trampoline as *const () as usize,
            sp: kstack.top() - TRAP_FRAME_SIZE,
            ..Default::default()
        };
        ctx.s[0] = entry as *const () as usize;
        ctx.s[1] = arg;
        let pid = NEXT_PID.fetch_add(1, Ordering::Relaxed);
        let task = Arc::new(Task {
            pid,
            name: SpinLock::new(String::from(name)),
            cmdline: SpinLock::new(String::new()),
            start_tick: crate::timer::ticks() as u32,
            inner: SpinLock::new(Inner {
                state: State::Runnable,
                exit_status: 0,
                exit_code: 0,
                parent: None,
                children: Vec::new(),
                pgid: pid,
                sid: pid,
                uid: 0,
                gid: 0,
                euid: 0,
                egid: 0,
                umask: 0o022,
                groups: Vec::new(),
                nice: 0,
                utime: 0,
                stime: 0,
                cutime: 0,
                cstime: 0,
                report_stop: None,
                report_continue: false,
            }),
            child_wait: WaitQueue::new(),
            ctx: UnsafeCell::new(ctx),
            kstack,
            mm: SpinLock::new(None),
            files: SpinLock::new(FdTable::new()),
            fs: SpinLock::new(crate::fs::FsContext::default()),
            signals: SpinLock::new(super::signal::SignalState::default()),
        });
        TASKS.lock().insert(pid, task.clone());
        Some(task)
    }

    pub fn state(&self) -> State {
        self.inner.lock().state
    }

    pub fn name(&self) -> String {
        self.name.lock().clone()
    }

    /// The trap frame at the top of the kernel stack (user register state
    /// of a process).
    pub fn trap_frame(&self) -> *mut TrapFrame {
        (self.kstack.top() - TRAP_FRAME_SIZE) as *mut TrapFrame
    }

    pub fn is_user(&self) -> bool {
        self.mm.lock().is_some()
    }

    pub fn parent(&self) -> Option<Arc<Task>> {
        self.inner.lock().parent.as_ref().and_then(|p| p.upgrade())
    }

    pub fn ppid(&self) -> Pid {
        self.parent().map_or(0, |p| p.pid)
    }
}

/// Number of tasks created since boot.
pub fn created() -> u32 {
    NEXT_PID.load(Ordering::Relaxed) - 1
}

/// Looks up a live task.
pub fn find(pid: Pid) -> Option<Arc<Task>> {
    TASKS.lock().get(&pid).cloned()
}

/// Snapshot of all live tasks.
pub fn all() -> Vec<Arc<Task>> {
    TASKS.lock().values().cloned().collect()
}
