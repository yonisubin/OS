//! The Rux32 kernel/user ABI, shared by the kernel and the user library.
//!
//! Numbers follow Linux `asm-generic` (see docs/SYSCALLS.md). Structure
//! layouts are Rux32's own (32-bit friendly) and documented in docs/ABI.md.

#![no_std]

pub mod nr {
    pub const GETCWD: usize = 17;
    pub const DUP: usize = 23;
    pub const DUP3: usize = 24;
    pub const FCNTL: usize = 25;
    pub const IOCTL: usize = 29;
    pub const MKNODAT: usize = 33;
    pub const MKDIRAT: usize = 34;
    pub const UNLINKAT: usize = 35;
    pub const SYMLINKAT: usize = 36;
    pub const LINKAT: usize = 37;
    pub const UMOUNT2: usize = 39;
    pub const MOUNT: usize = 40;
    pub const STATFS: usize = 43;
    pub const FTRUNCATE: usize = 46;
    pub const FACCESSAT: usize = 48;
    pub const CHDIR: usize = 49;
    pub const FCHDIR: usize = 50;
    pub const FCHMODAT: usize = 53;
    pub const FCHOWNAT: usize = 54;
    pub const OPENAT: usize = 56;
    pub const CLOSE: usize = 57;
    pub const PIPE2: usize = 59;
    pub const GETDENTS64: usize = 61;
    pub const LSEEK: usize = 62;
    pub const READ: usize = 63;
    pub const WRITE: usize = 64;
    pub const READV: usize = 65;
    pub const WRITEV: usize = 66;
    pub const PSELECT6: usize = 72;
    pub const PPOLL: usize = 73;
    pub const READLINKAT: usize = 78;
    pub const NEWFSTATAT: usize = 79;
    pub const FSTAT: usize = 80;
    pub const SYNC: usize = 81;
    pub const FSYNC: usize = 82;
    pub const FDATASYNC: usize = 83;
    pub const UTIMENSAT: usize = 88;
    pub const EXIT: usize = 93;
    pub const EXIT_GROUP: usize = 94;
    pub const SET_TID_ADDRESS: usize = 96;
    pub const FUTEX: usize = 98;
    pub const NANOSLEEP: usize = 101;
    pub const CLOCK_SETTIME: usize = 112;
    pub const CLOCK_GETTIME: usize = 113;
    pub const SYSLOG: usize = 116;
    pub const SCHED_YIELD: usize = 124;
    pub const KILL: usize = 129;
    pub const TKILL: usize = 130;
    pub const TGKILL: usize = 131;
    pub const RT_SIGACTION: usize = 134;
    pub const RT_SIGPROCMASK: usize = 135;
    pub const RT_SIGRETURN: usize = 139;
    pub const SETPRIORITY: usize = 140;
    pub const GETPRIORITY: usize = 141;
    pub const REBOOT: usize = 142;
    pub const SETGID: usize = 144;
    pub const SETUID: usize = 146;
    pub const TIMES: usize = 153;
    pub const SETPGID: usize = 154;
    pub const GETPGID: usize = 155;
    pub const GETSID: usize = 156;
    pub const SETSID: usize = 157;
    pub const GETGROUPS: usize = 158;
    pub const SETGROUPS: usize = 159;
    pub const UNAME: usize = 160;
    pub const SETHOSTNAME: usize = 161;
    pub const GETRUSAGE: usize = 165;
    pub const UMASK: usize = 166;
    pub const GETTIMEOFDAY: usize = 169;
    pub const GETPID: usize = 172;
    pub const GETPPID: usize = 173;
    pub const GETUID: usize = 174;
    pub const GETEUID: usize = 175;
    pub const GETGID: usize = 176;
    pub const GETEGID: usize = 177;
    pub const GETTID: usize = 178;
    pub const SYSINFO: usize = 179;
    pub const SOCKET: usize = 198;
    pub const SOCKETPAIR: usize = 199;
    pub const BIND: usize = 200;
    pub const LISTEN: usize = 201;
    pub const ACCEPT: usize = 202;
    pub const CONNECT: usize = 203;
    pub const GETSOCKNAME: usize = 204;
    pub const GETPEERNAME: usize = 205;
    pub const SENDTO: usize = 206;
    pub const RECVFROM: usize = 207;
    pub const SETSOCKOPT: usize = 208;
    pub const GETSOCKOPT: usize = 209;
    pub const SHUTDOWN: usize = 210;
    pub const SENDMSG: usize = 211;
    pub const RECVMSG: usize = 212;
    pub const BRK: usize = 214;
    pub const MUNMAP: usize = 215;
    pub const CLONE: usize = 220;
    pub const EXECVE: usize = 221;
    pub const MMAP: usize = 222;
    pub const MPROTECT: usize = 226;
    pub const MSYNC: usize = 227;
    pub const MADVISE: usize = 233;
    pub const ACCEPT4: usize = 242;
    pub const WAIT4: usize = 260;
    pub const PRLIMIT64: usize = 261;
    pub const RENAMEAT2: usize = 276;
    pub const GETRANDOM: usize = 278;
    pub const MEMFD_CREATE: usize = 279;
}

