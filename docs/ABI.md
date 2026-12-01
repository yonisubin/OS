# Rux32 ABI

## Boot

| Item | Value |
|---|---|
| Firmware | OpenSBI `fw_dynamic` (M-mode) on QEMU; `rux-emu` implements SBI itself |
| Kernel load address | physical `0x8020_0000` (ELF entry `__entry_phys`) |
| Kernel link address | virtual `0xC020_0000` (higher half) |
| Registers at entry | `a0` = hart id, `a1` = physical address of the flattened device tree |
| State at entry | S-mode, MMU off, interrupts disabled |
| Boot arguments | `/chosen/bootargs`: `quiet`, `root=initrd`, `init.<arg>` (passed to init) |

## Calling convention

The RISC-V `ilp32` psABI (soft-float). Kernel and user programs are built with frame pointers (`-C force-frame-pointers=yes`).

## System calls

- Instruction: `ecall` from U-mode.
- The number goes in `a7`, arguments in `a0`–`a5`, and the result comes back in `a0`.
- Errors are returned as `-errno` (−4095..−1). Numbers and errno values follow Linux asm-generic; see [SYSCALLS.md](SYSCALLS.md).

## Executables

- Static ELF32, `EM_RISCV`, little-endian, `ET_EXEC`, linked at `0x0001_0000` (`user/linker.ld`).
- `execve` maps each `PT_LOAD` segment with its R/W/X permissions. The program break starts at the page after the highest segment.
- A file that is not ELF makes `execve` fail with `ENOEXEC`. The shell then runs the file as a script.

### Initial stack

```
sp ->  argc
       argv[0] .. argv[argc-1], NULL
       envp[0] .. , NULL
       auxv pairs: AT_PAGESZ, AT_ENTRY, AT_PHNUM, AT_PHENT, [AT_PHDR], AT_UID, AT_GID, AT_NULL
       ... argument and environment strings (top of stack, below 0xBFFF_0000)
```

`sp` is 16-byte aligned.

## Virtual memory layout

| Range | Use |
|---|---|
| `0x0000_0000 – 0x0000_FFFF` | Unmapped (null guard) |
| `0x0001_0000 – …` | Program text, data, `brk` heap (grows up) |
| `… – 0xB77E_F000` | `mmap` area (grows down from below the stack) |
| `0xB7FF_0000 – 0xBFFF_0000` | User stack (8 MiB, pages allocated on demand) |
| `0xC000_0000 – 0xEFFF_FFFF` | Kernel: direct map of physical RAM |
| `0xF000_0000 – 0xFFBF_FFFF` | Kernel: MMIO window |

## Structures (little-endian, natural alignment)

| Structure | Layout |
|---|---|
| `Stat` | `u32 dev, ino, mode, nlink, uid, gid, rdev; u64 size; u32 blksize, blocks; i64 atime, mtime, ctime` |
| `getdents64` record | `u64 ino; i64 off; u16 reclen; u8 type; char name[]` (NUL-terminated, record padded to 8) |
| `Timespec` / `Timeval` | `i64 sec; i64 nsec` / `i64 sec; i64 usec` |
| `SigAction` | `usize handler; u32 flags; usize restorer; u32 mask` |
| `Termios` | `u32 iflag, oflag, cflag, lflag; u8 line; u8 cc[19]` (POSIX flag values) |
| `WinSize` | `u16 rows, cols, xpixel, ypixel` |
| `UtsName` | six `char[65]` fields |
| `SysInfo` | `u32 uptime, totalram, freeram, procs, mem_unit` |
| `StatFs` | `u32 block_size, blocks, free_blocks, files, free_files` |
| `Tms` | `u32 utime, stime, cutime, cstime` (clock ticks, 100 Hz) |
| `IfReq` | `u8 name[16]`, then a 16-byte union: a `sockaddr_in`, `i16` flags, an `i32` MTU or index, or a hardware address (`u16` family 1, then 6 bytes) |
| `IfConf` | `i32 len`, `usize buf` (an array of `IfReq`; `buf = 0` asks for the size) |
| `RtEntry` | `u8 dst[4], mask[4], gw[4]`, `u16 flags` (`RTF_UP`, `RTF_GATEWAY`, `RTF_HOST`), `u16 metric`, `u8 dev[16]`. This is Rux32's own layout, used by `SIOCADDRT`, `SIOCDELRT` and `SIOCDARP`. |

Signal masks are 32-bit; signal `n` is bit `n-1`.

## Signals

A caught signal pushes a frame on the user stack: the 32 saved registers, `sepc`, the old mask and the signal number. It then enters the handler with `a0 = signo` and `ra = SigAction.restorer`. The restorer must call `rt_sigreturn` (139), which restores the frame; `ulib` provides it (`__ulib_sigreturn`).

## Devices

| Node | Major:minor |
|---|---|
| `/dev/null`, `/dev/zero`, `/dev/random`, `/dev/urandom` | 1:3, 1:5, 1:8, 1:9 |
| `/dev/tty`, `/dev/console`, `/dev/tty0` | 5:0, 5:1, 4:0 |
| `/dev/vda`, `/dev/vdb`, … | 254:0, 254:1, … |
