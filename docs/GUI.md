# Rux32 graphical desktop

Rux32 boots into a graphical desktop whenever the machine has a display.
It works in QEMU (`cargo xtask run --gui`), in `rux-emu` and in the browser
version. The serial console keeps its shell either way.

![The Rux32 desktop](screenshot-desktop.png)

The design and milestones (G1–G7) are in [GUI_PLAN.md](GUI_PLAN.md); what comes next (G8–G21) is in [GUI_ROADMAP.md](GUI_ROADMAP.md).

## Using it

- **Starting:** `init` starts the window server `wsd` when `/dev/fb0` exists. The boot argument `init.gui=0` turns this off. You can also run `wsd &` by hand from the console shell.
- **Desktop:** double-click an icon to start an application, or use the **Rux32** menu in the panel. Files and folders in `~/Desktop` appear on the desktop after the applications and open with their default application. The desktop creates `~/Desktop`, `~/Documents`, `~/Downloads` and `~/Pictures` if they are missing. The panel lists the open windows of the current workspace: click one to focus it, or click the focused one to minimize it. The workspace pager and the clock are on the right.
- **Windows:**
  - Drag the title bar to move a window, or Alt+drag anywhere in it. Double-click the title, or press the square button, to maximize.
  - Drag any edge or corner to resize; the window redraws as you drag.
  - Drag a window against the left or right screen edge to fill that half, or against the top to maximize; an outline previews where it goes. Dragging a snapped window away restores its size.
  - The buttons on the right of the title bar close, maximize and minimize. Right-click the title bar (or press Alt+Space) for the window menu: move, resize, always on top, shade, fullscreen, move to another workspace, close. A middle click on the title shades the window.
  - Closing a program that does not respond, a second time after a few seconds, offers to force it to quit.
  - wsd remembers where each application's window was and opens the next one there.
- **Workspaces:** four virtual desktops. Ctrl+Alt+Left/Right switch; add Shift to take the focused window along. Click a cell of the pager in the panel to switch. `wmctl` lists windows and switches workspaces from the shell.
- **Keyboard:**
  - Alt+Tab shows the switcher with live thumbnails; keep Alt down and press Tab (Shift+Tab goes back), then release Alt. Esc cancels.
  - Alt+F4 closes the focused window; Alt+F7 and Alt+F8 move and resize it with the arrow keys (Shift for fine steps, Enter to finish, Esc to undo).
  - Super+Left/Right snap the focused window to half the screen, Super+Up maximizes, Super+Down restores or minimizes, Super+D shows the desktop. F11 toggles fullscreen.
  - Ctrl+Alt+T opens a terminal. The Windows/Meta key on its own opens the menu.
- **Clipboard:**
  - Ctrl+C, Ctrl+X and Ctrl+V copy, cut and paste in text fields and editors; in terminals use Ctrl+Shift+C and Ctrl+Shift+V.
  - Selecting text with the mouse makes it the *primary selection*; a middle click pastes it.
  - The clipboard keeps its contents when the program that copied them exits.
  - From the shell: `echo hi | clip` copies, `clip -o` prints the clipboard, and `-p` uses the primary selection instead.
- **Drag and drop:** drag files from Files onto Image Viewer or Text Editor to open them, onto a terminal to type their paths, onto text fields to insert the paths, or onto another Files window to copy them there. Esc cancels a drag.
- **Files:**
  - Files shows folders as icons (with picture thumbnails, cached in `~/.cache/thumbs`) or as a detailed list (Ctrl+1, Ctrl+2). It has back, forward and up, an editable path (Ctrl+L), search by name in the folder and below it (Ctrl+F), and places on the left.
  - Select with Ctrl/Shift-click, a rubber band or Ctrl+A. Ctrl+C, Ctrl+X and Ctrl+V copy, cut and paste through the desktop clipboard. When a name is taken it asks whether to replace, skip or keep both; a copy into the same folder gets a numbered name ("a (2).txt").
  - F2 renames, Ctrl+Shift+N makes a folder. Delete moves to the Trash (`~/.local/share/Trash`, the freedesktop.org layout) and Shift+Delete deletes for good. In the Trash, Restore puts items back where they were.
  - Right-click for the context menu, including **Open With** and **Open Terminal Here**. Alt+Enter shows properties: size, owner, dates, and permission checkboxes.
