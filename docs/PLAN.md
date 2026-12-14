# Rux32 project plan: a UNIX-like operating system in Rust for RISC-V 32-bit

## Context

The goal is a complete, self-contained operating system:

- It targets a **32-bit RISC-V CPU** (RV32).
- Its kernel is **UNIX-like**: processes, `fork`/`exec`, files, a tree-shaped filesystem, pipes, signals, a shell.
- It is written **entirely in Rust**.
- It includes a **toolchain that turns Rust into RISC-V machine code**.

Key decisions:
- **Compiler:** build with the official `rustc`/LLVM toolchain now. Add the project's own Rust-subset compiler later, as a milestone of its own, so the OS ships early.
- **Hardware:** QEMU `virt` machine (riscv32). Real boards are out of scope for v1.

The working name is **Rux32**; it can be renamed later.

---

## 1. Goals and non-goals

**Goals (v1.0)**
1. It boots on `qemu-system-riscv32 -machine virt` to a login-less shell on the serial console.
2. It follows the classic UNIX process model: `fork` (copy-on-write), `execve` (ELF), `wait`, `exit`, process groups, and signals.
3. It has a VFS with a mounted root filesystem (ext2) on virtio-blk, plus `devfs`, `tmpfs`/`procfs`, and pipes.
4. Scheduling is preemptive and multitasking. User and kernel memory are isolated with Sv32 paging.
5. It ships a userland written in Rust: `init`, `sh` (pipes and redirection), and about 25 coreutils.
6. One command (`cargo xtask run`) builds the kernel, builds the userland, creates the disk image, and boots it.
7. It has its own compiler, `rxc`. `rxc` compiles a defined Rust subset to RV32IM ELF executables. At the end, `rxc` compiles itself and runs **on Rux32**.
8. Automated tests run in CI: host unit tests, plus kernel and userland integration tests in QEMU.
9. **Easy to install and try, including on mobile.** Each release ships ready-made downloads with a one-line installer. A **web version** runs Rux32 in any browser, including phones, with nothing to install. See §11.

**Non-goals (v1)**
- POSIX certification, a GUI (added later, see GUI.md), and real hardware drivers.
- Full Rust language support in `rxc`. Traits, generics, and lifetimes are limited; see §6.
- Networking. It is a stretch milestone.

---

## 2. Target platform spec

| Item | Spec |
|---|---|
| ISA | RV32IMAC + Zicsr + Zifencei (`riscv32imac`); no FPU in v1 |
| Privilege | M-mode = OpenSBI firmware (QEMU default `-bios`); kernel runs in **S-mode**; programs in **U-mode** |
| MMU | **Sv32**: 2-level page tables, 4 KiB pages, 4 MiB megapages |
| Machine | QEMU `virt`, 128 MiB RAM at `0x8000_0000`; 1 hart first, SMP (up to 4) in a later milestone |
| Console | NS16550A UART @ `0x1000_0000` (IRQ 10) |
| Interrupts | PLIC @ `0x0c00_0000`; timer via SBI `set_timer` (CLINT under OpenSBI) |
| Storage | virtio-mmio block device @ `0x1000_1000`+ (IRQ 1..8) |
| RTC / power | Goldfish RTC @ `0x0010_1000`; poweroff/reboot via SBI SRST (or syscon @ `0x10_0000`) |
| Hardware discovery | Parse the Device Tree Blob passed in `a1` at boot; addresses are never hard-coded beyond fallbacks |

**Memory layout (virtual, Sv32)**
- `0x0000_1000 – 0xBFFF_FFFF`: user space. Program text is at `0x1_0000`. The heap grows up via `brk`. `mmap` areas are below the stack. The stack top is at `0xBFFF_F000`.
- `0xC000_0000 – 0xFFFF_FFFF`: kernel (higher half, 1 GiB). Physical RAM is direct-mapped at `0xC000_0000 + (pa - 0x8000_0000)`. MMIO is mapped in a reserved window. Every process page table shares the kernel mappings.

**ABI**
- Calling convention: the standard RISC-V ilp32 psABI.
- **System calls:** `ecall` from U-mode. The syscall number goes in `a7` and arguments in `a0–a5`. The return value comes back in `a0`, with negative errno for errors. Numbering follows the **Linux generic (asm-generic/unistd.h) table**. This leaves the option open of porting musl or C programs later.
- **Executables:** static ELF32, `EM_RISCV`, `ET_EXEC` (PIE in a later milestone). At process start the stack holds `argc, argv[], envp[], auxv[]`, in the System V layout.

