//! The Rux32 window system protocol.
//!
//! Clients talk to the window server (`wsd`) over a Unix stream socket at
//! [`SOCKET_PATH`]. Every message is a header (`u16` kind, `u16` 0, `u32`
//! payload length) followed by a little-endian payload. Window pixels live
//! in shared memory: `CreateWindow` and `SetBuffer` carry a memfd
//! (`SCM_RIGHTS`) holding `width * height` `0x00RRGGBB` pixels; the
//! receiver takes descriptors in the order the messages arrive.
//!
//! Window coordinates in events are relative to the window's content area.

#![no_std]

extern crate alloc;

pub mod keymap;

use alloc::string::String;
use alloc::vec::Vec;

pub const SOCKET_PATH: &str = "/run/wsd.sock";
pub const VERSION: u32 = 6;
const HEADER: usize = 8;
/// Largest payload accepted (protects against garbage).
pub const MAX_PAYLOAD: usize = 64 * 1024;

/// Window flags.
pub mod flags {
    /// Server-drawn title bar and border.
    pub const DECORATED: u32 = 1;
    /// The user may resize it (the server sends `Configure`).
    pub const RESIZABLE: u32 = 2;
    /// Desktop panel: always on top, never focused by clicks, not listed;
    /// receives `WindowList` and `Hotkey`.
    pub const PANEL: u32 = 4;
    /// Desktop background: always at the bottom, not listed.
    pub const BACKGROUND: u32 = 8;
    /// Pop-up (menus): undecorated, on top, closed when focus moves away.
    pub const POPUP: u32 = 16;
    /// With a parent: the parent gets no input while this window exists.
    pub const MODAL: u32 = 32;
}

/// Pointer shapes for `SetCursor`.
pub mod cursor {
    pub const ARROW: u8 = 0;
    pub const IBEAM: u8 = 1;
    pub const HAND: u8 = 2;
    pub const RESIZE_H: u8 = 3;
    pub const RESIZE_V: u8 = 4;
    pub const RESIZE_DIAG: u8 = 5;
    pub const BUSY: u8 = 6;
    pub const MOVE: u8 = 7;
    pub const CROSSHAIR: u8 = 8;
    /// The other diagonal (top-right / bottom-left corners).
    pub const RESIZE_DIAG2: u8 = 9;
    pub const COUNT: u8 = 10;
}

/// Selections for `ClipOffer`/`ClipRequest`.
pub mod selection {
    /// Ctrl+C / Ctrl+V.
    pub const CLIPBOARD: u8 = 0;
    /// The last text selected with the mouse (middle-click pastes it).
    pub const PRIMARY: u8 = 1;
}

/// Data types used for the clipboard and drag and drop.
pub mod mime {
    pub const TEXT: &str = "text/plain";
    /// `file://` URLs, one per line (`\r\n` separated).
    pub const URI_LIST: &str = "text/uri-list";
}

/// Clipboard and drag data travel in chunks of at most this many bytes.
pub const CHUNK: usize = 60 * 1024;
/// Largest clipboard or drag transfer.
pub const MAX_TRANSFER: usize = 16 << 20;

/// Splits `data` into protocol chunks: `(chunk, last)`; at least one.
pub fn chunks(data: &[u8]) -> impl Iterator<Item = (&[u8], bool)> {
    let n = data.len().div_ceil(CHUNK).max(1);
    (0..n).map(move |i| {
        let end = ((i + 1) * CHUNK).min(data.len());
        (&data[(i * CHUNK).min(data.len())..end], i + 1 == n)
    })
}

/// `file://` URL list for paths.
pub fn uri_list(paths: &[&str]) -> String {
    let mut s = String::new();
    for p in paths {
        s.push_str("file://");
        s.push_str(p);
        s.push_str("\r\n");
    }
    s
}

/// Paths of the `file://` URLs in a URL list.
pub fn parse_uri_list(s: &str) -> Vec<String> {
    s.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("file://"))
        .map(String::from)
        .collect()
}

/// Window icons are square, at most this many pixels across.
pub const ICON_MAX: u32 = 32;
/// Icons in `WindowList` are scaled to this size.
pub const LIST_ICON: u32 = 16;

