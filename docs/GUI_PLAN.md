# Rux32 GUI plan: graphics drivers, window server, desktop apps

## Context

Rux32 is serial-console only end to end: the kernel (UART + virtio-blk), `rux-emu` (UART, PLIC, CLINT, virtio-blk, RTC) and the web page (xterm.js in a worker). PLAN.md lists "a GUI" as a v1 non-goal; v1 is done, so this is the next major track. The user wants a **full desktop**: separate programs drawing in windows managed by a userspace window server, running in QEMU, the native `rux-emu`, and the browser/phone version.

Decisions made with the user:
- **Hardware:** virtio-gpu (2D) + virtio-input (keyboard + tablet). Standard QEMU devices, reuses the kernel's virtio-mmio transport (`kernel/src/drivers/virtio/mod.rs`); `rux-emu` implements only the subset Rux32 uses.
- **Coordination:** work on this session's branch `ccr-4e611c71-4n6lu9`, mostly in new files, merging the other session's branch (`ccr-c804ea19-78dau7`, currently U2: shell, line editing, `ulib`, `tty.rs`, selftest) regularly.

## Architecture (target)

```
 apps (term, files, edit, sysmon, ...)  ──  user/gui toolkit  ──  crates/gfx (draw, font)
        │  AF_UNIX socket: protocol (crates/wsproto)  +  memfd window buffers (MAP_SHARED, fd passing)
        ▼
 wsd (window server/compositor)  ── mmap /dev/fb0 ── ioctl flush(rect)   read/poll /dev/input/eventN
        ▼                                                         ▲
 kernel: virtio-gpu driver ─────────────────────────── virtio-input driver
        ▼                                                         ▲
 QEMU virtio-gpu-device / rux-emu gpu  ──► SDL window / browser canvas / PPM screenshot
```

Unix-style choices: the display is a device file, input events use Linux's `struct input_event` layout and key codes, IPC is Unix sockets with `SCM_RIGHTS`, shared buffers are `memfd_create` + `mmap(MAP_SHARED)`, all with Linux-generic syscall numbers (keeps the musl option in S3 open).

## Milestones

Each ends with `cargo xtask test` green on QEMU and `rux-emu`, and docs updated. Named **G1–G7** to avoid clashing with the other session's U-series.

### G1 — Devices in `rux-emu`, QEMU flags, browser canvas
- `emu/core/src/bus.rs`: generalize the single `blk` field into virtio-mmio slots (the `0x1000_2000..0x1000_8fff` range is currently stubbed). New `emu/core/src/gpu.rs` (device id 16: `GET_DISPLAY_INFO`, `RESOURCE_CREATE_2D`, `ATTACH_BACKING`, `SET_SCANOUT`, `TRANSFER_TO_HOST_2D`, `RESOURCE_FLUSH`, cursor queue optional) and `emu/core/src/input.rs` (device id 18, keyboard + absolute tablet, `ID_NAME`/`EV_BITS`/`ABS_INFO` config). Reuse the virtqueue logic from the existing blk device. Add nodes + IRQs to `emu/core/src/fdt.rs`.
- `Machine` API (`emu/core/src/lib.rs`): `framebuffer()`, `take_damage() -> Vec<Rect>`, `push_input_event(type, code, value)`, display size in `Config`.
- `emu/cli`: `--display WxH`, `--screenshot out.ppm --after-ms N`, `--input-script file` (headless, for CI). A real desktop window can come later (optional `minifb` feature).
- `emu/wasm/src/lib.rs` + `web/worker.js`: export fb pointer/damage; worker draws with `OffscreenCanvas` (`transferControlToOffscreen`) only on damage. `web/app.js`/`index.html`: a Display/Terminal toggle, pointer & touch → tablet events, keyboard → evdev codes, on-screen key bar reused.
- `xtask/src/main.rs` `qemu_command`: `--gui` adds `-device virtio-gpu-device -device virtio-keyboard-device -device virtio-tablet-device` (and drops `-nographic`). Serial console stays on stdio either way.
- **Check:** emu unit tests drive the gpu/input devices through virtqueues directly (`emu/core/src/tests.rs`).