---

## 3. Toolchain and build system spec ("Rust → machine code", phase 1)

- **Compiler:** stable `rustc`, pinned to an exact version in `rust-toolchain.toml` with the `riscv32imac-unknown-none-elf` target and the `llvm-tools` component. Targets:
  - Kernel: `riscv32imac-unknown-none-elf` (built-in, `no_std`, `core` + `alloc`, prebuilt by the Rust project, so no nightly is needed).
  - Userland: the same built-in target with `user/linker.ld` and the `ulib` runtime. A custom `riscv32imac-unknown-rux` target (which needs nightly `-Zbuild-std`) is needed only for the stretch Rux `std` port.
- **Linker:** `rust-lld`, with hand-written linker scripts: `kernel/linker.ld` (higher-half, entry `_start` at physical `0x8020_0000`, where OpenSBI jumps) and `user/linker.ld`.
- **Build orchestrator:** `cargo xtask` (the xtask pattern: a host-side Rust binary in the workspace), so no Makefiles are needed.
  - `xtask build [--release]`: builds the kernel ELF and all user programs.
  - `xtask image`: builds `disk.img` (ext2) with the host-side `mkfs-rux` crate (pure Rust, no e2fsprogs dependency). The image contains `/bin`, `/etc`, `/dev`, `/tmp`, and `/home`.
  - `xtask run [--gdb] [--smp N]`: launches QEMU with the right flags.
  - `xtask test`: runs host unit tests, then the kernel test build in QEMU, then the userland integration scripts.
  - `xtask objdump | addr2line`: debugging helpers that use the `llvm-tools` binaries.
- **CI:** GitHub Actions on Ubuntu. Install `qemu-system-misc` and the pinned toolchain, then run `cargo xtask test`.

---

## 4. Repository layout (Cargo workspace)

```
OS/
├── Cargo.toml                 # workspace
├── rust-toolchain.toml
├── .cargo/config.toml         # xtask alias, target-specific rustflags
├── docs/                      # PLAN.md, ARCHITECTURE.md, SYSCALLS.md, ABI.md, RXC_LANGUAGE.md
├── xtask/                     # build/run/test orchestrator (host)
├── kernel/                    # the kernel binary crate
│   ├── linker.ld
│   └── src/
│       ├── main.rs            # kmain
│       ├── arch/riscv32/      # entry.S, trap.S, csr, sbi, sv32 paging, context switch
│       ├── mm/                # frame allocator (buddy), kernel heap, address spaces, COW, mmap
│       ├── proc/              # task struct, scheduler, fork/exec/wait/exit, signals, ELF loader
│       ├── syscall/           # dispatch table + per-area handlers
│       ├── fs/                # vfs, fd table, pipe, devfs, tmpfs, procfs, ext2
│       ├── drivers/           # uart16550, plic, virtio (mmio + blk, later net), rtc
│       ├── tty/               # line discipline, termios subset, job control
│       ├── sync/              # spinlock, sleeplock/mutex, wait queues
│       └── test/              # in-kernel test runner (feature "ktest")
├── crates/                    # no_std libraries shared and host-testable
│   ├── fdt/                   # device-tree parser
│   ├── elf/                   # ELF32 parser
│   ├── ext2/                  # ext2 on-disk structs + logic (used by kernel AND mkfs)
│   ├── buddy/                 # physical allocator (host-testable)
│   └── abi/                   # syscall numbers, errno, structs (shared kernel/user)
├── user/
│   ├── ulib/                  # runtime: _start, syscall wrappers, allocator, print!, args, env
│   ├── init/  sh/             # PID 1, the shell
│   └── coreutils/             # ls cat echo mkdir rmdir rm cp mv ln touch wc head tail grep
│                              # ps kill sleep pwd env true false uname clear mount df stat
├── tools/mkfs-rux/            # host tool producing ext2 images
├── emu/                       # rux-emu: RV32 emulator in Rust (native CLI + WebAssembly), see §11
│   ├── core/                  # CPU (RV32IMAC, M/S/U, Sv32), CLINT, PLIC, UART16550, virtio-blk
│   ├── cli/                   # `rux-emu kernel.elf disk.img` for desktop/Termux
│   └── wasm/                  # wasm-bindgen wrapper
├── web/                       # browser front-end: xterm.js terminal, mobile key bar, PWA manifest
├── install/                   # install.sh / install.ps1 one-line installers
└── rxc/                       # own compiler (phase 2), see §6
    ├── rxc-lex  rxc-parse  rxc-sema  rxc-ir  rxc-codegen-rv32  rxc-asm  rxc-link  rxc-driver
    └── tests/
```

