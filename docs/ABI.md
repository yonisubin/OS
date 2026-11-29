# Rux32 ABI (draft)

## Boot

| Item | Value |
|---|---|
| Firmware | OpenSBI `fw_dynamic` (M-mode) |
| Kernel load / entry address | `0x8020_0000`, symbol `_start`, S-mode |
| Registers at entry | `a0` = hart id, `a1` = physical address of the flattened device tree |
| State at entry | MMU off (`satp` = 0), interrupts disabled |

## Calling convention

The RISC-V `ilp32` psABI (soft-float). Kernel and userland are built with frame pointers enabled (`-C force-frame-pointers=yes`), which allows simple stack backtraces.

## System calls (from M4)

- Instruction: `ecall` from U-mode.
- Number in `a7`, arguments in `a0`–`a5`, result in `a0`.
- Errors are returned as `-errno`, in the range -4095..-1.
- Numbers and errno values follow the Linux asm-generic tables (see [SYSCALLS.md](SYSCALLS.md)).

## Executables (from M4)

Static ELF32, `EM_RISCV`, little-endian, `ET_EXEC`, linked at `0x0001_0000`. The initial stack follows the System V layout, top-down: strings, then `auxv` (`AT_PHDR`, `AT_PHNUM`, `AT_PAGESZ`, `AT_ENTRY`, `AT_NULL`), then `envp` (NULL-terminated), then `argv` (NULL-terminated), then `argc` at `sp`.

## Virtual memory layout (from M2)

| Range | Use |
|---|---|
| `0x0000_0000 – 0x0000_0FFF` | Unmapped (null guard) |
| `0x0001_0000 – …` | Program text, data, `brk` heap ↑ |
| `… – 0xBFFF_F000` | `mmap` area ↓, user stack ↓ |
| `0xC000_0000 – 0xFFFF_FFFF` | Kernel: direct map of RAM, MMIO window |