- **Opening files:** each application's `/usr/share/applications/*.app` file names the types it opens (`Types=.txt text/plain …`). `open FILE` uses the default application, `open -a APP FILE` a given one, `open -l FILE` lists the candidates, and `open -d TYPE APP` sets the default (kept in `~/.config/rux/defaults`).
- **File dialogs:** Text Editor and Image Viewer open and save through the file chooser (Ctrl+O): places, a **Recent** list (`~/.local/share/recent`), a filter by type, and a check before replacing a file.
- **Panel status area:** a CPU and memory meter (click it for System Monitor), the notification bell (unread count; click for the history, "do not disturb" and "Clear all"), the workspace pager and the clock (click it for a calendar; `<` and `>` change the month, the title goes back to today).
- **Notifications** appear in the top-right corner for a few seconds; click one to dismiss it. Programs post them with the `Notify` message, and the shell with `notify-send [-u low|normal|critical] [-t MS] [-a APP] TITLE [BODY]` (`-t 0` keeps it until clicked). With "do not disturb" only critical ones pop up; all go to the history.
- **Session:** Super+L (or `session lock`) locks the screen until the session user's password is typed. **Power…** at the top of the menu (or `session`) offers Lock, Log Out, Restart and Shut Down. The screen blanks after 15 idle minutes and can lock itself too (`[session]` in the settings). Programs in `~/.config/autostart/*.app` start with the desktop.
- **Screenshots:** Print Screen saves the screen, Alt+Print Screen the focused window, to `~/Pictures/Screenshot-DATE-TIME.ppm`. `screenshot [-w] [FILE]` does the same from the shell. Only the session's user and root may take them.
- **Settings:** the **Settings** application changes the theme (light, dark, high contrast), accent colour, control size, desktop background (colour gradients or a picture), desktop icons, clock format, double-click speed, left-handed buttons and natural scrolling, and sets default applications. It also shows the network interfaces, manages user accounts (as root) and shows system information. Changes apply at once to every window and the window decorations.
  - Settings are INI files: system defaults in `/etc/xdg-rux/desktop.conf`, each user's choices in `~/.config/rux/desktop.conf`.
  - From the shell: `settings -s appearance theme dark`, `settings -u appearance theme` (back to the default), `settings -g clock 24h`. Quote colours (`'#16a34a'`), since `#` starts a shell comment.
- **Terminals** log in as the boot's autologin user (`cargo xtask run` and the tests use `root`, the browser uses `user`). Without autologin, they show a login prompt.
- **Browser:** the page switches to the **Screen** view when the desktop starts. The **Terminal** button switches back to the serial console. On phones:
  - tap to click, drag to drag, and long-press to right-click;
  - the ⌨ key-bar button shows the keyboard.

### Applications

| Program | What it does |
|---|---|
| `term` | Terminal emulator (VT100/xterm subset: colours, scroll regions, alternate screen). Scroll back with the wheel or Shift+PageUp/PageDown. Mouse selection, Ctrl+Shift+C/V, middle-click paste, dropped files become quoted paths. `term prog args` runs a program instead of a shell. |
| `files` | File manager: icon and list views, thumbnails, places, history, search, copy/cut/paste with conflict prompts, rename, Trash, properties with permissions, Open With, drag and drop (see **Files** above). `files DIR` starts in a folder. |
| `open` | Opens files with their default application: `open FILE...`, `open -a APP FILE`, `open -l FILE`, `open -d TYPE APP`. |
| `textpad` | Text editor with line numbers, auto-indent, mouse selection, undo/redo and the clipboard. Ctrl+N, Ctrl+O, Ctrl+S; asks before discarding changes. |
| `clip` | The clipboard from the shell: `clip` copies standard input, `clip -o` prints. |
| `wmctl` | The window manager from the shell: `wmctl` lists windows (id, workspace, geometry, state, title); `wmctl ws N`, `wmctl move ID N` and `wmctl activate ID`. |
| `notify-send` | Posts a desktop notification. |
| `screenshot` | Saves the screen (`-w`: the focused window) as PPM. |
| `session` | Lock, log out, restart or shut down (a dialog, or `session lock` and so on). |
| `settings` | Desktop settings (see **Settings** above). `settings PAGE` opens a page; `-s`, `-u` and `-g` change and read settings from the shell. |
| `sysmon` | CPU and memory graphs, load average and the process list (from `/proc`). **End process** sends SIGTERM. |
| `imgview` | Shows PPM, PGM and BMP images scaled to fit; Ctrl+O opens another. Try `/usr/share/images/hills.ppm`. |
| `life` | Conway's Game of Life. Click cells to toggle them. Space pauses, N steps, R randomizes, C clears. |
| `about` | System information. |
| `gallery` | Widget gallery: every control of the `ui` toolkit, menus, tabs, lists, a table, a text editor and modal dialogs (Ctrl+D). |
| `fbtest`, `guitest` | Device test pattern and input event dump; tests of the kernel features the GUI uses. |

