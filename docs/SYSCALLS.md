# Rux32 system calls (draft)

Numbering follows Linux `include/uapi/asm-generic/unistd.h` (the table used by riscv32 Linux). This keeps a future musl/C port simple. Status is updated as each milestone lands.

| No. | Name | Milestone | Status |
|---:|---|---|---|
| 17 | getcwd | M6 | planned |
| 23 | dup | M6 | planned |
| 24 | dup3 | M6 | planned |
| 25 | fcntl | M6 | planned |
| 29 | ioctl | M6 | planned |
| 34 | mkdirat | M7 | planned |
| 35 | unlinkat | M7 | planned |
| 36 | symlinkat | M7 | planned |
| 37 | linkat | M7 | planned |
| 39 | umount2 | M7 | planned |
| 40 | mount | M7 | planned |
| 46 | ftruncate | M7 | planned |
| 48 | faccessat | M7 | planned |
| 49 | chdir | M6 | planned |
| 53 | fchmodat | M10 | planned |
| 54 | fchownat | M10 | planned |
| 56 | openat | M6 | planned |
| 57 | close | M6 | planned |
| 59 | pipe2 | M6 | planned |
| 61 | getdents64 | M6 | planned |
| 62 | lseek | M6 | planned |
| 63 | read | M4 | planned |
| 64 | write | M4 | planned |
| 65 | readv | M6 | planned |
| 66 | writev | M6 | planned |
| 78 | readlinkat | M7 | planned |
| 79 | newfstatat | M6 | planned |
| 80 | fstat | M6 | planned |
| 81 | sync | M7 | planned |
| 93 | exit | M4 | planned |
| 94 | exit_group | M4 | planned |
| 101 | nanosleep | M5 | planned |
| 113 | clock_gettime | M10 | planned |
| 124 | sched_yield | M4 | planned |
| 129 | kill | M8 | planned |
| 134 | rt_sigaction | M8 | planned |
| 135 | rt_sigprocmask | M8 | planned |
| 139 | rt_sigreturn | M8 | planned |
| 142 | reboot | M10 | planned |
| 144 | setgid | M10 | planned |
| 146 | setuid | M10 | planned |
| 153 | times | M10 | planned |
| 154 | setpgid | M8 | planned |
| 155 | getpgid | M8 | planned |
| 157 | setsid | M8 | planned |
| 160 | uname | M5 | planned |
| 169 | gettimeofday | M10 | planned |
| 172 | getpid | M4 | planned |
| 173 | getppid | M5 | planned |
| 174 | getuid | M10 | planned |
| 176 | getgid | M10 | planned |
| 214 | brk | M5 | planned |
| 215 | munmap | M10 | planned |
| 220 | clone | M5 | planned |
| 221 | execve | M5 | planned |
| 222 | mmap | M10 | planned |
| 226 | mprotect | M10 | planned |
| 260 | wait4 | M5 | planned |
| 276 | renameat2 | M7 | planned |

Notes:
- On 32-bit Linux, some calls use `_time64` variants (for example `clock_gettime64` = 403). Rux32 will implement those numbers too when the userland needs them.
- `clone` is used with fork semantics only (`SIGCHLD` flag, no thread sharing) until threads are added.