---

## 5. Kernel architecture spec

**Style:** a monolithic, preemptible kernel. `unsafe` is confined to `arch/`, `mm/`, and `drivers/`, and each `unsafe` block carries a documented safety comment. Every other subsystem uses safe abstractions over them.

**Boot**
1. OpenSBI jumps to `_start` (S-mode, `a0` = hartid, `a1` = DTB).
2. Assembly sets up a stack, zeroes `.bss`, installs an early identity map plus the higher-half map, enables `satp`, and jumps high.
3. `kmain` parses the DTB, then initializes in order: frame allocator, kernel heap, UART console, trap vector, PLIC, timer, virtio-blk, VFS mount of `/`.
4. `kmain` spawns `/sbin/init`.

**Traps:** a single `stvec` entry. A trap frame is saved per task on the kernel stack, and kernel and user traps are handled separately. Exceptions handled: `ecall`, page faults (used for COW, lazy allocation, stack growth, and `SIGSEGV`), illegal instruction (`SIGILL`), and misaligned access. Interrupts handled: timer and external (PLIC).

**Memory management**
- Physical: a buddy allocator over the RAM reported by the DTB, with a per-frame refcount for COW.
- Kernel heap: a `GlobalAlloc`, implemented as a slab allocator for small sizes that falls back to buddy.
- Address spaces: `AddressSpace { page_table, vmas: BTreeMap<VirtAddr, Vma> }`. VMAs carry permissions, a backing source (anonymous or file), and flags.
- `fork` performs COW. Pages are allocated lazily. Supported syscalls: `brk`, `mmap`/`munmap` (anonymous and private file mappings), `mprotect`.

**Processes and scheduling**
- `Task` holds: pid, ppid, pgid, sid, state, credentials (uid/gid), address space, fd table (`Arc`), cwd, signal state, kernel stack, and saved context.
- The scheduler is round-robin with priorities and a 10 ms timer tick. Sleeping is done through wait queues.
- The SMP milestone adds per-hart run queues.
- Process lifecycle: zombie reaping, orphans re-parented to init, `wait4` with `WNOHANG`.

**Signals:** `kill`, `sigaction`, `sigprocmask`, `sigreturn` (with a trampoline in a user page), and the default actions. The terminal sends `SIGINT`/`SIGTSTP`; `SIGCHLD` is delivered on child exit.

**VFS and filesystems**
- Core abstractions: the traits `Inode`, `FileOps`, and `SuperBlock`; a dentry cache; mount table; path resolution with symlinks; and permission checks (rwx, uid/gid).
- Filesystems: **ext2**, read and write, through the shared `crates/ext2`, with a block cache. Also **devfs** (`/dev/console`, `tty`, `null`, `zero`, `vda`), **tmpfs** (`/tmp`), **procfs** (`/proc/<pid>/stat`, `/proc/meminfo`), and anonymous **pipes**.

**Drivers:** UART16550 (interrupt-driven RX ring), PLIC, virtio-mmio transport with split virtqueues, virtio-blk, and the goldfish RTC. A stretch goal adds virtio-net.

**TTY:** canonical and raw modes, echo, erase/kill, ^C/^Z/^D, a `termios` subset via `ioctl(TCGETS/TCSETS)`, and foreground process groups.

**Syscall set for v1** (Linux generic numbering)
- Process: `exit`, `exit_group`, `clone` (fork semantics), `execve`, `wait4`, `getpid`, `getppid`, `setpgid`, `getpgid`, `setsid`, `getuid`, `getgid`, `setuid`, `setgid`, `kill`, `rt_sigaction`, `rt_sigprocmask`, `rt_sigreturn`, `sched_yield`, `nanosleep`, `uname`, `reboot`.
- Files: `openat`, `close`, `read`, `write`, `readv`, `writev`, `lseek`, `fstat`, `newfstatat`, `getdents64`, `mkdirat`, `unlinkat`, `linkat`, `symlinkat`, `readlinkat`, `renameat2`, `fchmodat`, `fchownat`, `faccessat`, `ftruncate`, `dup`, `dup3`, `fcntl`, `pipe2`, `ioctl`, `chdir`, `getcwd`, `mount`, `umount2`, `sync`.
- Memory: `brk`, `mmap`, `munmap`, `mprotect`.
- Time: `clock_gettime`, `gettimeofday`, `times`.