## Architecture

```
 apps (term, files, textpad, ...)  ── user/gui toolkit ── crates/gfx (drawing, fonts)
        │ Unix socket /run/wsd.sock: crates/wsproto messages + memfd window buffers
        ▼
 wsd (window server) ── mmap /dev/fb0, FBIO_FLUSH ── read/poll /dev/input/event*
        ▼                                                    ▲
 kernel: virtio-gpu driver ───────────────────────── virtio-input driver
        ▼                                                    ▲
 QEMU virtio-gpu / rux-emu GPU ──► QEMU window, browser canvas, PPM screenshot
```

### Devices (G1, G2)

Rux32 uses the standard virtio devices, so QEMU and rux-emu look the same to the kernel.

| Device | virtio id | rux-emu slot (address, IRQ) | QEMU option |
|---|---|---|---|
| GPU (2D) | 16 | `0x1000_3000`, IRQ 3 | `-device virtio-gpu-device` |
| Keyboard | 18 | `0x1000_4000`, IRQ 4 | `-device virtio-keyboard-device` |
| Tablet (absolute pointer) | 18 | `0x1000_5000`, IRQ 5 | `-device virtio-tablet-device` |

The block device is slot 0 and the network card slot 1. QEMU fills virtio slots from the top, so the kernel finds devices through the device tree and their ids, never by address.

**Kernel:**
- **GPU driver** (`kernel/src/drivers/virtio/gpu.rs`):
  - Creates one framebuffer resource on scanout 0. Its pages form a `SharedPages` object.
  - `flush` sends `TRANSFER_TO_HOST_2D` and `RESOURCE_FLUSH` as one batch.
  - It also drives the hardware cursor.
  - The size is the host's display, capped at 1280×800. The boot argument `fb=WxH` sets a smaller one.
- **Input driver** (`input.rs`): queues Linux evdev events per device.
- **Device files** (`kernel/src/fs/gfxdev.rs`):
  - `/dev/fb0`:
    - ioctls (`abi::fb`): `FBIO_GET_INFO`, `FBIO_FLUSH(rect)`, `FBIO_CURSOR_IMAGE`, `FBIO_CURSOR_MOVE`;
    - `read`/`write`;
    - `mmap(MAP_SHARED)`.
  - `/dev/input/eventN`:
    - 16-byte `input_event` records;
    - `poll`;
    - `EVIOCGNAME` and `EVIOCGABS`.
- **Shared mappings** (`kernel/src/mm/shared.rs`, `aspace.rs`):
  - Objects that provide pages (the framebuffer, memfds) and `MAP_SHARED|MAP_ANONYMOUS` memory are mapped as `Shared` VMAs.
  - `fork` shares those pages instead of copying them on write.

**rux-emu** (`emu/core/src/{virtio,gpu,input}.rs`):
- **GPU:** implements the 2D command set:
  - `GET_DISPLAY_INFO`;
  - resources with scattered backing;
  - scanout, transfer and flush;
  - the cursor queue.
- **Damage:** it records damaged rectangles, so front ends redraw only what changed.
- **Options:**
  - `--display WxH` adds the devices;
  - `--input-script FILE` plays timed input (`key`, `type`, `move`, `button`, `click`, `wheel`, `screenshot`, and `wait TEXT`, which pauses until the console prints TEXT);
  - `--screenshot FILE` saves the screen as a PPM image when the machine stops.

