//! Raw system calls and thin typed wrappers.

use abi::nr;
use core::arch::asm;
use core::fmt;

/// A failed system call: the positive errno value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Errno(pub i32);

impl Errno {
    pub fn describe(&self) -> &'static str {
        abi::errno::describe(self.0)
    }
}

impl fmt::Debug for Errno {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Errno({}: {})", self.0, self.describe())
    }
}

impl fmt::Display for Errno {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.describe())
    }
}

pub type SysResult<T> = Result<T, Errno>;

/// Performs a system call with up to six arguments.
///
/// # Safety
/// Pointer arguments must be valid for the call's contract.
#[inline(always)]
pub unsafe fn syscall6(n: usize, a: [usize; 6]) -> isize {
    let ret: isize;
    // SAFETY: the kernel follows the syscall ABI (a0..a5 args, a7 number,
    // result in a0) and preserves all other registers.
    unsafe {
        asm!("ecall",
            inlateout("a0") a[0] => ret,
            in("a1") a[1], in("a2") a[2], in("a3") a[3], in("a4") a[4], in("a5") a[5],
            in("a7") n,
            options(nostack));
    }
    ret
}

fn check(r: isize) -> SysResult<usize> {
    if (-4095..0).contains(&r) {
        Err(Errno(-r as i32))
    } else {
        Ok(r as usize)
    }
}

macro_rules! sc {
    ($n:expr) => { check(unsafe { syscall6($n, [0; 6]) }) };
    ($n:expr, $($a:expr),+) => {{
        let mut args = [0usize; 6];
        let vals = [$($a as usize),+];
        args[..vals.len()].copy_from_slice(&vals);
        // SAFETY: wrappers below pass pointers derived from live references.
        check(unsafe { syscall6($n, args) })
    }};
}

pub fn read(fd: i32, buf: &mut [u8]) -> SysResult<usize> {
    sc!(nr::READ, fd, buf.as_mut_ptr(), buf.len())
}

pub fn write(fd: i32, buf: &[u8]) -> SysResult<usize> {
    sc!(nr::WRITE, fd, buf.as_ptr(), buf.len())
}

/// `path` must be NUL-terminated.
pub fn openat(dirfd: i32, path: &[u8], flags: u32, mode: u32) -> SysResult<i32> {
    sc!(nr::OPENAT, dirfd, path.as_ptr(), flags, mode).map(|f| f as i32)
}

pub fn close(fd: i32) -> SysResult<()> {
    sc!(nr::CLOSE, fd).map(|_| ())
}

pub fn lseek(fd: i32, off: i64, whence: u32) -> SysResult<u64> {
    // Offsets are passed as 32-bit values on RV32 (files are < 4 GiB).
    sc!(nr::LSEEK, fd, off as i32, whence).map(|v| v as u64)
}

pub fn dup(fd: i32) -> SysResult<i32> {
    sc!(nr::DUP, fd).map(|f| f as i32)
}

pub fn dup2(old: i32, new: i32) -> SysResult<i32> {
    if old == new {
        return fcntl(old, abi::fcntl::F_GETFD, 0).map(|_| new);
    }
    sc!(nr::DUP3, old, new, 0).map(|f| f as i32)
}

pub fn fcntl(fd: i32, cmd: u32, arg: usize) -> SysResult<usize> {
    sc!(nr::FCNTL, fd, cmd, arg)
}

pub fn pipe() -> SysResult<[i32; 2]> {
    let mut fds = [0i32; 2];
    sc!(nr::PIPE2, fds.as_mut_ptr(), 0)?;
    Ok(fds)
}

pub fn fstat(fd: i32) -> SysResult<abi::Stat> {
    let mut st = abi::Stat::default();
    sc!(nr::FSTAT, fd, &mut st as *mut abi::Stat)?;
    Ok(st)
}

pub fn fstatat(dirfd: i32, path: &[u8], flags: u32) -> SysResult<abi::Stat> {
    let mut st = abi::Stat::default();
    sc!(
        nr::NEWFSTATAT,
        dirfd,
        path.as_ptr(),
        &mut st as *mut abi::Stat,
        flags
    )?;
    Ok(st)
}

