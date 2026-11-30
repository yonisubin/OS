# Rux32 graphics

Rux32 is getting a graphical desktop: a framebuffer and input devices, a
window server in user space, a toolkit and apps. The plan and milestones
(G1–G7) are in [GUI_PLAN.md](GUI_PLAN.md). This page describes what exists.

## Status

| Milestone | Status |
|---|---|
| G1 — devices in rux-emu, QEMU `--gui`, browser screen | Done |
| G2 — kernel drivers (`/dev/fb0`, `/dev/input/event*`), shared mappings | Next |
| G3–G7 | Not started |

## Hardware

Rux32 uses the standard virtio devices, so QEMU and rux-emu look the same
to the kernel:

| Device | virtio id | rux-emu slot (address, IRQ) | QEMU option |
|---|---|---|---|
| GPU (2D) | 16 | `0x1000_2000`, IRQ 2 | `-device virtio-gpu-device` |
| Keyboard | 18 | `0x1000_3000`, IRQ 3 | `-device virtio-keyboard-device` |
| Tablet (absolute pointer) | 18 | `0x1000_4000`, IRQ 4 | `-device virtio-tablet-device` |

The block device stays in slot 0 (`0x1000_1000`, IRQ 1) on rux-emu. QEMU
fills slots from the top (`0x1000_8000` first), so drivers must find
devices through the device tree and their device ids, never by address.

### GPU (`emu/core/src/gpu.rs`)

The 2D command set: `GET_DISPLAY_INFO` (one scanout),
`RESOURCE_CREATE_2D` (32-bit formats), `RESOURCE_UNREF`,
`RESOURCE_ATTACH_BACKING`/`DETACH_BACKING` (scattered guest pages),
`SET_SCANOUT`, `TRANSFER_TO_HOST_2D` and `RESOURCE_FLUSH`, plus the cursor
queue (`UPDATE_CURSOR`, `MOVE_CURSOR`, 64×64 with alpha). Requests complete
at once, so fences are signalled in the response. 3D (virgl), EDID and
blobs are not offered.

The screen is kept as `0x00RRGGBB` pixels. Flushes record the changed
rectangles (damage), and front ends redraw only those.

### Input (`emu/core/src/input.rs`)

Linux evdev events (`type`, `code`, `value`) with the usual config space:
`ID_NAME`, `ID_DEVIDS`, `EV_BITS` and `ABS_INFO`. The keyboard reports
`EV_KEY` codes 1–248. The tablet reports `ABS_X`/`ABS_Y` in 0–32767,
`BTN_LEFT`/`RIGHT`/`MIDDLE` and `REL_WHEEL`. Events wait in the device
until the driver offers buffers; events sent before the driver is ready are
dropped.

## Running

- **QEMU:** `cargo xtask run --gui` opens a QEMU window for the screen;
  the serial console stays in the terminal.
- **rux-emu:** `rux-emu --display 800x600 ...` adds the devices. There is
  no window yet. For tests and scripting:
  - `--input-script FILE` plays timed input: `key`, `type`, `move`,
    `button`, `click`, `wheel` and `screenshot` steps
    (format in `emu/core/src/script.rs`);
  - `--screenshot FILE` saves the screen as a PPM image when the machine
    stops.
- **Browser:** the page boots with a display (800×600, or 640×480 on
  phones). The **Screen** button switches between the terminal and the
  screen. Mouse, touch, wheel and keyboard (by physical key, or by
  character for on-screen keyboards) go to the virtio keyboard and tablet.
  The worker draws changed rectangles straight into an `OffscreenCanvas`,
  or posts them to the page where that is not supported.

Until the G2 kernel driver exists, the screen stays black.