### IPC (G3)

- **`memfd_create`** (279): anonymous growable memory files that can be read, written, truncated and mapped shared (`kernel/src/fs/memfd.rs`, `ulib::shm::SharedMem`).
- **Unix-domain stream sockets** with `SCM_RIGHTS` come from the socket layer (N1, `kernel/src/net`). `gui::conn` wraps them for the window system.

### Protocol (G4, `crates/wsproto`)

- **Framing:** every message is a header (`u16` kind, `u16` 0, `u32` length) followed by a little-endian payload.
- **Window pixels:** they live in a memfd that is sent with `CreateWindow` and `SetBuffer`. Each window is `w × h` `0x00RRGGBB` words. The receiver takes the descriptors in message order.

| Direction | Messages |
|---|---|
| client → server | `Hello{version}`, `CreateWindow{id,x,y,w,h,flags,title,parent}`, `SetBuffer{id,w,h}`, `Damage{id,rects}`, `SetTitle`, `DestroyWindow`, `MoveWindow`, `SetCursor{id,shape}`, `SetSizeLimits{id,min_w,min_h,max_w,max_h}`, `SetIcon{id,size,pixels}`, panel only: `Activate{wid}`, `Minimize{wid}` |
| server → client | `Welcome{width,height,version,scale}`, `Created{id,wid}`, `Configure{id,w,h}` (resize request), `FrameDone{id}`, `Key{code,state,modifiers,ch}`, `Pointer{kind,x,y,button,buttons,wheel}`, `Focus`, `CloseRequest`, panel only: `WindowList` (with 16×16 icons), `Hotkey` |

**Version 2** (G8) added:
- **Frame pacing:** wsd answers each `Damage` with `FrameDone` once it is on screen. Toolkit windows draw the next frame only then, so they never draw faster than the screen.
- **Dialogs:** `parent` names the owner window (a client id). Dialogs open centred on their owner, stay above it and are not listed in the panel.
- **Pointer shapes:** arrow, I-beam, hand, resize (horizontal, vertical, diagonal), busy, move and crosshair (`wsproto::cursor`, images in `gui::cursor`). wsd shows the window's shape over its content and resize or move shapes over frames and during drags.
- **Size limits** for user resizing and maximizing, and **window icons** (ARGB, up to 32×32), shown in the panel.

**Version 3** (G9) added the clipboard and drag and drop:

| Direction | Messages |
|---|---|
| client → server | `ClipOffer{sel,mime,chunk,last}`, `ClipRequest{sel,serial}`, `StartDrag{id,mime,chunk,last}` |
| server → client | `ClipData{sel,serial,mime,chunk,last}`, `ClipLost{sel}`, `DragOver{id,x,y,mime}`, `DragLeave{id}`, `DropData{id,x,y,mime,chunk,last}`, `DragEnded{id,dropped}` |

- **Selections:** `CLIPBOARD` (Ctrl+C/V) and `PRIMARY` (mouse selection, middle click). wsd stores the last offer, so data outlives its owner.
- **Types:** `text/plain`, and `text/uri-list` (`file://` lines) for files.
- **Chunks:** data travels in chunks of at most 60 KiB, up to 16 MiB in all. `gui::Display` puts the chunks back together, so programs see one `ClipData` or `DropData`.
- **Queueing:** wsd queues output per client and writes it as the socket drains, so large transfers are never cut short. A client that stops reading entirely is dropped.
- **Dragging:** a client may start a drag only while a mouse button is held on one of its windows. wsd then follows the pointer and tells windows when the drag is over them. Releasing the button drops the data on the window under the pointer; Esc cancels.

**Version 4** (G10) added workspaces: `WindowInfo` carries the workspace and the window's geometry; panels get `Workspace{current,count}`; any client may send `SetWorkspace{ws,wid}` (switch, or move window `wid`) and `ListWindows` (one `WindowList` and `Workspace` in reply, used by `wmctl`). A second diagonal resize pointer was added.

**Version 5** (G12) added settings: a client that saved new settings sends `ReloadConfig`; the server re-reads them (decoration colours, left-handed buttons, natural scrolling) and sends `ConfigChanged` to every client, so windows re-theme themselves.