pub fn getdents64(fd: i32, buf: &mut [u8]) -> SysResult<usize> {
    sc!(nr::GETDENTS64, fd, buf.as_mut_ptr(), buf.len())
}

pub fn mkdirat(dirfd: i32, path: &[u8], mode: u32) -> SysResult<()> {
    sc!(nr::MKDIRAT, dirfd, path.as_ptr(), mode).map(|_| ())
}

pub fn unlinkat(dirfd: i32, path: &[u8], flags: u32) -> SysResult<()> {
    sc!(nr::UNLINKAT, dirfd, path.as_ptr(), flags).map(|_| ())
}

pub fn linkat(olddir: i32, old: &[u8], newdir: i32, new: &[u8]) -> SysResult<()> {
    sc!(nr::LINKAT, olddir, old.as_ptr(), newdir, new.as_ptr(), 0).map(|_| ())
}

pub fn symlinkat(target: &[u8], dirfd: i32, path: &[u8]) -> SysResult<()> {
    sc!(nr::SYMLINKAT, target.as_ptr(), dirfd, path.as_ptr()).map(|_| ())
}

pub fn readlinkat(dirfd: i32, path: &[u8], buf: &mut [u8]) -> SysResult<usize> {
    sc!(
        nr::READLINKAT,
        dirfd,
        path.as_ptr(),
        buf.as_mut_ptr(),
        buf.len()
    )
}

pub fn renameat(olddir: i32, old: &[u8], newdir: i32, new: &[u8]) -> SysResult<()> {
    sc!(nr::RENAMEAT2, olddir, old.as_ptr(), newdir, new.as_ptr(), 0).map(|_| ())
}

pub fn fchmodat(dirfd: i32, path: &[u8], mode: u32) -> SysResult<()> {
    sc!(nr::FCHMODAT, dirfd, path.as_ptr(), mode).map(|_| ())
}

pub fn fchownat(dirfd: i32, path: &[u8], uid: u32, gid: u32) -> SysResult<()> {
    sc!(nr::FCHOWNAT, dirfd, path.as_ptr(), uid, gid, 0).map(|_| ())
}

pub fn faccessat(dirfd: i32, path: &[u8], mode: u32) -> SysResult<()> {
    sc!(nr::FACCESSAT, dirfd, path.as_ptr(), mode).map(|_| ())
}

pub fn ftruncate(fd: i32, len: u64) -> SysResult<()> {
    sc!(nr::FTRUNCATE, fd, len as usize).map(|_| ())
}

pub fn chdir(path: &[u8]) -> SysResult<()> {
    sc!(nr::CHDIR, path.as_ptr()).map(|_| ())
}

pub fn getcwd(buf: &mut [u8]) -> SysResult<usize> {
    sc!(nr::GETCWD, buf.as_mut_ptr(), buf.len())
}

pub fn mount(source: &[u8], target: &[u8], fstype: &[u8], flags: u32) -> SysResult<()> {
    sc!(
        nr::MOUNT,
        source.as_ptr(),
        target.as_ptr(),
        fstype.as_ptr(),
        flags,
        0
    )
    .map(|_| ())
}

pub fn umount(target: &[u8]) -> SysResult<()> {
    sc!(nr::UMOUNT2, target.as_ptr(), 0).map(|_| ())
}

pub fn statfs(path: &[u8]) -> SysResult<abi::StatFs> {
    let mut s = abi::StatFs::default();
    sc!(nr::STATFS, path.as_ptr(), &mut s as *mut abi::StatFs)?;
    Ok(s)
}

pub fn mknodat(dirfd: i32, path: &[u8], mode: u32, dev: u32) -> SysResult<()> {
    sc!(nr::MKNODAT, dirfd, path.as_ptr(), mode, dev).map(|_| ())
}

pub fn sync() {
    let _ = sc!(nr::SYNC);
}

pub fn fsync(fd: i32) -> SysResult<()> {
    sc!(nr::FSYNC, fd).map(|_| ())
}