/// Modifier bits in key and pointer events.
pub mod modifiers {
    pub const SHIFT: u8 = 1;
    pub const CTRL: u8 = 2;
    pub const ALT: u8 = 4;
    pub const META: u8 = 8;
}

/// Pointer event kinds.
pub mod pointer {
    pub const MOVE: u8 = 0;
    pub const DOWN: u8 = 1;
    pub const UP: u8 = 2;
    pub const WHEEL: u8 = 3;
    pub const LEAVE: u8 = 4;
}

/// Mouse buttons in `Pointer::button` and the `buttons` mask.
pub mod button {
    pub const LEFT: u16 = 1;
    pub const RIGHT: u16 = 2;
    pub const MIDDLE: u16 = 4;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    /// Server-wide window id.
    pub wid: u32,
    pub title: String,
    pub focused: bool,
    pub minimized: bool,
    /// `LIST_ICON`² pixels (`0xAARRGGBB`), or empty.
    pub icon: Vec<u32>,
    /// Workspace (virtual desktop) the window is on.
    pub workspace: u8,
    /// Content rectangle on the screen.
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Number of workspaces (virtual desktops).
pub const WORKSPACES: u8 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msg {
    // ---- client -> server ----
    Hello {
        version: u32,
    },
    /// Creates window `id` (chosen by the client); a memfd follows.
    /// `x`/`y` of -1 let the server place it.
    CreateWindow {
        id: u32,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        flags: u32,
        title: String,
        /// The client's id of the parent window (dialogs), or 0.
        parent: u32,
    },
    /// New pixels for a window after a resize; a memfd follows.
    SetBuffer {
        id: u32,
        w: u32,
        h: u32,
    },
    /// The given parts of the window changed.
    Damage {
        id: u32,
        rects: Vec<WRect>,
    },
    SetTitle {
        id: u32,
        title: String,
    },
    DestroyWindow {
        id: u32,
    },
    /// Panel: raise and focus (or restore) a window by server id.
    Activate {
        wid: u32,
    },
    /// Panel: minimize a window by server id.
    Minimize {
        wid: u32,
    },
    /// Moves a window (popups position themselves).
    MoveWindow {
        id: u32,
        x: i32,
        y: i32,
    },

    /// The pointer shape over the window (`cursor::*`).
    SetCursor {
        id: u32,
        shape: u8,
    },
    /// Smallest and largest content size for user resizing (0 = no limit).
    SetSizeLimits {
        id: u32,
        min_w: u32,
        min_h: u32,
        max_w: u32,
        max_h: u32,
    },
    /// Window icon: `size`² pixels, `0xAARRGGBB` (size ≤ `ICON_MAX`).
    SetIcon {
        id: u32,
        size: u32,
        pixels: Vec<u32>,
    },

    /// Offers data as the new contents of a selection (`selection::*`).
    /// Large data is split into chunks; the last one has `last` set.
    ClipOffer {
        sel: u8,
        mime: String,
        chunk: Vec<u8>,
        last: bool,
    },
    /// Asks for a selection's contents (answered with `ClipData`).
    ClipRequest {
        sel: u8,
        serial: u32,
    },
    /// While a button is held over window `id`: start dragging this data.
    StartDrag {
        id: u32,
        mime: String,
        chunk: Vec<u8>,
        last: bool,
    },

    // ---- server -> client ----
    /// A selection's contents (empty `mime` if there is none), in chunks.
    ClipData {
        sel: u8,
        serial: u32,
        mime: String,
        chunk: Vec<u8>,
        last: bool,
    },
    /// Another program took over the selection.
    ClipLost {
        sel: u8,
    },
    /// Something is being dragged over window `id`.
    DragOver {
        id: u32,
        x: i32,
        y: i32,
        mime: String,
    },
    /// The drag left window `id` (or was cancelled).
    DragLeave {
        id: u32,
    },
    /// The data was dropped on window `id` at (x, y), in chunks.
    DropData {
        id: u32,
        x: i32,
        y: i32,
        mime: String,
        chunk: Vec<u8>,
        last: bool,
    },
    /// The drag started from window `id` is over.
    DragEnded {
        id: u32,
        dropped: bool,
    },
    Welcome {
        width: u32,
        height: u32,
        /// Protocol version the server speaks.
        version: u32,
        /// UI scale factor (1 = normal).
        scale: u32,
    },
    /// The damage sent for window `id` is on screen: draw the next frame.
    FrameDone {
        id: u32,
    },
    /// Window `id` was created with server id `wid`.
    Created {
        id: u32,
        wid: u32,
    },
    /// Please resize window `id` to `w` x `h` (answer with `SetBuffer`).
    Configure {
        id: u32,
        w: u32,
        h: u32,
    },
    Key {
        id: u32,
        /// Linux key code.
        code: u16,
        /// 1 = press, 0 = release, 2 = auto-repeat.
        state: u8,
        modifiers: u8,
        /// Character produced (US layout), or 0.
        ch: u32,
    },
    Pointer {
        id: u32,
        kind: u8,
        x: i32,
        y: i32,
        /// Button that changed (`button::*`), for DOWN/UP.
        button: u16,
        /// Buttons held.
        buttons: u16,
        /// Wheel steps (positive = up), for WHEEL.
        wheel: i32,
        modifiers: u8,
    },
    Focus {
        id: u32,
        focused: bool,
    },
    /// The user asked to close the window.
    CloseRequest {
        id: u32,
    },
    /// To panels: the windows the user can switch to, bottom to top.
    WindowList {
        windows: Vec<WindowInfo>,
    },
    /// To panels: a global shortcut (key code with modifiers).
    Hotkey {
        code: u16,
        modifiers: u8,
    },
    /// To panels: the workspace shown, of `count`.
    Workspace {
        current: u8,
        count: u8,
    },
    // ---- panel -> server (v4) ----
    /// Shows workspace `ws`; with `wid` != 0 moves that window there instead.
    SetWorkspace {
        ws: u8,
        wid: u32,
    },
    /// Asks for one `WindowList` (and `Workspace`), as panels get them.
    ListWindows,
    // ---- v5: settings ----
    /// Client -> server: the settings files changed; re-read them.
    ReloadConfig,
    /// Server -> every client: settings changed (re-read and re-theme).
    ConfigChanged,
    // ---- v6: notifications and session ----
    /// Client -> server: show a notification (`timeout_ms` 0 = until
    /// clicked; `urgency` 0 low, 1 normal, 2 critical).
    Notify {
        app: String,
        title: String,
        body: String,
        urgency: u8,
        timeout_ms: u32,
    },
    /// Server -> panels: a notification was posted (for the history).
    Notification {
        app: String,
        title: String,
        body: String,
        urgency: u8,
    },
    /// Client -> server: lock the screen.
    Lock,
    /// Client -> server: end the session (the server exits).
    Logout,
    /// Client -> server: save the screen (or the focused window) as a
    /// picture at `path` (empty: in the user's Pictures folder).
    Capture {
        path: String,
        window: bool,
    },
    /// Server -> client: the result of `Capture` (the file, or why not).
    CaptureDone {
        ok: bool,
        text: String,
    },
}

impl Msg {
    /// Whether a memfd accompanies this message.
    pub fn carries_fd(&self) -> bool {
        matches!(self, Msg::CreateWindow { .. } | Msg::SetBuffer { .. })
    }
}

struct W(Vec<u8>);

impl W {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn str(&mut self, s: &str) {
        let b = &s.as_bytes()[..s.len().min(1024)];
        self.u32(b.len() as u32);
        self.0.extend_from_slice(b);
    }
    fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.0.extend_from_slice(b);
    }
    fn rect(&mut self, r: &WRect) {
        self.i32(r.x);
        self.i32(r.y);
        self.u32(r.w);
        self.u32(r.h);
    }
}

