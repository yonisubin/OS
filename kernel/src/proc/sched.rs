//! Round-robin preemptive scheduler.
//!
//! Each hart has a scheduler context (running on the boot stack for hart 0).
//! Tasks give up the CPU by switching to it; it picks the next runnable task.

use super::switch::{context_switch, Context};
use super::task::{State, Task};
use crate::arch::riscv32 as arch;
use crate::sync::SpinLock;
use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering};

/// Timer ticks a task may run before being preempted.
const TIME_SLICE: u32 = 2;

struct Cpu {
    current: Option<Arc<Task>>,
    sched_ctx: Context,
    slice_left: u32,
}

struct CpuCell(UnsafeCell<Cpu>);
// SAFETY: each hart only touches its own `Cpu`, with interrupts disabled.
unsafe impl Sync for CpuCell {}

static CPU0: CpuCell = CpuCell(UnsafeCell::new(Cpu {
    current: None,
    sched_ctx: Context {
        ra: 0,
        sp: 0,
        s: [0; 12],
    },
    slice_left: TIME_SLICE,
}));

static RUN_QUEUE: SpinLock<VecDeque<Arc<Task>>> = SpinLock::new(VecDeque::new());
static SWITCHES: AtomicU32 = AtomicU32::new(0);

#[allow(clippy::mut_from_ref)]
fn cpu() -> &'static mut Cpu {
    // SAFETY: single hart for now; callers run with interrupts disabled or
    // only read `current`.
    unsafe { &mut *CPU0.0.get() }
}

/// The task running on this hart.
pub fn current() -> Arc<Task> {
    let was = arch::disable_interrupts();
    let t = cpu().current.clone().expect("no current task");
    arch::restore_interrupts(was);
    t
}

/// Like `current`, but `None` before the scheduler runs (or in its context).
pub fn try_current() -> Option<Arc<Task>> {
    let was = arch::disable_interrupts();
    let t = cpu().current.clone();
    arch::restore_interrupts(was);
    t
}

/// Runnable tasks: queued plus the one running (for the load average).
pub fn nr_running() -> usize {
    RUN_QUEUE.lock().len() + cpu().current.is_some() as usize
}

pub fn context_switches() -> u32 {
    SWITCHES.load(Ordering::Relaxed)
}

/// Makes a task runnable.
pub fn enqueue(task: Arc<Task>) {
    RUN_QUEUE.lock().push_back(task);
}

/// Marks a sleeping task runnable (no-op if it is not sleeping).
pub fn wake(task: &Arc<Task>) {
    let mut inner = task.inner.lock();
    if inner.state == State::Sleeping {
        inner.state = State::Runnable;
        drop(inner);
        enqueue(task.clone());
    }
}

/// Switches from the current task to the scheduler. The caller must have
/// set the task's state (and queued it, if it stays runnable) and must have
/// interrupts disabled.
fn switch_to_scheduler() {
    debug_assert!(!arch::interrupts_enabled());
    let cpu = cpu();
    let task = cpu.current.as_ref().expect("no current task");
    let ctx = task.ctx.get();
    // SAFETY: interrupts are off; the scheduler context is valid; the task
    // stays alive because the scheduler holds `cpu.current`.
    unsafe { context_switch(ctx, &cpu.sched_ctx) };
}

/// Gives up the CPU but stays runnable.
pub fn yield_now() {
    let was = arch::disable_interrupts();
    let task = current();
    enqueue(task);
    switch_to_scheduler();
    arch::restore_interrupts(was);
}

/// Blocks the current task until `wake` is called on it. The caller must
/// have registered the task on some wait list and disabled interrupts
/// before checking its wake-up condition.
pub fn block_current() {
    debug_assert!(!arch::interrupts_enabled());
    let task = current();
    {
        let mut inner = task.inner.lock();
        if inner.state == State::Runnable {
            inner.state = State::Sleeping;
        }
    }
    drop(task);
    switch_to_scheduler();
}

/// Parks the current task, which the caller has marked `Stopped`, until a
/// SIGCONT/SIGKILL makes it runnable again.
pub fn stop_current() {
    let was = arch::disable_interrupts();
    switch_to_scheduler();
    arch::restore_interrupts(was);
}

/// Stops running the current task forever (it must already be a zombie or
/// otherwise unreachable from run queues).
pub fn exit_current() -> ! {
    arch::disable_interrupts();
    switch_to_scheduler();
    unreachable!("exited task was scheduled again");
}

/// Timer tick hook: preempts the current task when its slice is used up.
/// Called from the trap handler with interrupts disabled.
pub fn on_tick() -> bool {
    let cpu = cpu();
    if cpu.current.is_none() {
        return false;
    }
    cpu.slice_left = cpu.slice_left.saturating_sub(1);
    cpu.slice_left == 0
}

/// Runs the scheduler loop on this hart forever.
pub fn run() -> ! {
    loop {
        arch::disable_interrupts();
        let next = RUN_QUEUE.lock().pop_front();
        let Some(task) = next else {
            // Nothing to run: sleep until an interrupt makes work.
            arch::enable_interrupts();
            arch::wait_for_interrupt();
            continue;
        };
        if task.state() != State::Runnable {
            continue; // stale queue entry (e.g. stopped or killed)
        }
        // Switch to the task's address space (kernel threads use the
        // kernel-only table).
        match task.mm.lock().as_ref() {
            Some(mm) => mm.pt.activate(),
            None => crate::mm::paging::activate_kernel(),
        }
        let cpu = cpu();
        // Niceness scales the time slice (2 ticks by default; 1 for nice
        // >= 10, 4 for nice -20).
        let nice = task.inner.lock().nice;
        cpu.slice_left = (TIME_SLICE * (20 - nice) as u32 / 20).max(1);
        let ctx = task.ctx.get();
        cpu.current = Some(task);
        SWITCHES.fetch_add(1, Ordering::Relaxed);
        // SAFETY: interrupts are off; `ctx` belongs to a task kept alive by
        // `cpu.current`.
        unsafe { context_switch(&mut cpu.sched_ctx, ctx) };
        cpu.current = None;
    }
}