pub fn ioctl(fd: i32, req: u32, arg: usize) -> SysResult<usize> {
    sc!(nr::IOCTL, fd, req, arg)
}

pub fn exit(code: i32) -> ! {
    loop {
        let _ = sc!(nr::EXIT_GROUP, code);
    }
}

/// Ends the calling thread only (the process ends with its last thread).
pub fn exit_thread(code: i32) -> ! {
    loop {
        let _ = sc!(nr::EXIT, code);
    }
}

pub fn gettid() -> u32 {
    sc!(nr::GETTID).unwrap_or(0) as u32
}

pub fn tgkill(tgid: u32, tid: u32, sig: u32) -> SysResult<()> {
    sc!(nr::TGKILL, tgid, tid, sig).map(|_| ())
}

/// `FUTEX_WAIT` (private): sleeps while `*addr == val`, at most
/// `timeout` when given. Spurious returns are possible.
pub fn futex_wait(
    addr: &core::sync::atomic::AtomicU32,
    val: u32,
    timeout: Option<&abi::Timespec>,
) -> SysResult<()> {
    let ts = timeout.map_or(0, |t| t as *const _ as usize);
    let op = abi::futex::WAIT | abi::futex::PRIVATE_FLAG;
    sc!(nr::FUTEX, addr.as_ptr() as usize, op, val, ts).map(|_| ())
}

/// `FUTEX_WAKE` (private): wakes up to `n` waiters on `addr`.
pub fn futex_wake(addr: &core::sync::atomic::AtomicU32, n: u32) -> usize {
    let op = abi::futex::WAKE | abi::futex::PRIVATE_FLAG;
    sc!(nr::FUTEX, addr.as_ptr() as usize, op, n).unwrap_or(0)
}

pub fn getpid() -> u32 {
    sc!(nr::GETPID).unwrap_or(0) as u32
}

pub fn getppid() -> u32 {
    sc!(nr::GETPPID).unwrap_or(0) as u32
}

pub fn getuid() -> u32 {
    sc!(nr::GETUID).unwrap_or(0) as u32
}

pub fn getgid() -> u32 {
    sc!(nr::GETGID).unwrap_or(0) as u32
}

pub fn getegid() -> u32 {
    sc!(nr::GETEGID).unwrap_or(0) as u32
}

pub fn geteuid() -> u32 {
    sc!(nr::GETEUID).unwrap_or(0) as u32
}

pub fn setuid(uid: u32) -> SysResult<()> {
    sc!(nr::SETUID, uid).map(|_| ())
}

pub fn setgid(gid: u32) -> SysResult<()> {
    sc!(nr::SETGID, gid).map(|_| ())
}

pub fn umask(mask: u32) -> u32 {
    sc!(nr::UMASK, mask).unwrap_or(0) as u32
}

pub fn sched_yield() {
    let _ = sc!(nr::SCHED_YIELD);
}

/// `fork` (implemented as `clone(SIGCHLD)`). Returns 0 in the child.
pub fn fork() -> SysResult<u32> {
    sc!(nr::CLONE, abi::clone::SIGCHLD_ONLY, 0, 0, 0, 0).map(|p| p as u32)
}

/// `path`, `argv` and `envp` entries must be NUL-terminated; the pointer
/// arrays must end with a null pointer.
pub fn execve(path: &[u8], argv: &[*const u8], envp: &[*const u8]) -> SysResult<()> {
    sc!(nr::EXECVE, path.as_ptr(), argv.as_ptr(), envp.as_ptr()).map(|_| ())
}

/// Returns (pid, status); pid 0 with WNOHANG means nothing to report.
pub fn wait4(pid: i32, options: u32) -> SysResult<(u32, i32)> {
    let mut status = 0i32;
    let p = sc!(nr::WAIT4, pid, &mut status as *mut i32, options, 0)?;
    Ok((p as u32, status))
}

pub fn kill(pid: i32, sig: u32) -> SysResult<()> {
    sc!(nr::KILL, pid, sig).map(|_| ())
}

