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
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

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
    /// A thread that exited while other threads of its process run on.
    Dead,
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

/// The threads of one process. The leader's pid is the process id; the
/// leader's `Task` stays in the task table until the whole group is gone
/// and the parent has reaped it.
pub struct ThreadGroup {
    pub leader: SpinLock<Weak<Task>>,
    /// Threads that have not exited yet (the leader included while it runs).
    pub threads: SpinLock<Vec<Weak<Task>>>,
    /// Status set by `exit_group` or a fatal signal; it wins over the
    /// status of the last thread to exit.
    pub exit: SpinLock<Option<i32>>,
}

impl ThreadGroup {
    pub fn live(&self) -> Vec<Arc<Task>> {
        self.threads
            .lock()
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    }
}

pub type Shared<T> = Arc<SpinLock<T>>;

pub struct Task {
    /// Thread id (equal to the process id for the leader).
    pub pid: Pid,
    /// Process id: the thread group leader's pid.
    pub tgid: Pid,
    pub group: Arc<ThreadGroup>,
    /// `CLONE_CHILD_CLEARTID`/`set_tid_address`: zeroed and woken at exit.
    pub clear_child_tid: AtomicUsize,
    /// Set by `execve` in another thread: exit quietly at the next chance.
    pub thread_kill: AtomicBool,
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
    /// User address space (`None` for kernel threads). The address space,
    /// open files, file system context and signal actions are shared by
    /// the threads of a process.
    pub mm: Shared<Option<AddressSpace>>,
    pub files: Shared<FdTable>,
    pub fs: Shared<crate::fs::FsContext>,
    pub sigactions: Shared<super::signal::Actions>,
    /// Pending signals and mask of this thread.
    pub signals: SpinLock<super::signal::SignalState>,
}

/// What a new task shares with an existing one (`clone` of a thread).
pub struct ShareFrom<'a>(pub &'a Arc<Task>);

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
        Self::create(name, entry, arg, None)
    }

    /// Creates a task in the same thread group as `from.0`, sharing its
    /// address space, files, file system context and signal actions.
    pub fn new_thread(
        from: ShareFrom,
        entry: extern "C" fn(usize) -> !,
        arg: usize,
    ) -> Option<Arc<Task>> {
        Self::create(&from.0.name(), entry, arg, Some(from.0))
    }

    fn create(
        name: &str,
        entry: extern "C" fn(usize) -> !,
        arg: usize,
        share: Option<&Arc<Task>>,
    ) -> Option<Arc<Task>> {
        let kstack = KernelStack::new()?;
        let mut ctx = Context {
            ra: super::switch::task_trampoline as *const () as usize,
            sp: kstack.top() - TRAP_FRAME_SIZE,
            ..Default::default()
        };
        ctx.s[0] = entry as *const () as usize;
        ctx.s[1] = arg;
        let pid = NEXT_PID.fetch_add(1, Ordering::Relaxed);
        let (tgid, group, mm, files, fs, sigactions) = match share {
            Some(t) => (
                t.tgid,
                t.group.clone(),
                t.mm.clone(),
                t.files.clone(),
                t.fs.clone(),
                t.sigactions.clone(),
            ),
            None => (
                pid,
                Arc::new(ThreadGroup {
                    leader: SpinLock::new(Weak::new()),
                    threads: SpinLock::new(Vec::new()),
                    exit: SpinLock::new(None),
                }),
                Arc::new(SpinLock::new(None)),
                Arc::new(SpinLock::new(FdTable::new())),
                Arc::new(SpinLock::new(crate::fs::FsContext::default())),
                Arc::new(SpinLock::new(super::signal::default_actions())),
            ),
        };
        let task = Arc::new(Task {
            pid,
            tgid,
            group,
            clear_child_tid: AtomicUsize::new(0),
            thread_kill: AtomicBool::new(false),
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
            mm,
            files,
            fs,
            sigactions,
            signals: SpinLock::new(super::signal::SignalState::default()),
        });
        if share.is_none() {
            *task.group.leader.lock() = Arc::downgrade(&task);
        }
        task.group.threads.lock().push(Arc::downgrade(&task));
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

    /// The parent process (of the thread group leader).
    pub fn parent(&self) -> Option<Arc<Task>> {
        if self.pid != self.tgid {
            return self.leader().parent();
        }
        self.inner.lock().parent.as_ref().and_then(|p| p.upgrade())
    }

    /// The thread group leader (the task itself for a single-threaded
    /// process). The leader stays in the task table until it is reaped,
    /// so it outlives every other thread of the group.
    pub fn leader(&self) -> Arc<Task> {
        self.group
            .leader
            .lock()
            .upgrade()
            .or_else(|| find(self.tgid))
            .expect("thread group without a leader")
    }

    pub fn is_leader(&self) -> bool {
        self.pid == self.tgid
    }

    /// Number of threads still running in this task's process.
    pub fn nr_threads(&self) -> usize {
        self.group.threads.lock().len()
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

/// Snapshot of all tasks (every thread).
pub fn all() -> Vec<Arc<Task>> {
    TASKS.lock().values().cloned().collect()
}

/// Snapshot of all processes (thread group leaders).
pub fn processes() -> Vec<Arc<Task>> {
    TASKS
        .lock()
        .values()
        .filter(|t| t.is_leader())
        .cloned()
        .collect()
}

/// Prints every task with its state, user pc and the kernel return address
/// it is blocked at (resolve with addr2line on the kernel ELF).
pub fn dump() {
    println!("--- tasks: tid tgid state name user-pc kernel-ra");
    let all = match TASKS.try_lock() {
        Some(t) => t.values().cloned().collect::<Vec<_>>(),
        None => {
            println!("(task table locked)");
            return;
        }
    };
    for t in all {
        let state = t.inner.try_lock().map(|i| i.state);
        // SAFETY: read-only peeks for debugging; the values may be stale.
        let (pc, ra) = unsafe { ((*t.trap_frame()).sepc, (*t.ctx.get()).ra) };
        println!(
            "{:>4} {:>4} {:?} {} {:#010x} {:#010x} threads={}",
            t.pid,
            t.tgid,
            state,
            t.name.try_lock().map(|n| n.clone()).unwrap_or_default(),
            pc,
            ra,
            t.group.threads.try_lock().map_or(0, |v| v.len())
        );
    }
}
