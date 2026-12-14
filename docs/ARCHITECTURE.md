# Rux32 architecture (draft)

This document tracks the kernel's actual design. It grows with each milestone; [PLAN.md](PLAN.md) §5 holds the target design.

## Boot flow (M0)

1. QEMU loads OpenSBI (M-mode) and the kernel ELF at `0x8020_0000`.
2. OpenSBI jumps to `_start` (`kernel/src/arch/riscv32/mod.rs`) in S-mode with `a0` = hart id and `a1` = DTB address.
3. `_start` sets `gp` and `sp` (64 KiB boot stack from `kernel/linker.ld`), zeroes `.bss`, and calls `kmain`.
4. `kmain` (`kernel/src/main.rs`) prints a banner through the SBI debug console (`kernel/src/sbi.rs`) and powers off with SBI SRST.

## M1: devices, traps and timer

- `crates/fdt` parses the DTB (nodes, properties, `reg` with correct `#address-cells`/`#size-cells`, `/chosen/bootargs`, memory, timebase). Host tests run against a DTB dumped from QEMU (`crates/fdt/tests/virt.dtb`).
- The console starts on the SBI debug console. It switches to the NS16550A UART found in the DTB (`kernel/src/drivers/uart16550.rs`).
- Traps (`kernel/src/arch/riscv32/trap.rs`) use one `stvec` entry. `sscratch` is 0 while in the kernel and holds the kernel stack top while in user mode, so one entry path serves both. Every trap saves a 144-byte `TrapFrame`. `trap_return` restores it and re-arms `sscratch` when returning to user mode.
- The timer (`kernel/src/timer.rs`) uses SBI `set_timer` at 100 Hz.
- Panics print the message and a frame-pointer backtrace. `cargo xtask addr2line <addr>` maps the addresses to function names.
- `SpinLock` (`kernel/src/sync/spin.rs`) disables local interrupts while held.

## M2: memory

- **Higher half.** The kernel is linked at `0xC020_0000` and loaded at `0x8020_0000` (`kernel/linker.ld`, entry `__entry_phys`). `_start` turns on a static boot page table (4 MiB pages: identity map plus direct map) and jumps to the virtual address.
- **Frames.** `crates/buddy` is a buddy allocator (orders 0..10) whose bookkeeping lives in side arrays placed right after the kernel image. `kernel/src/mm/frame.rs` wraps it with per-page reference counts, ready for copy-on-write. The DTB range stays reserved.
- **Kernel page table** (`kernel/src/mm/paging.rs`):
  - RAM is direct-mapped at `0xC000_0000` with 4 MiB RW pages and no execute permission.
  - The 4 MiB regions holding the kernel image use 4 KiB pages: text is RX, rodata is R, the rest is RW, and an unmapped guard page sits below the boot stack.
  - Devices are mapped on demand into the MMIO window at `0xF000_0000` (`map_mmio`).
  - User address spaces copy the kernel's root entries (768..1023) when they are created.
- **Heap** (`kernel/src/mm/heap.rs`): size classes from 16 B to 2 KiB are carved from pages. Larger requests go straight to the buddy allocator and are given back to it when freed.
- **ktest.** `cargo xtask test` also boots a kernel built with `--features ktest`, which runs the tests listed in `kernel/src/ktest.rs`.

## M3: tasks and scheduling

- **Task** (`kernel/src/proc/task.rs`): pid, name, a 16 KiB kernel stack, a saved `Context` (ra, sp, s0–s11), and locked state (runnable, sleeping, stopped, zombie, parent, children, exit code).
- **Scheduler** (`kernel/src/proc/sched.rs`): round-robin over a global run queue. Each hart has a scheduler context; hart 0's runs on the boot stack. Tasks switch to it (`context_switch`) to give up the CPU. The timer preempts a task after a 2-tick slice (20 ms), in user mode or in the kernel whenever interrupts are enabled. Spin locks disable interrupts, so a task is never preempted while holding one.
- **Sleeping:**
  - `WaitQueue::wait_until(cond)` checks the condition with interrupts off, so a wake-up cannot be lost.
  - `Mutex` is a sleeping lock built on a wait queue.
  - `timer::sleep_ticks` re-checks its deadline on every tick.
- **Lifecycle.** `spawn_kernel_thread` makes the new task a child of the caller. `exit` turns it into a zombie and wakes the parent. `wait_child` reaps it, which frees the kernel stack.
- **Boot.** After setup, `kmain` starts the `kinit` thread and turns into the scheduler loop.

## M4/M5: user space and processes

- **Building programs.** `cargo xtask build` compiles `user/apps` (one binary per program), strips the binaries and packs them, plus `user/rootfs/`, into an archive. The kernel embeds the archive (`kernel/src/initrd.rs`) and unpacks it into a tmpfs root at boot.
- **Address spaces** (`kernel/src/mm/aspace.rs`):
  - Each process has a list of virtual memory areas (VMAs). Pages are allocated when first touched; `fork` shares them copy-on-write, using the RSW PTE bit and frame reference counts.
  - The kernel never dereferences user pointers. `copy_in`/`copy_out` walk the page table, fault pages in as needed, and return `EFAULT` for bad addresses.
- **System calls.** `ecall` from U-mode lands in `kernel/src/syscall/mod.rs`, where a7 selects the call. Interrupts are enabled while the call runs. Calls that return `EINTR` can be restarted if the signal handler was installed with `SA_RESTART`.
- **`execve`** (`kernel/src/proc/exec.rs`) loads the PT_LOAD segments, builds the System V stack (argc, argv, envp, auxv) and resets the task's trap frame.
- **`fork`/`exit`/`wait4`** live in `kernel/src/proc/process.rs`. Orphaned children are re-parented to init.
- **pid 1.** The `kinit` kernel thread opens `/dev/console` three times (fds 0–2) and execs `/sbin/init`. Boot arguments of the form `init.X` become init's arguments.
- **User runtime** (`user/ulib`): `_start`, system-call wrappers, a K&R-style `brk` allocator, `print!`, files, processes and signals.

## M6/M8/M9: files, terminal, signals, userland

- **VFS** (`kernel/src/fs/vfs.rs`):
  - The `Inode` trait covers files, directories, symlinks, devices and pipes.
  - A mount table is keyed by canonical path.
  - Path walking keeps a stack of resolved directories, so `..` works across mounts and symlinks. Symlinks are followed up to 8 deep.
  - Permissions are checked against the effective uid/gid.
- **File systems:**
  - `tmpfs` serves as the root and is also mounted at /dev and /tmp.
  - `procfs` (/proc) has the per-pid `stat`, `status` and `cwd_path` files, plus `meminfo`, `mounts`, `uptime`, `cmdline`, `version` and `self`.
  - Device nodes resolve through `fs/dev.rs`: null, zero, random, tty and console, plus block devices registered at run time.
  - Pipes are 64 KiB ring buffers with blocking, non-blocking and EPIPE/SIGPIPE semantics.
- **TTY** (`kernel/src/tty.rs`):
  - UART receive interrupts arrive through the PLIC.
  - The line discipline handles canonical and raw modes, echo, erase/kill/werase, and EOF.
  - ISIG turns ^C, ^\ and ^Z into signals for the foreground process group.
  - Supported ioctls: TCGETS, TCSETS, TIOCGPGRP, TIOCSPGRP, TIOCGWINSZ, TIOCSWINSZ and TIOCSCTTY. Background reads get SIGTTIN.
- **Signals** (`kernel/src/proc/signal.rs`):
  - Signals can be pending and masked.
  - Default actions are terminate, ignore, stop or continue.
  - User handlers run on a signal frame and return through the program's `SA_RESTORER` stub and `rt_sigreturn`.
  - Process groups, sessions and stop/continue reporting through `wait4(WUNTRACED|WCONTINUED)` are supported.
- **Userland** (`user/apps`):
  - `init` starts a login shell in a new session and restarts it when it exits.
  - `sh` supports pipelines, redirections, `&&`/`||`, `if`/`while`/`until`/`for`, groups and subshells, variables, `$(...)`, `$((...))`, globbing, scripts and job control.
  - About 45 utilities ship in `/bin`.
- **Tests.** `tests/scenarios/*.txt` scripts drive the shell over the serial port (`cargo xtask scenarios`).

## M7: storage

