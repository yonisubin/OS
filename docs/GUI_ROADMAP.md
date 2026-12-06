# Rux32 desktop, phase 2: everything a complete OS GUI still needs

**Progress:** G8 is done (protocol v2, `crates/ui`, `gui::uiwin`, `gui::dialogs`, the widget gallery; About and Image Viewer use the new toolkit). G9 is done (clipboard and primary selection, drag and drop, `clip`; Files and Text Editor moved to the toolkit). The browser and rux-emu clipboard bridges move to G20, with the other front-end work. G10 is done (protocol v4: snapping, edge resizing with live redraw, window menu, always on top, shade, fullscreen, Alt+Tab switcher with thumbnails, four workspaces with a pager, keyboard move/resize, occlusion culling, remembered placement, force quit, `wmctl`; animations and client opaque regions were left out). G17 is done (`/usr/share/applications`, file associations and `open`, Files v2 with icon/list views, thumbnails, Trash, conflict prompts, properties and search, the file chooser in Text Editor and Image Viewer, recent files, `~/Desktop` on the desktop; archives and a progress dialog for long copies were left for later). G12 is done (protocol v5 `ReloadConfig`/`ConfigChanged`, INI settings in `/etc/xdg-rux` and `~/.config/rux`, runtime themes with accent colours and control sizes, live re-theming of windows and decorations, wallpapers, clock format, double-click time, left-handed buttons, natural scrolling, and the `settings` app; display, keyboard layout and sound pages wait for G13, G14 and G15, and timezones for kernel support). G11 is done (protocol v6: notifications with toasts, history and do-not-disturb, `notify-send`; panel CPU/memory meter, bell and calendar; lock screen with Super+L and idle locking; idle blanking; Log Out / Restart / Shut Down; autostart; Print Screen and `screenshot`; the network applet and blanking through the display driver were left for G13/G20).

## Context

G1–G7 are done and merged into the default branch `ccr-c804ea19-78dau7`. The pieces are:
- **Kernel:** virtio GPU and input drivers, shared mappings, memfd, ptys.
- **Window server:** `wsd`, a compositor with decorations and a panel/desktop.
- **Toolkit:** `user/gui`, `crates/gfx`, `crates/wsproto` and `crates/vt`.
- **Apps:** term, files, textpad, sysmon, imgview, life and about.
- **Front ends and tests:** browser/phone support and `cargo xtask gui-test`.

The user asked for every remaining feature a real desktop OS GUI should have, planned out. This document lists them as milestones **G8–G21**, ordered by dependency. Tiers mark what matters most:
- **[core]:** expected of any desktop.
- **[full]:** a complete desktop.
- **[stretch]:** large or optional.

Current gaps worth naming:
- No clipboard.
- No dialogs and no file chooser.
- No settings app.
- No graphical login.
- No sound.
- No native rux-emu window.
- No text selection.
- The toolkit is hand-laid-out with no layout engine.
- Fixed fonts.
- Fixed resolution.
- No notifications.
- No web browser.
- Single desktop only.

The rules from phase 1 still apply:
- **New files first.** Keep edits to shared files (`init`, `tty.rs`, `abi`, `syscall/mod.rs`, `web/*`, docs) small and additive.
- **Merge often.** Merge the default branch before each milestone. The other session is doing networking (N-series); TLS (N7) is still theirs.
- **Linux-compatible interfaces.** Where a Linux equivalent exists, use its numbers and layouts.

## Milestones

### G8 — Protocol and toolkit foundations [core]
Everything later builds on this.
- **wsproto v2:**
  - `FrameDone` (sent after the server composites a `Damage`) so clients throttle and never draw faster than the screen. Clients get double buffering by keeping two memfds and swapping with `SetBuffer`.
  - Cursor shapes: `SetCursor{arrow, ibeam, hand, resize-*, busy}`.
  - `SetMinSize` and `SetMaxSize`.
  - Transient/parent windows, for dialogs centred on their parent and kept above it.
  - Modal flag (blocks input to the parent).
  - Window icons: a small ARGB image used in the panel and the switcher.
  - Version negotiation in `Hello`.