/// Error numbers (returned negated in a0).
pub mod errno {
    pub const EPERM: i32 = 1;
    pub const ENOENT: i32 = 2;
    pub const ESRCH: i32 = 3;
    pub const EINTR: i32 = 4;
    pub const EIO: i32 = 5;
    pub const ENXIO: i32 = 6;
    pub const E2BIG: i32 = 7;
    pub const ENOEXEC: i32 = 8;
    pub const EBADF: i32 = 9;
    pub const ECHILD: i32 = 10;
    pub const EAGAIN: i32 = 11;
    pub const ENOMEM: i32 = 12;
    pub const EACCES: i32 = 13;
    pub const EFAULT: i32 = 14;
    pub const EBUSY: i32 = 16;
    pub const EEXIST: i32 = 17;
    pub const EXDEV: i32 = 18;
    pub const ENODEV: i32 = 19;
    pub const ENOTDIR: i32 = 20;
    pub const EISDIR: i32 = 21;
    pub const EINVAL: i32 = 22;
    pub const ENFILE: i32 = 23;
    pub const EMFILE: i32 = 24;
    pub const ENOTTY: i32 = 25;
    pub const EFBIG: i32 = 27;
    pub const ENOSPC: i32 = 28;
    pub const ESPIPE: i32 = 29;
    pub const EROFS: i32 = 30;
    pub const EMLINK: i32 = 31;
    pub const EPIPE: i32 = 32;
    pub const ERANGE: i32 = 34;
    pub const ENAMETOOLONG: i32 = 36;
    pub const ENOSYS: i32 = 38;
    pub const ENOTEMPTY: i32 = 39;
    pub const ELOOP: i32 = 40;
    pub const ENOTSOCK: i32 = 88;
    pub const EDESTADDRREQ: i32 = 89;
    pub const EMSGSIZE: i32 = 90;
    pub const EPROTOTYPE: i32 = 91;
    pub const ENOPROTOOPT: i32 = 92;
    pub const EPROTONOSUPPORT: i32 = 93;
    pub const EOPNOTSUPP: i32 = 95;
    pub const EAFNOSUPPORT: i32 = 97;
    pub const EADDRINUSE: i32 = 98;
    pub const EADDRNOTAVAIL: i32 = 99;
    pub const ENETDOWN: i32 = 100;
    pub const ENETUNREACH: i32 = 101;
    pub const ECONNABORTED: i32 = 103;
    pub const ECONNRESET: i32 = 104;
    pub const ENOBUFS: i32 = 105;
    pub const EISCONN: i32 = 106;
    pub const ENOTCONN: i32 = 107;
    pub const ETIMEDOUT: i32 = 110;
    pub const ECONNREFUSED: i32 = 111;
    pub const EHOSTUNREACH: i32 = 113;
    pub const EALREADY: i32 = 114;
    pub const EINPROGRESS: i32 = 115;

    /// Short description, as printed by `strerror`.
    pub fn describe(e: i32) -> &'static str {
        match e {
            EPERM => "Operation not permitted",
            ENOENT => "No such file or directory",
            ESRCH => "No such process",
            EINTR => "Interrupted system call",
            EIO => "I/O error",
            ENXIO => "No such device or address",
            E2BIG => "Argument list too long",
            ENOEXEC => "Exec format error",
            EBADF => "Bad file descriptor",
            ECHILD => "No child processes",
            EAGAIN => "Resource temporarily unavailable",
            ENOMEM => "Out of memory",
            EACCES => "Permission denied",
            EFAULT => "Bad address",
            EBUSY => "Device or resource busy",
            EEXIST => "File exists",
            EXDEV => "Cross-device link",
            ENODEV => "No such device",
            ENOTDIR => "Not a directory",
            EISDIR => "Is a directory",
            EINVAL => "Invalid argument",
            ENFILE => "Too many open files in system",
            EMFILE => "Too many open files",
            ENOTTY => "Not a terminal",
            EFBIG => "File too large",
            ENOSPC => "No space left on device",
            ESPIPE => "Illegal seek",
            EROFS => "Read-only file system",
            EMLINK => "Too many links",
            EPIPE => "Broken pipe",
            ERANGE => "Result out of range",
            ENAMETOOLONG => "File name too long",
            ENOSYS => "Function not implemented",
            ENOTEMPTY => "Directory not empty",
            ELOOP => "Too many levels of symbolic links",
            ENOTSOCK => "Socket operation on non-socket",
            EDESTADDRREQ => "Destination address required",
            EMSGSIZE => "Message too long",
            EPROTOTYPE => "Protocol wrong type for socket",
            ENOPROTOOPT => "Protocol not available",
            EPROTONOSUPPORT => "Protocol not supported",
            EOPNOTSUPP => "Operation not supported",
            EAFNOSUPPORT => "Address family not supported by protocol",
            EADDRINUSE => "Address already in use",
            EADDRNOTAVAIL => "Cannot assign requested address",
            ENETDOWN => "Network is down",
            ENETUNREACH => "Network is unreachable",
            ECONNABORTED => "Software caused connection abort",
            ECONNRESET => "Connection reset by peer",
            ENOBUFS => "No buffer space available",
            EISCONN => "Transport endpoint is already connected",
            ENOTCONN => "Transport endpoint is not connected",
            ETIMEDOUT => "Connection timed out",
            ECONNREFUSED => "Connection refused",
            EHOSTUNREACH => "No route to host",
            EALREADY => "Operation already in progress",
            EINPROGRESS => "Operation now in progress",
            _ => "Unknown error",
        }
    }
}

