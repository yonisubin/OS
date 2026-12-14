# Rux32 system calls

Numbering follows Linux `include/uapi/asm-generic/unistd.h`, the table used by riscv32 Linux. This keeps a future musl/C port simple. The numbers are defined once, in `crates/abi/src/lib.rs` (`abi::nr`), and the kernel dispatches them in `kernel/src/syscall/mod.rs`. Structure layouts are documented in [ABI.md](ABI.md).

Calling convention: `ecall` from U-mode, number in `a7`, arguments in `a0`–`a5`, result in `a0`. Errors come back as `-errno`. Any other number returns `-ENOSYS`.

| No. | Name | Status |
|---:|---|---|
| 17 | getcwd | implemented |
| 23 | dup | implemented |
| 24 | dup3 | implemented |
| 25 | fcntl | implemented |
| 29 | ioctl | implemented |
| 33 | mknodat | implemented |
| 34 | mkdirat | implemented |
| 35 | unlinkat | implemented |
| 36 | symlinkat | implemented |
| 37 | linkat | implemented |
| 39 | umount2 | implemented |
| 40 | mount | implemented |
| 43 | statfs | implemented |
| 46 | ftruncate | implemented |
| 48 | faccessat | implemented |
| 49 | chdir | implemented |
| 50 | fchdir | implemented |
| 53 | fchmodat | implemented |
| 54 | fchownat | implemented |
| 56 | openat | implemented |
| 57 | close | implemented |
| 59 | pipe2 | implemented |
| 61 | getdents64 | implemented |
| 62 | lseek | implemented |
| 63 | read | implemented |
| 64 | write | implemented |
| 65 | readv | implemented |
| 66 | writev | implemented |
| 72 | pselect6 | implemented |
| 73 | ppoll | implemented |
| 78 | readlinkat | implemented |
| 79 | newfstatat | implemented |
| 80 | fstat | implemented |
| 81 | sync | implemented (also writes back the page cache) |
| 82 | fsync | implemented (writes back the file's cached pages) |
| 83 | fdatasync | implemented (same as fsync) |
| 88 | utimensat | implemented |
| 93 | exit | implemented (ends the calling thread) |
| 94 | exit_group | implemented (ends every thread) |
| 96 | set_tid_address | implemented |
| 98 | futex | implemented (WAIT with timeout, WAKE; private and shared alike) |
| 101 | nanosleep | implemented |
| 112 | clock_settime | implemented |
| 113 | clock_gettime | implemented |
| 116 | syslog | implemented |
| 124 | sched_yield | implemented |
| 129 | kill | implemented |
| 130 | tkill | implemented |
| 131 | tgkill | implemented |
| 134 | rt_sigaction | implemented |
| 135 | rt_sigprocmask | implemented |
| 139 | rt_sigreturn | implemented |
| 140 | setpriority | implemented |
| 141 | getpriority | implemented |
| 142 | reboot | implemented |
| 144 | setgid | implemented |
| 146 | setuid | implemented |
| 153 | times | implemented |
| 154 | setpgid | implemented |
| 155 | getpgid | implemented |
| 156 | getsid | implemented |
| 157 | setsid | implemented |
| 158 | getgroups | implemented |
| 159 | setgroups | implemented |
| 160 | uname | implemented |
| 161 | sethostname | implemented |
| 165 | getrusage | implemented |
| 166 | umask | implemented |
| 169 | gettimeofday | implemented |
| 172 | getpid | implemented (the thread group id) |
| 173 | getppid | implemented |
| 174 | getuid | implemented |
| 175 | geteuid | implemented |
| 176 | getgid | implemented |
| 177 | getegid | implemented |
| 178 | gettid | implemented |
| 179 | sysinfo | implemented |
| 198 | socket | implemented |
| 199 | socketpair | implemented |
| 200 | bind | implemented |
| 201 | listen | implemented |
| 202 | accept | implemented |
| 203 | connect | implemented |
| 204 | getsockname | implemented |
| 205 | getpeername | implemented |
| 206 | sendto | implemented |
| 207 | recvfrom | implemented |
| 208 | setsockopt | implemented |
| 209 | getsockopt | implemented |
| 210 | shutdown | implemented |
| 211 | sendmsg | implemented |
| 212 | recvmsg | implemented |
| 214 | brk | implemented |
| 215 | munmap | implemented |
| 220 | clone | implemented: fork (`SIGCHLD`) or a thread (`CLONE_VM\|FS\|FILES\|SIGHAND\|THREAD`, plus `SYSVSEM`, `SETTLS`, `PARENT_SETTID`, `CHILD_SETTID`, `CHILD_CLEARTID`) |
| 221 | execve | implemented |
| 222 | mmap | implemented (file mappings through the page cache, shared or private) |
| 226 | mprotect | implemented |
| 227 | msync | implemented (writes back shared file mappings) |
| 233 | madvise | implemented (`MADV_DONTNEED`; other advice ignored) |
| 242 | accept4 | implemented |
| 260 | wait4 | implemented |
| 261 | prlimit64 | implemented |
| 276 | renameat2 | implemented |
| 278 | getrandom | implemented |
| 279 | memfd_create | implemented (`MFD_CLOEXEC`; for shared window buffers, see GUI.md) |

Notes:
- `clone` is supported with fork semantics only (`flags == SIGCHLD`). There are no threads.
- `mmap` supports anonymous mappings and private file mappings. A file mapping is a copy, so writes are not shared back to the file.
- `lseek` takes 32-bit offsets on RV32, so files are limited to 4 GiB, which is also the ext2 revision 1 limit.
- `nanosleep`, `clock_gettime` and `gettimeofday` use Rux32's 64-bit `Timespec`/`Timeval` layout (see ABI.md), not the Linux time32 calls.
- `ppoll` and `pselect6` ignore their signal-mask argument. Pipes, terminals and (later) sockets report readiness; regular files are always ready.
- `prlimit64` reports limits but only the descriptor-table size (256) is enforced.
- `setpriority`: niceness scales the scheduler time slice (default 2 ticks; nice ≥ 10 gets 1 tick, nice -20 gets 4).
- `utimensat` stores only the modification time.
- Sockets (N1): `AF_UNIX` stream and datagram sockets, including abstract names and `SCM_RIGHTS` descriptor passing. `AF_INET` returns `EAFNOSUPPORT` until the network stack lands (N2-N4).