---

## 6. Own compiler spec: `rxc` ("Rust → machine code", phase 2)

**Purpose:** a self-written compiler that translates a **defined subset of Rust** ("Rux-Rust", specified in `docs/RXC_LANGUAGE.md`) into RV32IM machine code. Its output is static ELF executables that run on Rux32. `rxc` is written in that same subset, so it can eventually compile itself.

**Pipeline:**
1. **Lexer:** produces tokens with spans.
2. **Parser:** a hand-written recursive-descent parser with Pratt expressions, producing an AST.
3. **Semantic analysis:** name resolution, modules, type checking and inference (local Hindley-Milner-lite), and simplified borrow rules. Phase A covers move checking and `&`/`&mut` exclusivity within a function; full NLL is not a goal.
4. **IR lowering:** a typed three-address SSA-style IR (`rxc-ir`), monomorphized.
5. **Optimizations:** constant folding, dead-code elimination, copy propagation, and simple inlining.
6. **Code generation:** RV32IM instruction selection with a linear-scan register allocator, following the ilp32 calling convention.
7. **Assembler (`rxc-asm`):** encodes instructions to bytes and handles relocations.
8. **Linker (`rxc-link`):** links objects and the `rxc` runtime into a static ELF32 executable that matches Rux32's process ABI.

**Language subset, by stage**
- **Stage 1:** integers (`i8`–`u32`, `usize`), `bool`, `char`, functions, `let`/`mut`, `if`/`while`/`loop`/`for` over ranges, `struct`, `enum` with data, `match`, references, raw pointers, `unsafe`, fixed arrays and slices, `const`/`static`, modules within one crate, and inline syscalls via an `asm!`-lite intrinsic.
- **Stage 2:** `impl` blocks with methods, monomorphized generics, simple traits with static dispatch only, `Option` and `Result` with `?`, `Box`, `Vec`, `String` in a small `rxc-std` built on Rux32 syscalls, closures without captures-by-move edge cases, and multi-file crates.
- **Out of scope:** `async`, macros beyond a fixed builtin set (`println!`, `vec!`, `assert!`), trait objects (optional stretch), lifetimes beyond elision, procedural macros, and the full Rust standard library.

**Correctness strategy**
- A golden test suite of programs, each compiled with both `rxc` and `rustc`. Both binaries run in QEMU user mode (`qemu-riscv32`) and in Rux32, and their outputs are compared.
- Instruction encodings are checked against `llvm-objdump` disassembly.

**Bootstrapping**
- **Stage 0:** `rxc` is built by `rustc` for the host.
- **Stage 1:** `rxc` compiles itself for Rux32.
- **Stage 2:** Stage 1 running on Rux32 compiles `rxc` again. Its output must be byte-identical to Stage 1's output.

---

## 7. Milestones

Each milestone has a goal and exit criteria that can be checked. Every milestone ends with the CI pipeline green and docs updated.

