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
| `xtask/` | `cargo xtask build/run/test` |

## Planned subsystems

Memory (M2), tasks and scheduler (M3), user mode and syscalls (M4), process model (M5), VFS and devices (M6), ext2 storage (M7), signals and job control (M8). See PLAN.md §7.