### G2 — Kernel drivers: `/dev/fb0`, `/dev/input/event*`, shared mappings
- `kernel/src/drivers/virtio/mod.rs`: probe every `virtio,mmio` DTB node and dispatch by `device_id()` (today only blk is attached). QEMU fills slots top-down, so never rely on slot order.
- New `drivers/virtio/gpu.rs`: allocate a physically-contiguous-or-scattered backing (frame allocator), create resource, attach, set scanout; `flush(rect)` = transfer + flush. New `drivers/virtio/input.rs`: event queue pre-filled with buffers, IRQ handler pushes into a ring + wakes a wait queue (`sync/wait.rs`).
- Devfs (`fs/dev.rs`): `/dev/fb0` (ioctls modelled on `FBIOGET_VSCREENINFO`/`FBIOGET_FSCREENINFO` + a Rux `FBIO_FLUSH(rect)`; `mmap` maps the backing frames), `/dev/input/event0..1` (read returns `input_event` records, pollable via `fs/poll.rs`, `EVIOCGNAME`).
- MM (`mm/aspace.rs`): new `VmaKind::Shared(Arc<SharedPages>)` — pages are mapped eagerly/lazily from a shared, refcounted frame list; `fork` shares instead of COW; `munmap`/drop releases refs. Extend `syscall/proc.rs::mmap` to accept `MAP_SHARED` for objects that provide pages (device, memfd) via a new `Inode::mmap_pages()` hook in `fs/vfs.rs` (default `ENODEV`).
- Small userland demo `fbtest` (draws gradients, echoes input events).
- **Check:** `fbtest` + `rux-emu --screenshot` golden hash in a new scenario `tests/scenarios/10-gui.txt`; selftest cases for MAP_SHARED across fork.

### G3 — IPC for the window system
- `memfd_create` (279) on a tmpfs-like anonymous inode, `ftruncate`, `mmap(MAP_SHARED)` via the G2 hook.
- `AF_UNIX` `SOCK_STREAM` sockets: `socket` (198), `socketpair` (199), `bind` (200), `listen` (201), `accept4` (242), `connect` (203), `sendmsg`/`recvmsg` (211/212) with `SCM_RIGHTS`, `shutdown`; socket inodes in the VFS so `bind` creates a path (`/run/ws.sock`); readiness in `poll`. New files `kernel/src/fs/socket.rs`, `kernel/src/syscall/net.rs` — also the base S2 networking will need.
- `ulib`: thin wrappers in a new `user/ulib/src/net.rs` (+ `shm`).
- **Check:** selftest-style cases in a separate `guitest` binary (pass fd over socket, write via one mapping, read via the other; poll wakeups; peer close → EOF).