pub mod fcntl {
    pub const O_RDONLY: u32 = 0;
    pub const O_WRONLY: u32 = 1;
    pub const O_RDWR: u32 = 2;
    pub const O_ACCMODE: u32 = 3;
    pub const O_CREAT: u32 = 0o100;
    pub const O_EXCL: u32 = 0o200;
    pub const O_NOCTTY: u32 = 0o400;
    pub const O_TRUNC: u32 = 0o1000;
    pub const O_APPEND: u32 = 0o2000;
    pub const O_NONBLOCK: u32 = 0o4000;
    pub const O_DIRECTORY: u32 = 0o200000;
    pub const O_NOFOLLOW: u32 = 0o400000;
    pub const O_CLOEXEC: u32 = 0o2000000;

    pub const AT_FDCWD: i32 = -100;
    pub const AT_SYMLINK_NOFOLLOW: u32 = 0x100;
    pub const AT_REMOVEDIR: u32 = 0x200;

    pub const F_DUPFD: u32 = 0;
    pub const F_GETFD: u32 = 1;
    pub const F_SETFD: u32 = 2;
    pub const F_GETFL: u32 = 3;
    pub const F_SETFL: u32 = 4;
    pub const FD_CLOEXEC: u32 = 1;

    pub const SEEK_SET: u32 = 0;
    pub const SEEK_CUR: u32 = 1;
    pub const SEEK_END: u32 = 2;

    pub const R_OK: u32 = 4;
    pub const W_OK: u32 = 2;
    pub const X_OK: u32 = 1;
    pub const F_OK: u32 = 0;
}

/// File mode bits.
pub mod mode {
    pub const S_IFMT: u32 = 0o170000;
    pub const S_IFSOCK: u32 = 0o140000;
    pub const S_IFLNK: u32 = 0o120000;
    pub const S_IFREG: u32 = 0o100000;
    pub const S_IFBLK: u32 = 0o060000;
    pub const S_IFDIR: u32 = 0o040000;
    pub const S_IFCHR: u32 = 0o020000;
    pub const S_IFIFO: u32 = 0o010000;
    pub const S_ISUID: u32 = 0o4000;
    pub const S_ISGID: u32 = 0o2000;
    pub const S_ISVTX: u32 = 0o1000;
}

/// `struct stat` as returned by `fstat`/`newfstatat`.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct Stat {
    pub dev: u32,
    pub ino: u32,
    pub mode: u32,
    pub nlink: u32,
    pub uid: u32,
    pub gid: u32,
    pub rdev: u32,
    pub size: u64,
    pub blksize: u32,
    pub blocks: u32,
    pub atime: i64,
    pub mtime: i64,
    pub ctime: i64,
}

/// File system statistics (`statfs`).
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct StatFs {
    pub block_size: u32,
    pub blocks: u32,
    pub free_blocks: u32,
    pub files: u32,
    pub free_files: u32,
}

/// Directory entry types (`d_type`).
pub mod dt {
    pub const UNKNOWN: u8 = 0;
    pub const FIFO: u8 = 1;
    pub const CHR: u8 = 2;
    pub const DIR: u8 = 4;
    pub const BLK: u8 = 6;
    pub const REG: u8 = 8;
    pub const LNK: u8 = 10;
}

/// Header of a `getdents64` record; the NUL-terminated name follows.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Dirent64Header {
    pub ino: u64,
    pub off: i64,
    pub reclen: u16,
    pub kind: u8,
}
pub const DIRENT64_NAME_OFFSET: usize = 19;

pub mod signal {
    pub const SIGHUP: u32 = 1;
    pub const SIGINT: u32 = 2;
    pub const SIGQUIT: u32 = 3;
    pub const SIGILL: u32 = 4;
    pub const SIGTRAP: u32 = 5;
    pub const SIGABRT: u32 = 6;
    pub const SIGBUS: u32 = 7;
    pub const SIGFPE: u32 = 8;
    pub const SIGKILL: u32 = 9;
    pub const SIGUSR1: u32 = 10;
    pub const SIGSEGV: u32 = 11;
    pub const SIGUSR2: u32 = 12;
    pub const SIGPIPE: u32 = 13;
    pub const SIGALRM: u32 = 14;
    pub const SIGTERM: u32 = 15;
    pub const SIGCHLD: u32 = 17;
    pub const SIGCONT: u32 = 18;
    pub const SIGSTOP: u32 = 19;
    pub const SIGTSTP: u32 = 20;
    pub const SIGTTIN: u32 = 21;
    pub const SIGTTOU: u32 = 22;
    pub const SIGWINCH: u32 = 28;
    pub const NSIG: u32 = 32;

