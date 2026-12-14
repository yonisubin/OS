//! Process lifecycle: fork, exit, wait.

use super::sched;
use super::switch::enter_trap_frame;
use super::task::{self, Pid, State, Task};
use crate::error::{Errno, KResult};
use alloc::sync::Arc;
use core::sync::atomic::Ordering;

extern "C" fn fork_child_entry(_: usize) -> ! {
    let tf = sched::current().trap_frame();
    // SAFETY: the trap frame was copied from the parent by `fork`.
    unsafe { enter_trap_frame(tf) }
}

/// Duplicates the current process. Returns the child's pid to the parent;
/// the child returns 0 from the system call.
pub fn fork() -> KResult<Pid> {
    let me = sched::current();
    // The child belongs to the process (the group leader), whichever
    // thread forked; it copies the calling thread's registers.
    let parent = me.leader();
    let child = Task::new(&parent.name(), fork_child_entry, 0).ok_or(Errno::ENOMEM)?;
    {
        let mm = me.mm.lock().as_mut().ok_or(Errno::EINVAL)?.fork()?;
        *child.mm.lock() = Some(mm);
    }
    *child.files.lock() = me.files.lock().clone();
    *child.cmdline.lock() = me.cmdline.lock().clone();
    *child.fs.lock() = me.fs.lock().clone();
    *child.sigactions.lock() = *me.sigactions.lock();
    *child.signals.lock() = me.signals.lock().fork_copy();
    {
        let p = me.inner.lock();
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
        *child.trap_frame() = *me.trap_frame();
        (*child.trap_frame()).set_a(0, 0);
    }
    parent.inner.lock().children.push(child.clone());
    let pid = child.pid;
    sched::enqueue(child);
    Ok(pid)
}

/// Arguments of `clone` for a new thread.
pub struct ThreadArgs {
    pub stack: usize,
    pub tls: Option<usize>,
    pub parent_tid: Option<usize>,
    pub child_tid: Option<usize>,
    pub clear_tid: Option<usize>,
}