### G4 — Drawing library, protocol, toolkit
- `crates/gfx` (`no_std` + `alloc`, host-testable like `crates/ext2`): `Surface` (XRGB8888), clip rects, fill/blit/alpha-blend, lines, rounded rects, region/damage set, embedded public-domain bitmap font (e.g. unscii 8x16) plus a bold variant, cursor sprites, PPM/BMP decode. Host tests render to buffers and compare hashes.
- `crates/wsproto`: fixed-layout little-endian messages — `Hello`, `CreateWindow{w,h,title,flags}` (+ memfd via SCM_RIGHTS), `Damage{rects}`, `Resize`, `SetTitle`, `Close`; server→client `Configure`, `Key`, `Pointer`, `Focus`, `CloseRequest`, `FrameDone`. Encode/decode tests on host.
- `user/gui` (new crate next to `ulib`, keeps out of the other session's files): `App`/`Window` event loop over `poll`, double-buffered surfaces, widgets (Label, Button, TextField, ListView with scroll, Menu, Dialog), simple row/column layout, theme.

### G5 — Window server and desktop
- `wsd` (new `user/gui-apps` crate or binaries in `user/apps/src/bin/` — prefer the new crate to avoid conflicts): owns `/dev/fb0` and input devices, listens on `/run/ws.sock`; composites windows in z-order from their shared buffers using damage regions only; draws decorations (title bar, close/minimise, drag-move, edge resize), focus-follows-click, software cursor, keyboard shortcuts (Alt-Tab, Alt-F4).
- `desktop`: taskbar/launcher (app list from `/usr/share/apps/*.desktop`-lite files), clock.
- Startup: `startgui` command; `init` starts it automatically when the kernel cmdline has `gui=1` and `/dev/fb0` exists (a small additive change to `init`/`/etc/inittab`, coordinated with the other session). Text console stays on the serial port.

### G6 — Apps
- **Kernel prerequisite:** pseudo-terminals (`/dev/ptmx`, `/dev/pts/N`, `TIOCGPTN`/`TIOCSPTLCK`, `TIOCSWINSZ` → `SIGWINCH`) in a new `kernel/src/fs/pty.rs` reusing the line discipline from `kernel/src/tty.rs`. That file is in the other session's area: do this only after merging their latest work, and keep the `tty.rs` change to extracting the ldisc behind a trait.
- `term`: GUI terminal emulator (VT100/ANSI subset, scrollback, copy/paste within the desktop) running `sh` on a pty.
- `files` (file manager over `getdents64`/`stat`), `edit` (text editor), `sysmon` (CPU/mem/processes from `/proc`, uses U1's loadavg/stat), `view` (PPM/BMP), `about`, a couple of demos/games of our own design. Later: a `gui` module for `rxc`-compiled programs.

### G7 — Web/phone polish, docs, release
- Scaling and letterboxing of the canvas, touch gestures (tap = click, long-press = right-click, two-finger scroll → `REL_WHEEL`), soft-keyboard button, choosing resolution by device (640x480 on phones, 1024x768 desktop).
- Performance pass: measure frames/s in the browser; only transfer damaged rects end to end (wsd → `FBIO_FLUSH` → gpu `TRANSFER` → emu damage → canvas).
- Docs: new `docs/GUI.md` (architecture, protocol, toolkit guide), `SYSCALLS.md`/`ABI.md` additions, README section + screenshot, PLAN.md status rows. Web page defaults to the desktop if `gui=1`.

## Working alongside the other session

- **New files wherever possible:** `emu/core/src/{gpu,input}.rs`, `kernel/src/drivers/virtio/{gpu,input}.rs`, `kernel/src/fs/{socket,memfd,pty}.rs`, `kernel/src/syscall/net.rs`, `crates/{gfx,wsproto}`, `user/gui`, `user/gui-apps`, `tests/scenarios/10-gui.txt`, `docs/GUI.md`.
- **Shared touch points (small, additive):** `crates/abi/src/lib.rs` (new constants at the end), `kernel/src/syscall/mod.rs` (dispatch arms), `kernel/src/main.rs` (driver init), `kernel/src/fs/{vfs,dev,poll}.rs`, `mm/aspace.rs`, `xtask` (`--gui`, image includes new binaries), `Cargo.toml` workspace members, `web/*`, docs.
- Before each milestone: `git fetch origin ccr-c804ea19-78dau7 && git merge` into this branch; check `crates/abi` for syscall numbers they already added (they use Linux numbers too, so overlaps mean "already implemented", not a clash). Never edit `sh.rs`, `lineedit.rs`, `shutil.rs`, `selftest.rs`; GUI tests go in `guitest` and `10-gui.txt`.

## Verification

- Host: `cargo test -p gfx -p wsproto -p rux-emu-core` (device-level virtqueue tests, render hashes, protocol round trips).
- Guest: `cargo xtask test` on QEMU and `rux-emu`, including `10-gui.txt`, which boots with `gui=1`, injects input via `--input-script`, takes `--screenshot` PPMs and compares hashes (tolerant: hash of a known region, e.g. a test window).
- Manual: `cargo xtask run --gui` (QEMU window: drag windows, type in `term`, run `ls`), `cargo xtask web serve` on desktop and a phone (tap, drag, soft keyboard, reload keeps files).

## Progress

All milestones G1–G7 are done; see [GUI.md](GUI.md). Differences from this plan:
- Unix-domain sockets came from the default branch's socket layer (N1) instead of this track's own G3 implementation; G3 kept `memfd_create`.
- Socket path: `/run/wsd.sock`. GUI programs are named `textpad` and `imgview` (the text-mode `edit` and `view` already existed).
- The GUI test is `cargo xtask gui-test` (also part of `cargo xtask test`) instead of a shell scenario.
- The fonts are generated from DejaVu (Bitstream Vera license) rather than unscii.