struct Rd<'a> {
    b: &'a [u8],
    p: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Malformed> {
        let s = self.b.get(self.p..self.p + n).ok_or(Malformed)?;
        self.p += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, Malformed> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, Malformed> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, Malformed> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, Malformed> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn str(&mut self) -> Result<String, Malformed> {
        let n = self.u32()? as usize;
        if n > 1024 {
            return Err(Malformed);
        }
        Ok(String::from_utf8_lossy(self.take(n)?).into())
    }
    fn bytes(&mut self) -> Result<Vec<u8>, Malformed> {
        let n = self.u32()? as usize;
        if n > CHUNK {
            return Err(Malformed);
        }
        Ok(self.take(n)?.into())
    }
    fn rect(&mut self) -> Result<WRect, Malformed> {
        Ok(WRect {
            x: self.i32()?,
            y: self.i32()?,
            w: self.u32()?,
            h: self.u32()?,
        })
    }
    fn bool(&mut self) -> Result<bool, Malformed> {
        Ok(self.u8()? != 0)
    }
}

/// Serializes a message (header included).
pub fn encode(m: &Msg) -> Vec<u8> {
    let mut w = W(Vec::new());
    let kind: u16 = match m {
        Msg::Hello { version } => {
            w.u32(*version);
            1
        }
        Msg::CreateWindow {
            id,
            x,
            y,
            w: ww,
            h,
            flags,
            title,
            parent,
        } => {
            w.u32(*id);
            w.i32(*x);
            w.i32(*y);
            w.u32(*ww);
            w.u32(*h);
            w.u32(*flags);
            w.str(title);
            w.u32(*parent);
            2
        }
        Msg::SetCursor { id, shape } => {
            w.u32(*id);
            w.u8(*shape);
            10
        }
        Msg::SetSizeLimits {
            id,
            min_w,
            min_h,
            max_w,
            max_h,
        } => {
            for v in [*id, *min_w, *min_h, *max_w, *max_h] {
                w.u32(v);
            }
            11
        }
        Msg::SetIcon { id, size, pixels } => {
            w.u32(*id);
            let n = (*size).min(ICON_MAX);
            w.u32(n);
            for i in 0..(n * n) as usize {
                w.u32(pixels.get(i).copied().unwrap_or(0));
            }
            12
        }
        Msg::SetBuffer { id, w: ww, h } => {
            w.u32(*id);
            w.u32(*ww);
            w.u32(*h);
            3
        }
        Msg::Damage { id, rects } => {
            w.u32(*id);
            w.u32(rects.len().min(256) as u32);
            for r in rects.iter().take(256) {
                w.rect(r);
            }
            4
        }
        Msg::SetTitle { id, title } => {
            w.u32(*id);
            w.str(title);
            5
        }
        Msg::DestroyWindow { id } => {
            w.u32(*id);
            6
        }
        Msg::Activate { wid } => {
            w.u32(*wid);
            7
        }
        Msg::Minimize { wid } => {
            w.u32(*wid);
            8
        }
        Msg::MoveWindow { id, x, y } => {
            w.u32(*id);
            w.i32(*x);
            w.i32(*y);
            9
        }
        Msg::Welcome {
            width,
            height,
            version,
            scale,
        } => {
            w.u32(*width);
            w.u32(*height);
            w.u32(*version);
            w.u32(*scale);
            100
        }
        Msg::FrameDone { id } => {
            w.u32(*id);
            109
        }
        Msg::ClipOffer {
            sel,
            mime,
            chunk,
            last,
        } => {
            w.u8(*sel);
            w.str(mime);
            w.bytes(chunk);
            w.u8(*last as u8);
            13
        }
        Msg::ClipRequest { sel, serial } => {
            w.u8(*sel);
            w.u32(*serial);
            14
        }
        Msg::StartDrag {
            id,
            mime,
            chunk,
            last,
        } => {
            w.u32(*id);
            w.str(mime);
            w.bytes(chunk);
            w.u8(*last as u8);
            15
        }
        Msg::ClipData {
            sel,
            serial,
            mime,
            chunk,
            last,
        } => {
            w.u8(*sel);
            w.u32(*serial);
            w.str(mime);
            w.bytes(chunk);
            w.u8(*last as u8);
            110
        }
        Msg::ClipLost { sel } => {
            w.u8(*sel);
            111
        }
        Msg::DragOver { id, x, y, mime } => {
            w.u32(*id);
            w.i32(*x);
            w.i32(*y);
            w.str(mime);
            112
        }
        Msg::DragLeave { id } => {
            w.u32(*id);
            113
        }
        Msg::DropData {
            id,
            x,
            y,
            mime,
            chunk,
            last,
        } => {
            w.u32(*id);
            w.i32(*x);
            w.i32(*y);
            w.str(mime);
            w.bytes(chunk);
            w.u8(*last as u8);
            114
        }
        Msg::DragEnded { id, dropped } => {
            w.u32(*id);
            w.u8(*dropped as u8);
            115
        }
        Msg::Created { id, wid } => {
            w.u32(*id);
            w.u32(*wid);
            101
        }
        Msg::Configure { id, w: ww, h } => {
            w.u32(*id);
            w.u32(*ww);
            w.u32(*h);
            102
        }
        Msg::Key {
            id,
            code,
            state,
            modifiers,
            ch,
        } => {
            w.u32(*id);
            w.u16(*code);
            w.u8(*state);
            w.u8(*modifiers);
            w.u32(*ch);
            103
        }
        Msg::Pointer {
            id,
            kind,
            x,
            y,
            button,
            buttons,
            wheel,
            modifiers,
        } => {
            w.u32(*id);
            w.u8(*kind);
            w.i32(*x);
            w.i32(*y);
            w.u16(*button);
            w.u16(*buttons);
            w.i32(*wheel);
            w.u8(*modifiers);
            104
        }
        Msg::Focus { id, focused } => {
            w.u32(*id);
            w.u8(*focused as u8);
            105
        }
        Msg::CloseRequest { id } => {
            w.u32(*id);
            106
        }
        Msg::WindowList { windows } => {
            w.u32(windows.len().min(256) as u32);
            for i in windows.iter().take(256) {
                w.u32(i.wid);
                w.str(&i.title);
                w.u8(i.focused as u8);
                w.u8(i.minimized as u8);
                let n = if i.icon.len() == (LIST_ICON * LIST_ICON) as usize {
                    i.icon.len()
                } else {
                    0
                };
                w.u32(n as u32);
                for p in &i.icon[..n] {
                    w.u32(*p);
                }
                w.u8(i.workspace);
                w.i32(i.x);
                w.i32(i.y);
                w.u32(i.w);
                w.u32(i.h);
            }
            107
        }
        Msg::Hotkey { code, modifiers } => {
            w.u16(*code);
            w.u8(*modifiers);
            108
        }
        Msg::Workspace { current, count } => {
            w.u8(*current);
            w.u8(*count);
            116
        }
        Msg::SetWorkspace { ws, wid } => {
            w.u8(*ws);
            w.u32(*wid);
            16
        }
        Msg::ListWindows => 17,
        Msg::ReloadConfig => 18,
        Msg::ConfigChanged => 117,
        Msg::Notify {
            app,
            title,
            body,
            urgency,
            timeout_ms,
        } => {
            w.str(app);
            w.str(title);
            w.str(body);
            w.u8(*urgency);
            w.u32(*timeout_ms);
            19
        }
        Msg::Notification {
            app,
            title,
            body,
            urgency,
        } => {
            w.str(app);
            w.str(title);
            w.str(body);
            w.u8(*urgency);
            118
        }
        Msg::Lock => 20,
        Msg::Logout => 21,
        Msg::Capture { path, window } => {
            w.str(path);
            w.u8(*window as u8);
            22
        }
        Msg::CaptureDone { ok, text } => {
            w.u8(*ok as u8);
            w.str(text);
            119
        }
    };
    let mut out = Vec::with_capacity(HEADER + w.0.len());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(w.0.len() as u32).to_le_bytes());
    out.extend_from_slice(&w.0);
    out
}

