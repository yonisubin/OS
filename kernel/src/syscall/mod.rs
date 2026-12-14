//! System call dispatch.

mod fs;
mod misc;
mod net;
mod proc;
mod shm;

use crate::arch::riscv32::trap::TrapFrame;
use crate::error::{Errno, KResult};
use crate::mm::aspace::AddressSpace;
use crate::proc::sched;
use abi::nr;
use alloc::string::String;
use alloc::vec::Vec;

/// Result of a syscall handler.
pub enum Ret {
    /// Store this value in a0.
    Value(usize),
    /// The handler rewrote the whole trap frame (execve, sigreturn).
    Frame,
}

impl From<usize> for Ret {
    fn from(v: usize) -> Ret {
        Ret::Value(v)
    }
}

/// Handles the system call in `tf`. Returns true if it may be restarted
/// after a signal (it returned EINTR).
pub fn dispatch(tf: &mut TrapFrame) -> bool {
    let n = tf.a(7);
    let a = [tf.a(0), tf.a(1), tf.a(2), tf.a(3), tf.a(4), tf.a(5)];
    let r = call(n, a, tf);
    match r {
        Ok(Ret::Value(v)) => {
            tf.set_a(0, v);
            false
        }
        Ok(Ret::Frame) => false,
        Err(e) => {
            tf.set_a(0, (-e.0) as usize);
            e == Errno::EINTR
        }
    }
}