- **virtio-mmio** (`kernel/src/drivers/virtio/`): modern (version 2) transport, split virtqueues and an interrupt-driven block driver. QEMU is started with `-global virtio-mmio.force-legacy=false`.
- **Block cache** (`kernel/src/fs/bcache.rs`): 4 KiB lines with LRU replacement. It is write-through, so data is on disk as soon as `write` returns.
- **ext2** (`crates/ext2`): one implementation shared by the kernel and the host tools.
  - Revision 1 with 1/2/4 KiB blocks, indirect blocks up to triple, the filetype feature, fast and slow symlinks, device nodes, hard links, rename and truncate.
  - Host tests check every image with `e2fsck -fn`.
- **Root file system.** At boot the kernel probes the virtio devices. If `/dev/vda` holds ext2 it becomes the root; otherwise the initramfs is used. Boot argument `root=initrd` forces the initramfs.
- **`mkfs-rux`** (`tools/mkfs-rux`) builds images (`cargo xtask image`, or `mkfs-rux new img 64 dir/`) and reads them on the host (`mkfs-rux ls|cat`). `cargo xtask test` uses it to check that a file written inside Rux32 is readable on the host.

## M10: hardening

- **Permissions.** Read/write/execute checks use the effective uid/gid. `/tmp` is sticky, so only the owner of an entry may remove it. Only root may call `setuid` to another user, `mount`, `reboot` or `mknod` for devices. `su` switches users (there are no passwords).
- **Memory pressure.** User pages cannot take the last 4 MiB of RAM (`USER_RESERVE_FRAMES`). Kernel buffers sized by user input use fallible allocation, so running out of memory fails the request or kills the process instead of panicking.
- **Time.** The wall clock comes from the Goldfish RTC (`clock_gettime(REALTIME)`, `date`). Sleeps always last at least the requested time.
- **Logging.** The `quiet` boot argument hides informational boot messages.
- **`selftest`** (`user/apps/src/bin/selftest.rs`) runs 11 in-guest checks: files, directories, pipes, EPIPE, signal handlers and masks, SIGSEGV, mmap/mprotect, permissions, sleep and the clock, and process and file-system stress with a leak check. It runs at boot under `init.test=1` and as scenario `07-system.txt`.

## W2: rux-emu, the built-in emulator

`emu/core` is a small system emulator written in Rust. `emu/cli` (the `rux-emu` binary) runs Rux32 without QEMU, and the same core is compiled to WebAssembly for the browser version (W3).

- **CPU** (`emu/core/src/cpu.rs`):
  - RV32IMAC with Zicsr and Zifencei. Compressed instructions are expanded to their 32-bit forms.
  - Supervisor and user modes, delegated traps and interrupts (SEI, SSI, STI), `sret`, `wfi`, and `sfence.vma`.
  - Sv32 translation with a 256-entry TLB. Accessed/dirty bits must already be set (the kernel always sets them).
- **No M-mode.** The emulator answers the SBI calls itself (base, TIME, DBCN, SRST, legacy console) and starts the kernel in S-mode with a device tree it generates (`fdt.rs`).
- **Devices** (`bus.rs`): RAM at `0x8000_0000`, NS16550A UART, PLIC, modern virtio-mmio devices (`virtio.rs`: block, and with `--display` a GPU, keyboard and tablet; see [GUI.md](GUI.md)), the Goldfish RTC, and the sifive test/syscon device. Addresses match QEMU `virt`, so the same kernel binary runs on both.
- **Time.** The `time` CSR follows the host's monotonic clock at 10 MHz. When the guest executes `wfi`, `run()` returns `Idle { wake_at_ns }` so the host can sleep until the next timer event or keypress.
- **Disk.** Written sectors are tracked (`take_dirty_sectors`). The CLI writes them back to the image file; the browser stores them in IndexedDB.
- **Testing.** `cargo xtask test --emu` runs the whole suite on rux-emu, and CI runs it on both QEMU and rux-emu.

## W3: browser and mobile version

`cargo xtask web` builds a static site into `target/web` (about 4.3 MiB):
- `rux-emu.wasm`: `emu/wasm`, the emulator core behind a plain C-ABI interface (no bindings generator).
- `kernel.elf`: a release kernel.
- `disk.sparse`: a 32 MiB ext2 root image, stored as its non-zero 4 KiB blocks only.
- `web/`: the page, a dependency-free terminal (`terminal.js`), a Web Worker that runs the machine (`worker.js`), a PWA manifest and a service worker.

How the page works:
- **Worker.** The machine runs in a Web Worker and the page stays responsive. When the guest is idle (`wfi`), the worker sleeps until the next timer tick or keypress.
- **Persistence.** Disk changes are saved to IndexedDB as 4 KiB blocks and laid over the base image on the next visit. A new OS build (new `version.json`) discards them.
- **Phones.** A key bar provides Ctrl, Esc, Tab, ^C/^Z/^D and symbols. A hidden textarea collects input from on-screen keyboards. The web version boots with `quiet`.
- **Self-test button.** It reboots with `init.test=1`, runs `forktest` and `selftest` in the guest, and shows PASS or FAIL.
- **Offline.** The service worker caches the app and OS image, keyed by build version.

To try it locally, run `cargo xtask web serve` and open http://127.0.0.1:8032. `cargo xtask web test` runs a headless Chromium (Playwright) test at desktop and Pixel 7 sizes: boot, run a command, reload to check persistence, and the self-test (phone). CI runs it as well. `.github/workflows/pages.yml` publishes the site to GitHub Pages once Pages is enabled for the repository.

## M11/M12: rxc, Rux32's own Rust compiler

`crates/rxc` (`no_std` + `alloc`) compiles Rux-Rust, the subset frozen in [RXC_LANGUAGE.md](RXC_LANGUAGE.md), straight to RV32IM ELF executables for Rux32. It has no external assembler or linker.

Pipeline:
1. **`lexer.rs` and `parser.rs`:** tokens, then an AST. The parser is recursive descent with precedence climbing.
2. **`sema.rs`:** module tree, `use` resolution, item tables, types and C-like layout. Enums are a 32-bit tag followed by the payload.
3. **`check.rs`:** type checking of one *monomorphized instance* at a time (template style: generics are checked with concrete types, so trait bounds never need to be solved). It covers:
   - local inference with unification variables;
   - method resolution with auto-deref and auto-ref;
   - coercions (`&mut T`→`&T`, `&[T;N]`/`&Vec<T>`→`&[T]`, `&String`→`&str`, `&Box<T>`→`&T`);
   - match ergonomics;
   - expansion of `println!`/`format!`/`vec!`/`assert*!` into ordinary calls of the Rux-Rust prelude.
4. **`gen.rs`:** code generation straight from the typed AST. Every value lives in the stack frame; scalars travel in `a0` and aggregates by address. Arguments are passed on the stack and aggregate results through a hidden pointer. Bounds checks call the prelude's panic.
5. **`asm.rs`:** instruction encoding, label fix-ups, and an ELF writer with two segments (text RX at `0x10000`, data RW).
6. **`prelude.rs`:** `Option`, `Result`, `Box`, `Vec`, `String`, str/slice/int/char methods, formatting, panics and a bump allocator. It is written in Rux-Rust on top of a few intrinsics (`__syscall`, `__size_of`, `__memcpy`, fat-pointer helpers).

The compiler is available in three places:
- `tools/rxc`, the host command-line tool;
- `/bin/rxc` inside Rux32 (`user/apps/src/bin/rxc.rs`, the same crate built for Rux32 with `ulib`), with examples in `/usr/src/rxc`;
- `rux-emu --user prog`, which runs a single Rux32 program in user mode with its system calls serviced on the host (used for fast testing).

**Golden tests.** `cargo xtask rxc-test` checks every `tests/rxc/*.rs`. Each is a valid Rust program; the host `rustc` output and the `rxc`-compiled output (run on rux-emu) must match exactly, stdout and exit code alike. There are 25 programs: structs, enums, generics, traits, Box trees, slices, strings, `?`, pattern matching, modules, formatting and panics. Scenario `08-rxc.txt` compiles and runs programs *inside* Rux32.

**Not done yet: M12 bootstrapping.** `rxc` is written in full Rust (closures, iterators, `BTreeMap`, trait objects), not in Rux-Rust, so it cannot compile itself yet. Byte-identical stage 1/stage 2 builds would need the compiler rewritten in the subset, or the subset widened (closures, iterators, traits with dynamic dispatch). Until then the plan's fallback deliverable applies: rxc runs on Rux32 and compiles multi-file Rux-Rust programs there.

## U1: kernel groundwork for interactive programs