fn decode_payload(kind: u16, p: &[u8]) -> Result<Msg, Malformed> {
    let r = &mut Rd { b: p, p: 0 };
    Ok(match kind {
        1 => Msg::Hello { version: r.u32()? },
        2 => Msg::CreateWindow {
            id: r.u32()?,
            x: r.i32()?,
            y: r.i32()?,
            w: r.u32()?,
            h: r.u32()?,
            flags: r.u32()?,
            title: r.str()?,
            parent: r.u32()?,
        },
        10 => Msg::SetCursor {
            id: r.u32()?,
            shape: r.u8()?,
        },
        11 => Msg::SetSizeLimits {
            id: r.u32()?,
            min_w: r.u32()?,
            min_h: r.u32()?,
            max_w: r.u32()?,
            max_h: r.u32()?,
        },
        12 => {
            let id = r.u32()?;
            let size = r.u32()?;
            if size > ICON_MAX {
                return Err(Malformed);
            }
            let pixels = (0..size * size)
                .map(|_| r.u32())
                .collect::<Result<_, _>>()?;
            Msg::SetIcon { id, size, pixels }
        }
        109 => Msg::FrameDone { id: r.u32()? },
        13 => Msg::ClipOffer {
            sel: r.u8()?,
            mime: r.str()?,
            chunk: r.bytes()?,
            last: r.bool()?,
        },
        14 => Msg::ClipRequest {
            sel: r.u8()?,
            serial: r.u32()?,
        },
        15 => Msg::StartDrag {
            id: r.u32()?,
            mime: r.str()?,
            chunk: r.bytes()?,
            last: r.bool()?,
        },
        110 => Msg::ClipData {
            sel: r.u8()?,
            serial: r.u32()?,
            mime: r.str()?,
            chunk: r.bytes()?,
            last: r.bool()?,
        },
        111 => Msg::ClipLost { sel: r.u8()? },
        112 => Msg::DragOver {
            id: r.u32()?,
            x: r.i32()?,
            y: r.i32()?,
            mime: r.str()?,
        },
        113 => Msg::DragLeave { id: r.u32()? },
        114 => Msg::DropData {
            id: r.u32()?,
            x: r.i32()?,
            y: r.i32()?,
            mime: r.str()?,
            chunk: r.bytes()?,
            last: r.bool()?,
        },
        115 => Msg::DragEnded {
            id: r.u32()?,
            dropped: r.bool()?,
        },
        3 => Msg::SetBuffer {
            id: r.u32()?,
            w: r.u32()?,
            h: r.u32()?,
        },
        4 => {
            let id = r.u32()?;
            let n = r.u32()?;
            if n > 256 {
                return Err(Malformed);
            }
            let rects = (0..n).map(|_| r.rect()).collect::<Result<_, _>>()?;
            Msg::Damage { id, rects }
        }
        5 => Msg::SetTitle {
            id: r.u32()?,
            title: r.str()?,
        },
        6 => Msg::DestroyWindow { id: r.u32()? },
        7 => Msg::Activate { wid: r.u32()? },
        8 => Msg::Minimize { wid: r.u32()? },
        9 => Msg::MoveWindow {
            id: r.u32()?,
            x: r.i32()?,
            y: r.i32()?,
        },
        100 => Msg::Welcome {
            width: r.u32()?,
            height: r.u32()?,
            version: r.u32()?,
            scale: r.u32()?,
        },
        101 => Msg::Created {
            id: r.u32()?,
            wid: r.u32()?,
        },
        102 => Msg::Configure {
            id: r.u32()?,
            w: r.u32()?,
            h: r.u32()?,
        },
        103 => Msg::Key {
            id: r.u32()?,
            code: r.u16()?,
            state: r.u8()?,
            modifiers: r.u8()?,
            ch: r.u32()?,
        },
        104 => Msg::Pointer {
            id: r.u32()?,
            kind: r.u8()?,
            x: r.i32()?,
            y: r.i32()?,
            button: r.u16()?,
            buttons: r.u16()?,
            wheel: r.i32()?,
            modifiers: r.u8()?,
        },
        105 => Msg::Focus {
            id: r.u32()?,
            focused: r.bool()?,
        },
        106 => Msg::CloseRequest { id: r.u32()? },
        107 => {
            let n = r.u32()?;
            if n > 256 {
                return Err(Malformed);
            }
            let mut windows = Vec::new();
            for _ in 0..n {
                let wid = r.u32()?;
                let title = r.str()?;
                let focused = r.bool()?;
                let minimized = r.bool()?;
                let n = r.u32()?;
                if n != 0 && n != LIST_ICON * LIST_ICON {
                    return Err(Malformed);
                }
                let icon = (0..n).map(|_| r.u32()).collect::<Result<_, _>>()?;
                let workspace = r.u8()?;
                windows.push(WindowInfo {
                    wid,
                    title,
                    focused,
                    minimized,
                    icon,
                    workspace,
                    x: r.i32()?,
                    y: r.i32()?,
                    w: r.u32()?,
                    h: r.u32()?,
                });
            }
            Msg::WindowList { windows }
        }
        108 => Msg::Hotkey {
            code: r.u16()?,
            modifiers: r.u8()?,
        },
        116 => Msg::Workspace {
            current: r.u8()?,
            count: r.u8()?,
        },
        16 => Msg::SetWorkspace {
            ws: r.u8()?,
            wid: r.u32()?,
        },
        17 => Msg::ListWindows,
        18 => Msg::ReloadConfig,
        117 => Msg::ConfigChanged,
        19 => Msg::Notify {
            app: r.str()?,
            title: r.str()?,
            body: r.str()?,
            urgency: r.u8()?,
            timeout_ms: r.u32()?,
        },
        118 => Msg::Notification {
            app: r.str()?,
            title: r.str()?,
            body: r.str()?,
            urgency: r.u8()?,
        },
        20 => Msg::Lock,
        21 => Msg::Logout,
        22 => Msg::Capture {
            path: r.str()?,
            window: r.bool()?,
        },
        119 => Msg::CaptureDone {
            ok: r.bool()?,
            text: r.str()?,
        },
        _ => return Err(Malformed),
    })
}