- **Layout engine** in `user/gui`:
  - a widget tree with `Box` (row/column, spacing, stretch), `Grid`, `Stack`, `ScrollArea` and `Splitter`;
  - size hints and padding/margins;
  - automatic relayout on `Configure`;
  - per-widget dirty rectangles, so only changed widgets redraw and present.
- **Event model:**
  - focus chain with Tab and Shift+Tab;
  - keyboard shortcuts per window;
  - hover and pressed states;
  - capture;
  - double and triple click;
  - drag thresholds.
- **Widget set:** Label, Button, IconButton, CheckBox, RadioGroup, Switch, Slider, SpinBox, ProgressBar, ComboBox/dropdown, TextField, TextArea, ListView, TreeView, TableView (sortable resizable columns), TabBar/TabView, MenuBar, ContextMenu (real POPUP windows), Toolbar, StatusBar, Tooltip, Separator, GroupBox, ImageView, Canvas (custom painting).
- **Text editing core** (shared by TextField, TextArea, term and textpad):
  - selection with mouse, Shift+arrows, word and line;
  - undo/redo;
  - word movement (Ctrl+arrows);
  - Home/End;
  - insert/overwrite.
- **Port the existing apps** to the new toolkit, then delete the ad-hoc code.
- **Check:** host tests run widget layout and event dispatch against an off-screen `gfx::Surface`, with no server, using a fake `Display` backend. There are golden image hashes per widget, in light and dark themes.

### G9 — Clipboard, drag and drop, selections [core]
- **Clipboard in wsd** (`CLIPBOARD` plus X11-style PRIMARY):
  - an owner client offers MIME-like types (`text/plain`, `text/uri-list`, `image/x-rux`);
  - data travels over a pipe passed with `SCM_RIGHTS`, so it is lazy and handles large data;
  - the last copy is cached when the owner exits.
- **Copy/cut/paste everywhere:**
  - Ctrl+C/X/V in widgets and textpad;
  - in term, Ctrl+Shift+C/V plus select-to-copy and middle-click paste.
- **Drag and drop between windows:**
  - files from `files` to `textpad`, `imgview` and other `files` windows;
  - text between fields;
  - a drag image on the cursor;
  - wsd mediates the enter, motion, drop and leave events.
- **Host bridges:**
  - **Browser:** the page syncs the guest clipboard with `navigator.clipboard`. Dropping host files onto the page copies them to `~/Downloads` in the guest, and a "Download" action does the reverse.
  - **rux-emu:** a `--clipboard` bridge via a virtio-console port, or a simple host command channel.
- **Command-line tools:** `wl-copy`/`wl-paste`-style `clip` and `paste` for the shell.

### G10 — Window management [core]
- **Snapping:**
  - drag to the left/right edge for half screen, to the top to maximize;
  - Super+arrows do the same;
  - Super+Up/Down maximize and restore.
- **Keyboard:** Alt+F7 moves and Alt+F8 resizes from the keyboard.
- **Window states:** always-on-top, fullscreen (F11, no panel) and shade.
- **Alt+Tab overlay:** a switcher with icons, titles and live thumbnails (wsd scales the client buffers).
- **Virtual desktops (workspaces):**
  - 4 by default;
  - panel pager;
  - Ctrl+Alt+arrows;
  - move window to workspace.
- **Window menu** on a right-click on the title: move, resize, always on top, workspace, close.
- **Feedback:**
  - a resize-cursor hint on edges;
  - all four edges and corners resizable;
  - live resize (redraw during the drag, throttled by `FrameDone`).
- **Rendering:**
  - wsd occlusion culling: skip windows fully covered within a damage rectangle;
  - an opaque-region hint from clients;
  - optional animations (minimize to panel, open/close fade), off by default on rux-emu.
- **Robustness:**
  - wsd keeps window placement per app (remembers geometry);
  - a client that stops answering `CloseRequest` gets "not responding, force quit?".

### G11 — Notifications, panel status area, session [core]
- **Notification service:**
  - wsproto `Notify{title, body, icon, urgency, timeout}`;
  - a toast stack in the top-right corner;
  - history in a panel popup;
  - a `notify-send` command;
  - "do not disturb".
- **Status area applets** in the panel:
  - network (from `/proc/net` / `ip` of N2–N6: address, link, DHCP state);
  - CPU and memory meter;
  - volume (after G15);
  - clock with a calendar popup;
  - keyboard layout.