- **`poll`/`select`** (`kernel/src/fs/poll.rs`): every inode answers `Inode::poll()` with its readiness. Pipes, terminals and later sockets call `poll::notify()` when their state changes, which wakes all pollers so they re-scan. Pollers with a timeout are also woken on every timer tick. `ppoll` and `pselect6` both use this.
- **Terminal:** full raw/cbreak mode through `TCSETS` (already in M6) and window size through `TIOCGWINSZ`. `ulib::term` wraps them: `RawMode` (a guard that restores settings when dropped), `size()`, and `read_key()`, which decodes arrow, Home/End, PageUp/PageDown, Delete, Alt and UTF-8 input.
- **Kernel log:** a 16 KiB ring buffer receives every kernel message, including those hidden by `quiet`. It is readable through `syslog(2)` and `/proc/kmsg`.
- **Accounting:** per-CPU user/system/idle ticks, and 1/5/15-minute load averages (fixed point, updated every 5 s). They appear in `/proc/stat` and `/proc/loadavg`.
- **Per-process data:** `/proc/PID/cmdline`, `cwd` and `fd/`, and an extended `stat`. Rux32's `stat` layout is: `pid (comm) state ppid pgid sid utime stime nice start_tick rss_pages uid`.
- **New system calls:**
  - `getrandom`, `/dev/full`, `utimensat`, `fchdir`;
  - `getrusage`, `prlimit64` (descriptor limit enforced, others reported);
  - supplementary groups (used in permission checks), `get/setpriority` (niceness scales the time slice);
  - `sethostname`, `syslog`.

## U2: the interactive shell

`user/apps/src/bin/sh.rs` is a POSIX-style shell. It covers:
- **Grammar:** pipelines, lists, `if`/`while`/`until`/`for`/`case`, functions (`name()` and `function name`, with `local` and `return`), and redirections on compound commands.
- **Here-documents:** `<<`, `<<-`, `<<'EOF'`, and here-strings `<<<`. Bodies are read by the lexer at the end of the line, then fed through a pipe, or through an unlinked temporary file when large.
- **Expansions:** `${V:-w}`, `${V:=w}`, `${V:+w}`, `${V:?w}`, `${#V}`, `${V%p}`, `${V%%p}`, `${V#p}`, `${V##p}`, `${V/p/r}`, `${V//p/r}` and `${V:off:len}`; backquotes; a correct `"$@"`; `$RANDOM`.
- **Aliases** are expanded by the parser in command position. Scripts and sourced files are parsed and run one complete command at a time, so an alias or function defined on one line applies on the next.
- **Signals and options:** `trap` (signals and `EXIT`; handlers only set a flag, and the trap runs between commands), `set -e` and `set -x`.
- **Builtins:** `echo`, `printf`, `test`/`[` (the code is shared with the stand-alone programs in `apps::shutil`), `getopts`, `eval` and `command`.
- **Interactive use:** `user/apps/src/lineedit.rs` is a line editor with Emacs keys, a kill ring, history (`~/.sh_history`, `!!`/`!n`/`!prefix`, ^R search) and Tab completion (commands, then file names).
  - It switches the terminal to raw mode only while a line is edited.
  - Typing at the end of a line just echoes the character, so the output looks like plain terminal echo. Other edits redraw the line, and the redraw handles lines longer than one row.
- **Start-up files:** a login shell reads `/etc/profile` then `~/.profile`; interactive shells also read `$ENV` or `~/.shrc`. The prompt `PS1` supports `\u \h \w \W \$ \e \[ \]`.
- **Terminal size:** the console size comes from the `tty.rows=`/`tty.cols=` boot arguments.

Tests:
- `/usr/share/tests/sh/*.sh` are scripts with expected `.out` files, run by `selftest`.
- Scenario `09-shell.txt` drives the editor with raw key presses (its `>>` lines).

## U3: everyday tools

- **`crates/textkit`** (`no_std` + `alloc`, with unit tests on the host):
  - regular expressions: POSIX BRE and ERE, classes, back-references and word boundaries. It is a backtracking matcher; repeats of single characters are iterative, so long lines do not overflow the stack;
  - MD5, SHA-1, SHA-256 and HMAC, plus the zlib CRC-32 and the POSIX `cksum` CRC;
  - DEFLATE: LZ77 with hash chains and dynamic Huffman codes, falling back to stored blocks for incompressible data. It has a gzip container and an inflater;
  - floating-point maths and C-style `%e`/`%g` formatting, which `core` lacks.
- **Shared helpers in the `apps` library:**
  - `getopt`;
  - a buffered `Out` writer, which can also capture output in memory;
  - a `/proc` reader, used by `ps`, `top`, `pgrep` and `lsof`;
  - `textbuf`, the buffer and screen code shared by `edit` and `vi`;
  - `shutil`, the `test`/`printf`/`echo` code shared with the shell.
- **About 110 programs.** Screen programs (`less`, `vi`, `edit`, `top`, `watch`) use the alternate screen and raw mode through `ulib::term`. When standard input is a pipe, `less` reads keys from `/dev/tty`.
- **Names and manual pages:**
  - programs with several names (`gunzip`, `zcat`, `egrep`, `sha256sum`, `pkill`, `more`, `nano`, ...) are symbolic links in `/bin`, and the initrd and `mkfs-rux` support symlinks;
  - manual pages are generated by `xtask` from each program's `//!` documentation comment, into `/usr/share/man/man1`. `man` renders the roff subset and pages through `less`.
- **The browser terminal** (`web/terminal.js`) is a screen terminal. It has a grid with scrollback; SGR colours (16, 256 and true colour); cursor addressing; insert and delete of characters and lines; scroll regions; the alternate screen; and save/restore cursor. The page measures rows and columns and boots the kernel with `tty.rows=`/`tty.cols=`.
- **Tests:**
  - `cargo xtask utils-test` runs `tests/utils/*.t`: about 100 golden cases (command, standard input, expected output, exit status) executed on the user-mode emulator;
  - scenario `10-tools.txt` drives `tar`, `gzip`, `vi`, `edit`, `less`, `man` and `top` on QEMU.

## U4: users and login

- **Booting to a shell:** `init` starts `/bin/login`. The boot argument `init.autologin=NAME` logs in without a password instead (`cargo xtask run` and the tests use `root`, the browser uses `user`).
- **`login`:**
  - checks `/etc/shadow`;
  - creates and hands over `/home/NAME` on the first login;
  - sets supplementary groups, gid and uid, then starts the user's shell as a login shell;
  - records the session in `/var/run/utmp` and `/var/log/wtmp`, which `who` and `last` read.
- **Passwords** are SHA-256 crypt (`$5$`, glibc and OpenSSL compatible, in `textkit::crypt`). `xtask` generates `/etc/shadow` (mode 600) at image build time.
- **Set-user-ID:** `exec` honours the set-user-ID and set-group-ID bits. `su`, `sudo` and `passwd` are installed set-user-ID root.
  - An unprivileged `setuid(real uid)` only drops the effective id.
  - A process running as root changes all of its ids.
- **`sudo`:**
  - is allowed for root and for members of `wheel`;
  - asks for the caller's own password;
  - remembers a successful authentication for 5 minutes in `/var/run/sudo`.
- **Other new tools:** `useradd`, `userdel`, `groupadd`, `groups`, `id` (rewritten with names and groups), `whoami`, `who`, `last`. Their code shares the `apps::users` module.
- **Tests:** scenario `11-users.txt` creates a user, sets a password through the no-echo prompt, and exercises `su` (right and wrong password), `sudo`, permission errors, `login` and `userdel`.

## N1: sockets and Unix-domain sockets

- **Sockets are files.** `kernel/src/net/socket.rs` defines `Socket`, an inode whose operations dispatch to a protocol, so `read`, `write`, `poll` and `close` work as for any descriptor. `kernel/src/syscall/net.rs` implements `socket`, `socketpair`, `bind`, `listen`, `accept4`, `connect`, `sendto`/`recvfrom`, `sendmsg`/`recvmsg`, `shutdown`, `getsockname`/`getpeername` and `get`/`setsockopt` (`SO_REUSEADDR`, `SO_RCVTIMEO`, `SO_ERROR`, `SO_TYPE`, `TCP_NODELAY`, ...).
- **Unix sockets** (`kernel/src/net/unix.rs`):
  - A stream connection is two byte channels, one per direction, each with a 64 KiB buffer.
  - Passed descriptors (`SCM_RIGHTS`) travel with the stream offset at which they were sent.
  - Datagram sockets each have a message queue.
  - Binding a path creates an `S_IFSOCK` node in the file system; `@name` addresses use the abstract namespace. A global table maps bound names to sockets.