/// Creates a thread in the current process. Returns its thread id; the
/// thread returns 0 from `clone` on its own stack.
pub fn clone_thread(a: ThreadArgs) -> KResult<Pid> {
    let me = sched::current();
    if me.group.exit.lock().is_some() {
        return Err(Errno::EAGAIN);
    }
    let t = Task::new_thread(task::ShareFrom(&me), fork_child_entry, 0).ok_or(Errno::ENOMEM)?;
    *t.cmdline.lock() = me.cmdline.lock().clone();
    *t.signals.lock() = me.signals.lock().fork_copy();
    {
        let p = me.inner.lock();
        let mut c = t.inner.lock();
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
    let tid = t.pid;
    if let Some(addr) = a.clear_tid {
        t.clear_child_tid.store(addr, Ordering::Relaxed);
    }
    // Both tid stores go to the shared address space.
    let store = |addr: usize| -> KResult<()> {
        me.mm
            .lock()
            .as_mut()
            .ok_or(Errno::EFAULT)?
            .copy_out(addr, &tid.to_le_bytes())
    };
    let stored = a
        .parent_tid
        .map_or(Ok(()), store)
        .and_then(|_| a.child_tid.map_or(Ok(()), store));
    if let Err(e) = stored {
        discard(&t);
        return Err(e);
    }
    // SAFETY: both trap frames live at the top of their kernel stacks.
    unsafe {
        let tf = &mut *t.trap_frame();
        *tf = *me.trap_frame();
        tf.set_a(0, 0);
        if a.stack != 0 {
            tf.regs[2] = a.stack;
        }
        if let Some(tp) = a.tls {
            tf.regs[4] = tp;
        }
    }
    sched::enqueue(t);
    Ok(tid)
}

/// Undoes a thread creation that failed before the thread ran.
fn discard(t: &Arc<Task>) {
    t.group
        .threads
        .lock()
        .retain(|w| w.upgrade().is_some_and(|x| x.pid != t.pid));
    t.inner.lock().state = State::Dead;
    task::TASKS.lock().remove(&t.pid);
}

/// Terminates the whole process with a raw wait status (`exit_group`,
/// fatal signals): the other threads are killed, and the status is the
/// one reported to the parent.
pub fn exit_with_status(status: i32) -> ! {
    let task = sched::current();
    let others: alloc::vec::Vec<Arc<Task>> = {
        let mut e = task.group.exit.lock();
        if e.is_none() {
            *e = Some(status);
        }
        drop(e);
        task.group
            .live()
            .into_iter()
            .filter(|t| t.pid != task.pid)
            .collect()
    };
    for t in &others {
        super::signal::send(t, abi::signal::SIGKILL);
    }
    drop(others);
    drop(task);
    exit_thread(status)
}

/// Terminates the calling thread (`exit`). The last thread to go ends
/// the process: resources are released and the leader becomes a zombie
/// for the parent to reap.
pub fn exit_thread(status: i32) -> ! {
    let task = sched::current();
    if task.pid == 1 && task.is_user() {
        panic!("init exited (status {status:#x})");
    }
    // CLONE_CHILD_CLEARTID: tell joiners the thread is gone.
    let ctid = task.clear_child_tid.swap(0, Ordering::Relaxed);
    if ctid != 0 {
        let ok = task
            .mm
            .lock()
            .as_mut()
            .is_some_and(|mm| mm.copy_out(ctid, &0u32.to_le_bytes()).is_ok());
        if ok {
            crate::proc::futex::wake(&task.mm, ctid, 1);
        }
    }
    let last = {
        let mut threads = task.group.threads.lock();
        threads.retain(|w| w.upgrade().is_some_and(|t| t.pid != task.pid));
        threads.is_empty()
    };
    if !last {
        // Other threads run on: this one just disappears (a leader stays
        // in the task table as the process's identity).
        let _ = crate::arch::riscv32::disable_interrupts();
        task.inner.lock().state = State::Dead;
        if !task.is_leader() {
            task::TASKS.lock().remove(&task.pid);
        }
        drop(task);
        sched::exit_current()
    }
    let status = task.group.exit.lock().unwrap_or(status);
    let leader = task.leader();

    // Release resources.
    let mm = task.mm.lock().take();
    if mm.is_some() {
        crate::mm::paging::activate_kernel();
        drop(mm);
    }
    task.files.lock().clear();
    *task.fs.lock() = Default::default();

    // Re-parent children to init.
    let children = core::mem::take(&mut leader.inner.lock().children);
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
    if !task.is_leader() {
        task.inner.lock().state = State::Dead;
        let (u, s) = {
            let i = task.inner.lock();
            (i.utime, i.stime)
        };
        let mut l = leader.inner.lock();
        l.utime += u;
        l.stime += s;
        drop(l);
        task::TASKS.lock().remove(&task.pid);
    }
    let parent = {
        let mut inner = leader.inner.lock();
        inner.state = State::Zombie;
        inner.exit_status = status;
        inner.exit_code = abi::wait::exit_status(status);
        inner.parent.as_ref().and_then(|p| p.upgrade())
    };
    if let Some(p) = parent {
        p.child_wait.wake_all();
        super::signal::send_process(&p, abi::signal::SIGCHLD);
    }
    drop(leader);
    drop(task);
    sched::exit_current()
}

/// Kills the other threads of the current process quietly and waits for
/// them to go (`execve` in a multi-threaded process).
pub fn kill_other_threads() {
    let me = sched::current();
    loop {
        let others: alloc::vec::Vec<Arc<Task>> = me
            .group
            .live()
            .into_iter()
            .filter(|t| t.pid != me.pid)
            .collect();
        if others.is_empty() {
            return;
        }
        for t in &others {
            t.thread_kill.store(true, Ordering::Relaxed);
            super::signal::send(t, abi::signal::SIGKILL);
        }
        drop(others);
        sched::yield_now();
    }
}

/// Terminates the current process with an exit code (`exit_group`).
pub fn exit(code: i32) -> ! {
    exit_with_status(abi::wait::exited(code))
}

/// `wait4`: returns `Some((pid, status))`, or `None` for WNOHANG with
/// nothing to report.
pub fn wait(pid: i32, options: u32) -> KResult<Option<(Pid, i32)>> {
    use abi::wait::*;
    // Children belong to the process, whichever thread waits.
    let me = sched::current().leader();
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