    pub const SIG_DFL: usize = 0;
    pub const SIG_IGN: usize = 1;

    pub const SA_NOCLDSTOP: u32 = 1;
    pub const SA_SIGINFO: u32 = 4;
    pub const SA_ONSTACK: u32 = 0x0800_0000;
    pub const SA_RESTART: u32 = 0x1000_0000;
    pub const SA_NODEFER: u32 = 0x4000_0000;
    pub const SA_RESETHAND: u32 = 0x8000_0000;
    pub const SA_RESTORER: u32 = 0x0400_0000;

    pub const SIG_BLOCK: u32 = 0;
    pub const SIG_UNBLOCK: u32 = 1;
    pub const SIG_SETMASK: u32 = 2;

    /// `struct sigaction` (kernel layout).
    #[repr(C)]
    #[derive(Debug, Default, Clone, Copy)]
    pub struct SigAction {
        pub handler: usize,
        pub flags: u32,
        pub restorer: usize,
        pub mask: u32,
    }

    /// Short names, as used by `kill -l` and `trap` (without "SIG").
    pub const ABBREV: &[(u32, &str)] = &[
        (SIGHUP, "HUP"),
        (SIGINT, "INT"),
        (SIGQUIT, "QUIT"),
        (SIGILL, "ILL"),
        (SIGTRAP, "TRAP"),
        (SIGABRT, "ABRT"),
        (SIGBUS, "BUS"),
        (SIGFPE, "FPE"),
        (SIGKILL, "KILL"),
        (SIGUSR1, "USR1"),
        (SIGSEGV, "SEGV"),
        (SIGUSR2, "USR2"),
        (SIGPIPE, "PIPE"),
        (SIGALRM, "ALRM"),
        (SIGTERM, "TERM"),
        (SIGCHLD, "CHLD"),
        (SIGCONT, "CONT"),
        (SIGSTOP, "STOP"),
        (SIGTSTP, "TSTP"),
        (SIGTTIN, "TTIN"),
        (SIGTTOU, "TTOU"),
        (SIGWINCH, "WINCH"),
    ];

    /// Parses a signal number or name (`TERM`, `SIGTERM`, `term`, `15`).
    pub fn from_name(s: &str) -> Option<u32> {
        if let Ok(n) = s.parse::<u32>() {
            return (n < 32).then_some(n);
        }
        let mut buf = [0u8; 8];
        let up = s
            .strip_prefix("SIG")
            .or_else(|| s.strip_prefix("sig"))
            .unwrap_or(s);
        if up.len() > buf.len() {
            return None;
        }
        for (i, b) in up.bytes().enumerate() {
            buf[i] = b.to_ascii_uppercase();
        }
        let up = core::str::from_utf8(&buf[..up.len()]).ok()?;
        ABBREV.iter().find(|(_, n)| *n == up).map(|(s, _)| *s)
    }

    pub fn abbrev(sig: u32) -> &'static str {
        ABBREV
            .iter()
            .find(|(s, _)| *s == sig)
            .map_or("?", |(_, n)| n)
    }

    pub fn name(sig: u32) -> &'static str {
        match sig {
            SIGHUP => "Hangup",
            SIGINT => "Interrupt",
            SIGQUIT => "Quit",
            SIGILL => "Illegal instruction",
            SIGTRAP => "Trace/breakpoint trap",
            SIGABRT => "Aborted",
            SIGBUS => "Bus error",
            SIGFPE => "Floating point exception",
            SIGKILL => "Killed",
            SIGUSR1 => "User defined signal 1",
            SIGSEGV => "Segmentation fault",
            SIGUSR2 => "User defined signal 2",
            SIGPIPE => "Broken pipe",
            SIGALRM => "Alarm clock",
            SIGTERM => "Terminated",
            SIGCHLD => "Child exited",
            SIGCONT => "Continued",
            SIGSTOP => "Stopped (signal)",
            SIGTSTP => "Stopped",
            SIGTTIN => "Stopped (tty input)",
            SIGTTOU => "Stopped (tty output)",
            SIGWINCH => "Window changed",
            _ => "Unknown signal",
        }
    }
}

pub mod wait {
    pub const WNOHANG: u32 = 1;
    pub const WUNTRACED: u32 = 2;
    pub const WCONTINUED: u32 = 8;

    pub fn exited(code: i32) -> i32 {
        (code & 0xff) << 8
    }
    pub fn signaled(sig: u32) -> i32 {
        (sig & 0x7f) as i32
    }
    pub fn stopped(sig: u32) -> i32 {
        ((sig as i32) << 8) | 0x7f
    }
    pub const CONTINUED: i32 = 0xffff;

