//! POSIX signals: sending, default actions, handler frames, job control.

use super::sched;
use super::task::{self, Pid, State, Task};
use crate::arch::riscv32::trap::TrapFrame;
use crate::error::{Errno, KResult};
use abi::signal::*;
use alloc::sync::Arc;

pub const fn bit(sig: u32) -> u32 {
    1 << (sig - 1)
}

const UNBLOCKABLE: u32 = bit(SIGKILL) | bit(SIGSTOP);
const STOP_SIGNALS: u32 = bit(SIGSTOP) | bit(SIGTSTP) | bit(SIGTTIN) | bit(SIGTTOU);

/// Signal actions, shared by the threads of a process.
pub type Actions = [SigAction; NSIG as usize];

pub fn default_actions() -> Actions {
    [SigAction::default(); NSIG as usize]
}

/// On `execve`: caught signals revert to default; ignored stay ignored.
pub fn reset_on_exec(actions: &mut Actions) {
    for a in actions.iter_mut() {
        if a.handler != SIG_IGN {
            *a = SigAction::default();
        }
    }
}

/// Per-thread signal state.
#[derive(Clone, Default)]
pub struct SignalState {
    pub pending: u32,
    pub mask: u32,
}

impl SignalState {
    /// Signals that would interrupt a blocking call.
    pub fn deliverable(&self) -> u32 {
        self.pending & !(self.mask & !UNBLOCKABLE)
    }

    /// For `fork` and new threads: same mask, nothing pending.
    pub fn fork_copy(&self) -> Self {
        SignalState {
            pending: 0,
            mask: self.mask,
        }
    }
}

enum Default_ {
    Terminate,
    Ignore,
    Stop,
    Continue,
}

fn default_action(sig: u32) -> Default_ {
    match sig {
        SIGCHLD | SIGWINCH => Default_::Ignore,
        SIGCONT => Default_::Continue,
        SIGSTOP | SIGTSTP | SIGTTIN | SIGTTOU => Default_::Stop,
        _ => Default_::Terminate,
    }
}

/// Whether the current task has a signal that should interrupt a sleep.
pub fn has_pending() -> bool {
    match sched::try_current() {
        Some(t) => t.signals.lock().deliverable() != 0,
        None => false,
    }
}

/// Sends `sig` to one task.
pub fn send(task: &Arc<Task>, sig: u32) {
    if sig == 0 || sig >= NSIG {
        return;
    }
    if task.mm.lock().is_none() {
        return; // kernel threads ignore signals
    }
    {
        let act = task.sigactions.lock()[sig as usize];
        let mut s = task.signals.lock();
        // Discard signals that are ignored (explicitly or by default),
        // except where they have side effects (SIGCONT).
        let ignored = act.handler == SIG_IGN
            || (act.handler == SIG_DFL && matches!(default_action(sig), Default_::Ignore));
        if sig == SIGCONT {
            s.pending &= !STOP_SIGNALS;
        } else if STOP_SIGNALS & bit(sig) != 0 {
            s.pending &= !bit(SIGCONT);
        }
        if ignored && sig != SIGKILL && sig != SIGSTOP {
            // still continue a stopped task on SIGCONT
        } else {
            s.pending |= bit(sig);
        }
    }
    // SIGCONT and SIGKILL resume a stopped task.
    if sig == SIGCONT || sig == SIGKILL {
        let mut inner = task.inner.lock();
        if inner.state == State::Stopped {
            inner.state = State::Runnable;
            if sig == SIGCONT {
                inner.report_continue = true;
                inner.report_stop = None;
            }
            drop(inner);
            sched::enqueue(task.clone());
            if sig == SIGCONT {
                notify_parent(task, false);
            }
        }
    }
    // Interrupt a blocking sleep so the signal is handled promptly.
    sched::wake(task);
}

/// Sends `sig` to a process: to the first of its threads that does not
/// block it (or the first thread when all do).
pub fn send_process(task: &Arc<Task>, sig: u32) {
    let threads = task.group.live();
    let target = threads
        .iter()
        .find(|t| t.signals.lock().mask & bit(sig.max(1)) == 0)
        .or(threads.first());
    match target {
        Some(t) => send(t, sig),
        None => send(task, sig),
    }
}

/// Sends a signal to a process (`pid > 0`), the caller's process group
/// (`pid == 0`), a process group (`pid < -1`) or everyone (`pid == -1`).
pub fn kill(pid: i32, sig: u32) -> KResult<()> {
    if sig >= NSIG {
        return Err(Errno::EINVAL);
    }
    let me = sched::current();
    let targets: alloc::vec::Vec<Arc<Task>> = if pid > 0 {
        let t = task::find(pid as Pid).ok_or(Errno::ESRCH)?;
        if t.state() == State::Dead && t.nr_threads() == 0 {
            return Err(Errno::ESRCH);
        }
        alloc::vec![t]
    } else if pid == -1 {
        task::processes()
            .into_iter()
            .filter(|t| t.pid != 1 && t.tgid != me.tgid && t.is_user())
            .collect()
    } else {
        let pgid = if pid == 0 {
            me.inner.lock().pgid
        } else {
            (-pid) as Pid
        };
        task::processes()
            .into_iter()
            .filter(|t| t.inner.lock().pgid == pgid && t.state() != State::Zombie)
            .collect()
    };
    if targets.is_empty() {
        return Err(Errno::ESRCH);
    }
    for t in targets {
        send_process(&t, sig);
    }
    Ok(())
}