- **`ulib::net`:** raw wrappers, an `Addr` type, `Stream`/`Listener`, and `send_fds`/`recv_fds`.
- **Tests:** the selftest case `unix_sockets` covers a socketpair echo, a path server with `poll` on the listener, `EADDRINUSE`, abstract datagrams with sender addresses, and descriptor passing.

## N2: network devices, IPv4, ICMP (and the TCP/IP stack)

- **`crates/net`** is a sans-IO TCP/IP stack (`no_std` + `alloc`). Callers feed it frames (`Stack::input`), call `Stack::poll(now_ms)` for timers and loopback delivery, and collect outgoing frames from `stack.tx`. Nothing in it touches hardware, so it is tested on the host and the emulator's gateway (N6) can reuse it.
  - `wire.rs` parses and builds Ethernet, ARP, IPv4, ICMP, UDP and TCP headers, with checksums.
  - `stack.rs` covers interfaces (index 0 is `lo`, 127.0.0.1/8), routing (connected networks first, then the longest matching route), an ARP cache with a queue of packets waiting for resolution and retries, IPv4 fragment reassembly, ICMP echo (with ping sockets), and UDP sockets with ephemeral ports, broadcast and port-unreachable errors.
  - `tcp.rs` is a full TCP: the state machine with TIME_WAIT and a listen backlog; MSS and window-scale options; RFC 6298 retransmission timers with Karn's rule; go-back-N after a timeout; fast retransmit; Reno congestion control; Nagle; an out-of-order queue; and zero-window probes.
  - Host tests connect two stacks through a simulated link that loses, duplicates and reorders packets. They move 1 MiB intact in each case, check refused connections and ping, and feed random frames to check the stack never panics.