    pub fn if_exited(s: i32) -> bool {
        s & 0x7f == 0
    }
    pub fn exit_status(s: i32) -> i32 {
        (s >> 8) & 0xff
    }
    pub fn if_signaled(s: i32) -> bool {
        ((s & 0x7f) + 1) as i8 >> 1 > 0
    }
    pub fn term_sig(s: i32) -> u32 {
        (s & 0x7f) as u32
    }
    pub fn if_stopped(s: i32) -> bool {
        s & 0xff == 0x7f
    }
    pub fn stop_sig(s: i32) -> u32 {
        ((s >> 8) & 0xff) as u32
    }
}

pub mod clone {
    /// Fork semantics: `flags == SIGCHLD`.
    pub const SIGCHLD_ONLY: usize = 17;
    pub const CLONE_VM: usize = 0x100;
    pub const CLONE_FS: usize = 0x200;
    pub const CLONE_FILES: usize = 0x400;
    pub const CLONE_SIGHAND: usize = 0x800;
    pub const CLONE_THREAD: usize = 0x10000;
    pub const CLONE_SYSVSEM: usize = 0x40000;
    pub const CLONE_SETTLS: usize = 0x80000;
    pub const CLONE_PARENT_SETTID: usize = 0x100000;
    pub const CLONE_CHILD_CLEARTID: usize = 0x200000;
    pub const CLONE_CHILD_SETTID: usize = 0x1000000;
    /// What a thread must share; other combinations are refused.
    pub const THREAD_FLAGS: usize =
        CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD;
}

pub mod futex {
    pub const WAIT: u32 = 0;
    pub const WAKE: u32 = 1;
    pub const PRIVATE_FLAG: u32 = 128;
    pub const CLOCK_REALTIME: u32 = 256;
}

pub mod mman {
    pub const PROT_NONE: u32 = 0;
    pub const PROT_READ: u32 = 1;
    pub const PROT_WRITE: u32 = 2;
    pub const PROT_EXEC: u32 = 4;
    pub const MAP_SHARED: u32 = 1;
    pub const MAP_PRIVATE: u32 = 2;
    pub const MAP_FIXED: u32 = 0x10;
    pub const MAP_ANONYMOUS: u32 = 0x20;
    pub const MAP_FAILED: usize = usize::MAX;
    pub const MS_ASYNC: u32 = 1;
    pub const MS_INVALIDATE: u32 = 2;
    pub const MS_SYNC: u32 = 4;
    pub const MADV_NORMAL: u32 = 0;
    pub const MADV_DONTNEED: u32 = 4;
}

pub mod reboot {
    pub const MAGIC1: u32 = 0xfee1_dead;
    pub const MAGIC2: u32 = 672_274_793;
    pub const CMD_RESTART: u32 = 0x0123_4567;
    pub const CMD_POWER_OFF: u32 = 0x4321_fedc;
    pub const CMD_HALT: u32 = 0xcdef_0123;
}

pub mod ioctl {
    pub const TCGETS: u32 = 0x5401;
    pub const TCSETS: u32 = 0x5402;
    pub const TCSETSW: u32 = 0x5403;
    pub const TCSETSF: u32 = 0x5404;
    pub const TIOCSCTTY: u32 = 0x540e;
    pub const TIOCGPGRP: u32 = 0x540f;
    pub const TIOCSPGRP: u32 = 0x5410;
    pub const TIOCGWINSZ: u32 = 0x5413;
    pub const TIOCSWINSZ: u32 = 0x5414;
    /// Number of a pty master's slave (`/dev/pts/N`).
    pub const TIOCGPTN: u32 = 0x8004_5430;
    /// Locks or unlocks a pty slave (accepted, no effect).
    pub const TIOCSPTLCK: u32 = 0x4004_5431;
}

/// Terminal attributes (subset of POSIX `termios`).
pub mod termios {
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Termios {
        pub iflag: u32,
        pub oflag: u32,
        pub cflag: u32,
        pub lflag: u32,
        pub line: u8,
        pub cc: [u8; 19],
    }