/// Sends `sig` to every member of process group `pgid`.
pub fn kill_pgrp(pgid: Pid, sig: u32) {
    for t in task::processes() {
        if t.inner.lock().pgid == pgid && t.state() != State::Zombie {
            send_process(&t, sig);
        }
    }
}

/// Tells the parent about a stop (`stopped`) or continue event.
fn notify_parent(task: &Arc<Task>, stopped: bool) {
    let Some(parent) = task.parent() else { return };
    parent.child_wait.wake_all();
    let nocldstop = parent.sigactions.lock()[SIGCHLD as usize].flags & SA_NOCLDSTOP != 0;
    if !stopped || !nocldstop {
        send_process(&parent, SIGCHLD);
    }
}

/// Saved user context pushed on the user stack while a handler runs.
#[repr(C)]
#[derive(Clone, Copy)]
struct SigFrame {
    regs: [usize; 32],
    sepc: usize,
    mask: u32,
    sig: u32,
}

/// Delivers pending signals before returning to user mode. `restart`
/// holds the original a0 if the interrupted syscall can be restarted.
pub fn deliver(tf: &mut TrapFrame, restart: Option<usize>) {
    loop {
        let task = sched::current();
        if task.thread_kill.load(core::sync::atomic::Ordering::Relaxed) {
            drop(task);
            super::process::exit_thread(0);
        }
        let (sig, act) = {
            let mut s = task.signals.lock();
            let ready = s.deliverable();
            if ready == 0 {
                return;
            }
            let sig = ready.trailing_zeros() + 1;
            s.pending &= !bit(sig);
            (sig, task.sigactions.lock()[sig as usize])
        };
        if sig == SIGKILL {
            super::exit_with_status(abi::wait::signaled(sig));
        }
        match act.handler {
            SIG_IGN if sig != SIGSTOP => continue,
            SIG_DFL | SIG_IGN => match default_action(sig) {
                Default_::Ignore | Default_::Continue => continue,
                Default_::Stop => {
                    stop_current(sig);
                    continue;
                }
                Default_::Terminate => super::exit_with_status(abi::wait::signaled(sig)),
            },
            handler => {
                if let Some(a0) = restart {
                    if act.flags & SA_RESTART != 0 {
                        tf.set_a(0, a0);
                        tf.sepc -= 4;
                    } else {
                        tf.set_a(0, (-abi::errno::EINTR) as usize);
                    }
                }
                if setup_frame(&task, tf, sig, &act, handler).is_err() {
                    super::exit_with_status(abi::wait::signaled(SIGSEGV));
                }
                return;
            }
        }
    }
}

fn setup_frame(
    task: &Arc<Task>,
    tf: &mut TrapFrame,
    sig: u32,
    act: &SigAction,
    handler: usize,
) -> KResult<()> {
    let old_mask = task.signals.lock().mask;
    let frame = SigFrame {
        regs: tf.regs,
        sepc: tf.sepc,
        mask: old_mask,
        sig,
    };
    let size = core::mem::size_of::<SigFrame>();
    let sp = (tf.sp() - size) & !15;
    // SAFETY: `SigFrame` is plain old data.
    let bytes =
        unsafe { core::slice::from_raw_parts(&frame as *const SigFrame as *const u8, size) };
    {
        let mut mm = task.mm.lock();
        mm.as_mut().ok_or(Errno::EFAULT)?.copy_out(sp, bytes)?;
    }
    {
        let mut s = task.signals.lock();
        s.mask |= act.mask;
        if act.flags & SA_NODEFER == 0 {
            s.mask |= bit(sig);
        }
        s.mask &= !UNBLOCKABLE;
        if act.flags & SA_RESETHAND != 0 {
            task.sigactions.lock()[sig as usize] = SigAction::default();
        }
    }
    tf.regs[2] = sp;
    tf.regs[1] = act.restorer; // ra: return into the sigreturn stub
    tf.set_a(0, sig as usize);
    tf.sepc = handler;
    Ok(())
}

/// `rt_sigreturn`: restores the context saved by `setup_frame`.
pub fn sigreturn(tf: &mut TrapFrame) -> KResult<()> {
    let task = sched::current();
    let size = core::mem::size_of::<SigFrame>();
    let mut buf = alloc::vec![0u8; size];
    task.mm
        .lock()
        .as_mut()
        .ok_or(Errno::EFAULT)?
        .copy_in(tf.sp(), &mut buf)?;
    // SAFETY: `buf` holds `size` bytes; SigFrame is plain old data.
    let frame: SigFrame = unsafe { core::ptr::read_unaligned(buf.as_ptr() as *const SigFrame) };
    let sstatus = tf.sstatus;
    tf.regs = frame.regs;
    tf.regs[0] = 0;
    tf.sepc = frame.sepc;
    tf.sstatus = sstatus;
    task.signals.lock().mask = frame.mask & !UNBLOCKABLE;
    Ok(())
}

/// Stops the current task until SIGCONT (or SIGKILL).
fn stop_current(sig: u32) {
    let task = sched::current();
    {
        let mut inner = task.inner.lock();
        inner.state = State::Stopped;
        inner.report_stop = Some(sig);
        inner.report_continue = false;
    }
    notify_parent(&task, true);
    drop(task);
    sched::stop_current();
}
