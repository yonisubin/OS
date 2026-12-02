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
pub const VERSION: u32 = 1;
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
}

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
}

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

    // ---- server -> client ----
    Welcome {
        width: u32,
        height: u32,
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
        } => {
            w.u32(*id);
            w.i32(*x);
            w.i32(*y);
            w.u32(*ww);
            w.u32(*h);
            w.u32(*flags);
            w.str(title);
            2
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
        Msg::Welcome { width, height } => {
            w.u32(*width);
            w.u32(*height);
            100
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
            }
            107
        }
        Msg::Hotkey { code, modifiers } => {
            w.u16(*code);
            w.u8(*modifiers);
            108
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
                windows.push(WindowInfo {
                    wid: r.u32()?,
                    title: r.str()?,
                    focused: r.bool()?,
                    minimized: r.bool()?,
                });
            }
            Msg::WindowList { windows }
        }
        108 => Msg::Hotkey {
            code: r.u16()?,
            modifiers: r.u8()?,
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
                windows: vec![WindowInfo {
                    wid: 1,
                    title: "a".into(),
                    focused: true,
                    minimized: false,
                }],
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