    // c_iflag
    pub const ICRNL: u32 = 0o400;
    pub const IXON: u32 = 0o2000;
    // c_oflag
    pub const OPOST: u32 = 0o1;
    pub const ONLCR: u32 = 0o4;
    // c_lflag
    pub const ISIG: u32 = 0o1;
    pub const ICANON: u32 = 0o2;
    pub const ECHO: u32 = 0o10;
    pub const ECHOE: u32 = 0o20;
    pub const ECHOK: u32 = 0o40;
    pub const ECHOCTL: u32 = 0o1000;
    pub const IEXTEN: u32 = 0o100000;
    // c_cc indices
    pub const VINTR: usize = 0;
    pub const VQUIT: usize = 1;
    pub const VERASE: usize = 2;
    pub const VKILL: usize = 3;
    pub const VEOF: usize = 4;
    pub const VTIME: usize = 5;
    pub const VMIN: usize = 6;
    pub const VSUSP: usize = 10;
    pub const VWERASE: usize = 14;

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct WinSize {
        pub rows: u16,
        pub cols: u16,
        pub xpixel: u16,
        pub ypixel: u16,
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Timespec {
    pub sec: i64,
    pub nsec: i64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Timeval {
    pub sec: i64,
    pub usec: i64,
}

pub mod clock {
    pub const REALTIME: u32 = 0;
    pub const MONOTONIC: u32 = 1;
}

/// `struct utsname`: six 65-byte fields.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct UtsName {
    pub sysname: [u8; 65],
    pub nodename: [u8; 65],
    pub release: [u8; 65],
    pub version: [u8; 65],
    pub machine: [u8; 65],
    pub domainname: [u8; 65],
}

/// Subset of `struct sysinfo`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct SysInfo {
    pub uptime: u32,
    pub totalram: u32,
    pub freeram: u32,
    pub procs: u32,
    pub mem_unit: u32,
}

/// `struct tms` for `times`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Tms {
    pub utime: u32,
    pub stime: u32,
    pub cutime: u32,
    pub cstime: u32,
}

/// Auxiliary vector keys.
pub mod auxv {
    pub const AT_NULL: usize = 0;
    pub const AT_PHDR: usize = 3;
    pub const AT_PHENT: usize = 4;
    pub const AT_PHNUM: usize = 5;
    pub const AT_PAGESZ: usize = 6;
    pub const AT_ENTRY: usize = 9;
    pub const AT_UID: usize = 11;
    pub const AT_GID: usize = 13;
    pub const AT_HWCAP: usize = 16;
}

/// Mount flags.
pub mod mount {
    pub const MS_RDONLY: u32 = 1;
}

/// `poll`/`ppoll` events and `struct pollfd`.
pub mod poll {
    pub const POLLIN: u16 = 0x1;
    pub const POLLPRI: u16 = 0x2;
    pub const POLLOUT: u16 = 0x4;
    pub const POLLERR: u16 = 0x8;
    pub const POLLHUP: u16 = 0x10;
    pub const POLLNVAL: u16 = 0x20;
    pub const POLLRDHUP: u16 = 0x2000;

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct PollFd {
        pub fd: i32,
        pub events: u16,
        pub revents: u16,
    }
}

/// `struct rusage` (time fields are 64-bit, as on rv32 Linux).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct Rusage {
    pub utime: Timeval,
    pub stime: Timeval,
    pub maxrss: i32,
    pub rest: [i32; 13],
}

pub mod rusage {
    pub const SELF: i32 = 0;
    pub const CHILDREN: i32 = -1;
}

/// Resource limits for `prlimit64`.
pub mod rlimit {
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Rlimit64 {
        pub cur: u64,
        pub max: u64,
    }
    pub const INFINITY: u64 = u64::MAX;
    pub const CPU: u32 = 0;
    pub const FSIZE: u32 = 1;
    pub const DATA: u32 = 2;
    pub const STACK: u32 = 3;
    pub const CORE: u32 = 4;
    pub const NPROC: u32 = 6;
    pub const NOFILE: u32 = 7;
    pub const AS: u32 = 9;
    pub const NLIMITS: u32 = 16;
}

/// `utimensat` special nanosecond values and flags.
pub mod utime {
    pub const UTIME_NOW: i64 = (1 << 30) - 1;
    pub const UTIME_OMIT: i64 = (1 << 30) - 2;
}

/// `syslog` actions.
pub mod syslog {
    pub const READ_ALL: u32 = 3;
    pub const READ_CLEAR: u32 = 4;
    pub const CLEAR: u32 = 5;
    pub const SIZE_UNREAD: u32 = 9;
    pub const SIZE_BUFFER: u32 = 10;
}

/// `getpriority`/`setpriority` targets.
pub mod prio {
    pub const PROCESS: u32 = 0;
    pub const PGRP: u32 = 1;
    pub const USER: u32 = 2;
}

/// Sockets: address families, types, options and address structures.
pub mod net {
    pub const AF_UNSPEC: u16 = 0;
    pub const AF_UNIX: u16 = 1;
    pub const AF_INET: u16 = 2;

    pub const SOCK_STREAM: u32 = 1;
    pub const SOCK_DGRAM: u32 = 2;
    pub const SOCK_RAW: u32 = 3;
    pub const SOCK_TYPE_MASK: u32 = 0xf;
    pub const SOCK_NONBLOCK: u32 = 0o4000;
    pub const SOCK_CLOEXEC: u32 = 0o2000000;

    pub const IPPROTO_IP: u32 = 0;
    pub const IPPROTO_ICMP: u32 = 1;
    pub const IPPROTO_TCP: u32 = 6;
    pub const IPPROTO_UDP: u32 = 17;