**Version 6** (G11) added `Notify` (shown by the server as a toast, and passed to panels as `Notification` for the history), `Lock`, `Logout`, and `Capture{path, window}` answered with `CaptureDone{ok, text}` (refused unless the client runs as root or as the session user).

**Window flags:**
- `DECORATED`: server-drawn title bar and border.
- `RESIZABLE`.
- `PANEL`: always on top. It gets the window list and hotkeys.
- `BACKGROUND`: always at the bottom.
- `POPUP`: undecorated and on top. The server sends it `Focus(false)` when you click elsewhere.
- `MODAL`: with a `parent`, blocks the owner. Clicking the owner raises it and focuses the dialog instead.

Pointer coordinates are relative to the window's content area. Key events carry the Linux key code and the character it produces (US layout, `wsproto::keymap`).

### Window server (G5, `user/gui/src/bin/wsd.rs`)

- **Compositing:**
  - wsd keeps the windows in z-order and records damaged screen rectangles.
  - For each damaged rectangle it draws the cached background, then each window's shadow, frame, title bar and content. It draws straight into the mapped framebuffer, then flushes that rectangle.
  - Moving the pointer only moves the hardware cursor, so nothing is repainted.
  - Pointer motion is coalesced: each pass of the main loop handles one move.
- **Occlusion:** for each damaged rectangle, windows (and the background) entirely behind an opaque frame above them are not drawn.
- **Window management:** the geometry (resize edges, snapping, occlusion, thumbnails) is in `ui::wm`, tested on the host; the window menu, switcher, snap preview and the "not responding" prompt are drawn by `gui::overlay`. While a window is being resized wsd sends one `Configure` at a time and waits for the client's new buffer before the next. Windows on other workspaces are kept but neither drawn nor hit.
- **Dead clients:** when a client disconnects, its windows go away.
- **Errors:** wsd ignores SIGPIPE, and it drops messages to clients that stop reading.

### Toolkit (`user/gui`, `crates/gfx`, `crates/vt`)

- **`gfx`:**
  - canvases with clipping and translation, fills, gradients, rounded rectangles, lines, shadows, blits (opaque, alpha, scaled);
  - damage lists;
  - PPM, PGM and BMP decoding;
  - antialiased bitmap fonts. `MONO` is 8×16; `SANS`, `SANS_BOLD` and `SANS_LARGE` are proportional. They are generated from the DejaVu fonts by `crates/gfx/fontgen.py`.
- **`ui`** (`crates/ui`, G8): the widget toolkit. It has no system dependencies, so all of it is tested on the host.
  - **Tree:** a `Ui` owns a tree of `Node`s (id, rectangle, widget, stretch, visibility, tooltip). Programs find widgets by id (`get`, `get_mut`) and react to `Action`s (`Clicked`, `Toggled`, `Changed`, `Submitted`, `Selected`, `Activated`, `Command`, `ContextMenu`, …).
  - **Layout:** `Flex` rows and columns (spacing, padding, stretch), `Grid`, `ScrollArea`, `Splitter`, `Stack`. The tree is laid out again when the window or a widget's size changes.
  - **Events:** focus chain (Tab, Shift+Tab), per-window shortcuts, hover and pressed states, pointer capture, double and triple clicks, tooltips.
  - **Painting:** only widgets that changed are repainted, and only their rectangles are presented.
  - **Widgets:** Label, Button (primary, flat, icon, toggle), CheckBox, RadioGroup, Switch, Slider, SpinBox, ProgressBar, ComboBox, TextField (placeholder, password), TextArea (line numbers, highlighting), ListView, TreeView, TableView (sortable), Tabs, MenuBar, context menus, toolbars, StatusBar, Separator, GroupBox, ImageView, DrawArea.
  - **Text editing** (`ui::text::TextBuf`, shared by TextField and TextArea): selection with the mouse, Shift+arrows, words and lines; undo and redo; Ctrl+arrows; Home/End; insert and overwrite.
  - **Clipboard and drag and drop:** text widgets emit `Copy`, `PasteRequest`, `Selection` (primary) and `PastePrimary`, which `UiWindow` turns into protocol requests. They also insert dropped text and file paths. Lists with `draggable` emit `DragStart`. Data dropped elsewhere arrives as `Action::Dropped`.
  - **Icon view** (`ui::IconView`): a grid of icons with rubber-band and Ctrl/Shift selection, used by Files.
  - **Settings:** `ui::config` parses and writes INI files (`Ini`, with merging of defaults and user values) and turns the desktop settings into an `Appearance`: a `Theme` (with `with_accent` and `with_density`), background, clock format and pointer options.
  - **Helpers:** `ui::wm` (window-management geometry for wsd) and `ui::files` (extensions, sizes, numbered copy names, text sniffing, `key=value` files).
  - **Themes:** light, dark and high contrast (`ui::Theme`).
