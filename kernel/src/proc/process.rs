//! Process lifecycle: fork, exit, wait.

use super::sched;
use super::switch::enter_trap_frame;
use super::task::{self, Pid, State, Task};
use crate::error::{Errno, KResult};
use alloc::sync::Arc;

extern "C" fn fork_child_entry(_: usize) -> ! {
    let tf = sched::current().trap_frame();
    // SAFETY: the trap frame was copied from the parent by `fork`.
    unsafe { enter_trap_frame(tf) }
}

/// Duplicates the current process. Returns the child's pid to the parent;
/// the child returns 0 from the system call.
pub fn fork() -> KResult<Pid> {
    let parent = sched::current();
    let child = Task::new(&parent.name(), fork_child_entry, 0).ok_or(Errno::ENOMEM)?;
    {
        let mm = parent.mm.lock().as_mut().ok_or(Errno::EINVAL)?.fork()?;
        *child.mm.lock() = Some(mm);
    }
    *child.files.lock() = parent.files.lock().clone();
    *child.cmdline.lock() = parent.cmdline.lock().clone();
    *child.fs.lock() = parent.fs.lock().clone();
    *child.signals.lock() = parent.signals.lock().fork_copy();
    {
        let p = parent.inner.lock();
        let mut c = child.inner.lock();
        c.parent = Some(Arc::downgrade(&parent));
        c.pgid = p.pgid;
        c.sid = p.sid;
        c.uid = p.uid;
        c.gid = p.gid;
        c.euid = p.euid;
        c.egid = p.egid;
        c.umask = p.umask;
        c.groups = p.groups.clone();
        c.nice = p.nice;
    }
    // SAFETY: both trap frames live at the top of their kernel stacks.
    unsafe {
        *child.trap_frame() = *parent.trap_frame();
        (*child.trap_frame()).set_a(0, 0);
    }
    parent.inner.lock().children.push(child.clone());
    let pid = child.pid;
    sched::enqueue(child);
    Ok(pid)
}

/// Terminates the current task with a raw wait status.
pub fn exit_with_status(status: i32) -> ! {
    let task = sched::current();
    if task.pid == 1 && task.is_user() {
        panic!("init exited (status {status:#x})");
    }
    // Release resources.
    let mm = task.mm.lock().take();
    if mm.is_some() {
        crate::mm::paging::activate_kernel();
        drop(mm);
    }
    task.files.lock().clear();
    *task.fs.lock() = Default::default();

    // Re-parent children to init.
    let children = core::mem::take(&mut task.inner.lock().children);
    if !children.is_empty() {
        if let Some(init) = task::find(1) {
            for c in &children {
                c.inner.lock().parent = Some(Arc::downgrade(&init));
            }
            init.inner.lock().children.extend(children);
            init.child_wait.wake_all();
        }
    }

    // From here on the task must not be preempted: a timer tick after it
    // becomes a zombie would drop it from the run queue (the scheduler
    // skips tasks that are not runnable) before its parent is woken, and
    // the parent would sleep in wait4 until something else woke it.
    // `exit_current` switches away with interrupts still off.
    let _ = crate::arch::riscv32::disable_interrupts();
    let parent = {
        let mut inner = task.inner.lock();
        inner.state = State::Zombie;
        inner.exit_status = status;
        inner.exit_code = abi::wait::exit_status(status);
        inner.parent.as_ref().and_then(|p| p.upgrade())
    };
    if let Some(p) = parent {
        p.child_wait.wake_all();
        super::signal::send(&p, abi::signal::SIGCHLD);
    }
    drop(task);
    sched::exit_current()
}

/// Terminates the current task with an exit code.
pub fn exit(code: i32) -> ! {
    exit_with_status(abi::wait::exited(code))
}

/// `wait4`: returns `Some((pid, status))`, or `None` for WNOHANG with
/// nothing to report.
pub fn wait(pid: i32, options: u32) -> KResult<Option<(Pid, i32)>> {
    use abi::wait::*;
    let me = sched::current();
    let my_pgid = me.inner.lock().pgid;
    let matches = |c: &Arc<Task>| -> bool {
        match pid {
            -1 => true,
            0 => c.inner.lock().pgid == my_pgid,
            p if p > 0 => c.pid == p as Pid,
            p => c.inner.lock().pgid == (-p) as Pid,
        }
    };
    let mut result: KResult<Option<(Pid, i32)>> = Ok(None);
    let ok = me.child_wait.wait_until_or(
        || {
            let mut inner = me.inner.lock();
            let mut any = false;
            for i in 0..inner.children.len() {
                let c = inner.children[i].clone();
                if !matches(&c) {
                    continue;
                }
                any = true;
                let mut ci = c.inner.lock();
                if ci.state == State::Zombie {
                    let status = ci.exit_status;
                    let (u, s) = (ci.utime + ci.cutime, ci.stime + ci.cstime);
                    drop(ci);
                    inner.children.remove(i);
                    // Reaped: drop the task table's reference.
                    task::TASKS.lock().remove(&c.pid);
                    inner.cutime += u;
                    inner.cstime += s;
                    result = Ok(Some((c.pid, status)));
                    return true;
                }
                if options & WUNTRACED != 0 {
                    if let Some(sig) = ci.report_stop.take() {
                        result = Ok(Some((c.pid, stopped(sig))));
                        return true;
                    }
                }
                if options & WCONTINUED != 0 && ci.report_continue {
                    ci.report_continue = false;
                    result = Ok(Some((c.pid, CONTINUED)));
                    return true;
                }
            }
            if !any {
                result = Err(Errno::ECHILD);
                return true;
            }
            if options & WNOHANG != 0 {
                result = Ok(None);
                return true;
            }
            false
        },
        super::signal::has_pending,
    );
    if !ok {
        return Err(Errno::EINTR);
    }
    result
}
