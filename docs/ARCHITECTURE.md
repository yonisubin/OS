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
| `kernel/src/proc/` | Tasks, context switch, scheduler |
| `kernel/src/sync/{wait,mutex}.rs` | Wait queues, sleeping mutex |
| `xtask/` | `cargo xtask build/run/test` |

## Planned subsystems

Memory (M2), tasks and scheduler (M3), user mode and syscalls (M4), process model (M5), VFS and devices (M6), ext2 storage (M7), signals and job control (M8). See PLAN.md §7.
