# Rux32

A UNIX-like operating system for 32-bit RISC-V, written in Rust.

- **Kernel:** monolithic, runs in S-mode on top of OpenSBI, targets the QEMU `virt` board (RV32IMAC, Sv32 paging).
- **Toolchain:** stable `rustc`/LLVM (`riscv32imac-unknown-none-elf`) today. The project's own Rust-subset compiler, `rxc`, comes in a later milestone.
- **Status:** boots to an interactive shell with job control. Processes, a VFS (tmpfs, /proc, /dev), pipes, signals and about 45 utilities work (milestones M0–M9). See [docs/PLAN.md](docs/PLAN.md) for the full plan, specs and milestones.

## Quick start

Requirements:
- [rustup](https://rustup.rs). The pinned toolchain and RISC-V target install automatically on first build.
- QEMU with RISC-V support and a 32-bit OpenSBI firmware.

| OS | Install |
|---|---|
| Ubuntu / Debian | `sudo apt install qemu-system-misc opensbi` |
| Fedora | `sudo dnf install qemu-system-riscv opensbi` |
| macOS | `brew install qemu` |

Then:

```sh
cargo xtask run      # build and boot in QEMU (quit with Ctrl-A, X)
cargo xtask test     # host unit tests + headless QEMU boot test
cargo xtask build    # build only; kernel ELF in target/riscv32imac-unknown-none-elf/
```

If QEMU reports it cannot find the RISC-V BIOS, point Rux32 at a 32-bit OpenSBI build:
`RUX32_BIOS=/path/to/fw_dynamic.bin cargo xtask run`.

One-line installers, Docker images and a version that runs in the browser (including on phones) are planned in milestones W1–W3.

## Documentation

- [docs/PLAN.md](docs/PLAN.md): goals, specs, milestones
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): kernel design
- [docs/ABI.md](docs/ABI.md): boot, process and calling conventions
- [docs/SYSCALLS.md](docs/SYSCALLS.md): system call table
