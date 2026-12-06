//! Threads: `spawn` and `join`, on `clone` with a shared address space.
//!
//! Each thread gets an mmap'd stack with a guard page below it. The
//! kernel clears the thread's id word and wakes its futex when the thread
//! ends (`CLONE_CHILD_CLEARTID`), which is what `join` waits for; the
//! thread pointer (`tp`) holds the address of the thread's shared state.

use crate::sys;
use alloc::boxed::Box;
use alloc::sync::Arc;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering};

/// Default stack size of a new thread.
pub const DEFAULT_STACK: usize = 256 * 1024;
const GUARD: usize = 4096;

struct Packet<T> {
    /// Thread id while the thread runs; the kernel zeroes it at exit.
    tid: AtomicU32,
    result: UnsafeCell<Option<T>>,
}

// SAFETY: `result` is written by the thread before it exits and read by
// `join` only after the kernel has cleared `tid`.
unsafe impl<T: Send> Sync for Packet<T> {}

/// Owns a running thread; `join` waits for it and returns its result.
/// Dropping the handle detaches the thread (its stack is then not freed).
pub struct JoinHandle<T> {
    packet: Arc<Packet<T>>,
    stack: usize,
    stack_len: usize,
}

type Main = Box<dyn FnOnce() + Send>;

extern "C" fn thread_start(arg: usize) -> i32 {
    // SAFETY: `arg` is the `Box<Main>` leaked by `spawn_with_stack`.
    let f: Box<Main> = unsafe { Box::from_raw(arg as *mut Main) };
    f();
    0
}

core::arch::global_asm!(
    r#"
    .section .text
    .globl __ulib_clone
// a0 flags, a1 child stack (entry at 0(a1), argument at 4(a1)),
// a2 parent tid pointer, a3 thread pointer, a4 child tid pointer.
__ulib_clone:
    li      a7, 220
    ecall
    bnez    a0, 1f
    lw      t0, 0(sp)
    lw      a0, 4(sp)
    jalr    t0
    li      a7, 93
    ecall
2:
    j       2b
1:
    ret
    "#
);

extern "C" {
    fn __ulib_clone(flags: usize, stack: usize, ptid: usize, tls: usize, ctid: usize) -> isize;
}

/// Starts a thread running `f`.
pub fn spawn<T, F>(f: F) -> sys::SysResult<JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    spawn_with_stack(DEFAULT_STACK, f)
}

/// Starts a thread with a stack of `size` bytes (rounded up to pages).
pub fn spawn_with_stack<T, F>(size: usize, f: F) -> sys::SysResult<JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    use abi::mman::*;
    let size = size.max(16 * 1024).next_multiple_of(4096);
    let len = size + GUARD;
    let base = sys::mmap(
        0,
        len,
        PROT_READ | PROT_WRITE,
        MAP_PRIVATE | MAP_ANONYMOUS,
        -1,
        0,
    )?;
    // A fault below the stack kills the process instead of corrupting
    // whatever lies there.
    let _ = sys::mprotect(base, GUARD, PROT_NONE);
    let packet = Arc::new(Packet {
        tid: AtomicU32::new(0),
        result: UnsafeCell::new(None),
    });
    let p2 = packet.clone();
    let main: Main = Box::new(move || {
        let v = f();
        // SAFETY: only this thread writes `result`, before it exits.
        unsafe { *p2.result.get() = Some(v) };
        // The kernel still writes the tid word after this closure ends, so
        // the packet must outlive the thread: `join` drops this reference.
        core::mem::forget(p2);
    });
    let arg = Box::into_raw(Box::new(main)) as usize;
    let top = base + len - 16;
    // SAFETY: [base + GUARD, base + len) is the new, writable stack.
    unsafe {
        (top as *mut usize).write(thread_start as *const () as usize);
        ((top + 4) as *mut usize).write(arg);
    }
    use abi::clone::*;
    let flags =
        THREAD_FLAGS | CLONE_SYSVSEM | CLONE_SETTLS | CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID;
    let tid_ptr = packet.tid.as_ptr() as usize;
    let tls = Arc::as_ptr(&packet) as usize;
    // SAFETY: the stack and the tid word stay valid until the thread exits
    // (the handle or the thread's closure keeps the packet alive).
    let r = unsafe { __ulib_clone(flags, top, tid_ptr, tls, tid_ptr) };
    if r < 0 {
        // SAFETY: the thread never started, so `arg` is still ours.
        drop(unsafe { Box::from_raw(arg as *mut Main) });
        let _ = sys::munmap(base, len);
        return Err(sys::Errno(-r as i32));
    }
    Ok(JoinHandle {
        packet,
        stack: base,
        stack_len: len,
    })
}

impl<T> JoinHandle<T> {
    /// The thread's id (`gettid` in the thread), or 0 once it has ended.
    pub fn tid(&self) -> u32 {
        self.packet.tid.load(Ordering::Acquire)
    }

    /// Whether the thread has ended.
    pub fn is_finished(&self) -> bool {
        self.tid() == 0
    }

    /// Waits for the thread to end. `None` if it ended without a result
    /// (it called `exit_thread` itself).
    pub fn join(self) -> Option<T> {
        loop {
            let tid = self.packet.tid.load(Ordering::Acquire);
            if tid == 0 {
                break;
            }
            let _ = sys::futex_wait(&self.packet.tid, tid, None);
        }
        let _ = sys::munmap(self.stack, self.stack_len);
        // SAFETY: the thread has exited; nobody else touches `result`.
        let v = unsafe { (*self.packet.result.get()).take() };
        if v.is_some() {
            // SAFETY: the reference the finished thread left behind.
            unsafe { Arc::decrement_strong_count(Arc::as_ptr(&self.packet)) };
        }
        v
    }
}

/// The calling thread's id.
pub fn current_id() -> u32 {
    sys::gettid()
}

/// The thread pointer: 0 in the main thread, the thread's shared state in
/// threads made by `spawn`.
pub fn thread_pointer() -> usize {
    let tp: usize;
    // SAFETY: reads a register.
    unsafe { core::arch::asm!("mv {}, tp", out(reg) tp) };
    tp
}

/// How many threads can run at once (one hart until SMP).
pub fn available_parallelism() -> usize {
    1
}

pub fn yield_now() {
    sys::sched_yield();
}

pub fn sleep_ms(ms: u64) {
    let _ = crate::time::sleep_ms(ms);
}
