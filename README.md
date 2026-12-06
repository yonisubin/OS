# Rux32

A UNIX-like operating system for 32-bit RISC-V, written entirely in Rust.

```
root@rux32:~$ ls /bin | wc -l
      53
root@rux32:~$ seq 1 5 | sort -r | tr '\n' ' '
5 4 3 2 1
root@rux32:~$ sleep 100 &
[1] 12
root@rux32:~$ ps
  PID  PPID  PGID S  TIME CMD
    1     0     1 S  0:00 init
    2     1     2 S  0:00 sh
   12     2    12 S  0:00 sleep
   13     2    13 R  0:00 ps
```

- **Kernel:**
  - A monolithic kernel running in S-mode under OpenSBI, with Sv32 paging (higher-half kernel), a buddy frame allocator and heap.
  - Preemptive scheduling with `fork` (copy-on-write), `exec` and `wait`, plus signals, process groups, sessions and job control.
  - A VFS with ext2 on a virtio disk, tmpfs, /proc and /dev, plus pipes and a terminal line discipline.
  - About 65 Linux-numbered system calls.
- **Userland:**
  - `init`, a POSIX-style shell, and about 110 programs: coreutils, `grep`/`sed`/`awk`, `tar`/`gzip`, `less`, `man`, the editors `vi` and `edit` (nano-style), `top`, `bc` and more. The shell has pipes, redirections, here-documents, `if`/`case`/loops, functions, aliases, traps, `$(...)`, globbing and job control. Its line editor has history, Ctrl-R search and Tab completion.
  - All of it is built on the `ulib` runtime, with no libc.
- **Graphical desktop:** with a display (QEMU `--gui`, `rux-emu --display`, or the browser), Rux32 boots into a desktop:
  - **Window server:** `wsd`, a compositing window server, with window decorations, moving, resizing and keyboard shortcuts.
  - **Desktop:** a panel with a launcher, the open windows and a clock.
  - **Applications:** a terminal emulator, file manager, text editor, system monitor, image viewer and more.
  - **Kernel support:** virtio-gpu and virtio-input drivers, shared memory mappings, memfds and pseudo-terminals. See [docs/GUI.md](docs/GUI.md).
- **Toolchains:**
  - The OS is built with stable `rustc`/LLVM (`riscv32imac-unknown-none-elf`).
  - Rux32 also has its **own compiler, `rxc`**, which compiles a subset of Rust straight to RISC-V executables. It runs on the host and inside Rux32: `rxc hello.rs && ./hello`.
- **Emulator:** `rux-emu`, a RISC-V emulator written in Rust that boots the same kernel. No QEMU needed, and it is the basis for the browser and mobile version.
- **Status:** milestones M0–M11 and W1–W3 are done. M12 is partly done: rxc runs inside Rux32, but it cannot yet compile itself. See [docs/PLAN.md](docs/PLAN.md) for the plan.

<img src="docs/screenshot-desktop.png" alt="The Rux32 desktop with a terminal, the system monitor, the file manager and the image viewer" width="720">

## Install (no build needed)

Releases come with ready-made bundles that include the `rux-emu` emulator, so you don't need QEMU or Rust.

```sh
# Linux and macOS
curl -fsSL https://raw.githubusercontent.com/yonisubin/OS/HEAD/install/install.sh | sh
rux32          # boot (your disk is kept in ~/.rux32); the guest has internet
rux32 test     # run the self-tests
rux32 run --hostfwd tcp:8080-:80   # also forward host port 8080 to the guest
rux32 run --share ~/stuff          # share a folder (at /mnt/host inside)
ssh -p 2222 user@localhost         # log in over SSH while it runs (password: user)
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/yonisubin/OS/HEAD/install/install.ps1 | iex
```

Other ways to run it:
- **Docker:** `docker run -it ghcr.io/yonisubin/rux32`. Add `-v rux32:/data` to keep the disk between runs.
- **GitHub Codespaces:** the repository has a dev container with the toolchain and QEMU. Open a codespace and run `cargo xtask run`.

These need a published release: push a tag such as `v1.0.0` and `.github/workflows/release.yml` builds and publishes the bundles, the web version and the Docker image. To build a bundle locally, run `cargo xtask bundle`.

## Try it in a browser (desktop or phone)

```sh
cargo xtask web serve      # then open http://127.0.0.1:8032
```

The same kernel runs in the page on `rux-emu` compiled to WebAssembly. The page shows the graphical desktop once it starts; the **Terminal** button switches to the serial console and back. Files you create are saved in the browser, a key bar helps on phones (tap to click, long-press to right-click, ⌨ for the keyboard), and **Run self-test** checks the system. The guest's `wget` and `curl` work through a built-in HTTP proxy that uses the browser's `fetch`, so HTTPS works too. A web page can only reach its own site and sites that allow cross-origin requests (CORS). To publish it, enable GitHub Pages for the repository (Settings, Pages, Source: GitHub Actions). The `Web version` workflow then deploys it on pushes to the default branch.

<img src="docs/screenshot-phone.png" alt="Rux32 running on a phone-sized screen" width="280">

## Quick start