/// Reassembles messages from a byte stream.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder { buf: Vec::new() }
    }

    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// The next complete message: `None` if more bytes are needed,
    /// `Some(Err)` if the stream is corrupt (the connection should close).
    pub fn next_msg(&mut self) -> Option<Result<Msg, Malformed>> {
        if self.buf.len() < HEADER {
            return None;
        }
        let kind = u16::from_le_bytes([self.buf[0], self.buf[1]]);
        let len = u32::from_le_bytes(self.buf[4..8].try_into().unwrap()) as usize;
        if len > MAX_PAYLOAD {
            return Some(Err(Malformed));
        }
        if self.buf.len() < HEADER + len {
            return None;
        }
        let m = decode_payload(kind, &self.buf[HEADER..HEADER + len]);
        self.buf.drain(..HEADER + len);
        Some(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn chunking_and_uri_lists() {
        let big = vec![7u8; CHUNK * 2 + 5];
        let c: Vec<_> = chunks(&big).collect();
        assert_eq!(c.len(), 3);
        assert_eq!(c[2], (&big[..5], true));
        assert!(!c[0].1);
        assert_eq!(chunks(&[]).collect::<Vec<_>>(), vec![(&[][..], true)]);
        let l = uri_list(&["/a b", "/etc/motd"]);
        assert_eq!(parse_uri_list(&l), vec!["/a b", "/etc/motd"]);
        assert_eq!(parse_uri_list("# c\nhttp://x\nfile:///t"), vec!["/t"]);
    }

    #[test]
    fn round_trip_every_message() {
        let all = vec![
            Msg::Hello { version: 1 },
            Msg::CreateWindow {
                id: 1,
                x: -1,
                y: 20,
                w: 300,
                h: 200,
                flags: 3,
                title: "Terminal".into(),
                parent: 0,
            },
            Msg::CreateWindow {
                id: 2,
                x: -1,
                y: -1,
                w: 30,
                h: 20,
                flags: flags::MODAL,
                title: "Ask".into(),
                parent: 1,
            },
            Msg::SetCursor {
                id: 1,
                shape: cursor::IBEAM,
            },
            Msg::SetSizeLimits {
                id: 1,
                min_w: 100,
                min_h: 50,
                max_w: 0,
                max_h: 0,
            },
            Msg::SetIcon {
                id: 1,
                size: 2,
                pixels: vec![1, 2, 3, 4],
            },
            Msg::FrameDone { id: 1 },
            Msg::ClipOffer {
                sel: selection::PRIMARY,
                mime: String::from(mime::TEXT),
                chunk: b"hello".to_vec(),
                last: true,
            },
            Msg::ClipRequest { sel: 0, serial: 9 },
            Msg::StartDrag {
                id: 2,
                mime: String::from(mime::URI_LIST),
                chunk: b"file:///etc/motd\r\n".to_vec(),
                last: false,
            },
            Msg::ClipData {
                sel: 0,
                serial: 9,
                mime: String::new(),
                chunk: Vec::new(),
                last: true,
            },
            Msg::ClipLost { sel: 1 },
            Msg::DragOver {
                id: 3,
                x: -4,
                y: 7,
                mime: String::from(mime::TEXT),
            },
            Msg::DragLeave { id: 3 },
            Msg::DropData {
                id: 3,
                x: 1,
                y: 2,
                mime: String::from(mime::TEXT),
                chunk: b"x".to_vec(),
                last: true,
            },
            Msg::DragEnded {
                id: 2,
                dropped: true,
            },
            Msg::SetBuffer {
                id: 1,
                w: 10,
                h: 20,
            },
            Msg::Damage {
                id: 1,
                rects: vec![WRect {
                    x: 1,
                    y: 2,
                    w: 3,
                    h: 4,
                }],
            },
            Msg::SetTitle {
                id: 2,
                title: "ünïcode".into(),
            },
            Msg::DestroyWindow { id: 3 },
            Msg::Activate { wid: 7 },
            Msg::Minimize { wid: 8 },
            Msg::MoveWindow { id: 1, x: -5, y: 6 },
            Msg::Welcome {
                width: 800,
                height: 600,
                version: 2,
                scale: 1,
            },
            Msg::Created { id: 1, wid: 99 },
            Msg::Configure {
                id: 1,
                w: 640,
                h: 480,
            },
            Msg::Key {
                id: 1,
                code: 30,
                state: 1,
                modifiers: 1,
                ch: 'A' as u32,
            },
            Msg::Pointer {
                id: 1,
                kind: pointer::WHEEL,
                x: -3,
                y: 4,
                button: 0,
                buttons: 1,
                wheel: -2,
                modifiers: 0,
            },
            Msg::Focus {
                id: 1,
                focused: true,
            },
            Msg::CloseRequest { id: 1 },
            Msg::WindowList {
                windows: vec![
                    WindowInfo {
                        wid: 1,
                        title: "a".into(),
                        focused: true,
                        minimized: false,
                        icon: vec![],
                        workspace: 0,
                        x: -5,
                        y: 6,
                        w: 7,
                        h: 8,
                    },
                    WindowInfo {
                        wid: 2,
                        title: "b".into(),
                        focused: false,
                        minimized: true,
                        icon: vec![7; 256],
                        workspace: 3,
                        x: 1,
                        y: 2,
                        w: 3,
                        h: 4,
                    },
                ],
            },
            Msg::Workspace {
                current: 1,
                count: 4,
            },
            Msg::SetWorkspace { ws: 2, wid: 7 },
            Msg::ListWindows,
            Msg::ReloadConfig,
            Msg::ConfigChanged,
            Msg::Notify {
                app: "mail".into(),
                title: "New message".into(),
                body: "Hello\nthere".into(),
                urgency: 2,
                timeout_ms: 0,
            },
            Msg::Notification {
                app: String::new(),
                title: "t".into(),
                body: String::new(),
                urgency: 1,
            },
            Msg::Lock,
            Msg::Logout,
            Msg::Capture {
                path: "/tmp/s.ppm".into(),
                window: true,
            },
            Msg::CaptureDone {
                ok: false,
                text: "denied".into(),
            },
            Msg::Hotkey {
                code: 20,
                modifiers: 6,
            },
        ];
        // Encode everything into one stream and feed it in odd chunks.
        let mut stream = Vec::new();
        for m in &all {
            stream.extend(encode(m));
        }
        let mut d = Decoder::new();
        let mut out = Vec::new();
        for chunk in stream.chunks(7) {
            d.push(chunk);
            while let Some(m) = d.next_msg() {
                out.push(m.unwrap());
            }
        }
        assert_eq!(out, all);
        assert!(all[1].carries_fd() && !all[0].carries_fd());
    }

    #[test]
    fn rejects_garbage() {
        let mut d = Decoder::new();
        d.push(&[0xff, 0xff, 0, 0, 0, 0, 0, 0]);
        assert_eq!(d.next_msg(), Some(Err(Malformed)));
        let mut d = Decoder::new();
        d.push(&[1, 0, 0, 0, 0xff, 0xff, 0xff, 0x7f]);
        assert_eq!(d.next_msg(), Some(Err(Malformed)));
        let mut d = Decoder::new();
        d.push(&[1, 0, 0, 0, 2, 0, 0, 0, 1]); // short payload, wait for more
        assert_eq!(d.next_msg(), None);
        d.push(&[0]);
        assert_eq!(
            d.next_msg(),
            Some(Err(Malformed)),
            "payload too short for Hello"
        );
    }
}