- **Driver:** `kernel/src/drivers/virtio/net.rs` is a modern virtio-net MMIO driver. It has one receive queue and one transmit queue, each with page-sized buffers, and reads the MAC address from configuration space. Each probed device becomes `eth0`, `eth1`, ...
- **Kernel glue** (`kernel/src/net/inet.rs`):
  - The stack lives behind one lock. Every socket operation runs through `inet::with`, which afterwards delivers loopback traffic, passes queued frames to the devices (with a backlog when their rings are full), and wakes waiters if the stack's change counter moved.
  - The `netd` kernel thread is woken by device interrupts and by every timer tick. It receives frames, runs the protocol timers, and wakes blocked socket calls so they re-check their condition and timeouts.
  - `AF_INET` sockets (`Proto::Inet`) are TCP (`SOCK_STREAM`), UDP (`SOCK_DGRAM`) and ICMP echo (`SOCK_DGRAM` with `IPPROTO_ICMP`, Linux's unprivileged ping socket). They support blocking and non-blocking use, `poll`, `SO_RCVTIMEO`, `SO_ERROR` and `shutdown`.
  - Interface and routing ioctls work on any socket. They are `SIOCGIFCONF`, `SIOC[GS]IFADDR`, `SIOC[GS]IFNETMASK` and `SIOC[GS]IFFLAGS`, `SIOCGIFHWADDR`/`MTU`/`INDEX`, `SIOCADDRT`/`SIOCDELRT` (with Rux32's simplified `RtEntry`) and `SIOCDARP`. Changing anything needs root.
  - `/proc/net/{dev,ifaces,route,arp,tcp,udp}` list the stack's state in simple whitespace-separated tables with a header line.
- **Boot configuration:** init runs `/etc/rc` before the login prompt. It applies `/etc/network.conf` (`IFACE ADDRESS/PREFIX [GATEWAY]`) to the interfaces that exist; on QEMU that gives eth0 10.0.2.15/24 with gateway 10.0.2.2. `/etc/hosts` names the gateway.
- **Commands:** `ifconfig`, `ip` (addr, link, route, neigh), `route`, `arp` and `ping`. They read `/proc/net` and use the ioctls through helpers in `ulib::net`. That module also parses addresses and resolves names (dotted quads, then `/etc/hosts`).
- **Tests:**
  - the host tests of `crates/net`;
  - the selftest case `inet_loopback`, covering UDP with ephemeral ports and `ECONNREFUSED`, and TCP connection refused and 256 KiB each way between two processes;
  - scenario `12-net.txt`. Lines marked `@qemu` need QEMU's network and are skipped on rux-emu until N6.

## N3: UDP, DHCP and DNS

- **UDP sockets** came with N2. They have ephemeral ports, `SO_BROADCAST`, `ECONNREFUSED` after an ICMP port-unreachable on a connected socket, and now `SO_BINDTODEVICE` (root only), which sends broadcasts out of one interface before it has an address.
- **Message formats** live in `crates/net` so they are tested on the host, and the emulator's gateway (N6) will reuse them for its DHCP and DNS server side:
  - `dhcp.rs` encodes and decodes DHCP messages (type, mask, router, DNS servers, host and domain name, requested address, lease, server id);
  - `dns.rs` builds queries and parses responses, including compressed names and A, NS, CNAME, PTR, MX and TXT records.
- **`dhcpc`** sends DISCOVER and then REQUEST from 0.0.0.0:68 to the broadcast address. Each is sent up to four times, two seconds apart. It then sets the address, netmask and default route, and writes `/etc/resolv.conf`. `/etc/network.conf` now says `eth0 dhcp`, and `/etc/rc` runs `dhcpc -q` for such lines; static lines still work.
- **Resolver** (`ulib::dns`):
  - It queries the `nameserver`s from `/etc/resolv.conf` over UDP, two tries with a two-second timeout, and retries over TCP when the answer is truncated.
  - `ulib::net::resolve` looks for a dotted quad first, then `/etc/hosts` and `localhost`, then DNS. So `ping`, `route` and the coming TCP tools all accept host names.
- **Commands:**
  - `nslookup` queries one server, by default the first in resolv.conf, with `-type=`; an address gets a reverse lookup.
  - `host` answers from `/etc/hosts` first, then DNS (A and MX, or `-t TYPE`, or PTR for an address).
- **Tests:**
  - host tests for both message formats;
  - the selftest case `dns_resolver`, where a child process serves DNS on 127.0.0.1:5353: one name over UDP, another truncated over UDP and answered over TCP;
  - scenario `13-dhcp-dns.txt`, covering the boot-time lease, resolv.conf, `dhcpc -n`, refusal for non-root users and a resolver timeout.

## N4: TCP tools

- **TCP** came with the stack in N2. N4 adds keep-alive (`SO_KEEPALIVE`), with Linux's timings: the first probe after 2 hours idle, then one every 75 s, and the connection is dropped after 9 unanswered probes. A host test with shortened timers checks that answered probes keep a connection and unanswered ones close it with `ETIMEDOUT`. `SO_KEEPALIVE` and `TCP_NODELAY` take effect as soon as they are set, and accepted sockets inherit the listener's options.
- **`/proc/net/unix`** lists bound Unix sockets, for `netstat -x`.
- **Commands:**
  - `nc` (netcat): TCP and UDP clients and servers (`-l`, `-k`, `-u`), port checks (`-z`, with ranges), connect and idle timeouts (`-w`), and closing after standard input ends (`-q`). At the end of standard input it shuts down the sending side, so the peer sees end-of-file while replies still arrive. When the peer finishes first, input that is already waiting is still sent.
  - `telnet`: line-mode relay that refuses option negotiation and ends on `^]`.
  - `netstat`, also installed as `ss`: TCP, UDP and Unix sockets (`-t`, `-u`, `-x`, `-l`, `-a`), the routing table (`-r`) and interface counters (`-i`).
- **Tests:** scenario `14-tcp.txt` runs on both machines over loopback. It covers a one-way transfer, a two-way exchange, 100 KB compared with `cmp`, `netstat`/`ss` showing a listener, `nc -z` for open and closed ports, a UDP exchange and `telnet`.

## N5: network applications

- **`apps::http`** is a small HTTP/1.1 client shared by `wget` and `curl`.
  - It parses URLs, sends requests (with a body for POST), and reads chunked, length-delimited and read-until-close bodies.
  - It follows redirects, discarding each redirect's own body.
  - Proxies come from `http_proxy`/`https_proxy`/`no_proxy`. A proxy is sent the absolute URL.
  - Rux32 has no TLS, so `https://` URLs work only through a proxy; otherwise a clear error says so.
- **Commands:**
  - `wget` saves to a file (`-O`, `-O -`) and supports `--post-data`, `--header`, `-S` and `-T`.
  - `curl` writes to standard output and supports `-o`, `-O`, `-i`, `-I`, `-L`, `-f` (exit 22), `-d` (also `@file`), `-H`, `-X`, `-v`, `-s`, `-S` and `-m`.
  - `httpd` is a static server: it serves `/var/www` on port 80 by default, answers directories with `index.html` or a listing, sets content types by extension, refuses `..`, and forks one process per connection. It detaches unless given `-f`.
  - `tftp` gets and puts files (RFC 1350, octet mode, retries).
  - `ntpdate` is an SNTP client: it measures offset and delay and steps the clock (`-q` only reports).
- **Kernel:** binding a port below 1024 now needs root.
- **Test fixtures (`xtask/src/hostnet.rs`):**
  - Scenario runs start a host HTTP server, which the guest reaches as `10.0.2.2:PORT` (`{{HTTP}}` in scenario lines). It serves a text file, 300 kB of data checked by SHA-256, a redirect, a chunked response and an echo of POST requests, and it also accepts proxy-style absolute URLs.
  - QEMU's built-in TFTP server is given a directory to serve.
  - A free host port is forwarded to guest port 8080. The new scenario directive `?get PATH TEXT` fetches from it on the host, which checks the guest's `httpd` from outside.
- **Tests:** scenario `15-http.txt`.
  - On both machines, over loopback: `httpd` with `wget`/`curl` (files, directory listings, HEAD, 404 with `-f`, the directory redirect) and the root-only ports.
  - On QEMU: downloads from the host, checksummed; the redirect, chunked, POST and proxy cases; a TFTP download; and the host fetching from the guest's `httpd`.

## N6: networking in rux-emu (desktop and browser)

- **Device:** `emu/core/src/virtio_net.rs` is a modern virtio-net MMIO device at 0x1000_2000 (IRQ 2, in the generated device tree). It has the MAC feature, a receive and a transmit queue, and a backlog for frames waiting on receive buffers. The machine passes frames between it and the gateway at the start of each run slice, when the guest transmits, and while it idles. When traffic is in flight, idle waits are capped at 2 ms.
- **Gateway** (`emu/core/src/netgw.rs`): a `net::Stack` in the new *promiscuous* mode.
  - In that mode the stack accepts packets for any address and answers ARP for the other addresses on 10.0.2.0/24. It holds the SYNs of connections nobody listens for until the owner admits or refuses them (`tcp_admit`/`tcp_refuse`). It also queues UDP datagrams and echo requests that no socket wants.
  - On top of that, the gateway is 10.0.2.2 and serves DHCP (10.0.2.15/24, router 10.0.2.2, DNS 10.0.2.3, like QEMU). It answers DNS at 10.0.2.3 for A records through the backend, answers pings to itself, and relays TCP and UDP to any address.
  - A guest connection is accepted only once the backend's connection succeeds, so a closed remote port gives the guest `ECONNREFUSED`.
- **Backends** implement `netgw::Backend` (non-blocking calls, results as events):
  - **Desktop** (`emu/cli/src/hostnet.rs`): host `TcpStream`s and `UdpSocket`s with a reader thread each. Names go through the host resolver. 10.0.2.2 means the host's loopback. Ping is answered when the host accepts or refuses a TCP connection on port 80 or 443, so no privileges are needed. `--hostfwd tcp:[ADDR]:HOSTPORT-:GUESTPORT` forwards host ports into the guest. Networking is on by default (`--no-net` turns it off), and `rux32 run --hostfwd ...` passes such options through.
  - **Browser** (`emu/wasm/src/webnet.rs` with `web/worker.js`): a page can only use `fetch`, so 10.0.2.2:3128 is an HTTP proxy.
    - The gateway parses each proxy request (absolute URL, headers, body). The worker performs it with `fetch()`, dropping headers a page may not set, and the response goes back as HTTP/1.1 with a `Content-Length`. HTTPS works because the browser does the TLS.
    - Requests the browser blocks (CORS) or cannot reach get a 502 that explains why.
    - Names resolve to stand-in addresses in 198.18.0.0/15, which also answer pings.
    - The page boots with `net.proxy=http://10.0.2.2:3128`. `/etc/profile` turns that into `http_proxy`/`https_proxy`, with `no_proxy` for the guest's own addresses.
- **TCP fixes found on the way:** no window updates after the peer's FIN (they drew resets from a peer that had already finished), and a RST no longer cuts TIME-WAIT short (RFC 1337).
- **Tests:**
  - host tests of the gateway against a guest stack and a scripted backend: the DHCP lease; DNS answers and NXDOMAIN; UDP NAT; pings to the gateway, the DNS address and outside; 200 kB through TCP NAT and a refused connection; the browser proxy, including a bad request; and port forwarding;
  - scenarios 12–15 now run their network steps on rux-emu too, including the host's test server and `?get` through `--hostfwd`. Only the TFTP step remains QEMU-only;
  - the web test fetches the site's own `version.json` with `wget` from inside the guest on both the desktop and phone profiles.

## S1: services supervised by init

- **Service files:** `init` runs `/etc/rc`, then reads `/etc/services.d/*.conf`.
  - Each file holds `key=value` lines: `exec=` (quoting allowed), `description=`, `user=`, `enabled=yes|no`, `restart=always|on-failure|no` and `log=` (default `/var/log/NAME.log`).
  - Enabled services start at boot.
- **How a service runs:** in its own session, with standard input from `/dev/null` and its output appended to its log. If `user=` is set, it switches to that user (`users::become_user`).
- **Supervision:**
  - init no longer blocks in `wait4`. It polls its control socket every 250 ms and reaps without blocking.
  - A service that exits is restarted as its policy says. When it keeps dying within 2 s of starting, the restart delay doubles (up to 30 s), and init gives up after 5 such failures ("failed").
  - Stopping sends SIGTERM to the service's process group, then SIGKILL after 3 s.
- **Control socket:** `/run/initctl` (Unix stream, mode 0666), one request line and a reply whose first line is `OK`/`ERR`/`STOPPED`.
  - Requests: `list`, `status`, `start`, `stop`, `restart`, `reload`, `poweroff` and `reboot`.
  - init checks the caller with the new **`SO_PEERCRED`**. Unix stream sockets record the connecting process's credentials and the listener's. Only root may change anything; anyone may ask for status.
- **Commands:**
  - `service` (`apps::initctl` is the client);
  - `poweroff` and `reboot` now ask init, which stops services (newest first) before powering off. `-f` skips init.
- **Shipped service:** `httpd.conf` (disabled by default).
- **Tests:** scenario `16-services.txt` covers start and stop, refusal for non-root users, the log file, a restart after `pkill`, and `reload` with a new service file.

## S2: system log, cron and at

- **`syslogd`** (a service, enabled at boot):
  - It receives `<PRI>tag: message` datagrams on the Unix socket `/dev/log` (mode 0666) and appends them to `/var/log/messages` with a time stamp, the host name and, for warnings and worse, the severity.
  - It copies new kernel-log lines (`syslog(2)` read) tagged `kernel:`. It remembers how much it has copied rather than clearing the ring, so `dmesg` keeps working.
- **Library helpers and small tools:**
  - `apps::syslog::log` is the client used by `logger`, `cron` and others.
  - `logrotate` rotates by size (`-s`, `-n`, `-z` gzip with `textkit::deflate`) and truncates in place, so writers carry on. `/etc/crontab` runs it daily.
- **`cron`** (a service):
  - It runs `/etc/crontab` (with a user field) and `/var/spool/cron/USER` (written by `crontab`). Both are re-read every minute.
  - `apps::cronspec` parses the five fields (lists, ranges, steps, month and day names) and the `@hourly`-style shortcuts, including `@reboot`.
  - Jobs run as their user under `/bin/sh -c`, with their output appended to `/var/log/cron.log`. Each start is logged to syslog.
  - Missed minutes are caught up, for at most an hour.
  - `-s SECS` makes a minute last SECS seconds, so tests run quickly.
- **`at`** (also installed as `atq` and `atrm`) queues jobs in `/var/spool/at` as `ID.TIME.USER`. `cron` runs them once they are due, as the user, in the directory `at` was called from.
- **Set-user-ID:** `crontab` and `at` are set-user-ID root to write the spools. `crontab -e` runs the editor as the calling user, and `-u` is for root only.
- **Fix:** `head -c N` read all of standard input before cutting, so `yes | head -c N` never ended. Byte counts now stream from standard input too.
- **Tests:** scenario `17-logs-cron.txt` covers `logger` severities, kernel lines, crontab checking and per-user crontabs, an `at` job, cron with fast minutes, `logrotate -z` and `yes | head -c`.

## S3: host folder sharing (virtio-9p)

- **Protocol:** `crates/p9` encodes and decodes the 9P2000.L messages Rux32 uses (version, attach, walk, lopen/lcreate, read/write, clunk, getattr/setattr, readdir, mkdir, unlinkat, renameat, symlink/readlink, statfs, fsync, lerror). The kernel client and the emulator's server share it, and host tests check every message both ways.
- **Kernel:**
  - `drivers/virtio/p9.rs`: the virtio-9p transport. It reads the mount tag from configuration space and sends each request as a two-descriptor chain, using two 64 KiB buffers from the frame allocator (msize 64 KiB). Requests are serialized.
  - `fs/p9fs.rs`: every inode holds a fid.
    - `lookup` is a walk; `stat` is a getattr (nothing is cached); create, remove and rename map to the matching 9P requests.
    - Reads and writes use a second, opened fid per inode, opened read-write or else read-only on first use, in chunks of up to msize.
    - `mount -t 9p TAG DIR` mounts a share, and `/etc/rc` mounts the tag `host` at `/mnt/host` when one exists.
- **QEMU:** `cargo xtask run --share DIR` adds `-fsdev local,…,security_model=none -device virtio-9p-device,mount_tag=host`.
- **rux-emu:**
  - `emu/core/src/p9srv.rs` is a 9P server with a fid table, over a path-based `HostFs` trait. `P9Device` sits at virtio slot 5 and is added to the device tree when sharing. `MemFs` is an in-memory `HostFs`, used by the tests.
  - On the desktop, `rux-emu --share DIR` (and `rux32 run --share DIR`) serves a host folder with `std::fs` (`emu/cli/src/hostfs.rs`).
  - Paths arrive as single components, never `..`. Intermediate symbolic links are refused, so the guest cannot leave DIR.
  - Shared files show the guest's `user` account as owner; the host enforces its own user's rights.
  - The browser version has no share yet.
- **Tests:**
  - host tests: message round trips, a server session against `MemFs`, and `HostDir` confinement;
  - scenario `18-share.txt`, on QEMU and rux-emu: listing, reading, writing and appending, `mkdir`/`mv`/`rm`/`rmdir`, a 169 kB round trip and `df`. The new directive `?hostfile PATH TEXT` checks the result on the host side.

## T1: cryptography (`crates/crypto`)

- **The crate:** `no_std` + `alloc`, no third-party code, one module per primitive:
  - hashes and key derivation: `sha2` (SHA-224/256/384/512 behind a `Hash` trait), `hmac` and `hkdf` (generic over `Hash`), `ct::eq` (constant-time comparison);
  - ciphers: `chacha20`, `poly1305`, `aead` (ChaCha20-Poly1305 per RFC 8439, and an `Aead` enum over it and AES-GCM), `aes` and `gcm` (AES-128/256-GCM);
  - Curve25519: `x25519` (RFC 7748) and `ed25519` (RFC 8032 sign and verify, rejecting S >= l), over a TweetNaCl-style field of 16 limbs in `i64` (`field25519`), which suits RV32's 32×32→64 multiplies;
  - verification only: `bignum` (Montgomery arithmetic on `u32` limbs), `rsa` (PKCS#1 v1.5 and PSS with SHA-256/384/512) and `ecdsa` (P-256 and P-384 from curve parameters, Jacobian coordinates, Shamir's double-scalar multiply; `p256::verify` remains as an alias).
  - AES uses lookup tables and the big-number code is not constant-time; both are noted in the source. ChaCha20-Poly1305 is the preferred cipher.
- **Randomness:** `crypto::rand::Rng` is the generator trait; `ulib::rand::OsRng` implements it over `getrandom`. The kernel generator (`fs/dev.rs`) is now ChaCha20 with fast key erasure: each request re-keys from the first output block, timer readings are hashed into the key on every call, the initial key hashes a burst of timer readings, and writes to `/dev/random` are mixed in.
- **Users:** `textkit::hash` re-exports SHA-256 and HMAC-SHA256 from the crate, so `crypt` and the checksum tools share one implementation. `hashsum` adds `sha224sum`, `sha384sum` and `sha512sum`; `cryptotest [-v]` times the primitives on the running machine.
- **Tests:**
  - host: FIPS 180-4 (including a million `a`s), RFC 7748 (including 1,000 iterations), RFC 8032 and RFC 8439 vectors, plus known answers for every primitive generated with Python's `hashlib` and `cryptography` (`vectors.rs`), with RSA-2048 PKCS#1/PSS and P-256 ECDSA fixtures. Every AEAD and signature case is also checked with a flipped bit.
  - guest: the `cryptography` selftest case recomputes RFC answers on RV32 and checks `getrandom`.

## T2: TLS 1.3 client (`crates/tls`) and HTTPS

- **The crate:** `no_std` + `alloc`, depends only on `crypto`, and does no I/O itself.
  - `client::Client` is a sans-I/O state machine (`feed` bytes in, `take_output` bytes out). It follows RFC 8446:
    - ClientHello with SNI (left out for IP addresses), ALPN `http/1.1`, a 32-byte legacy session id and supported_versions 1.3;
    - X25519 key share only;
    - suites CHACHA20_POLY1305_SHA256 (preferred), AES_128_GCM_SHA256 and AES_256_GCM_SHA384;
    - HelloRetryRequest (message-hash transcript, cookie echo);
    - CertificateVerify with ECDSA P-256/P-384, RSA-PSS and Ed25519; both Finished messages;
    - a compatibility ChangeCipherSpec; KeyUpdate in both directions; NewSessionTicket ignored; alerts sent on failure and close_notify on close.
  - `keys` holds the suites and the HKDF key schedule; `record` holds the record layer (per-direction sequence numbers, inner content types, padding, 16 KiB fragments).
  - `der`, `pem` and `x509` parse certificates: names, validity, RSA/P-256/P-384/Ed25519 keys, subjectAltName (DNS and IP), basicConstraints and keyUsage.
  - `verify::verify_chain` builds the chain from the leaf, trying trusted roots before the certificates the server sent. Each link checks the signature (RSA PKCS#1 v1.5/PSS, ECDSA, Ed25519), the dates, the CA flag, path length and keyCertSign. The host is matched against SAN names with a leftmost-label wildcard (CN only when there are no SANs). Errors are typed (`CertError`): unknown issuer, expired, not yet valid, name mismatch, bad signature, not a CA, chain too long.
  - `stream::TlsStream` drives a `Client` over any `Io` transport.
  - Not supported: P-521 keys, client certificates, resumption and 0-RTT.
- **Trust store:** `/etc/ssl/certs/ca-bundle.pem` holds the Mozilla root set (117 roots). `cargo xtask ca-bundle` regenerates it from the host's `/usr/share/ca-certificates/mozilla/` only, never from `/etc/ssl/certs`, which can hold local proxy CAs.
- **Userland:**
  - `apps::http` uses TLS for `https://` URLs when no proxy is set. The trust store comes from `--cacert`, then `SSL_CERT_FILE`, then the bundle.
  - `curl` gains `-k`/`--insecure` and `--cacert FILE`; it exits 60 on certificate errors and 35 on other TLS errors.
  - `wget` gains `--no-check-certificate` and `--ca-certificate=FILE`; it exits 5 on certificate errors.
  - `tlsinfo [-k] [--cacert FILE] HOST[:PORT]` prints the protocol, suite, ALPN, handshake time, each certificate and the result of verification.
  - The browser version still uses its `fetch` gateway through `https_proxy`.
- **Tests:**
  - host (`cargo test -p tls`): record round trips and padding, the key schedule, DER times and PEM. Chain checks run against a test PKI made by `tests/tls/mkcerts.sh` (RSA root, P-384 intermediate, EC/RSA/Ed25519 leaves, a wrong-name leaf and a leaf-signed impostor). They cover good chains, unknown issuer, an untrusted root sent by the server, expiry, a tampered signature, a non-CA issuer, wildcards and name mismatch. Handshakes and downloads run against `openssl s_server` for every suite and key type, including a HelloRetryRequest (`-stateless`). The bundled roots must parse.
  - Interoperability with OpenSSL covers the key schedule, so the RFC 8448 trace is not used.
  - guest: scenario `19-https.txt` (`@tls` steps, skipped when `openssl` is missing). xtask starts `openssl s_server -WWW` servers with the test PKI (`{{HTTPS}}`, `{{HTTPS_RSA}}`, `{{HTTPS_WRONG}}`) and serves the CA at `/testca.pem`. The steps check downloads with `--cacert` and `SSL_CERT_FILE`, `-k`, certificate-error exit codes, and `tlsinfo`. `@net` steps reach example.com only with `RUX32_NET_EXTERNAL=1`. The `tls_roots` selftest case parses the bundle and checks the ISRG roots' self-signatures.

## T3: SSH (`crates/ssh`, `sshd`, `ssh`, `ssh-keygen`)

- **The crate:** `no_std` + `alloc`, depends only on `crypto`, sans-I/O like `crates/tls`.
  - `wire`: SSH data types (uint32, string, mpint, name-list) and base64. `drbg`: a ChaCha20 generator for padding and nonces.
  - `transport::Transport` is the version exchange plus the binary packet protocol. It supports:
    - key exchange `curve25519-sha256` (and the `@libssh.org` alias), with ssh-ed25519 host keys and key derivation per RFC 4253 §7.2;
    - ciphers `chacha20-poly1305@openssh.com` (preferred), `aes256-gcm@openssh.com` and `aes128-gcm@openssh.com`;
    - strict key exchange (`kex-strict-*-v00@openssh.com`): sequence numbers reset at NEWKEYS, and KEXINIT must come first;
    - re-keying from either side; application messages are held while a key exchange runs;
    - `ext-info` with `server-sig-algs`.
  - `cipher`: OpenSSH's chacha20-poly1305 (one key for the length, one for the payload, the Poly1305 key from block 0) and AES-GCM with the length as associated data. Both AEADs leave the length field out of block alignment.
  - `keys`:
    - Ed25519 keys in the unencrypted `openssh-key-v1` PEM format, public key lines and `SHA256:` fingerprints;
    - user keys `ssh-ed25519`, `rsa-sha2-256/512` (at least 1024 bits) and `ecdsa-sha2-nistp256/384` are verified;
    - `authorized_keys` lines (options are skipped), and `known_hosts` with `[host]:port` names (hashed lines are ignored).
  - `client::Client` and `server::Server` do user authentication (`none`, `password`, and `publickey` with query and signature; a disconnect after 6 failures) and `session` channels: 2 MiB windows, 32 KiB packets, `pty-req`, `shell`, `exec`, `env`, `window-change`, `signal`, `exit-status` and `exit-signal`. Port, agent and X11 forwarding, subsystems (sftp) and keyboard-interactive are refused.
- **Programs:**
  - `sshd [-p PORT] [-h KEY] [-d]` is an S1 service (`/etc/services.d/sshd.conf`). `/etc/rc` makes the host key with `ssh-keygen -A` on first boot.
    - One process per connection. Passwords are checked with `users::check_password`, keys come from `~/.ssh/authorized_keys`, and root may log in only with a key. Unauthenticated connections close after 120 s.
    - A session runs in a pseudo-terminal when the client asks for one (`setsid` + `TIOCSCTTY`), otherwise with pipes. Window changes reach the child as SIGWINCH, and the master is polled with a 50 ms timeout plus `wait4(WNOHANG)`, since the master reports no hangup.
    - Logins go to utmp (`who`, `last`) and to syslog (facility `auth`).
  - `ssh [-p PORT] [-i KEY] [-l USER] [-t|-T] [-q] [-o OPTION=VALUE] [user@]host [command]`:
    - checks `~/.ssh/known_hosts`, asking on first use; a changed key is refused. `-o` accepts StrictHostKeyChecking, UserKnownHostsFile, BatchMode, Port, User and IdentityFile;
    - authentication tries `none`, then `~/.ssh/id_ed25519` (or `-i`), then up to three passwords;
    - interactive sessions use raw mode, pass on window changes and support the `~.` escape. The exit status is the remote one, or 255 on errors.
  - `ssh-keygen` handles `-t ed25519 -f FILE -N '' -C COMMENT`, `-l` (fingerprint), `-y` (public from private) and `-A` (host keys). Passphrases are not supported.
  - `script [-q] [-a] [-c CMD] [FILE]` records a session through a pseudo-terminal.
- **From the host:** `cargo xtask run` and the `rux32` launcher forward host port 2222 to the guest's 22, so `ssh -p 2222 user@localhost` logs in (password `user`). `RUX32_SSH_PORT` changes the port; 0 turns it off. A busy port only skips the forward.
- **Fixes found on the way:** `/proc/<pid>/fd` is now owned by the process's user (so `tty` works for normal users), and the exit path disables interrupts before a task becomes a zombie.
- **Tests:**
  - host (`cargo test -p ssh`): wire types, the cipher round trips, key formats and a key made by OpenSSH, fingerprints, `known_hosts` checks, and full in-memory sessions (key and password login, exec with exit status, window adjust, re-keying). Interop tests run the host's OpenSSH `ssh` against our server for every cipher, and our client against `sshd` when it is installed.
  - guest: scenario `20-ssh.txt` covers the service, `ssh-keygen`, password and key logins over loopback, stdin through `exec`, exit status, `-t`, refused root passwords, a changed host key and `script`. Its `@ssh` steps run the host's `ssh` through the forward with a test key that xtask serves at `/testkey.pub` (`?ssh CMD => TEXT`, `{{SSH_FWD}}`). The `ssh_keys` selftest case checks key generation, PEM round trips, signatures and fingerprints in the guest.

## D1: threads

- **Kernel model:** a process is a thread group. Each thread is a `Task` with its own pid (the thread id), kernel stack, registers, pending signals and signal mask. `tgid` is the leader's pid, which `getpid` returns.
  - The address space, open files, file system context (cwd, root) and signal actions are `Arc<SpinLock<…>>` shared by the threads of a group; `fork` copies them for the child.
  - `ThreadGroup` lists the running threads and holds the group exit status. The leader's `Task` stays in the task table as the process's identity until the parent reaps it, even when the leader thread exits first.
- **`clone`:** `SIGCHLD` alone forks. A thread needs `CLONE_VM|FS|FILES|SIGHAND|THREAD` (other sharing combinations are refused), and may add `SYSVSEM`, `SETTLS` (sets `tp`), `PARENT_SETTID`, `CHILD_SETTID` and `CHILD_CLEARTID`. The thread starts on the given stack with `a0 = 0`. Threads are not children: they send no SIGCHLD and are not reaped with `wait4`.
- **Exit:**
  - `exit` ends one thread. With `CHILD_CLEARTID` (or `set_tid_address`) its tid word is zeroed and its futex woken, which is how `join` works.
  - `exit_group`, and fatal signals, set the group status and SIGKILL the other threads.
  - The last thread to go releases the shared resources, reparents the children, makes the leader a zombie and notifies the parent. A process's CPU time includes its finished threads.
- **Signals:** a signal to a process goes to the first thread that does not block it; `tgkill`/`tkill` target one thread. Job-control stops apply to the receiving thread only.
- **`execve`** in a multi-threaded process first kills the other threads (quietly, without ending the process) and waits for them, so the new program starts with one thread.
- **Futexes** (`proc/futex.rs`): keyed by (address space, address). Waiters sleep on one queue and compare their futex's wake counter, so wake-ups can be spurious, which callers allow for anyway. `FUTEX_WAIT` takes a relative timeout (the tick re-checks timed waiters); `FUTEX_WAKE` returns how many waiters there were, at most the count asked for.
- **/proc:** `/proc` lists processes only; `/proc/PID/task/` lists the threads; `status` has `Threads:` and `stat` ends with the thread count. `ps -L` prints a row per thread (LWP and NLWP columns, also `-o nlwp`), and `top` has a THR column.
- **ulib:**
  - `ulib::thread::spawn(f) -> JoinHandle` gives each thread an mmap'd stack with a guard page. A small assembly stub calls `clone` and runs the closure; `join` waits on the tid futex and frees the stack.
  - `ulib::sync` has `Mutex` (the three-state futex mutex), `Condvar` (a futex sequence counter, with timeouts), `Once`, an unbounded mpsc `channel`, and the yielding `SpinLock` that now guards the heap allocator.
  - Output from `print!` is one `write` per call, so lines from different threads do not interleave mid-line.
- **Programs:**
  - `sort --parallel=N` sorts N slices in threads and merges the runs stably, so the output equals a plain sort.
  - `gzip -p N` compresses 128 KiB pieces in N threads. Each piece ends with an empty stored block (pigz-style), so the pieces join into one ordinary gzip stream.
- **Debugging:** Ctrl-] on the console prints the task table (thread id, process id, state, user pc, and the kernel address each task is blocked at). The scenario runner sends it when a step times out.
- **Tests:** the `threads` selftest case covers:
  - 8 threads with a shared mutex counter, thread ids and `tp`;
  - Condvar ping-pong and channel fan-in;
  - `/proc` thread counts and futex timeouts;
  - `exit` from a thread, a process signal reaching the one unblocked thread, and `execve` from a thread.
  - Also: a ktest for futex keys, a textkit test for pieces that concatenate, and scenario `21-threads.txt` (`ps -L`, `sort --parallel` and `gzip -p` against the single-threaded output).

## D2: page cache and shared file mappings

- **Page cache** (`kernel/src/fs/pagecache.rs`): one `FileCache` per cached file, found by (file system id, inode number). It holds a frame reference for each cached page; mappings take more references to the same frames, so a mapped page stays valid even after it leaves the cache.
  - Inodes opt in with `cache_key()` (ext2, tmpfs and 9P regular files). ext2 reads always go through the cache (`cache_reads()`); the others use it only once the file has been mapped, and then keep `read` coherent with the mappings.
  - `write` goes to the file system first (write-through, as before) and then updates the cached pages. `ftruncate` and `O_TRUNC` drop pages past the end and zero the tail of the last one.
  - When ext2 hands out an inode number, any cache left over from a deleted file with that number is forgotten.
- **File mappings:** a VMA can carry a `FileMap` (cache, file page offset, shared or private). Faults fill pages on demand.
  - Shared mappings (`MAP_SHARED`) map the cached frames themselves, so every process mapping the file, and `read`/`write`, see the same bytes.
  - Private mappings map the cached frames copy-on-write; a write takes a private copy. Private file mappings are no longer copied at `mmap` time.
  - A fault on a page wholly past the end of the file raises SIGBUS. Pages that were already mapped when the file shrank stay mapped (there is no reverse mapping to find them).
  - Filling a page reads the file system, which can sleep, so it never happens with an address space locked: `fault_in` records the miss and fails with EAGAIN, and its caller (the page-fault handler, or `with_mm` for system calls copying user memory) fills the page with the lock released and retries.
  - `fork` shares the pages of shared file mappings and marks private ones copy-on-write, as for other memory.
- **Writeback:** without hardware dirty bits, a page that is mapped by a shared writable mapping counts as changed while it stays mapped (it is written back each time); when such a mapping goes away (`munmap`, `exec`, exit), its pages are marked dirty.
  - Changed pages are written by `msync`, `munmap`, `fsync`/`fdatasync`, `sync`, unmount and reboot, and every 5 seconds by the `flushd` kernel thread.
- **Reclaim:** clean pages that nothing maps are dropped when free memory runs low (before a page is filled, and by `flushd`); empty caches nobody uses are forgotten.
- **exec** maps whole pages of program text and data straight from the page cache, copy-on-write, so processes running the same program share its text and pages are read on first touch. Only the partial pages next to zero-filled memory (bss) are copied. Files that cannot be cached are still read whole.
- **New system calls:** `msync` (all flags write back), `madvise` (`MADV_DONTNEED` drops private pages: anonymous memory reads back as zeros, private file pages are read from the file again; other advice is ignored), `fsync` and `fdatasync`.
- **Reporting:** `/proc/meminfo` has `Cached` and `Dirty` (and `MemAvailable` counts clean cached pages); `free` shows a cache column and `-h`.
- **Tools:** `mapwrite [-s] FILE OFFSET TEXT` writes through a shared mapping (used by the persistence test).
- **Tests:**
  - the `shared_file_mapping` selftest case: a write in one process's mapping is seen by another's and by `read`, `write` is seen by the mapping, private mappings keep their changes, `msync` reaches the file, SIGBUS past the end, and `MADV_DONTNEED`;
  - a ktest for cache fill, update, truncation and reclaim;
  - scenario `06-disk.txt`: text written with `mapwrite` survives a reboot on the ext2 disk, and `/proc/meminfo` shows cached pages.

## Source map

| Path | Purpose |
|---|---|
| `kernel/linker.ld` | Memory layout of the kernel image |
| `kernel/src/arch/riscv32/` | Entry code; later traps, paging and context switch |
| `kernel/src/sbi.rs` | SBI calls: base, DBCN console, SRST reset (with legacy fallbacks) |
| `kernel/src/console.rs` | `print!`/`println!` |
| `kernel/src/panic.rs` | Panic handler: message, backtrace, failure exit |
| `kernel/src/arch/riscv32/{csr,trap}.rs` | CSR access, trap entry/exit, cause decoding |
| `kernel/src/trap.rs` | Trap dispatch |
| `kernel/src/timer.rs` | Periodic tick, uptime |
| `kernel/src/drivers/uart16550.rs` | UART driver |
| `kernel/src/sync/` | Locks |
| `crates/fdt` | Device tree parser |
| `crates/buddy` | Buddy frame allocator |
| `kernel/src/mm/` | Frames, heap, Sv32 page tables, MMIO window |
| `kernel/src/ktest.rs` | In-kernel test runner |
| `kernel/src/proc/` | Tasks and thread groups, context switch, scheduler |
| `kernel/src/proc/futex.rs`, `user/ulib/src/{thread,sync}.rs` | Futexes; user threads, mutexes, condition variables, channels |
| `kernel/src/fs/pagecache.rs`, `kernel/src/mm/aspace.rs` | Page cache and writeback; address spaces with file mappings |
| `kernel/src/sync/{wait,mutex}.rs` | Wait queues, sleeping mutex |
| `emu/core`, `emu/cli` | rux-emu emulator library and command-line front end |
| `emu/core/src/{virtio_net,netgw}.rs` | Emulated network card and the NAT gateway |
| `emu/cli/src/hostnet.rs`, `emu/wasm/src/webnet.rs` | Gateway backends: host sockets, browser `fetch` |
| `crates/rxc`, `tools/rxc` | The rxc compiler and its host front end |
| `tests/rxc/` | rxc golden programs (valid Rust) |
| `crates/p9` | 9P2000.L messages (shared folders) |
| `kernel/src/fs/p9fs.rs`, `kernel/src/drivers/virtio/p9.rs` | 9P client file system and virtio-9p driver |
| `emu/core/src/p9srv.rs`, `emu/cli/src/hostfs.rs` | Emulated virtio-9p device, its server and the host-folder backend |
| `crates/net` | TCP/IP stack (Ethernet, ARP, IPv4, ICMP, UDP, TCP) |
| `kernel/src/net/` | Sockets: socket files, Unix sockets, internet sockets and network devices |
| `kernel/src/drivers/virtio/net.rs` | virtio-net driver |
| `crates/textkit` | Regex, hashes, DEFLATE/gzip, float maths (shared by programs) |
| `crates/crypto` | Hashes, HMAC/HKDF, AEADs, X25519, Ed25519, RSA and ECDSA (P-256/P-384) verification |
| `crates/tls` | TLS 1.3 client, X.509 parsing and chain verification |
| `crates/ssh` | SSH-2 transport, keys, client and server |
| `user/apps/src/bin/{sshd,ssh,ssh-keygen,script}.rs`, `user/apps/src/sshutil.rs` | SSH programs and their shared helpers |
| `user/rootfs/etc/ssl/certs/ca-bundle.pem` | Trusted root certificates (Mozilla set) |
| `tests/tls/mkcerts.sh` | Test PKI for the TLS host tests and scenario 19 |
| `tests/utils/` | Golden tests for user programs (`cargo xtask utils-test`) |
| `xtask/` | `cargo xtask build/run/test` |
| `kernel/src/drivers/virtio/{gpu,input}.rs`, `kernel/src/fs/{gfxdev,memfd,pty}.rs`, `kernel/src/mm/shared.rs` | Graphics devices, memfds, pseudo-terminals, shared mappings (see GUI.md) |
| `crates/gfx`, `crates/wsproto`, `crates/vt`, `user/gui` | Drawing and fonts, window protocol, terminal emulation, the window server, desktop and applications (see GUI.md) |

## Planned subsystems

Memory (M2), tasks and scheduler (M3), user mode and syscalls (M4), process model (M5), VFS and devices (M6), ext2 storage (M7), signals and job control (M8). See PLAN.md §7.
