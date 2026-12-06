//! Tasks, scheduling and processes.

pub mod exec;
pub mod futex;
pub mod process;
pub mod sched;
pub mod signal;
pub mod switch;
pub mod task;

use crate::arch::riscv32 as arch;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use task::Task;

pub use process::{exit, exit_thread, exit_with_status};
pub use sched::{current, yield_now};

type Thunk = Box<dyn FnOnce() + Send + 'static>;

extern "C" fn kthread_entry(arg: usize) -> ! {
    // SAFETY: `arg` is the `Box<Thunk>` leaked by `spawn_kernel_thread`.
    let f: Box<Thunk> = unsafe { Box::from_raw(arg as *mut Thunk) };
    arch::enable_interrupts();
    f();
    exit(0)
}

/// Starts a kernel thread running `f`. It becomes a child of the current
/// task (if any), which can wait for it with `wait_child`.
pub fn spawn_kernel_thread(name: &str, f: impl FnOnce() + Send + 'static) -> Arc<Task> {
    let thunk: Box<Thunk> = Box::new(Box::new(f));
    let arg = Box::into_raw(thunk) as usize;
    let task = Task::new(name, kthread_entry, arg).expect("out of memory for kernel thread");
    if let Some(parent) = sched::try_current() {
        task.inner.lock().parent = Some(Arc::downgrade(&parent));
        parent.inner.lock().children.push(task.clone());
    }
    sched::enqueue(task.clone());
    task
}

/// Waits until the child `pid` has exited, reaps it and returns its exit
/// code (kernel-internal helper).
#[cfg_attr(not(feature = "ktest"), allow(dead_code))]
pub fn wait_child(pid: task::Pid) -> Option<i32> {
    loop {
        match process::wait(pid as i32, 0) {
            Ok(Some((_, status))) => return Some(abi::wait::exit_status(status)),
            Ok(None) => continue,
            Err(_) => return None,
        }
    }
}

/// Turns the current kernel thread into a user process running `path`.
pub fn exec_user(path: &str, argv: &[String], envp: &[String]) -> crate::error::KResult<()> {
    exec::exec(path, argv, envp)?;
    let tf = current().trap_frame();
    arch::disable_interrupts();
    // SAFETY: `exec` filled in the trap frame.
    unsafe { switch::enter_trap_frame(tf) }
}

#[cfg(feature = "ktest")]
pub mod tests {
    use super::*;
    use crate::sync::Mutex;
    use alloc::vec::Vec;
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    pub fn threads_interleave_under_preemption() {
        static A: AtomicU32 = AtomicU32::new(0);
        static B: AtomicU32 = AtomicU32::new(0);
        static STOP: AtomicBool = AtomicBool::new(false);
        // Busy loops that never yield: only the timer can switch them.
        let ta = spawn_kernel_thread("spin-a", || {
            while !STOP.load(Ordering::Relaxed) {
                A.fetch_add(1, Ordering::Relaxed);
            }
        });
        let tb = spawn_kernel_thread("spin-b", || {
            while !STOP.load(Ordering::Relaxed) {
                B.fetch_add(1, Ordering::Relaxed);
            }
        });
        let switches = sched::context_switches();
        crate::timer::sleep_ticks(20);
        STOP.store(true, Ordering::Relaxed);
        assert_eq!(wait_child(ta.pid), Some(0));
        assert_eq!(wait_child(tb.pid), Some(0));
        assert!(A.load(Ordering::Relaxed) > 0 && B.load(Ordering::Relaxed) > 0);
        assert!(sched::context_switches() - switches >= 4);
    }

    pub fn mutex_contention() {
        static COUNTER: Mutex<u32> = Mutex::new(0);
        const THREADS: usize = 4;
        const ITERS: u32 = 50;
        let mut tasks = Vec::new();
        for _ in 0..THREADS {
            tasks.push(spawn_kernel_thread("mutex", || {
                for _ in 0..ITERS {
                    let mut g = COUNTER.lock();
                    let v = *g;
                    yield_now(); // invite others to contend while holding it
                    *g = v + 1;
                }
            }));
        }
        for t in tasks {
            assert_eq!(wait_child(t.pid), Some(0));
        }
        assert_eq!(*COUNTER.lock(), THREADS as u32 * ITERS);
    }

    pub fn exit_codes_and_reaping() {
        let before = crate::mm::frame::free_frames();
        let t = spawn_kernel_thread("exiter", || exit(42));
        assert_eq!(wait_child(t.pid), Some(42));
        drop(t);
        assert_eq!(crate::mm::frame::free_frames(), before);
    }
}