pub fn setpgid(pid: u32, pgid: u32) -> SysResult<()> {
    sc!(nr::SETPGID, pid, pgid).map(|_| ())
}

pub fn getpgid(pid: u32) -> SysResult<u32> {
    sc!(nr::GETPGID, pid).map(|p| p as u32)
}

pub fn setsid() -> SysResult<u32> {
    sc!(nr::SETSID).map(|p| p as u32)
}

pub fn getsid(pid: u32) -> SysResult<u32> {
    sc!(nr::GETSID, pid).map(|p| p as u32)
}

pub fn brk(addr: usize) -> usize {
    sc!(nr::BRK, addr).unwrap_or(0)
}

pub fn mmap(
    addr: usize,
    len: usize,
    prot: u32,
    flags: u32,
    fd: i32,
    off: usize,
) -> SysResult<usize> {
    sc!(nr::MMAP, addr, len, prot, flags, fd, off)
}

pub fn munmap(addr: usize, len: usize) -> SysResult<()> {
    sc!(nr::MUNMAP, addr, len).map(|_| ())
}

pub fn mprotect(addr: usize, len: usize, prot: u32) -> SysResult<()> {
    sc!(nr::MPROTECT, addr, len, prot).map(|_| ())
}

pub fn msync(addr: usize, len: usize, flags: u32) -> SysResult<()> {
    sc!(nr::MSYNC, addr, len, flags).map(|_| ())
}

pub fn madvise(addr: usize, len: usize, advice: u32) -> SysResult<()> {
    sc!(nr::MADVISE, addr, len, advice).map(|_| ())
}

pub fn nanosleep(ts: &abi::Timespec) -> SysResult<()> {
    sc!(nr::NANOSLEEP, ts as *const abi::Timespec, 0).map(|_| ())
}

pub fn clock_gettime(clock: u32) -> SysResult<abi::Timespec> {
    let mut ts = abi::Timespec::default();
    sc!(nr::CLOCK_GETTIME, clock, &mut ts as *mut abi::Timespec)?;
    Ok(ts)
}

pub fn uname() -> SysResult<abi::UtsName> {
    let mut u = abi::UtsName {
        sysname: [0; 65],
        nodename: [0; 65],
        release: [0; 65],
        version: [0; 65],
        machine: [0; 65],
        domainname: [0; 65],
    };
    sc!(nr::UNAME, &mut u as *mut abi::UtsName)?;
    Ok(u)
}

pub fn sysinfo() -> SysResult<abi::SysInfo> {
    let mut s = abi::SysInfo::default();
    sc!(nr::SYSINFO, &mut s as *mut abi::SysInfo)?;
    Ok(s)
}

pub fn times() -> SysResult<(abi::Tms, u32)> {
    let mut t = abi::Tms::default();
    let ticks = sc!(nr::TIMES, &mut t as *mut abi::Tms)?;
    Ok((t, ticks as u32))
}

pub fn reboot(cmd: u32) -> SysResult<()> {
    sc!(nr::REBOOT, abi::reboot::MAGIC1, abi::reboot::MAGIC2, cmd).map(|_| ())
}

pub fn rt_sigaction(
    sig: u32,
    act: Option<&abi::signal::SigAction>,
    old: Option<&mut abi::signal::SigAction>,
) -> SysResult<()> {
    let a = act.map_or(0, |a| a as *const _ as usize);
    let o = old.map_or(0, |o| o as *mut _ as usize);
    sc!(nr::RT_SIGACTION, sig, a, o, 4).map(|_| ())
}

pub fn rt_sigprocmask(how: u32, set: Option<u32>) -> SysResult<u32> {
    let mut old = 0u32;
    let s = set.unwrap_or(0);
    let sp = if set.is_some() {
        &s as *const u32 as usize
    } else {
        0
    };
    sc!(nr::RT_SIGPROCMASK, how, sp, &mut old as *mut u32, 4)?;
    Ok(old)
}