- **Session:**
  - autostart from `~/.config/autostart/*.app`;
  - Log out / Restart / Shut down dialog (uses `reboot`);
  - a lock screen (Super+L, idle timeout) that asks for the user's password via the U4 password check (`textkit::crypt`, `/etc/shadow`, through a small setuid-root helper `unlock`);
  - screen blanking after idle (FBIO blank ioctl: virtio-gpu disable scanout).
- **Screenshot:**
  - Print Screen saves a PPM/PNG of the screen, window or area to `~/Pictures`;
  - wsd provides the capture to privileged clients only.

### G12 — Settings and configuration [core]
- **Config store:**
  - `~/.config/rux/*.conf` in INI format, plus system defaults in `/etc/xdg-rux/`;
  - a small `gui::config` library;
  - wsd watches for changes (a reload message) and applies them live.
- **`settings` app** with these pages:
  - **Appearance:** light/dark theme, accent colour, wallpaper (images or colours), font size and UI scale.
  - **Display:** resolution and scale; needs G13.
  - **Keyboard:** layout (US, UK, DE, FR, IL/Hebrew, needs G14), repeat delay and rate, shortcuts editor.
  - **Mouse/touch:** speed, double-click time, left-handed, natural scrolling.
  - **Date and time:** timezone (a zoneinfo-lite table), 24-hour clock, NTP via N5's `ntpdate`.
  - **Network:** interfaces, DHCP/static, DNS; drives the N2–N3 tools.
  - **Users:** add/remove users and change passwords through the U4 tools, with an admin password prompt.
  - **Sound:** after G15.
  - **Default applications and file associations.**
  - **About:** this replaces the `about` app.
- **Theme engine:**
  - the `gui::theme` constants become a runtime `Theme` loaded from config, so apps and wsd follow changes live;
  - a high-contrast theme for accessibility.

### G13 — Display: resolution, scaling, multi-head [full]
- **Kernel:**
  - virtio-gpu `VIRTIO_GPU_EVENT_DISPLAY` config-change interrupt, then a re-query of display info;
  - an `FBIO_SET_MODE` ioctl that re-creates the scanout resource and reallocates `SharedPages`;
  - a new ioctl generation counter so wsd remaps.
  - `/dev/fb0` gets the Linux `FBIOGET_VSCREENINFO`/`FBIOGET_FSCREENINFO` compatibility ioctls.
- **wsd:**
  - handles a mode change: remaps, re-lays-out the panel/desktop, clamps windows, sends `Configure` to maximized windows;
  - **UI scale (1x, 2x):** clients render at scale with larger fonts (generate 2x font sizes with `fontgen.py`), and wsd passes the scale in `Welcome`.
- **Front ends:**
  - **Browser:** the display follows the page size, sending a resize to the emulator GPU on window resize or rotation, with a debounce.
  - **rux-emu:** emits the virtio-gpu display-change event.
  - **QEMU:** window resizes already send it.
- **Multi-head [stretch]:** several scanouts. virtio-gpu supports up to 16; QEMU uses `max_outputs`.

### G14 — Text, fonts and internationalisation [full]
- **Font engine:**
  - a TrueType/OpenType rasterizer in a new crate `crates/ttf`: glyf outlines, quadratic Béziers, coverage antialiasing, kerning via `kern`/GPOS-lite, glyph cache;
  - ship DejaVu Sans/Mono `.ttf` in `/usr/share/fonts` (license notice);
  - any size, bold and italic;
  - the bitmap fonts stay as a fast path for the terminal.