    pub const SOL_SOCKET: u32 = 1;
    pub const SO_REUSEADDR: u32 = 2;
    pub const SO_TYPE: u32 = 3;
    pub const SO_ERROR: u32 = 4;
    pub const SO_BROADCAST: u32 = 6;
    pub const SO_SNDBUF: u32 = 7;
    pub const SO_RCVBUF: u32 = 8;
    pub const SO_KEEPALIVE: u32 = 9;
    pub const SO_PEERCRED: u32 = 17;
    pub const SO_LINGER: u32 = 13;
    pub const SO_BINDTODEVICE: u32 = 25;
    pub const SO_RCVTIMEO: u32 = 20;
    pub const SO_SNDTIMEO: u32 = 21;
    pub const SO_ACCEPTCONN: u32 = 30;
    pub const TCP_NODELAY: u32 = 1;

    pub const MSG_OOB: u32 = 1;
    pub const MSG_PEEK: u32 = 2;
    pub const MSG_TRUNC: u32 = 0x20;
    pub const MSG_DONTWAIT: u32 = 0x40;
    pub const MSG_WAITALL: u32 = 0x100;
    pub const MSG_NOSIGNAL: u32 = 0x4000;

    pub const SHUT_RD: u32 = 0;
    pub const SHUT_WR: u32 = 1;
    pub const SHUT_RDWR: u32 = 2;

    pub const SCM_RIGHTS: u32 = 1;

    /// `struct sockaddr_un`.
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct SockAddrUn {
        pub family: u16,
        pub path: [u8; 108],
    }

    /// `struct sockaddr_in` (port and address in network byte order).
    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct SockAddrIn {
        pub family: u16,
        pub port: u16,
        pub addr: [u8; 4],
        pub zero: [u8; 8],
    }

    /// `struct msghdr` (32-bit layout).
    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct MsgHdr {
        pub name: usize,
        pub namelen: u32,
        pub iov: usize,
        pub iovlen: usize,
        pub control: usize,
        pub controllen: usize,
        pub flags: u32,
    }

    /// `struct cmsghdr` header (followed by data, 4-byte aligned).
    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct CmsgHdr {
        pub len: usize,
        pub level: u32,
        pub kind: u32,
    }

    // Interface and routing ioctls (on any socket).
    pub const SIOCADDRT: u32 = 0x890b;
    pub const SIOCDELRT: u32 = 0x890c;
    pub const SIOCGIFCONF: u32 = 0x8912;
    pub const SIOCGIFFLAGS: u32 = 0x8913;
    pub const SIOCSIFFLAGS: u32 = 0x8914;
    pub const SIOCGIFADDR: u32 = 0x8915;
    pub const SIOCSIFADDR: u32 = 0x8916;
    pub const SIOCGIFNETMASK: u32 = 0x891b;
    pub const SIOCSIFNETMASK: u32 = 0x891c;
    pub const SIOCGIFMTU: u32 = 0x8921;
    pub const SIOCGIFHWADDR: u32 = 0x8927;
    pub const SIOCGIFINDEX: u32 = 0x8933;
    /// Rux32: add (arg != 0 in `IfReq` data[0]) or flush the ARP entry
    /// in a `RtEntry` (dst = address, gw = ignored).
    pub const SIOCDARP: u32 = 0x8953;

    pub const IFF_UP: u16 = 0x1;
    pub const IFF_BROADCAST: u16 = 0x2;
    pub const IFF_LOOPBACK: u16 = 0x8;
    pub const IFF_RUNNING: u16 = 0x40;

    pub const RTF_UP: u16 = 0x1;
    pub const RTF_GATEWAY: u16 = 0x2;
    pub const RTF_HOST: u16 = 0x4;

    /// `struct ifreq`: an interface name and a 16-byte union (a
    /// `sockaddr_in`, flags as i16, an MTU or index as i32, or a hardware
    /// address as family + 6 bytes).
    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct IfReq {
        pub name: [u8; 16],
        pub data: [u8; 16],
    }

    /// `struct ifconf`.
    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct IfConf {
        pub len: i32,
        pub buf: usize,
    }

    /// A route for SIOCADDRT/SIOCDELRT (Rux32's simplified `rtentry`).
    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct RtEntry {
        pub dst: [u8; 4],
        pub mask: [u8; 4],
        pub gw: [u8; 4],
        pub flags: u16,
        pub metric: u16,
        /// Interface name (empty: chosen by the gateway's route).
        pub dev: [u8; 16],
    }

    /// `struct ucred` (SO_PEERCRED).
    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct Ucred {
        pub pid: u32,
        pub uid: u32,
        pub gid: u32,
    }

    /// `struct linger`.
    #[repr(C)]
    #[derive(Clone, Copy, Default, Debug)]
    pub struct Linger {
        pub onoff: i32,
        pub linger: i32,
    }
}