/// Waits for events on `fds`; `timeout_ms < 0` waits forever.
pub fn poll(fds: &mut [abi::poll::PollFd], timeout_ms: i32) -> SysResult<usize> {
    let ts;
    let tp = if timeout_ms < 0 {
        0
    } else {
        ts = abi::Timespec {
            sec: (timeout_ms / 1000) as i64,
            nsec: (timeout_ms % 1000) as i64 * 1_000_000,
        };
        &ts as *const abi::Timespec as usize
    };
    sc!(nr::PPOLL, fds.as_mut_ptr(), fds.len(), tp, 0, 0)
}

pub fn getrandom(buf: &mut [u8]) -> SysResult<usize> {
    sc!(nr::GETRANDOM, buf.as_mut_ptr(), buf.len(), 0)
}

/// Sets the modification time (`None` = now). `path` must be NUL-terminated.
pub fn utimensat(dirfd: i32, path: &[u8], mtime: Option<i64>) -> SysResult<()> {
    match mtime {
        None => sc!(nr::UTIMENSAT, dirfd, path.as_ptr(), 0, 0).map(|_| ()),
        Some(t) => {
            let ts = [
                abi::Timespec {
                    sec: 0,
                    nsec: abi::utime::UTIME_OMIT,
                },
                abi::Timespec { sec: t, nsec: 0 },
            ];
            sc!(nr::UTIMENSAT, dirfd, path.as_ptr(), ts.as_ptr(), 0).map(|_| ())
        }
    }
}

pub fn fchdir(fd: i32) -> SysResult<()> {
    sc!(nr::FCHDIR, fd).map(|_| ())
}

pub fn getrusage(who: i32) -> SysResult<abi::Rusage> {
    let mut r = abi::Rusage::default();
    sc!(nr::GETRUSAGE, who, &mut r as *mut abi::Rusage)?;
    Ok(r)
}

pub fn getrlimit(res: u32) -> SysResult<abi::rlimit::Rlimit64> {
    let mut r = abi::rlimit::Rlimit64::default();
    sc!(
        nr::PRLIMIT64,
        0,
        res,
        0,
        &mut r as *mut abi::rlimit::Rlimit64
    )?;
    Ok(r)
}

pub fn getgroups() -> SysResult<alloc::vec::Vec<u32>> {
    let mut v = alloc::vec![0u32; 64];
    let n = sc!(nr::GETGROUPS, v.len(), v.as_mut_ptr())?;
    v.truncate(n);
    Ok(v)
}

pub fn setgroups(groups: &[u32]) -> SysResult<()> {
    sc!(nr::SETGROUPS, groups.len(), groups.as_ptr()).map(|_| ())
}

/// Returns the nice value (-20..19) of the target.
pub fn getpriority(which: u32, who: u32) -> SysResult<i32> {
    sc!(nr::GETPRIORITY, which, who).map(|v| 20 - v as i32)
}

pub fn setpriority(which: u32, who: u32, nice: i32) -> SysResult<()> {
    sc!(nr::SETPRIORITY, which, who, nice).map(|_| ())
}

pub fn sethostname(name: &str) -> SysResult<()> {
    sc!(nr::SETHOSTNAME, name.as_ptr(), name.len()).map(|_| ())
}

/// Kernel log (`dmesg`); `clear` also empties it (root only).
pub fn syslog_read(clear: bool) -> SysResult<alloc::vec::Vec<u8>> {
    let mut v = alloc::vec![0u8; 16 * 1024];
    let kind = if clear {
        abi::syslog::READ_CLEAR
    } else {
        abi::syslog::READ_ALL
    };
    let n = sc!(nr::SYSLOG, kind, v.as_mut_ptr(), v.len())?;
    v.truncate(n);
    Ok(v)
}

pub fn syslog_clear() -> SysResult<()> {
    sc!(nr::SYSLOG, abi::syslog::CLEAR, 0, 0).map(|_| ())
}

pub fn clock_settime(clock: u32, ts: &abi::Timespec) -> SysResult<()> {
    sc!(nr::CLOCK_SETTIME, clock, ts as *const abi::Timespec).map(|_| ())
}