| # | Milestone | Goal / deliverables | Exit criteria |
|---|---|---|---|
| **M0** | Scaffolding & toolchain | Workspace, `rust-toolchain.toml`, `xtask` (build/run), linker script, CI, docs skeleton | `cargo xtask run` boots and prints "Rux32 booting" via SBI console, then shuts down via SBI |
| **M1** | Bare-metal foundation | UART driver, `print!`/`log`, panic handler with backtrace via frame pointers, DTB parsing, trap vector, SBI timer ticks | Kernel prints memory map from DTB; timer IRQ counts ticks; a deliberate fault prints a decoded trap report |
| **M2** | Memory management | Buddy frame allocator, Sv32 page tables, higher-half kernel, kernel heap (`alloc` works) | In-kernel tests (`ktest`) for allocator/paging pass; `Vec`/`BTreeMap` usable in kernel |
| **M3** | Tasks & scheduler | Kernel threads, context switch, preemptive round-robin, spinlocks/sleeplocks, wait queues | Two kernel threads interleave output under preemption; lock tests pass |
| **M4** | User mode & syscalls | U-mode entry, syscall dispatch, ELF loader, embedded initrd user program, `ulib` (`_start`, `write`, `exit`) | A Rust user program, linked into the kernel, prints "hello from user space" and exits; a bad pointer passed to a syscall returns `EFAULT` without crashing the kernel |
| **M5** | Process model | `fork` (COW), `execve`, `wait4`, `exit`, `getpid`, `brk`, page-fault handling, argv/envp/auxv | User test forks 100 children, each execs, all reaped; COW verified by memory accounting |
| **M6** | VFS + devices | VFS core, fd tables, devfs, tmpfs, pipes, PLIC + interrupt-driven UART, TTY line discipline | `echo hi \| cat`-style pipe test passes with a minimal built-in shell; ^C delivers a signal stub |
| **M7** | Storage & ext2 | virtio-mmio + virtio-blk, block cache, ext2 read/write, `mount`, `mkfs-rux` host tool, `xtask image` | Kernel boots `/sbin/init` from the ext2 disk; files written in Rux32 persist across reboot and are readable by the host tool |
| **M8** | Signals & job control | Full signal delivery/`sigreturn`, process groups, sessions, foreground TTY control, `SIGCHLD` | `sleep 100` interrupted by ^C; `cat` stopped with ^Z and resumed with `fg` |
| **M9** | Userland v1 | `init` (reads `/etc/inittab`-lite, respawns shell), `sh` (pipes, `< > >>`, `&&`/`\|\|`, `;`, `&`, variables, `cd`, `exit`, `fg`/`bg`/`jobs`), ~25 coreutils, procfs | Scripted QEMU integration suite (expect-style over serial) runs ~50 shell scenarios green |
| **M10** | Hardening & polish | Users/permissions, `mmap`/`mprotect`, `clock_gettime` via RTC, `reboot`/`poweroff`, kernel log levels, stress tests, `docs/` complete | 24h-equivalent stress script (fork bombs with limits, fs churn) runs without panic or leak; **Rux32 v1.0 tag** |
| **W1** | Releases & installer *(runs alongside, starting after M0)* | CI publishes a GitHub Release on each tag: `rux32-<ver>.zip` (kernel ELF, `disk.img`, run scripts); `install.sh`/`install.ps1`; a Docker image `rux32` with QEMU inside; Codespaces devcontainer | On a fresh Linux, macOS, or Windows machine, the one-liner installs and boots Rux32 in under 2 minutes; `docker run -it rux32` boots too |
| **W2** | `rux-emu` emulator *(starts after M4, done by M7)* | RV32IMAC interpreter with M/S/U, Sv32, CLINT, PLIC, UART, virtio-blk; runs OpenSBI `fw_jump` + unchanged Rux32 kernel; native CLI | Full integration suite passes on `rux-emu` as well as QEMU (CI runs both) |
| **W3** | Try-in-browser / mobile *(after W2)* | `rux-emu` compiled to WASM; `web/` page with xterm.js, on-screen Ctrl/Esc/Tab/arrow key bar, file-system persisted in IndexedDB, installable PWA; deployed to GitHub Pages by CI | On an Android and an iOS phone, opening the URL boots to the shell in under 10 s; files survive reload; works offline after first visit |
| **M11** | `rxc` stage 1 | Lexer, parser, sema, IR, RV32 codegen, assembler, linker for Stage-1 subset; host-built | Golden suite (≥100 programs) compiled by `rxc` produces correct output on Rux32; `rxc`-built `echo`/`cat` replace the rustc ones in an image variant |
| **M12** | `rxc` stage 2 + self-host | Generics, traits, `rxc-std`, optimizer; port `rxc` source to the subset; run `rxc` on Rux32 | `rxc` compiles itself on Rux32; stage-1 and stage-2 binaries byte-identical; can edit-compile-run a program entirely inside Rux32 |
| **S1** *(stretch)* | SMP | Per-hart run queues, IPIs via SBI, TLB shootdown | Boots with `--smp 4`; stress suite passes |
| **S2** *(stretch)* | Networking | virtio-net, minimal TCP/IP stack (or `smoltcp`), sockets syscalls | `ping` and a tiny HTTP fetch from the guest |
| **S3** *(stretch)* | Ecosystem | Rux `std` target for rustc; musl port for C programs; simple text editor | Unmodified small `std` Rust program builds and runs |
| **S4** *(stretch)* | Real hardware | Port to an RV32 board/FPGA SoC with an MMU (e.g., LiteX + VexRiscv) | Boots to shell on hardware |

