# Rux32 architecture (draft)

This document tracks the kernel's actual design. It grows with each milestone; [PLAN.md](PLAN.md) §5 holds the target design.

## Boot flow (M0)

1. QEMU loads OpenSBI (M-mode) and the kernel ELF at `0x8020_0000`.
2. OpenSBI jumps to `_start` (`kernel/src/arch/riscv32/mod.rs`) in S-mode with `a0` = hart id and `a1` = DTB address.
3. `_start` sets `gp` and `sp` (64 KiB boot stack from `kernel/linker.ld`), zeroes `.bss`, and calls `kmain`.
4. `kmain` (`kernel/src/main.rs`) prints a banner through the SBI debug console (`kernel/src/sbi.rs`) and powers off with SBI SRST.

## Source map

| Path | Purpose |
|---|---|
| `kernel/linker.ld` | Memory layout of the kernel image |
| `kernel/src/arch/riscv32/` | Entry code; later traps, paging and context switch |
| `kernel/src/sbi.rs` | SBI calls: base, DBCN console, SRST reset (with legacy fallbacks) |
| `kernel/src/console.rs` | `print!`/`println!` |
| `kernel/src/panic.rs` | Panic handler: prints the message and reports failure to the platform |
| `xtask/` | `cargo xtask build/run/test` |

## Planned subsystems

Memory (M2), tasks and scheduler (M3), user mode and syscalls (M4), process model (M5), VFS and devices (M6), ext2 storage (M7), signals and job control (M8). See PLAN.md §7.