fn call(n: usize, a: [usize; 6], tf: &mut TrapFrame) -> KResult<Ret> {
    let v = |r: KResult<usize>| r.map(Ret::Value);
    match n {
        nr::READ => v(fs::read(a[0] as i32, a[1], a[2])),
        nr::WRITE => v(fs::write(a[0] as i32, a[1], a[2])),
        nr::READV => v(fs::readv(a[0] as i32, a[1], a[2])),
        nr::WRITEV => v(fs::writev(a[0] as i32, a[1], a[2])),
        nr::CLOSE => v(fs::close(a[0] as i32)),
        nr::DUP => v(fs::dup(a[0] as i32)),
        nr::DUP3 => v(fs::dup3(a[0] as i32, a[1] as i32, a[2] as u32)),
        nr::FCNTL => v(fs::fcntl(a[0] as i32, a[1] as u32, a[2])),
        nr::IOCTL => v(fs::ioctl(a[0] as i32, a[1] as u32, a[2])),
        nr::OPENAT => v(fs::openat(a[0] as i32, a[1], a[2] as u32, a[3] as u32)),
        nr::LSEEK => v(fs::lseek(a[0] as i32, a[1] as i32 as i64, a[2] as u32)),
        nr::PIPE2 => v(fs::pipe2(a[0], a[1] as u32)),
        nr::FSTAT => v(fs::fstat(a[0] as i32, a[1])),
        nr::NEWFSTATAT => v(fs::fstatat(a[0] as i32, a[1], a[2], a[3] as u32)),
        nr::GETDENTS64 => v(fs::getdents64(a[0] as i32, a[1], a[2])),
        nr::MKDIRAT => v(fs::mkdirat(a[0] as i32, a[1], a[2] as u32)),
        nr::MKNODAT => v(fs::mknodat(a[0] as i32, a[1], a[2] as u32, a[3] as u32)),
        nr::STATFS => v(fs::statfs(a[0], a[1])),
        nr::UNLINKAT => v(fs::unlinkat(a[0] as i32, a[1], a[2] as u32)),
        nr::LINKAT => v(fs::linkat(a[0] as i32, a[1], a[2] as i32, a[3])),
        nr::SYMLINKAT => v(fs::symlinkat(a[0], a[1] as i32, a[2])),
        nr::READLINKAT => v(fs::readlinkat(a[0] as i32, a[1], a[2], a[3])),
        nr::RENAMEAT2 => v(fs::renameat(a[0] as i32, a[1], a[2] as i32, a[3])),
        nr::FCHMODAT => v(fs::fchmodat(a[0] as i32, a[1], a[2] as u32)),
        nr::FCHOWNAT => v(fs::fchownat(a[0] as i32, a[1], a[2] as u32, a[3] as u32)),
        nr::FACCESSAT => v(fs::faccessat(a[0] as i32, a[1], a[2] as u32)),
        nr::FTRUNCATE => v(fs::ftruncate(a[0] as i32, a[1])),
        nr::CHDIR => v(fs::chdir(a[0])),
        nr::GETCWD => v(fs::getcwd(a[0], a[1])),
        nr::MOUNT => v(fs::mount(a[0], a[1], a[2], a[3] as u32)),
        nr::UMOUNT2 => v(fs::umount(a[0])),
        nr::SYNC => v(fs::sync()),
        nr::FSYNC | nr::FDATASYNC => v(fs::fsync(a[0] as i32)),
        nr::FCHDIR => v(fs::fchdir(a[0] as i32)),
        nr::UTIMENSAT => v(fs::utimensat(a[0] as i32, a[1], a[2], a[3] as u32)),
        nr::PPOLL => v(fs::ppoll(a[0], a[1], a[2])),
        nr::PSELECT6 => v(fs::pselect6(a[0], a[1], a[2], a[3], a[4])),

        nr::EXIT => crate::proc::exit_thread(abi::wait::exited(a[0] as i32)),
        nr::EXIT_GROUP => crate::proc::exit(a[0] as i32),
        nr::CLONE => v(proc::clone(a[0], a[1], a[2], a[3], a[4])),
        nr::SET_TID_ADDRESS => v(proc::set_tid_address(a[0])),
        nr::FUTEX => v(proc::futex(a[0], a[1] as u32, a[2] as u32, a[3])),
        nr::GETTID => v(Ok(sched::current().pid as usize)),
        nr::TGKILL => v(proc::tgkill(a[0] as u32, a[1] as u32, a[2] as u32)),
        nr::TKILL => v(proc::tgkill(0, a[0] as u32, a[1] as u32)),
        nr::EXECVE => proc::execve(a[0], a[1], a[2]).map(|_| Ret::Frame),
        nr::WAIT4 => v(proc::wait4(a[0] as i32, a[1], a[2] as u32)),
        nr::GETPID => v(Ok(sched::current().tgid as usize)),
        nr::GETPPID => v(Ok(sched::current().ppid() as usize)),
        nr::GETUID => v(Ok(sched::current().inner.lock().uid as usize)),
        nr::GETEUID => v(Ok(sched::current().inner.lock().euid as usize)),
        nr::GETGID => v(Ok(sched::current().inner.lock().gid as usize)),
        nr::GETEGID => v(Ok(sched::current().inner.lock().egid as usize)),
        nr::SETUID => v(proc::setuid(a[0] as u32)),
        nr::SETGID => v(proc::setgid(a[0] as u32)),
        nr::SETPGID => v(proc::setpgid(a[0] as u32, a[1] as u32)),
        nr::GETPGID => v(proc::getpgid(a[0] as u32)),
        nr::SETSID => v(proc::setsid()),
        nr::GETSID => v(proc::getsid(a[0] as u32)),
        nr::UMASK => v(proc::umask(a[0] as u32)),
        nr::KILL => v(crate::proc::signal::kill(a[0] as i32, a[1] as u32).map(|_| 0)),
        nr::RT_SIGACTION => v(proc::sigaction(a[0] as u32, a[1], a[2])),
        nr::RT_SIGPROCMASK => v(proc::sigprocmask(a[0] as u32, a[1], a[2])),
        nr::RT_SIGRETURN => crate::proc::signal::sigreturn(tf).map(|_| Ret::Frame),
        nr::SCHED_YIELD => {
            crate::proc::yield_now();
            v(Ok(0))
        }
        nr::BRK => v(proc::brk(a[0])),
        nr::MMAP => v(proc::mmap(
            a[0],
            a[1],
            a[2] as u32,
            a[3] as u32,
            a[4] as i32,
            a[5],
        )),
        nr::MUNMAP => v(proc::munmap(a[0], a[1])),
        nr::MPROTECT => v(proc::mprotect(a[0], a[1], a[2] as u32)),

        nr::NANOSLEEP => v(misc::nanosleep(a[0], a[1])),
        nr::CLOCK_GETTIME => v(misc::clock_gettime(a[0] as u32, a[1])),
        nr::CLOCK_SETTIME => v(misc::clock_settime(a[0] as u32, a[1])),
        nr::GETTIMEOFDAY => v(misc::gettimeofday(a[0])),
        nr::TIMES => v(misc::times(a[0])),
        nr::UNAME => v(misc::uname(a[0])),
        nr::SYSINFO => v(misc::sysinfo(a[0])),
        nr::REBOOT => v(misc::reboot(a[0] as u32, a[1] as u32, a[2] as u32)),
        nr::GETRANDOM => v(misc::getrandom(a[0], a[1], a[2] as u32)),
        nr::SETHOSTNAME => v(misc::sethostname(a[0], a[1])),
        nr::GETRUSAGE => v(misc::getrusage(a[0] as i32, a[1])),
        nr::PRLIMIT64 => v(misc::prlimit64(a[0] as u32, a[1] as u32, a[2], a[3])),
        nr::GETGROUPS => v(misc::getgroups(a[0], a[1])),
        nr::SETGROUPS => v(misc::setgroups(a[0], a[1])),
        nr::GETPRIORITY => v(misc::getpriority(a[0] as u32, a[1] as u32)),
        nr::SETPRIORITY => v(misc::setpriority(a[0] as u32, a[1] as u32, a[2] as i32)),
        nr::SYSLOG => v(misc::syslog(a[0] as u32, a[1], a[2])),

        nr::SOCKET => v(net::socket(a[0] as u32, a[1] as u32, a[2] as u32)),
        nr::SOCKETPAIR => v(net::socketpair(a[0] as u32, a[1] as u32, a[2] as u32, a[3])),
        nr::BIND => v(net::bind(a[0] as i32, a[1], a[2])),
        nr::LISTEN => v(net::listen(a[0] as i32, a[1] as i32)),
        nr::ACCEPT => v(net::accept4(a[0] as i32, a[1], a[2], 0)),
        nr::ACCEPT4 => v(net::accept4(a[0] as i32, a[1], a[2], a[3] as u32)),
        nr::CONNECT => v(net::connect(a[0] as i32, a[1], a[2])),
        nr::GETSOCKNAME => v(net::getsockname(a[0] as i32, a[1], a[2])),
        nr::GETPEERNAME => v(net::getpeername(a[0] as i32, a[1], a[2])),
        nr::SENDTO => v(net::sendto(
            a[0] as i32,
            a[1],
            a[2],
            a[3] as u32,
            a[4],
            a[5],
        )),
        nr::RECVFROM => v(net::recvfrom(
            a[0] as i32,
            a[1],
            a[2],
            a[3] as u32,
            a[4],
            a[5],
        )),
        nr::SETSOCKOPT => v(net::setsockopt(
            a[0] as i32,
            a[1] as u32,
            a[2] as u32,
            a[3],
            a[4],
        )),
        nr::GETSOCKOPT => v(net::getsockopt(
            a[0] as i32,
            a[1] as u32,
            a[2] as u32,
            a[3],
            a[4],
        )),
        nr::SHUTDOWN => v(net::shutdown(a[0] as i32, a[1] as u32)),
        nr::SENDMSG => v(net::sendmsg(a[0] as i32, a[1], a[2] as u32)),
        nr::RECVMSG => v(net::recvmsg(a[0] as i32, a[1], a[2] as u32)),
        nr::MSYNC => v(proc::msync(a[0], a[1], a[2] as u32)),
        nr::MADVISE => v(proc::madvise(a[0], a[1], a[2] as u32)),
        nr::MEMFD_CREATE => v(shm::memfd_create(a[0], a[1] as u32)),
        _ => Err(Errno::ENOSYS),
    }
}