Requirements:
- [rustup](https://rustup.rs). The pinned toolchain installs itself on the first build.
- QEMU with RISC-V support, plus a 32-bit OpenSBI firmware.

| OS | Install |
|---|---|
| Ubuntu / Debian | `sudo apt install qemu-system-misc opensbi` |
| Fedora | `sudo dnf install qemu-system-riscv opensbi` |
| macOS | `brew install qemu` |

```sh
cargo xtask run          # build everything and boot (quit QEMU with Ctrl-A, X)
cargo xtask run --gui    # with a display: QEMU opens a window with the desktop
cargo xtask run --fresh  # start from a new disk image
cargo xtask run --ram    # no disk: root file system in RAM
cargo xtask run --share ~/stuff   # the folder appears in Rux32 at /mnt/host
ssh -p 2222 user@localhost        # from another terminal: SSH into the running guest
cargo xtask test         # all tests (host, in-kernel, boot self-tests, shell scenarios, desktop)
cargo xtask gui-test     # only the graphical desktop test (rux-emu with a display)
cargo xtask image        # (re)create target/rux32/disk.img
cargo xtask rxc-test     # rxc golden tests (rxc output must match rustc's)
cargo xtask utils-test   # golden tests of user programs (user-mode emulator)
cargo run -p rxc-cli -- prog.rs -o prog && target/debug/rux-emu --user prog
```

Files you create under `/root` persist in `target/rux32/disk.img`. You can inspect the image on the host with `cargo run -p mkfs-rux -- ls target/rux32/disk.img /root`.

No QEMU? Use the built-in emulator instead, with `cargo xtask run --emu` and `cargo xtask test --emu`. Inside it, quit with Ctrl-A, X.

If QEMU cannot find the RISC-V BIOS, point Rux32 at a 32-bit OpenSBI build with `RUX32_BIOS=/path/to/fw_dynamic.bin cargo xtask run`.

## Trying things in the shell

Accounts:

| Name | Password | Notes |
|---|---|---|
| `root` | `rux32` | Administrator |
| `user` | `user` | Member of `wheel`, so it may use `sudo` |

How you start depends on where Rux32 runs:
- `cargo xtask run` and the test suite log in as `root` automatically.
- The browser version logs in as `user`.
- The installed `rux32` launcher shows a login prompt.

```sh
help                       # shell syntax
ls -l /bin; cat /etc/motd
for i in 1 2 3; do echo $((i * i)); done
sleep 30                   # then Ctrl-Z, `jobs`, `fg`, Ctrl-C
su user -c 'touch /etc/x'  # permission denied
sudo id; passwd; useradd -m bob; who
df; free; uptime; ps; mount
selftest                   # run the in-guest test suite
man ls                     # manual pages (apropos WORD searches them)
vi notes.txt               # or: edit notes.txt (nano-style, good on phones)
top                        # live process view (q quits)
ifconfig; ip route         # network: eth0 is 10.0.2.15 on QEMU
ping -c 3 gateway          # QEMU's gateway (ping 127.0.0.1 works everywhere)
host example.com           # DNS (eth0 is configured by dhcpc at boot)
nc -l 7000 & echo hi | nc localhost 7000   # TCP; also telnet, netstat, ss
httpd -p 8080; curl localhost:8080/        # web server and client (also wget)
service list; service httpd start          # services supervised by init
crontab -e; echo 'date' | at now + 1 minute # scheduled jobs (times in UTC)
logger hello; tail /var/log/messages       # the system log
wget http://example.com/   # real internet
curl -I https://example.com/  # HTTPS with TLS 1.3 (-k skips the certificate check)
tlsinfo example.com        # TLS connection and certificate details
ssh-keygen -t ed25519; ssh user@localhost  # SSH client and server
cd /tmp; echo 'fn main() { println!("{}", 6 * 7); }' > a.rs; rxc a.rs && ./a
poweroff
```

## Repository layout

| Path | Contents |
|---|---|
| `kernel/` | The kernel |
| `crates/` | `no_std` libraries shared by the kernel, user space and host tools: `abi`, `elf`, `fdt`, `buddy`, `ext2`, `net` (TCP/IP stack), `textkit`, `crypto`, `tls`, `ssh`, and for the GUI `gfx`, `wsproto`, `vt` |
| `user/ulib`, `user/apps` | User runtime library and programs |
| `user/gui` | GUI toolkit, the window server `wsd`, the desktop and graphical applications |
| `user/rootfs/` | Files copied into the root file system (`/etc/...`) |
| `tools/mkfs-rux/` | Host tool that creates and reads ext2 images |
| `emu/` | `rux-emu`: RV32 emulator (core library, CLI, WebAssembly build) |
| `web/` | Browser front end (terminal, worker, PWA) |
| `install/` | Installers and the `rux32` launcher |
| `xtask/` | Build, run and test orchestration |
| `tests/scenarios/` | Scripted shell sessions run by `cargo xtask test` |
| `docs/` | Plan, architecture, ABI and system calls |

## Documentation

- [docs/PLAN.md](docs/PLAN.md): goals, specs, milestones
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): how the kernel works
- [docs/ABI.md](docs/ABI.md): boot, process, memory and structure conventions
- [docs/SYSCALLS.md](docs/SYSCALLS.md): system call table
- [docs/RXC_LANGUAGE.md](docs/RXC_LANGUAGE.md): the language accepted by rxc
- [docs/GUI.md](docs/GUI.md): the graphical desktop (devices, window server, protocol, toolkit, apps)