Suggested order of work: M0 → M10 in sequence (the OS), then M11 → M12 (the compiler). The `rxc` lexer and parser can start in parallel after M4, because they are host-testable.

---

## 8. Testing strategy

- **Host unit tests (`cargo test`):** the `crates/*` libraries (fdt, elf, ext2, buddy, abi), `mkfs-rux`, and every `rxc` crate. These are `no_std`-compatible and test with `std` on the host.
- **In-kernel tests:** the `ktest` feature builds a kernel that runs registered test functions (via a custom test framework) and exits QEMU through SBI with a pass or fail code.
- **Integration tests:** `xtask test` boots the full image. A Rust harness drives the serial console: it sends commands and matches expected output with timeouts. The scenarios live in `tests/scenarios/*.txt`.
- **Compiler tests:** golden programs with expected stdout. Each is compiled by both `rxc` and `rustc` and the results are compared. There is also an encoder round-trip check against `llvm-objdump`.
- **CI:** every push runs all of the above. A failing QEMU test uploads the serial log as an artifact.

## 9. Key risks and mitigations

- **Debugging the kernel is hard.** Mitigations: a `--gdb` flag on `xtask run`, symbolized panics, verbose trap dumps, and small milestones that each produce visible output.
- **Unsafe code bugs (memory corruption).** Mitigations: keep the unsafe surface minimal and documented, run host tests under Miri where possible, and add debug-mode guard pages around kernel stacks.
- **ext2 complexity.** Mitigation: kernel and host share one crate, so the host tool tests the on-disk logic exhaustively.
- **`rxc` scope creep.** Mitigations: the language subset is frozen in `docs/RXC_LANGUAGE.md` before M11 starts, and self-hosting requires only that `rxc` is written in its own subset.
- **Toolchain churn.** Mitigation: stay on stable Rust, pin an exact version, and bump it deliberately.

## 10. Verification (end to end)

1. `cargo xtask run` boots QEMU to a `$ ` prompt. Then `ls /bin`, `echo hello > /tmp/a && cat /tmp/a`, `ps | grep sh`, and `sleep 5` interrupted by ^C all behave correctly.
2. `cargo xtask test` passes: host unit tests, `ktest` in QEMU, and the full shell scenario suite.
3. After M12, run inside Rux32: `rxc /src/hello.rs -o /tmp/hello && /tmp/hello` prints the expected output, and `rxc` rebuilding itself yields a byte-identical binary.
4. CI is green on the development branch for each milestone.
5. On a phone, the GitHub Pages URL boots to the shell and "Run self-test" passes. On a clean desktop machine, the one-line installer followed by `rux32 test` passes.

## 11. Installing and trying Rux32 (desktop and mobile)

| Who | How | What happens |
|---|---|---|
| **Anyone, any device (incl. phones)** | Open the GitHub Pages link | The browser runs `rux-emu` (WASM) and boots the real kernel and disk image. A touch-friendly terminal adds a key bar with Ctrl, Esc, Tab, arrows, and `\|`. It can be "installed" to the home screen as a PWA and works offline. |
| **Desktop, quick** | `curl -fsSL <repo>/install/install.sh \| sh` (Linux/macOS) or `irm <repo>/install/install.ps1 \| iex` (Windows) | Downloads the latest release and installs QEMU if missing (via apt/dnf/brew/winget), falling back to the bundled `rux-emu` binary. Adds a `rux32` command; `rux32` boots to the shell and `rux32 test` runs the bundled self-test. |
| **Desktop, no host changes** | `docker run -it ghcr.io/yonisubin/rux32` | Boots in a container that has QEMU. |
| **Zero install, full dev env** | "Open in GitHub Codespaces" button (devcontainer) | Browser VS Code with the toolchain ready, where `cargo xtask run` works. This also works from a tablet. |
| **Android power users** | Termux: `pkg install qemu-system-riscv32-headless` (if Termux packages it), or run the `rux-emu` Android/aarch64 binary that ships in releases | Native-speed console on the phone. |
| **Developers** | `git clone` → `cargo xtask run` | Builds from source (§3). |

**Testing on mobile.** The web page includes a **"Run self-test"** button. It boots the image with `init.test=1`, runs the integration scenarios inside the guest, and shows pass/fail. This is the same suite CI runs, so anyone can verify a build from a phone.