// ---- user memory helpers ----

/// Runs `f` on the current task's address space.
///
/// A touch of a file page that is not in the page cache makes `f` fail
/// with EAGAIN: the page is then read with the address space unlocked and
/// `f` runs again.
pub fn with_mm<R>(mut f: impl FnMut(&mut AddressSpace) -> KResult<R>) -> KResult<R> {
    let task = sched::current();
    loop {
        let r = {
            let mut mm = task.mm.lock();
            f(mm.as_mut().ok_or(Errno::EFAULT)?)
        };
        match r {
            Err(Errno::EAGAIN) if crate::fs::pagecache::fill_pending()? => continue,
            r => return r,
        }
    }
}

pub fn copy_in(va: usize, len: usize) -> KResult<Vec<u8>> {
    let mut buf = crate::error::try_zeroed(len)?;
    with_mm(|mm| mm.copy_in(va, &mut buf))?;
    Ok(buf)
}

pub fn copy_out(va: usize, data: &[u8]) -> KResult<()> {
    with_mm(|mm| mm.copy_out(va, data))
}

/// Reads a plain-old-data value from user memory.
pub fn read_user<T: Copy>(va: usize) -> KResult<T> {
    let b = copy_in(va, core::mem::size_of::<T>())?;
    // SAFETY: `b` has the size of T; callers only use POD types.
    Ok(unsafe { core::ptr::read_unaligned(b.as_ptr() as *const T) })
}

/// Writes a plain-old-data value to user memory.
pub fn write_user<T: Copy>(va: usize, v: &T) -> KResult<()> {
    // SAFETY: viewing a POD value as bytes.
    let b = unsafe {
        core::slice::from_raw_parts(v as *const T as *const u8, core::mem::size_of::<T>())
    };
    copy_out(va, b)
}

pub const PATH_MAX: usize = 4096;

pub fn read_path(va: usize) -> KResult<String> {
    if va == 0 {
        return Err(Errno::EFAULT);
    }
    with_mm(|mm| mm.read_cstr(va, PATH_MAX))
}

/// Reads a NULL-terminated array of string pointers (argv/envp).
pub fn read_str_array(va: usize) -> KResult<Vec<String>> {
    let mut out = Vec::new();
    if va == 0 {
        return Ok(out);
    }
    let mut total = 0;
    for i in 0.. {
        let p: usize = read_user(va + i * 4)?;
        if p == 0 {
            break;
        }
        let s = with_mm(|mm| mm.read_cstr(p, PATH_MAX * 32))?;
        total += s.len() + 1;
        if total > 128 * 1024 {
            return Err(Errno::E2BIG);
        }
        out.push(s);
    }
    Ok(out)
}