/// Framebuffer device (`/dev/fb0`). Pixels are 32-bit `0x00RRGGBB`, rows
/// `stride` bytes apart; `mmap(MAP_SHARED)` maps them. Changes become
/// visible after `FBIO_FLUSH`. See docs/GUI.md.
pub mod fb {
    /// Fills an [`FbInfo`].
    pub const FBIO_GET_INFO: u32 = 0x4680;
    /// Shows the [`FbRect`] the argument points to.
    pub const FBIO_FLUSH: u32 = 0x4681;
    /// Sets the hardware cursor image from a [`FbCursorImage`] (a width of
    /// 0 hides the cursor).
    pub const FBIO_CURSOR_IMAGE: u32 = 0x4682;
    /// Moves the hardware cursor (argument: [`FbPoint`]).
    pub const FBIO_CURSOR_MOVE: u32 = 0x4683;
    /// Largest cursor image (the virtio GPU's fixed size).
    pub const CURSOR_MAX: u32 = 64;

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct FbInfo {
        pub width: u32,
        pub height: u32,
        /// Bytes per row.
        pub stride: u32,
        pub bits_per_pixel: u32,
        /// Bytes to map.
        pub size: u32,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct FbRect {
        pub x: u32,
        pub y: u32,
        pub w: u32,
        pub h: u32,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct FbPoint {
        pub x: u32,
        pub y: u32,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct FbCursorImage {
        pub width: u32,
        pub height: u32,
        pub hot_x: u32,
        pub hot_y: u32,
        /// User address of `width * height` pixels, `0xAARRGGBB`.
        pub pixels: usize,
    }
}

/// Input devices (`/dev/input/event*`), Linux evdev compatible.
pub mod input {
    /// One event as read from an event device (16 bytes).
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct InputEvent {
        pub sec: u32,
        pub usec: u32,
        pub kind: u16,
        pub code: u16,
        pub value: i32,
    }

    /// Range of an absolute axis (`EVIOCGABS`).
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct AbsInfo {
        pub value: i32,
        pub minimum: i32,
        pub maximum: i32,
        pub fuzz: i32,
        pub flat: i32,
        pub resolution: i32,
    }

    pub const EV_SYN: u16 = 0x00;
    pub const EV_KEY: u16 = 0x01;
    pub const EV_REL: u16 = 0x02;
    pub const EV_ABS: u16 = 0x03;
    pub const SYN_REPORT: u16 = 0;
    pub const REL_X: u16 = 0;
    pub const REL_Y: u16 = 1;
    pub const REL_WHEEL: u16 = 8;
    pub const ABS_X: u16 = 0;
    pub const ABS_Y: u16 = 1;
    pub const BTN_LEFT: u16 = 0x110;
    pub const BTN_RIGHT: u16 = 0x111;
    pub const BTN_MIDDLE: u16 = 0x112;
    pub const BTN_TOUCH: u16 = 0x14a;

    /// `EVIOCGNAME(len)`: device name.
    pub const fn eviocgname(len: u32) -> u32 {
        (2 << 30) | (len << 16) | (0x45 << 8) | 0x06
    }
    /// `EVIOCGABS(axis)`: [`AbsInfo`] of an absolute axis.
    pub const fn eviocgabs(axis: u32) -> u32 {
        (2 << 30) | (24 << 16) | (0x45 << 8) | (0x40 + axis)
    }

    /// Linux key codes (`linux/input-event-codes.h`).
    pub mod key {
        pub const ESC: u16 = 1;
        pub const N1: u16 = 2;
        pub const N0: u16 = 11;
        pub const MINUS: u16 = 12;
        pub const EQUAL: u16 = 13;
        pub const BACKSPACE: u16 = 14;
        pub const TAB: u16 = 15;
        pub const Q: u16 = 16;
        pub const LEFTBRACE: u16 = 26;
        pub const RIGHTBRACE: u16 = 27;
        pub const ENTER: u16 = 28;
        pub const LEFTCTRL: u16 = 29;
        pub const A: u16 = 30;
        pub const SEMICOLON: u16 = 39;
        pub const APOSTROPHE: u16 = 40;
        pub const GRAVE: u16 = 41;
        pub const LEFTSHIFT: u16 = 42;
        pub const BACKSLASH: u16 = 43;
        pub const Z: u16 = 44;
        pub const COMMA: u16 = 51;
        pub const DOT: u16 = 52;
        pub const SLASH: u16 = 53;
        pub const RIGHTSHIFT: u16 = 54;
        pub const LEFTALT: u16 = 56;
        pub const SPACE: u16 = 57;
        pub const CAPSLOCK: u16 = 58;
        pub const F1: u16 = 59;
        pub const F4: u16 = 62;
        pub const F10: u16 = 68;
        pub const RIGHTCTRL: u16 = 97;
        pub const RIGHTALT: u16 = 100;
        pub const HOME: u16 = 102;
        pub const UP: u16 = 103;
        pub const PAGEUP: u16 = 104;
        pub const LEFT: u16 = 105;
        pub const RIGHT: u16 = 106;
        pub const END: u16 = 107;
        pub const DOWN: u16 = 108;
        pub const PAGEDOWN: u16 = 109;
        pub const INSERT: u16 = 110;
        pub const DELETE: u16 = 111;
        pub const LEFTMETA: u16 = 125;
    }
}

/// `memfd_create` flags.
pub mod memfd {
    pub const MFD_CLOEXEC: u32 = 1;
}