**Why a custom emulator.** QEMU cannot run in a phone browser. Writing the emulator in Rust keeps the whole project in one language, and the emulator only has to model the devices Rux32 uses. Its machine description matches the QEMU `virt` board, so the same kernel binary runs unchanged on both. Running CI on both also catches bugs that would be hidden by one emulator's quirks.

## 12. Status

| Milestone | Status |
|---|---|
| M0–M10 | Done |
| W1–W3 | Done. The release workflow runs on `v*` tags; GitHub Pages must be enabled for the web version. |
| M11 | Done |
| M12 | Partly done |
| S1–S4 | Not started |

Phase 2 (a complete basic system, then networking):

| Milestone | Status |
|---|---|
| U1 kernel groundwork (poll, kernel log, accounting, new system calls) | Done |
| U2 interactive shell (line editing, history, functions, case, here-documents) | Done |
| U3 everyday tools (about 110 programs, editors, pager, manuals, browser screen terminal) | Done |
| U4 users and login | Done |
| N1 sockets and Unix-domain sockets | Done |
| N2 virtio-net, TCP/IP stack (`crates/net`), ICMP/UDP/TCP sockets, ifconfig/ip/route/arp/ping | Done |
| N3 DHCP client, DNS resolver, nslookup/host | Done |
| N4 TCP keep-alive, nc, telnet, netstat/ss | Done |
| N5 wget, curl, httpd, tftp, ntpdate; host test fixtures | Done |
| N6 networking in rux-emu: virtio-net, NAT gateway (DHCP, DNS, TCP/UDP), host sockets on desktop, `fetch` proxy in the browser | Done |
| N7 TLS in the guest | Moved to phase 3 (T2) |

Phase 3 (services, then security, developer platform, kernel maturity):

| Milestone | Status |
|---|---|
| S1 init system with supervised services (`service`, `/etc/services.d`, `SO_PEERCRED`) | Done |
| S2 syslogd, logger, logrotate, cron/crontab, at/atq/atrm | Done |
| S3 host folder sharing (virtio-9p): `run --share DIR`, `/mnt/host` | Done |
| T1 cryptography (`crates/crypto`), ChaCha20 kernel random generator | Done |
| T2 TLS 1.3 client (`crates/tls`), HTTPS in wget/curl, `tlsinfo` | Done |
| T3 SSH (`crates/ssh`, `sshd`, `ssh`, `ssh-keygen`, `script`) | Done |
| D1 threads (`clone` threads, futex, `ulib::thread`/`ulib::sync`, `sort --parallel`, `gzip -p`) | Done |
| D2 page cache and shared file mappings (`msync`, `madvise`, `fsync`, exec from the cache) | Done |
| D3–D5 C toolchain, rxc self-host, pkg | Planned |
| K1–K3 SMP, demand paging and swap, ptrace/debugger | Planned |

Graphical desktop (see [GUI_PLAN.md](GUI_PLAN.md) and [GUI.md](GUI.md)):

| Milestone | Status |
|---|---|
| G1 virtio GPU, keyboard and tablet in rux-emu; QEMU `--gui`; browser screen | Done |
| G2 kernel GPU and input drivers, `/dev/fb0`, `/dev/input`, shared mappings | Done |
| G3 memfd (Unix sockets come from N1) | Done |
| G4 drawing library, window protocol, toolkit | Done |
| G5 window server and desktop, started by init | Done |
| G6 pseudo-terminals and applications (terminal, files, editor, monitor, viewer) | Done |
| G7 browser and phone support, tests, documentation | Done |

Where the work differs from the plan:
- **SBI.** `rux-emu` implements the SBI itself instead of running OpenSBI.
- **rxc architecture.** `rxc` is one crate that generates code from a typed AST. It does not use the planned SSA IR with optimizer passes.
- **M12.** `rxc` runs inside Rux32 and compiles programs there, so you can edit, compile and run entirely in the OS. It is not yet written in its own subset, so it cannot bootstrap itself (see ARCHITECTURE.md).

## 13. Earlier next steps (historical)

- **M0 is done:** the workspace, toolchain pin, `cargo xtask build/run/test`, the kernel linker script, a minimal `_start` → `kmain` that prints over the SBI console and shuts down, and CI.
- **Next:** M1 (UART driver, DTB parsing, trap vector, timer ticks). W1 (release bundles and installers) can start in parallel.