- **Unicode:**
  - UTF-8 everywhere in widgets;
  - grapheme-aware cursor movement;
  - wide (CJK) cells in `vt`;
  - glyph fallback across fonts;
  - Hebrew and Arabic right-to-left with basic bidi (UAX #9 subset) and mirrored layouts [stretch].
- **Keyboard:**
  - layouts as data files (`/usr/share/kbd/*.map`, which the console could reuse too);
  - dead keys and compose (Right Alt);
  - a layout switch shortcut and panel indicator;
  - per-key repeat generated in wsd (delay/rate from settings) instead of relying on host repeat.
- **Input methods [stretch]:** a protocol hook for pre-edit text, for CJK and emoji pickers. An emoji picker app is simple and useful (Super+.).
- **Translations [stretch]:** gettext-lite message catalogs for the GUI strings.

### G15 — Sound [full]
- **Devices:**
  - **rux-emu:** a virtio-snd device that plays PCM through the host (cpal-free: write a WAV, or use the platform API behind a feature).
  - **Browser:** Web Audio (`AudioWorklet` fed from the worker).
  - **QEMU:** `-device virtio-sound-device`.
- **Kernel:** a virtio-snd driver (PCM output first, then capture) exposing `/dev/dsp`-style or ALSA-lite `/dev/snd/pcmC0D0p` with `ioctl` hw params.
- **Sound server `sndd`:**
  - mixes clients over a Unix socket plus memfd ring buffers;
  - per-app volume;
  - a system volume applet;
  - event sounds (notification, error), which can be turned off.
- **Apps:**
  - `player` (WAV and a simple decoder: an own codec or ADPCM; MP3 [stretch]);
  - `beep`/`play` command-line tools;
  - a sound test in settings.

### G16 — Graphical login and multi-user desktop [full]
- **Display manager `rdm`** (started by init instead of wsd):
  - a greeter with a user list, password field and session choice;
  - authenticates via the U4 password code;
  - starts the user session (`wsd` children run as the user);
  - restarts on logout.
  - `init.autologin` still bypasses it (tests and the browser).
- **Privilege separation:**
  - `/dev/fb0` and `/dev/input/*` are owned by group `video`/`input` and given to the logged-in user (device node chown on login, à la logind);
  - wsd runs as the user, not root.
  - Per-session sockets: `/run/user/<uid>/wsd.sock` and `XDG_RUNTIME_DIR`-like.
- **Switch user [stretch]:** several sessions with a VT-like switch. wsd instances hand over the framebuffer: only the active one maps it.
- **Admin prompts:** a `pkexec`-like `sudo` GUI prompt for settings that need root.

### G17 — File manager and desktop integration [core]
- **files v2:**
  - icon, list and details views;
  - thumbnails (images, cached in `~/.cache/thumbs`);
  - breadcrumbs, back/forward and a sidebar (Home, Desktop, Documents, Downloads, Trash, mounts);
  - multiple selection (Ctrl/Shift click, rubber band);
  - copy/cut/paste with a progress dialog and conflict prompts;
  - rename (F2), new folder, delete to Trash (freedesktop trash spec layout in `~/.local/share/Trash`);
  - properties dialog with size, owner, permissions (chmod/chown checkboxes) and dates;
  - search (name, then content);
  - archives: open `.tar`/`.tar.gz` with the U3 tools and `textkit` deflate, and "Compress".
- **File associations:**
  - `/usr/share/applications/*.app` (name, exec, icon, MIME/extension list) replaces the hard-coded `gui::apps::APPS`;
  - "Open with…";
  - default apps in settings;
  - an `xdg-open`-like `open` command.
- **Desktop folder:**
  - `~/Desktop` contents shown as desktop icons (drag, arrange, rename);
  - "Show desktop" (Super+D).
- **File chooser dialog** (open, save, select folder) in the toolkit, used by every app. It is built on the files widgets plus favourites, recent files and a filter by type.
- **Recent files list** (`~/.local/share/recent`), in the launcher too.

### G18 — Applications [full]
Original designs only (no recreations of existing products).
- **Text editor (`textpad` v2):**
  - tabs;
  - find/replace with regex (`textkit::regex`);
  - go to line;
  - syntax highlighting (Rust, shell, C, Markdown, INI);
  - line wrap;
  - autosave;
  - encoding and line-ending display.
- **Terminal (`term` v2):**
  - tabs and splits;
  - selection, copy/paste and URL detection;
  - font size zoom;
  - profiles and colour schemes;
  - search in scrollback;
  - bell (visual, or sound after G15).
- **Code workspace `rxide`:**
  - a project tree, editor and output pane;
  - build and run with the in-guest `rxc` (M12);
  - click compile errors to jump to the line.
  - This makes Rux32 self-contained for development.
- **Calculator:** basic and scientific, using `textkit::fmath` and the U3 `bc` engine for arbitrary precision.
- **Calendar and clock:** month view, events stored in `~/.local/share/calendar`, alarms (notifications), timer, stopwatch, world clock.
- **Paint:** pencil, line, rectangle, ellipse, fill, text, select/move, undo, zoom; saves PNG/BMP/PPM.
- **Image viewer v2:** zoom and pan, fit/1:1, rotate, next/previous in folder, slideshow, PNG (inflate via `textkit::deflate`) and GIF; JPEG baseline [stretch].
- **Document viewer [stretch]:** Markdown and man pages rendered with formatting (reuses U3 `man` sources); plain PDF text extraction [stretch].
- **Archive manager:** browse, extract, create `.tar.gz`.
- **Task manager (`sysmon` v2):** tabs for processes (tree, sort, nice/renice, signals menu), performance (per-resource graphs), network (N4 `netstat`/`ss` data) and disk (`df`, I/O counters).
- **Disk usage analyser:** a treemap of a folder.
- **Log viewer:** `/proc/kmsg` and `syslog` with a filter and follow.
- **Help centre:** manual pages and GUI guides, with search.
- **Network apps** (on N2–N6):
  - a downloads manager (wget/curl backend);
  - a chat client (IRC protocol, plain TCP);
  - a simple mail reader (POP3/IMAP without TLS until N7) [stretch].
- **Web browser `web` [stretch, large]:**
  - HTTP/1.1 on N2–N6 (HTTPS after N7, or through the rux-emu `fetch` gateway in the browser front end);
  - an HTML tokenizer/tree builder subset and a CSS subset (block/inline layout, fonts, colours, margins, lists, tables-lite, images PNG/GIF);
  - links, forms (GET/POST), back/forward, bookmarks;
  - no JavaScript (or a tiny interpreter much later).
- **Games:** two or three of our own design (for example a tile puzzle and a falling-blocks variant with original rules and art), plus a high-score table.

### G19 — Accessibility [full]
- **Keyboard-only operation:** every control reachable with Tab and arrows, visible focus rings, panel and menus via keyboard (F10 for the menu bar), and mouse keys (numpad moves the pointer).
- **Visual aids:**
  - high-contrast and large-text themes (from G12);
  - a magnifier (wsd scales a region around the pointer);
  - cursor size;
  - reduced motion.
- **Input aids:** sticky keys and slow keys in wsd's key path.
- **Accessibility tree [stretch]:** widgets publish role, name and state over a socket. A minimal screen reader reads the focus and changes aloud via speech synthesis (formant synthesizer, needs G15) or a braille-lite text output on the serial console.

### G20 — Native, browser and phone front ends [core]
- **rux-emu native window:**
  - shows the display in a real host window with keyboard and mouse, so `cargo xtask run --emu --gui` is usable without QEMU;
  - implemented with `minifb` (or `winit` plus `softbuffer`) behind a default-on cargo feature;
  - headless stays the default in tests;
  - window title shows the guest state;
  - HiDPI scaling.
- **Browser page:**
  - fullscreen button;
  - HiDPI canvas (devicePixelRatio);
  - display auto-resize (G13);
  - clipboard and file bridges (G9);
  - pointer lock for games;
  - gamepad input [stretch];
  - an installable PWA that opens straight to the desktop.
- **Phone:**
  - two-finger scroll gives `REL_WHEEL`;
  - pinch zooms the canvas;
  - an on-screen keyboard tuned for the guest (Ctrl/Alt/Super keys, arrows);
  - landscape layout;
  - long-press is already done.
- **Performance:**
  - measure frames/s and input latency in the browser and natively;
  - SIMD-free fast paths in `gfx` (row copies, 4-pixel blends);
  - wsd composites only visible damaged areas (G10);
  - batch `FBIO_FLUSH` rectangles into one ioctl (`FBIO_FLUSH_MANY`);
  - virtio-gpu cursor already avoids repaint.

### G21 — Developer platform and quality [full]
- **SDK docs:**
  - `docs/GUI_TOOLKIT.md` with widget reference, layout guide and examples;
  - example programs in `user/gui/examples` (hello window, form, canvas drawing, custom widget);
  - a template for new apps.
- **GUI for rxc-compiled programs:** a small `gui` module in `rxc-std` exposing windows, drawing and events through a C-ABI shim library, so programs written and compiled inside Rux32 can open windows.
- **Testing infrastructure:**
  - per-app UI tests driven by input scripts with `wait` steps (already in rux-emu), checking golden region hashes;
  - a tolerant image diff tool in xtask;
  - accessibility-tree queries (G19) for robust selectors;
  - stress tests (100 windows, rapid resize, client crash) to check that wsd never dies;
  - fuzzing the wsproto decoder and the image decoders on the host.
- **Robustness and security:**
  - wsd survives malformed clients (decoder limits exist; add per-client quotas on windows and memory);
  - only the focused window receives keys;
  - no client can read another's buffer;
  - screenshots only for privileged clients;
  - wsd restarts with clients reconnecting (toolkit auto-reconnect with re-creation of windows).
- **Documentation:** a user guide, keyboard shortcut cheat sheet, and screenshots in the README; update `GUI.md` per milestone.

## Order and dependencies

```
G8 foundations ─┬─ G9 clipboard/DnD ─┬─ G17 files v2 ── G18 apps
                ├─ G10 window mgmt ───┤
                ├─ G12 settings ── G13 display ── G20 front ends
                ├─ G11 notifications/session ── G16 login
                ├─ G14 fonts/i18n ── G19 accessibility
                └─ G15 sound (independent; kernel + emu + browser)
G21 runs alongside everything (tests, docs, SDK).
```

Suggested sequence:
1. G8, G9, G10, G17, G12, G11 (a solid everyday desktop).
2. G20, G13, G18 (core apps first: editor, terminal, calculator, paint, image viewer, task manager).
3. G14, G15, G16, G19.
4. The browser app and the other stretch items.

Each milestone ends with:
- `cargo xtask test` green on QEMU and rux-emu (GUI stage extended with that milestone's UI tests);
- the browser test green;
- docs updated;
- a merge into the default branch, as with G1–G7.

## Critical files (by area)

| Area | Files |
|---|---|
| Kernel | `kernel/src/drivers/virtio/gpu.rs` (modes, blanking, display events), new `drivers/virtio/snd.rs`, `kernel/src/fs/gfxdev.rs` (new ioctls, permissions), `kernel/src/tty.rs` / `fs/pty.rs` (only if term v2 needs more) |
| Protocol and server | `crates/wsproto/src/lib.rs` (v2 messages), `user/gui/src/bin/wsd.rs` (to be split into modules: `compositor`, `wm`, `input`, `clipboard`, `dnd`, `notify`, `session`) |
| Toolkit | `user/gui/src/{lib,theme,widgets}.rs` (becomes `widgets/*`, `layout.rs`, `text.rs`, `dialogs/*`, `config.rs`), `crates/gfx` (TrueType from G14 in `crates/ttf`, PNG in `gfx::image`) |
| Apps | `user/gui/src/bin/*` (new: settings, rdm, player, paint, calc, calendar, rxide, web, …) and `/usr/share/applications/*.app` in `user/rootfs` |
| Emulator and front ends | `emu/core/src/{gpu,input}.rs` and new `snd.rs`, `emu/cli` (native window), `emu/wasm`, `web/{display,worker,app}.js` |
| Tests | `xtask/src/gui_test.rs` (grows into a suite of app tests), host tests in `crates/*` and `user/gui` (off-screen backend) |

## Verification

- **Host:**
  - `cargo test` for `gfx`, `ttf`, `wsproto`, `vt` and the toolkit's off-screen tests (layout, widgets, text editing, clipboard state machine);
  - fuzz targets for decoders.
- **Guest:**
  - `cargo xtask gui-test` grows per milestone, each with a scripted scenario and a screenshot-region check. For example:
    - copy text in textpad and paste it into term;
    - drag a file onto imgview;
    - snap a window;
    - switch workspace;
    - change the theme in settings;
    - log in through rdm;
    - play a sound and check the virtio-snd byte count.
  - `guitest` grows kernel-level checks (mode set, snd PCM, device permissions).
- **Full suites:** `cargo xtask test` on QEMU and rux-emu; `cargo xtask web test` on desktop and phone.
- **Manual:**
  - `cargo xtask run --gui` (QEMU) and, after G20, `cargo xtask run --emu --gui` (native window);
  - the web page on a phone.