- **`gui`:**
  - `Display` (connection, event waiting with extra descriptors), `Window` (shared-memory pixels, `present`, `resize`, cursor, size limits, icon);
  - `UiWindow` (`gui::uiwin`): a window showing a `ui` tree. It converts server events, follows resizes and paces frames;
  - `gui::dialogs`: modal message and input dialogs; `gui::filechooser`: open, save and folder dialogs;
  - `gui::config`: loading and saving settings files and announcing changes; `UiWindow` applies the theme and double-click time and follows `ConfigChanged`. `gui::deco` derives the window decoration colours from the theme;
  - `gui::notify` (toasts and the lock screen, drawn by wsd) and `gui::panelui` (the panel's meter, bell, history and calendar); `ui::calendar` has the date arithmetic;
  - `gui::run_capture` (run a program and collect its output) and `gui::system_info`;
  - `gui::apps` (applications from `/usr/share/applications`), `gui::assoc` (file types, default applications, recent files) and `gui::fileops` (recursive copy, move and delete, the Trash);
  - older hand-drawn widgets (`Button`, `TextField`, `ListView`, `Menu`), used by the apps not yet ported;
  - the theme, the application list and its icons.
- **`vt`:** the terminal model used by `term`, tested on the host.

### Pseudo-terminals (G6)

- **Opening:** opening `/dev/ptmx` creates a master and a slave `/dev/pts/N` (`kernel/src/fs/pty.rs`).
- **Line discipline:** the slave uses the same line discipline as the console. Its output goes to the master instead of the UART.
- **ioctls:** `TIOCGPTN` gives the slave's number. `TIOCSWINSZ` on either side sets the size and sends `SIGWINCH`.
- **Closing:** closing the master hangs up the slave's session.

## Tests

- **Host:** `cargo test -p rux-emu-core -p gfx -p wsproto -p vt -p ui`.
  - Device-level virtqueue tests of the GPU and input devices.
  - Drawing, fonts and images.
  - Protocol round trips.
  - Terminal emulation.
  - Toolkit layout, event dispatch, focus, text editing, lists, menus and painting, off screen.
  - Window-management geometry (`ui::wm`): edges, resizing, snapping, occlusion, thumbnails.
- **`guitest`** (in the guest) checks:
  - shared memory across `fork`;
  - memfds;
  - descriptor passing;
  - listening sockets with `poll`;
  - the graphics devices.
- **`cargo xtask gui-test`** (also the last stage of `cargo xtask test`) boots rux-emu with a 640×480 display and:
  - checks that init started wsd;
  - runs `guitest`;
  - types a command into the GUI terminal and checks its effect from the serial console;
  - opens About from the panel menu with the mouse;
  - starts the widget gallery, types into a text field and answers a modal dialog from the keyboard;
  - copies the field's text with Ctrl+A, Ctrl+C and reads it back with `clip -o`;
  - snaps the gallery with Super+Left, switches to workspace 2 and back with Ctrl+Alt+arrows and restores it with Super+Down, checking each with `wmctl`;
  - asks `open -l` for a text file's default application;
  - in Files, selects all, copies and pastes into the same folder (checking the numbered copy) and moves both files to the Trash with Delete;
  - opens Settings and closes it with Alt+F4, then sets a green accent with `settings -s`;
  - locks the screen with Super+L and unlocks it by typing the password, posts a notification and saves a screenshot with `screenshot`;
  - checks the final screenshot for the panel, a terminal, the About window and title bars in the new accent colour, and the notification.
- **The browser test** (`cargo xtask web test`) checks that the page switches to the desktop, and that the Screen and Terminal views both work.
