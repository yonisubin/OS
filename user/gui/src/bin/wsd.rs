//! wsd: the Rux32 window server.
//!
//! Owns the framebuffer and input devices, accepts clients on
//! `wsproto::SOCKET_PATH`, and composites their windows (pixels in shared
//! memory) into the framebuffer, redrawing only damaged areas. Draws title
//! bars and borders, moves/resizes/maximizes/minimizes windows, routes
//! keyboard and pointer input, and starts the desktop.
//!
//!   wsd [--no-desktop]
#![no_std]
#![no_main]

use abi::input::{self as ev, key};
extern crate alloc;
use alloc::collections::VecDeque;
use gfx::font::SANS_BOLD;
use gfx::{Canvas, Damage, Image, Rect};
use gui::conn::{UnixListener, UnixStream};
use gui::theme::*;
use ulib::fb::Framebuffer;
use ulib::fs::File;
use ulib::input::InputDevice;
use ulib::prelude::*;
use ulib::shm::SharedMem;
use wsproto::{flags, modifiers as mods, pointer, Msg, WindowInfo};

const SHADOW: i32 = 8;
const BTN_W: i32 = 30;
const GRIP: i32 = 6;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    Content,
    Title,
    Close,
    Maximize,
    Minimize,
    Resize,
}

struct Client {
    sock: UnixStream,
    dec: wsproto::Decoder,
    fds: VecDeque<File>,
    dead: bool,
    panel: bool,
    /// Bytes not yet written to the socket (`out[sent..]`).
    out: Vec<u8>,
    sent: usize,
    /// Selection data being received: (selection, mime, bytes).
    offer: Option<(u8, String, Vec<u8>)>,
    /// Drag data being received: (window id, mime, bytes).
    drag_offer: Option<(u32, String, Vec<u8>)>,
}

impl Client {
    fn new(sock: UnixStream) -> Client {
        Client {
            sock,
            dec: wsproto::Decoder::new(),
            fds: VecDeque::new(),
            dead: false,
            panel: false,
            out: Vec::new(),
            sent: 0,
            offer: None,
            drag_offer: None,
        }
    }

    fn pending(&self) -> bool {
        self.sent < self.out.len()
    }

    /// Writes as much queued output as the socket takes.
    fn flush(&mut self) {
        while self.pending() {
            match self.sock.send(&self.out[self.sent..], &[]) {
                Ok(0) => break,
                Ok(n) => self.sent += n,
                Err(e) if e.0 == abi::errno::EAGAIN => break,
                Err(_) => {
                    self.dead = true;
                    break;
                }
            }
        }
        if !self.pending() {
            self.out.clear();
            self.sent = 0;
        } else if self.sent > 1 << 20 {
            self.out.drain(..self.sent);
            self.sent = 0;
        }
    }
}

/// A clipboard or primary selection (kept after its owner exits).
#[derive(Default)]
struct Selection {
    mime: String,
    data: Vec<u8>,
    owner: Option<usize>,
}

/// Data being dragged between windows.
struct Dnd {
    src_client: usize,
    src_id: u32,
    mime: String,
    data: Vec<u8>,
    /// Window under the pointer.
    over: Option<u32>,
}

/// A client whose output backs up beyond this is dropped.
const MAX_QUEUED: usize = 2 * wsproto::MAX_TRANSFER;

struct Win {
    wid: u32,
    client: usize,
    cid: u32,
    /// Content area in screen coordinates.
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    flags: u32,
    title: String,
    shm: Option<SharedMem>,
    minimized: bool,
    /// Geometry before maximizing.
    restore: Option<Rect>,
    /// Owner window of a dialog (kept above it).
    parent: Option<u32>,
    /// Smallest and largest content size (0 = no limit).
    min: (u32, u32),
    max: (u32, u32),
    /// Pointer shape over the content.
    cursor: u8,
    /// `LIST_ICON`² pixels or empty.
    icon: Vec<u32>,
    /// Damage was composited but `FrameDone` not sent yet.
    frame_owed: bool,
}

impl Win {
    fn decorated(&self) -> bool {
        self.flags & flags::DECORATED != 0
    }

    fn special(&self) -> bool {
        self.flags & (flags::PANEL | flags::BACKGROUND | flags::POPUP) != 0
    }

    fn content(&self) -> Rect {
        Rect::new(self.x, self.y, self.w as i32, self.h as i32)
    }

    /// Content plus title bar and border.
    fn frame(&self) -> Rect {
        if self.decorated() {
            Rect::new(
                self.x - BORDER_W,
                self.y - TITLE_H - BORDER_W,
                self.w as i32 + 2 * BORDER_W,
                self.h as i32 + TITLE_H + 2 * BORDER_W,
            )
        } else {
            self.content()
        }
    }

    /// Everything the window paints, shadow included.
    fn outer(&self) -> Rect {
        if self.decorated() {
            self.frame().inset(-SHADOW)
        } else {
            self.content()
        }
    }

    fn title_bar(&self) -> Rect {
        let f = self.frame();
        Rect::new(f.x + BORDER_W, f.y + BORDER_W, f.w - 2 * BORDER_W, TITLE_H)
    }

    fn button(&self, part: Part) -> Rect {
        let t = self.title_bar();
        let i = match part {
            Part::Close => 1,
            Part::Maximize => 2,
            _ if !self.resizable() => 2,
            _ => 3,
        };
        Rect::new(t.right() - i * BTN_W, t.y, BTN_W, TITLE_H)
    }

    fn resizable(&self) -> bool {
        self.flags & flags::RESIZABLE != 0
    }

    fn modal(&self) -> bool {
        self.flags & flags::MODAL != 0
    }

    /// Clamps a content size to the window's limits.
    fn clamp_size(&self, w: i32, h: i32) -> (i32, i32) {
        let lim = |v: i32, lo: u32, hi: u32| {
            let v = v.max(lo.max(1) as i32);
            if hi > 0 {
                v.min(hi as i32)
            } else {
                v
            }
        };
        (
            lim(w, self.min.0.max(120), self.max.0),
            lim(h, self.min.1.max(60), self.max.1),
        )
    }
}

/// Scales an ARGB icon to `LIST_ICON`² (nearest neighbour).
fn scale_icon(size: u32, pixels: &[u32]) -> Vec<u32> {
    let n = wsproto::LIST_ICON;
    if size == 0 || pixels.len() < (size * size) as usize {
        return Vec::new();
    }
    // Box filter: average each block of source pixels (alpha-weighted).
    let mut out = Vec::with_capacity((n * n) as usize);
    for y in 0..n {
        for x in 0..n {
            let (x0, x1) = (x * size / n, ((x + 1) * size / n).max(x * size / n + 1));
            let (y0, y1) = (y * size / n, ((y + 1) * size / n).max(y * size / n + 1));
            let mut acc = [0u32; 4];
            for sy in y0..y1.min(size) {
                for sx in x0..x1.min(size) {
                    let p = pixels[(sy * size + sx) as usize];
                    let a = p >> 24;
                    acc[0] += a;
                    acc[1] += (p >> 16 & 0xff) * a;
                    acc[2] += (p >> 8 & 0xff) * a;
                    acc[3] += (p & 0xff) * a;
                }
            }
            let cnt = ((x1 - x0) * (y1 - y0)).max(1);
            let a = acc[0] / cnt;
            let ch = |v: u32| v.checked_div(acc[0]).unwrap_or(0);
            out.push(if a == 0 {
                0
            } else {
                (a << 24) | (ch(acc[1]) << 16) | (ch(acc[2]) << 8) | ch(acc[3])
            });
        }
    }
    out
}

#[derive(Clone, Copy)]
enum DragKind {
    Move,
    Resize,
}

struct Drag {
    wid: u32,
    kind: DragKind,
    start: (i32, i32),
    orig: Rect,
    /// Target content rectangle.
    target: Rect,
}

struct Server {
    fb: Framebuffer,
    sw: i32,
    sh: i32,
    background: Vec<u32>,
    wins: Vec<Win>,
    clients: Vec<Option<Client>>,
    focus: Option<u32>,
    damage: Damage,
    next_wid: u32,
    cx: i32,
    cy: i32,
    cursor_moved: bool,
    buttons: u16,
    shift: bool,
    ctrl: bool,
    alt: bool,
    meta: bool,
    caps: bool,
    drag: Option<Drag>,
    /// Window receiving pointer events while a button is held.
    grab: Option<u32>,
    /// Window the pointer was last over (for LEAVE).
    hover: Option<u32>,
    /// Title button under the pointer.
    hot: Option<(u32, Part)>,
    pending_move: bool,
    list_dirty: bool,
    title_clicks: gui::widgets::ClickTracker,
    cascade: i32,
    /// Hardware cursor shape currently shown.
    cursor_shape: u8,
    /// Clipboard and primary selection.
    sel: [Selection; 2],
    dnd: Option<Dnd>,
}

fn mods_now(s: &Server) -> u8 {
    let mut m = 0;
    if s.shift {
        m |= mods::SHIFT;
    }
    if s.ctrl {
        m |= mods::CTRL;
    }
    if s.alt {
        m |= mods::ALT;
    }
    if s.meta {
        m |= mods::META;
    }
    m
}

impl Server {
    fn index(&self, wid: u32) -> Option<usize> {
        self.wins.iter().position(|w| w.wid == wid)
    }

    fn win(&self, wid: u32) -> Option<&Win> {
        self.wins.iter().find(|w| w.wid == wid)
    }

    fn work_area(&self) -> Rect {
        let panel = self
            .wins
            .iter()
            .any(|w| w.flags & flags::PANEL != 0 && w.content().bottom() >= self.sh);
        Rect::new(0, 0, self.sw, self.sh - if panel { PANEL_H } else { 0 })
    }

    /// Queues a message for a client and writes what the socket takes.
    fn send(&mut self, client: usize, m: &Msg) {
        if let Some(Some(c)) = self.clients.get_mut(client) {
            if c.dead {
                return;
            }
            c.out.extend_from_slice(&wsproto::encode(m));
            c.flush();
            if c.out.len() - c.sent > MAX_QUEUED {
                // Not reading at all: give up on it.
                c.dead = true;
            }
        }
    }

    /// Sends `data` as a series of chunked messages.
    fn send_chunks(&mut self, client: usize, data: &[u8], mut f: impl FnMut(Vec<u8>, bool) -> Msg) {
        for (chunk, last) in wsproto::chunks(data) {
            let m = f(chunk.to_vec(), last);
            self.send(client, &m);
        }
    }

    // ---- clipboard and drag and drop ----

    fn clip_offer(&mut self, ci: usize, sel: u8, mime: String, chunk: Vec<u8>, last: bool) {
        let sel = sel.min(1);
        let Some(c) = self.clients[ci].as_mut() else {
            return;
        };
        let o = c.offer.get_or_insert_with(|| (sel, mime, Vec::new()));
        if o.2.len() + chunk.len() > wsproto::MAX_TRANSFER {
            c.offer = None;
            return;
        }
        o.2.extend_from_slice(&chunk);
        if !last {
            return;
        }
        let Some((sel, mime, data)) = c.offer.take() else {
            return;
        };
        let old = self.sel[sel as usize].owner.replace(ci);
        self.sel[sel as usize].mime = mime;
        self.sel[sel as usize].data = data;
        if let Some(o) = old.filter(|&o| o != ci) {
            self.send(o, &Msg::ClipLost { sel });
        }
    }

    fn clip_request(&mut self, ci: usize, sel: u8, serial: u32) {
        let s = &self.sel[sel.min(1) as usize];
        let (mime, data) = (
            s.mime.clone(),
            core::mem::take(&mut self.sel[sel.min(1) as usize].data),
        );
        self.send_chunks(ci, &data, |chunk, last| Msg::ClipData {
            sel,
            serial,
            mime: mime.clone(),
            chunk,
            last,
        });
        self.sel[sel.min(1) as usize].data = data;
    }

    fn drag_offer(&mut self, ci: usize, id: u32, mime: String, chunk: Vec<u8>, last: bool) {
        let Some(c) = self.clients[ci].as_mut() else {
            return;
        };
        let o = c.drag_offer.get_or_insert_with(|| (id, mime, Vec::new()));
        if o.2.len() + chunk.len() > wsproto::MAX_TRANSFER {
            c.drag_offer = None;
            self.send(ci, &Msg::DragEnded { id, dropped: false });
            return;
        }
        o.2.extend_from_slice(&chunk);
        if !last {
            return;
        }
        let Some((id, mime, data)) = c.drag_offer.take() else {
            return;
        };
        // Only while a button is held on one of the client's windows.
        let src = self
            .grab
            .and_then(|g| self.win(g))
            .filter(|w| w.client == ci);
        if self.buttons == 0 || src.is_none() || self.dnd.is_some() {
            self.send(ci, &Msg::DragEnded { id, dropped: false });
            return;
        }
        if let Some(g) = self.grab.take() {
            self.pointer_event(g, pointer::LEAVE, 0, 0);
        }
        self.hover = None;
        self.dnd = Some(Dnd {
            src_client: ci,
            src_id: id,
            mime,
            data,
            over: None,
        });
        self.pending_move = true;
    }

    /// Follows the pointer during a drag.
    fn dnd_motion(&mut self) {
        let Some(d) = &self.dnd else { return };
        let (old, mime) = (d.over, d.mime.clone());
        let over = match self.hit(self.cx, self.cy) {
            Some((w, Part::Content)) => Some(w),
            _ => None,
        };
        if old != over {
            if let Some(o) = old {
                self.send_win(o, |id| Msg::DragLeave { id });
            }
        }
        if let Some(w) = over {
            let (x, y) = self.local(w, self.cx, self.cy);
            self.send_win(w, |id| Msg::DragOver { id, x, y, mime });
        }
        if let Some(d) = &mut self.dnd {
            d.over = over;
        }
        self.update_cursor(None);
    }

    /// Ends the drag: drops the data (or cancels).
    fn dnd_finish(&mut self, drop: bool) {
        let Some(d) = self.dnd.take() else { return };
        let mut dropped = false;
        if let Some(w) = d.over {
            if drop {
                let (x, y) = self.local(w, self.cx, self.cy);
                if let Some(win) = self.win(w) {
                    let (client, cid) = (win.client, win.cid);
                    let mime = d.mime.clone();
                    self.send_chunks(client, &d.data, |chunk, last| Msg::DropData {
                        id: cid,
                        x,
                        y,
                        mime: mime.clone(),
                        chunk,
                        last,
                    });
                    dropped = true;
                }
            } else {
                self.send_win(w, |id| Msg::DragLeave { id });
            }
        }
        self.send(
            d.src_client,
            &Msg::DragEnded {
                id: d.src_id,
                dropped,
            },
        );
        self.pending_move = true;
    }

    fn send_win(&mut self, wid: u32, f: impl FnOnce(u32) -> Msg) {
        if let Some(w) = self.win(wid) {
            let (client, cid) = (w.client, w.cid);
            let m = f(cid);
            self.send(client, &m);
        }
    }

    // ---- window management ----

    fn damage_win(&mut self, wid: u32) {
        if let Some(w) = self.win(wid) {
            if !w.minimized {
                let r = w.outer();
                self.damage.add(r);
            }
        }
    }

    fn set_focus(&mut self, wid: Option<u32>) {
        if self.focus == wid {
            return;
        }
        if let Some(old) = self.focus {
            self.send_win(old, |id| Msg::Focus { id, focused: false });
            if let Some(w) = self.win(old) {
                let t = w.title_bar();
                if w.decorated() {
                    self.damage.add(t);
                }
            }
        }
        self.focus = wid;
        if let Some(new) = wid {
            self.send_win(new, |id| Msg::Focus { id, focused: true });
            if let Some(w) = self.win(new) {
                let t = w.title_bar();
                if w.decorated() {
                    self.damage.add(t);
                }
            }
        }
        self.list_dirty = true;
    }

    /// Moves a window to the top of its layer.
    fn raise(&mut self, wid: u32) {
        let Some(i) = self.index(wid) else { return };
        let w = self.wins.remove(i);
        let pos = if w.flags & flags::BACKGROUND != 0 {
            0
        } else if w.special() {
            self.wins.len()
        } else {
            // Below panels and popups.
            self.wins
                .iter()
                .position(|o| o.flags & (flags::PANEL | flags::POPUP) != 0)
                .unwrap_or(self.wins.len())
        };
        self.wins.insert(pos, w);
        self.damage_win(wid);
        self.list_dirty = true;
        // Dialogs stay above their owner.
        let kids: Vec<u32> = self
            .wins
            .iter()
            .filter(|c| c.parent == Some(wid))
            .map(|c| c.wid)
            .collect();
        for k in kids {
            self.raise(k);
        }
    }

    /// The modal dialog that blocks `wid`, if any (searching nested dialogs).
    fn modal_child(&self, wid: u32) -> Option<u32> {
        let kid = self
            .wins
            .iter()
            .rev()
            .find(|c| c.parent == Some(wid) && c.modal() && !c.minimized)?
            .wid;
        Some(self.modal_child(kid).unwrap_or(kid))
    }

    fn activate(&mut self, wid: u32) {
        if let Some(i) = self.index(wid) {
            if self.wins[i].minimized {
                self.wins[i].minimized = false;
            }
            self.raise(wid);
            if !self
                .wins
                .iter()
                .any(|w| w.wid == wid && w.flags & (flags::PANEL | flags::BACKGROUND) != 0)
            {
                let f = self.modal_child(wid).unwrap_or(wid);
                self.set_focus(Some(f));
            }
        }
    }

    /// Focuses the topmost ordinary window.
    fn focus_top(&mut self) {
        let top = self
            .wins
            .iter()
            .rev()
            .find(|w| !w.special() && !w.minimized)
            .map(|w| w.wid);
        self.set_focus(top);
    }

    fn minimize(&mut self, wid: u32) {
        self.damage_win(wid);
        if let Some(i) = self.index(wid) {
            self.wins[i].minimized = true;
        }
        if self.focus == Some(wid) {
            self.focus_top();
        }
        self.list_dirty = true;
    }

    fn toggle_maximize(&mut self, wid: u32) {
        let area = self.work_area();
        let Some(i) = self.index(wid) else { return };
        if !self.wins[i].resizable() || self.wins[i].max != (0, 0) {
            return;
        }
        let target = match self.wins[i].restore.take() {
            Some(r) => r,
            None => {
                let w = &mut self.wins[i];
                w.restore = Some(w.content());
                Rect::new(
                    area.x + BORDER_W,
                    area.y + TITLE_H + BORDER_W,
                    area.w - 2 * BORDER_W,
                    area.h - TITLE_H - 2 * BORDER_W,
                )
            }
        };
        self.reshape(wid, target);
    }

    /// Moves a window and asks its client for a new size if it changed.
    fn reshape(&mut self, wid: u32, r: Rect) {
        self.damage_win(wid);
        let Some(i) = self.index(wid) else { return };
        let w = &mut self.wins[i];
        w.x = r.x;
        w.y = r.y;
        let resized = r.w as u32 != w.w || r.h as u32 != w.h;
        if resized {
            let (client, cid) = (w.client, w.cid);
            let (nw, nh) = (r.w.max(1) as u32, r.h.max(1) as u32);
            self.send(
                client,
                &Msg::Configure {
                    id: cid,
                    w: nw,
                    h: nh,
                },
            );
        }
        self.damage_win(wid);
    }

    fn close_request(&mut self, wid: u32) {
        self.send_win(wid, |id| Msg::CloseRequest { id });
    }

    fn remove_window(&mut self, wid: u32) {
        self.damage_win(wid);
        if let Some(i) = self.index(wid) {
            self.wins.remove(i);
        }
        if self.grab == Some(wid) {
            self.grab = None;
        }
        if self.hover == Some(wid) {
            self.hover = None;
        }
        if self.drag.as_ref().is_some_and(|d| d.wid == wid) {
            self.drag = None;
        }
        if self.focus == Some(wid) {
            self.focus = None;
            self.focus_top();
        }
        self.list_dirty = true;
    }

    fn send_window_list(&mut self) {
        let windows: Vec<WindowInfo> = self
            .wins
            .iter()
            .filter(|w| !w.special() && w.parent.is_none())
            .map(|w| WindowInfo {
                wid: w.wid,
                title: w.title.clone(),
                focused: self.focus == Some(w.wid)
                    || self.focus.is_some_and(|f| self.root_of(f) == w.wid),
                minimized: w.minimized,
                icon: w.icon.clone(),
            })
            .collect();
        let panels: Vec<usize> = self
            .clients
            .iter()
            .enumerate()
            .filter(|(_, c)| c.as_ref().is_some_and(|c| c.panel))
            .map(|(i, _)| i)
            .collect();
        for p in panels {
            self.send(
                p,
                &Msg::WindowList {
                    windows: windows.clone(),
                },
            );
        }
    }

    /// The top-level owner of a window.
    fn root_of(&self, mut wid: u32) -> u32 {
        for _ in 0..8 {
            match self.win(wid).and_then(|w| w.parent) {
                Some(p) => wid = p,
                None => break,
            }
        }
        wid
    }

    /// Sends `FrameDone` for windows whose damage is now on screen.
    fn frames_done(&mut self) {
        let owed: Vec<(usize, u32)> = self
            .wins
            .iter_mut()
            .filter(|w| w.frame_owed)
            .map(|w| {
                w.frame_owed = false;
                (w.client, w.cid)
            })
            .collect();
        for (ci, id) in owed {
            self.send(ci, &Msg::FrameDone { id });
        }
    }

    /// Shows the pointer shape for what is under it.
    fn update_cursor(&mut self, under: Option<(u32, Part)>) {
        use wsproto::cursor as cur;
        let shape = match (&self.drag, under) {
            _ if self.dnd.is_some() => {
                if self.dnd.as_ref().is_some_and(|d| d.over.is_some()) {
                    cur::HAND
                } else {
                    cur::CROSSHAIR
                }
            }
            (Some(d), _) => match d.kind {
                DragKind::Move => cur::MOVE,
                DragKind::Resize => cur::RESIZE_DIAG,
            },
            _ if self.grab.is_some() => self
                .grab
                .and_then(|g| self.win(g))
                .map_or(cur::ARROW, |w| w.cursor),
            (None, Some((wid, Part::Content))) => self.win(wid).map_or(cur::ARROW, |w| w.cursor),
            (None, Some((_, Part::Resize))) => cur::RESIZE_DIAG,
            _ => cur::ARROW,
        };
        if shape != self.cursor_shape {
            self.cursor_shape = shape;
            let img = gui::cursor::image(shape);
            let _ = self
                .fb
                .set_cursor(&img.pixels, img.width, img.height, img.hot_x, img.hot_y);
        }
    }

    // ---- hit testing ----

    fn hit(&self, x: i32, y: i32) -> Option<(u32, Part)> {
        for w in self.wins.iter().rev() {
            if w.minimized {
                continue;
            }
            let f = w.frame();
            let grab = if w.resizable() && w.restore.is_none() {
                GRIP
            } else {
                0
            };
            let zone = Rect::new(f.x, f.y, f.w + grab, f.h + grab);
            if !zone.contains(x, y) {
                continue;
            }
            if grab > 0 && (x >= f.right() - 2 || y >= f.bottom() - 2) && w.decorated() {
                return Some((w.wid, Part::Resize));
            }
            if w.content().contains(x, y) {
                return Some((w.wid, Part::Content));
            }
            if w.decorated() && w.title_bar().contains(x, y) {
                for p in [Part::Close, Part::Maximize, Part::Minimize] {
                    if p == Part::Maximize && !w.resizable() {
                        continue;
                    }
                    if w.button(p).contains(x, y) {
                        return Some((w.wid, p));
                    }
                }
                return Some((w.wid, Part::Title));
            }
            return Some((w.wid, Part::Title)); // border
        }
        None
    }

    fn local(&self, wid: u32, x: i32, y: i32) -> (i32, i32) {
        match self.win(wid) {
            Some(w) => (x - w.x, y - w.y),
            None => (x, y),
        }
    }

    // ---- input ----

    fn pointer_event(&mut self, wid: u32, kind: u8, button: u16, wheel: i32) {
        let (x, y) = self.local(wid, self.cx, self.cy);
        let (buttons, modifiers) = (self.buttons, mods_now(self));
        self.send_win(wid, |id| Msg::Pointer {
            id,
            kind,
            x,
            y,
            button,
            buttons,
            wheel,
            modifiers,
        });
    }

    fn on_motion(&mut self) {
        self.cursor_moved = true;
        if let Some(d) = &mut self.drag {
            let (dx, dy) = (self.cx - d.start.0, self.cy - d.start.1);
            let old = d.target;
            d.target = match d.kind {
                DragKind::Move => d.orig.offset(dx, dy),
                DragKind::Resize => {
                    let (w, h) = self
                        .wins
                        .iter()
                        .find(|w| w.wid == d.wid)
                        .map_or(((d.orig.w + dx).max(120), (d.orig.h + dy).max(60)), |w| {
                            w.clamp_size(d.orig.w + dx, d.orig.h + dy)
                        });
                    Rect::new(d.orig.x, d.orig.y, w, h)
                }
            };
            if matches!(d.kind, DragKind::Resize) {
                let (o, n) = (outline(old), outline(d.target));
                self.damage.add(o);
                self.damage.add(n);
            }
            return;
        }
        self.pending_move = true;
    }

    fn flush_motion(&mut self) {
        if let Some(d) = &self.drag {
            if let DragKind::Move = d.kind {
                let (wid, t) = (d.wid, d.target);
                if let Some(w) = self.win(wid) {
                    if (w.x, w.y) != (t.x, t.y) {
                        let r = Rect::new(t.x, t.y, w.w as i32, w.h as i32);
                        self.reshape(wid, r);
                    }
                }
            }
        }
        if !self.pending_move {
            return;
        }
        self.pending_move = false;
        if self.dnd.is_some() {
            return self.dnd_motion();
        }
        let under = self.hit(self.cx, self.cy);
        self.update_cursor(under);
        let hot = under.filter(|(_, p)| matches!(p, Part::Close | Part::Maximize | Part::Minimize));
        if hot != self.hot {
            for (wid, _) in [self.hot, hot].into_iter().flatten() {
                if let Some(w) = self.win(wid) {
                    let t = w.title_bar();
                    self.damage.add(t);
                }
            }
            self.hot = hot;
        }
        let target = self
            .grab
            .or(under.filter(|(_, p)| *p == Part::Content).map(|(w, _)| w));
        if self.hover != target {
            if let Some(old) = self.hover {
                self.pointer_event(old, pointer::LEAVE, 0, 0);
            }
            self.hover = target;
        }
        if let Some(wid) = target {
            self.pointer_event(wid, pointer::MOVE, 0, 0);
        }
    }

    fn on_button(&mut self, button: u16, down: bool) {
        self.flush_motion();
        if down {
            self.buttons |= button;
        } else {
            self.buttons &= !button;
        }
        if self.dnd.is_some() {
            if !down && self.buttons == 0 {
                self.dnd_finish(true);
            }
            return;
        }
        if !down {
            if let Some(d) = self.drag.take() {
                if let DragKind::Resize = d.kind {
                    self.damage.add(outline(d.target));
                    self.reshape(d.wid, d.target);
                }
                self.pending_move = true;
                return;
            }
            if let Some(wid) = self.grab {
                self.pointer_event(wid, pointer::UP, button, 0);
                if self.buttons == 0 {
                    self.grab = None;
                    self.pending_move = true;
                }
            }
            return;
        }
        let Some((wid, part)) = self.hit(self.cx, self.cy) else {
            return;
        };
        let (flags, content) = match self.win(wid) {
            Some(w) => (w.flags, w.content()),
            None => return,
        };
        // A window with a modal dialog only gets raised; the dialog gets focus.
        if let Some(m) = self.modal_child(wid) {
            self.raise(self.root_of(wid));
            self.set_focus(Some(m));
            return;
        }
        if flags & (flags::PANEL | flags::BACKGROUND) == 0 {
            self.raise(wid);
            self.set_focus(Some(wid));
        }
        // Clicking elsewhere tells pop-ups to close (they lose focus).
        let popups: Vec<u32> = self
            .wins
            .iter()
            .filter(|w| w.flags & flags::POPUP != 0 && w.wid != wid)
            .map(|w| w.wid)
            .collect();
        for p in popups {
            self.send_win(p, |id| Msg::Focus { id, focused: false });
        }
        match part {
            Part::Content => {
                self.grab = Some(wid);
                self.pointer_event(wid, pointer::DOWN, button, 0);
            }
            Part::Close if button == wsproto::button::LEFT => self.close_request(wid),
            Part::Minimize if button == wsproto::button::LEFT => self.minimize(wid),
            Part::Maximize if button == wsproto::button::LEFT => self.toggle_maximize(wid),
            Part::Title if button == wsproto::button::LEFT => {
                if self.title_clicks.press(self.cx, self.cy) {
                    self.toggle_maximize(wid);
                } else {
                    self.drag = Some(Drag {
                        wid,
                        kind: DragKind::Move,
                        start: (self.cx, self.cy),
                        orig: content,
                        target: content,
                    });
                }
            }
            Part::Resize if button == wsproto::button::LEFT => {
                self.drag = Some(Drag {
                    wid,
                    kind: DragKind::Resize,
                    start: (self.cx, self.cy),
                    orig: content,
                    target: content,
                });
                self.damage.add(outline(content));
            }
            _ => {}
        }
        if self.drag.is_some() {
            self.update_cursor(None);
        }
    }

    fn on_wheel(&mut self, delta: i32) {
        self.flush_motion();
        if let Some((wid, Part::Content)) = self.hit(self.cx, self.cy) {
            self.pointer_event(wid, pointer::WHEEL, 0, delta);
        }
    }

    fn cycle_focus(&mut self) {
        let normal: Vec<u32> = self
            .wins
            .iter()
            .filter(|w| !w.special())
            .map(|w| w.wid)
            .collect();
        if normal.is_empty() {
            return;
        }
        // Bring the bottom-most ordinary window to the top.
        let wid = normal[0];
        self.activate(wid);
    }

    fn panel_hotkey(&mut self, code: u16) {
        let m = mods_now(self);
        let panels: Vec<usize> = self
            .clients
            .iter()
            .enumerate()
            .filter(|(_, c)| c.as_ref().is_some_and(|c| c.panel))
            .map(|(i, _)| i)
            .collect();
        for p in panels {
            self.send(p, &Msg::Hotkey { code, modifiers: m });
        }
    }

    fn on_key(&mut self, code: u16, value: i32) {
        let down = value != 0;
        if self.dnd.is_some() {
            if code == key::ESC && value == 1 {
                self.dnd_finish(false);
            }
            return;
        }
        match code {
            key::LEFTSHIFT | key::RIGHTSHIFT => self.shift = down,
            key::LEFTCTRL | key::RIGHTCTRL => self.ctrl = down,
            key::LEFTALT | key::RIGHTALT => self.alt = down,
            key::LEFTMETA => {
                self.meta = down;
                if down {
                    self.panel_hotkey(code);
                }
            }
            key::CAPSLOCK if value == 1 => self.caps = !self.caps,
            _ => {}
        }
        if value == 1 && self.alt {
            match code {
                key::TAB => return self.cycle_focus(),
                key::F4 => {
                    if let Some(f) = self.focus {
                        self.close_request(f);
                    }
                    return;
                }
                _ if self.ctrl && code != key::LEFTCTRL && code != key::LEFTALT => {
                    return self.panel_hotkey(code);
                }
                _ => {}
            }
        }
        let Some(wid) = self.focus else { return };
        let ch = wsproto::keymap::to_char(code, self.shift, self.caps).map_or(0, |c| c as u32);
        let modifiers = mods_now(self);
        self.send_win(wid, |id| Msg::Key {
            id,
            code,
            state: value.clamp(0, 2) as u8,
            modifiers,
            ch,
        });
    }

    // ---- clients ----

    fn handle(&mut self, ci: usize, m: Msg) {
        match m {
            Msg::Hello { .. } => {
                let (width, height) = (self.sw as u32, self.sh as u32);
                self.send(
                    ci,
                    &Msg::Welcome {
                        width,
                        height,
                        version: wsproto::VERSION,
                        scale: 1,
                    },
                );
            }
            Msg::CreateWindow {
                id,
                x,
                y,
                w,
                h,
                flags: fl,
                title,
                parent,
            } => {
                let fd = self.clients[ci].as_mut().and_then(|c| c.fds.pop_front());
                let (w, h) = (w.clamp(1, 4096), h.clamp(1, 4096));
                let shm = fd.and_then(|f| SharedMem::map(f, (w * h * 4) as usize).ok());
                let decorated = fl & flags::DECORATED != 0;
                let parent = (parent != 0)
                    .then(|| {
                        self.wins
                            .iter()
                            .find(|x| x.client == ci && x.cid == parent)
                            .map(|p| (p.wid, p.content()))
                    })
                    .flatten();
                let (x, y) = if let (Some((_, pc)), true) = (parent, x < 0 || y < 0) {
                    // Centre dialogs on their owner, on screen.
                    let area = self.work_area();
                    let top = if decorated { TITLE_H + BORDER_W } else { 0 };
                    (
                        (pc.x + (pc.w - w as i32) / 2)
                            .min(area.right() - w as i32 - BORDER_W)
                            .max(area.x + BORDER_W),
                        (pc.y + (pc.h - h as i32) / 3)
                            .min(area.bottom() - h as i32 - BORDER_W)
                            .max(area.y + top),
                    )
                } else if x < 0 || y < 0 {
                    let area = self.work_area();
                    let off = 40 + 28 * (self.cascade % 8);
                    let off_x = off + 100;
                    self.cascade += 1;
                    let cx = if decorated { off_x + BORDER_W } else { off_x };
                    let cy = if decorated {
                        off / 2 + TITLE_H + BORDER_W
                    } else {
                        off
                    };
                    (
                        cx.min((area.w - w as i32 - BORDER_W).max(BORDER_W)),
                        cy.min((area.h - h as i32 - BORDER_W).max(TITLE_H + BORDER_W)),
                    )
                } else {
                    (x, y)
                };
                let wid = self.next_wid;
                self.next_wid += 1;
                if fl & flags::PANEL != 0 {
                    if let Some(c) = self.clients[ci].as_mut() {
                        c.panel = true;
                    }
                }
                self.wins.push(Win {
                    wid,
                    client: ci,
                    cid: id,
                    x,
                    y,
                    w,
                    h,
                    flags: fl,
                    title,
                    shm,
                    minimized: false,
                    restore: None,
                    parent: parent.map(|p| p.0),
                    min: (0, 0),
                    max: (0, 0),
                    cursor: wsproto::cursor::ARROW,
                    icon: Vec::new(),
                    frame_owed: false,
                });
                self.send(ci, &Msg::Created { id, wid });
                self.raise(wid);
                if fl & (flags::PANEL | flags::BACKGROUND) == 0 {
                    self.set_focus(Some(wid));
                }
                self.list_dirty = true;
            }
            Msg::SetBuffer { id, w, h } => {
                let fd = self.clients[ci].as_mut().and_then(|c| c.fds.pop_front());
                let Some(i) = self.wins.iter().position(|x| x.client == ci && x.cid == id) else {
                    return;
                };
                let wid = self.wins[i].wid;
                self.damage_win(wid);
                let (w, h) = (w.clamp(1, 4096), h.clamp(1, 4096));
                let win = &mut self.wins[i];
                win.shm = fd.and_then(|f| SharedMem::map(f, (w * h * 4) as usize).ok());
                win.w = w;
                win.h = h;
                self.damage_win(wid);
            }
            Msg::Damage { id, rects } => {
                if let Some(w) = self.wins.iter_mut().find(|x| x.client == ci && x.cid == id) {
                    // Answered with FrameDone after the next composite.
                    w.frame_owed = true;
                    if w.minimized {
                        return;
                    }
                    let c = w.content();
                    let rs: Vec<Rect> = rects
                        .iter()
                        .map(|r| {
                            Rect::new(r.x + w.x, r.y + w.y, r.w as i32, r.h as i32).intersect(&c)
                        })
                        .collect();
                    for r in rs {
                        self.damage.add(r);
                    }
                }
            }
            Msg::SetTitle { id, title } => {
                if let Some(i) = self.wins.iter().position(|x| x.client == ci && x.cid == id) {
                    self.wins[i].title = title;
                    let t = self.wins[i].title_bar();
                    self.damage.add(t);
                    self.list_dirty = true;
                }
            }
            Msg::DestroyWindow { id } => {
                if let Some(w) = self.wins.iter().find(|x| x.client == ci && x.cid == id) {
                    let wid = w.wid;
                    self.remove_window(wid);
                }
            }
            Msg::ClipOffer {
                sel,
                mime,
                chunk,
                last,
            } => self.clip_offer(ci, sel, mime, chunk, last),
            Msg::ClipRequest { sel, serial } => self.clip_request(ci, sel, serial),
            Msg::StartDrag {
                id,
                mime,
                chunk,
                last,
            } => self.drag_offer(ci, id, mime, chunk, last),
            Msg::SetCursor { id, shape } => {
                if let Some(w) = self.wins.iter_mut().find(|x| x.client == ci && x.cid == id) {
                    w.cursor = shape.min(wsproto::cursor::COUNT - 1);
                    self.pending_move = true;
                }
            }
            Msg::SetSizeLimits {
                id,
                min_w,
                min_h,
                max_w,
                max_h,
            } => {
                if let Some(w) = self.wins.iter_mut().find(|x| x.client == ci && x.cid == id) {
                    w.min = (min_w.min(4096), min_h.min(4096));
                    w.max = (max_w.min(4096), max_h.min(4096));
                }
            }
            Msg::SetIcon { id, size, pixels } => {
                if let Some(w) = self.wins.iter_mut().find(|x| x.client == ci && x.cid == id) {
                    w.icon = scale_icon(size, &pixels);
                    self.list_dirty = true;
                }
            }
            Msg::Activate { wid } => self.activate(wid),
            Msg::Minimize { wid } => self.minimize(wid),
            Msg::MoveWindow { id, x, y } => {
                if let Some(w) = self.wins.iter().find(|x| x.client == ci && x.cid == id) {
                    let (wid, r) = (w.wid, Rect::new(x, y, w.w as i32, w.h as i32));
                    self.reshape(wid, r);
                }
            }
            _ => {}
        }
    }

    fn read_client(&mut self, ci: usize) {
        let mut buf = [0u8; 4096];
        loop {
            let Some(c) = self.clients[ci].as_mut() else {
                return;
            };
            match c.sock.recv(&mut buf) {
                Ok((0, _)) => {
                    c.dead = true;
                    break;
                }
                Ok((n, files)) => {
                    c.fds.extend(files);
                    c.dec.push(&buf[..n]);
                }
                Err(e) if e.0 == abi::errno::EAGAIN => break,
                Err(_) => {
                    c.dead = true;
                    break;
                }
            }
        }
        loop {
            let Some(c) = self.clients[ci].as_mut() else {
                return;
            };
            match c.dec.next_msg() {
                Some(Ok(m)) => self.handle(ci, m),
                Some(Err(_)) => {
                    c.dead = true;
                    break;
                }
                None => break,
            }
        }
    }

    fn drop_dead_clients(&mut self) {
        for ci in 0..self.clients.len() {
            if self.clients[ci].as_ref().is_some_and(|c| c.dead) {
                let wids: Vec<u32> = self
                    .wins
                    .iter()
                    .filter(|w| w.client == ci)
                    .map(|w| w.wid)
                    .collect();
                for wid in wids {
                    self.remove_window(wid);
                }
                for s in &mut self.sel {
                    if s.owner == Some(ci) {
                        s.owner = None; // the data stays
                    }
                }
                if self.dnd.as_ref().is_some_and(|d| d.src_client == ci) {
                    self.dnd_finish(false);
                }
                self.clients[ci] = None;
            }
        }
    }

    // ---- drawing ----

    fn compose(&mut self) {
        if self.damage.is_empty() {
            return;
        }
        let rects = self.damage.take();
        let screen = Rect::new(0, 0, self.sw, self.sh);
        let (sw, sh, stride) = (self.sw as u32, self.sh as u32, self.fb.info.stride / 4);
        let mut flushes = Vec::new();
        {
            let pixels = self.fb.pixels();
            let mut c = Canvas::new(pixels, sw, sh, stride);
            for r in &rects {
                let r = r.intersect(&screen);
                if r.is_empty() {
                    continue;
                }
                let saved = c.push_clip(r);
                // Background (cached gradient).
                c.blit_part(
                    &Image {
                        width: sw,
                        height: sh,
                        stride: sw,
                        pixels: &self.background,
                    },
                    r,
                    r.x,
                    r.y,
                );
                for w in &self.wins {
                    if w.minimized || !w.outer().overlaps(&r) {
                        continue;
                    }
                    draw_window(&mut c, w, self.focus == Some(w.wid), self.hot);
                }
                if let Some(d) = &self.drag {
                    if let DragKind::Resize = d.kind {
                        let o = outline(d.target);
                        c.stroke_rect(o, ACCENT);
                        c.stroke_rect(o.inset(1), ACCENT);
                    }
                }
                c.restore(saved);
                flushes.push(r);
            }
        }
        for r in flushes {
            let _ = self
                .fb
                .flush(r.x as u32, r.y as u32, r.w as u32, r.h as u32);
        }
    }
}

/// Frame outline for a content rectangle (shown while resizing).
fn outline(content: Rect) -> Rect {
    Rect::new(
        content.x - BORDER_W,
        content.y - TITLE_H - BORDER_W,
        content.w + 2 * BORDER_W,
        content.h + TITLE_H + 2 * BORDER_W,
    )
}

fn draw_window(c: &mut Canvas, w: &Win, focused: bool, hot: Option<(u32, Part)>) {
    if w.decorated() {
        let f = w.frame();
        c.shadow(f, SHADOW, if focused { 150 } else { 90 });
        c.fill_rect(f, if focused { BORDER_STRONG } else { BORDER });
        let t = w.title_bar();
        if focused {
            c.fill_gradient(t, TITLE_ACTIVE_TOP, TITLE_ACTIVE_BOTTOM);
        } else {
            c.fill_gradient(t, TITLE_INACTIVE_TOP, TITLE_INACTIVE_BOTTOM);
        }
        let fg = if focused {
            TITLE_TEXT_ACTIVE
        } else {
            TITLE_TEXT_INACTIVE
        };
        let nbtn = if w.resizable() { 3 } else { 2 };
        c.text_clipped(
            SANS_BOLD,
            Rect::new(t.x + 10, t.y, t.w - 20 - nbtn * BTN_W, t.h),
            &w.title,
            fg,
        );
        let parts: &[Part] = if w.resizable() {
            &[Part::Close, Part::Maximize, Part::Minimize]
        } else {
            &[Part::Close, Part::Minimize]
        };
        for &p in parts {
            let b = w.button(p);
            let is_hot = hot == Some((w.wid, p));
            if is_hot {
                let col = if p == Part::Close {
                    CLOSE_HOVER
                } else {
                    gfx::rgb(0x5a, 0x8d, 0xf0)
                };
                c.fill_rect(
                    b,
                    if focused || p == Part::Close {
                        col
                    } else {
                        BORDER_STRONG
                    },
                );
            }
            let ic = if is_hot && p == Part::Close {
                TEXT_ON_ACCENT
            } else {
                fg
            };
            let (mx, my) = (b.x + b.w / 2, b.y + b.h / 2);
            match p {
                Part::Close => {
                    for d in -4..=4 {
                        c.put(mx + d, my + d, ic);
                        c.put(mx + d, my - d, ic);
                        c.put(mx + d + 1, my + d, ic);
                        c.put(mx + d + 1, my - d, ic);
                    }
                }
                Part::Maximize => {
                    let r = if w.restore.is_some() {
                        Rect::new(mx - 4, my - 3, 8, 7)
                    } else {
                        Rect::new(mx - 5, my - 5, 10, 10)
                    };
                    c.stroke_rect(r, ic);
                    c.fill_rect(Rect::new(r.x, r.y, r.w, 2), ic);
                }
                _ => c.fill_rect(Rect::new(mx - 5, my + 3, 10, 2), ic),
            }
        }
    }
    let content = w.content();
    match &w.shm {
        Some(shm) if shm.len >= (w.w * w.h * 4) as usize => {
            let img = Image {
                width: w.w,
                height: w.h,
                stride: w.w,
                pixels: &shm.pixels_ref()[..(w.w * w.h) as usize],
            };
            c.blit(&img, content.x, content.y);
        }
        _ => c.fill_rect(content, WINDOW_BG),
    }
}

fn make_background(w: u32, h: u32) -> Vec<u32> {
    let mut s = gfx::Surface::new(w, h, 0);
    s.canvas().fill_gradient(
        Rect::new(0, 0, w as i32, h as i32),
        DESKTOP_TOP,
        DESKTOP_BOTTOM,
    );
    s.pixels
}

fn scale(v: i32, info: &abi::input::AbsInfo, size: i32) -> i32 {
    let range = (info.maximum - info.minimum).max(1) as i64;
    (((v - info.minimum) as i64 * (size - 1) as i64) / range).clamp(0, size as i64 - 1) as i32
}

#[no_mangle]
pub fn main() -> i32 {
    let no_desktop = env::args().iter().any(|a| a == "--no-desktop");
    let _ = ulib::signal::signal(abi::signal::SIGPIPE, ulib::signal::Handler::Ignore);
    let fb = match Framebuffer::open() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("wsd: cannot open /dev/fb0: {e}");
            return 1;
        }
    };
    let _ = fs::mkdir("/run", 0o755);
    let listener = match UnixListener::bind(wsproto::SOCKET_PATH) {
        Ok(l) => l,
        Err(e) => {
            eprintln!(
                "wsd: cannot listen on {}: {e} (already running?)",
                wsproto::SOCKET_PATH
            );
            return 1;
        }
    };
    // Any user's programs may open windows.
    let _ = fs::chmod(wsproto::SOCKET_PATH, 0o666);
    let _ = listener.accept(true); // makes the listener non-blocking
    let inputs = InputDevice::open_all();
    let (sw, sh) = (fb.width() as i32, fb.height() as i32);
    let mut s = Server {
        background: make_background(sw as u32, sh as u32),
        fb,
        sw,
        sh,
        wins: Vec::new(),
        clients: Vec::new(),
        focus: None,
        damage: Damage::new(),
        next_wid: 1,
        cx: sw / 2,
        cy: sh / 2,
        cursor_moved: true,
        buttons: 0,
        shift: false,
        ctrl: false,
        alt: false,
        meta: false,
        caps: false,
        drag: None,
        grab: None,
        hover: None,
        hot: None,
        pending_move: false,
        list_dirty: false,
        title_clicks: gui::widgets::ClickTracker::default(),
        cascade: 0,
        cursor_shape: wsproto::cursor::ARROW,
        sel: Default::default(),
        dnd: None,
    };
    s.damage.add(Rect::new(0, 0, sw, sh));
    s.compose();
    let (img, cw, ch, hx, hy) = gui::cursor::arrow();
    let _ = s.fb.set_cursor(&img, cw, ch, hx, hy);
    println!("wsd: {}x{} display, {} input devices", sw, sh, inputs.len());
    if !no_desktop {
        let _ = gui::spawn("/bin/desktop", &[]);
    }
    let mut pending_abs = (None, None);
    loop {
        // Wait for input, connections or client messages.
        let mut set = Vec::new();
        set.push(abi::poll::PollFd {
            fd: listener.fd(),
            events: abi::poll::POLLIN,
            revents: 0,
        });
        for d in &inputs {
            set.push(abi::poll::PollFd {
                fd: d.file.fd(),
                events: abi::poll::POLLIN,
                revents: 0,
            });
        }
        let client_base = set.len();
        let mut order = Vec::new();
        for (i, c) in s.clients.iter().enumerate() {
            if let Some(c) = c {
                let out = if c.pending() { abi::poll::POLLOUT } else { 0 };
                set.push(abi::poll::PollFd {
                    fd: c.sock.fd(),
                    events: abi::poll::POLLIN | out,
                    revents: 0,
                });
                order.push(i);
            }
        }
        let _ = sys::poll(&mut set, 1000);
        gui::reap_children();
        // New clients.
        if set[0].revents != 0 {
            while let Ok(sock) = listener.accept(true) {
                let _ = sock.set_nonblocking(true);
                let c = Client::new(sock);
                match s.clients.iter().position(|c| c.is_none()) {
                    Some(i) => s.clients[i] = Some(c),
                    None => s.clients.push(Some(c)),
                }
            }
        }
        // Input.
        for (di, d) in inputs.iter().enumerate() {
            if set[1 + di].revents == 0 {
                continue;
            }
            for e in d.read_events().unwrap_or_default() {
                match e.kind {
                    ev::EV_ABS => {
                        if let Some((ax, ay)) = d.abs {
                            match e.code {
                                ev::ABS_X => pending_abs.0 = Some(scale(e.value, &ax, sw)),
                                ev::ABS_Y => pending_abs.1 = Some(scale(e.value, &ay, sh)),
                                _ => {}
                            }
                        }
                    }
                    ev::EV_REL => match e.code {
                        ev::REL_X => {
                            s.cx = (s.cx + e.value).clamp(0, sw - 1);
                            s.on_motion();
                        }
                        ev::REL_Y => {
                            s.cy = (s.cy + e.value).clamp(0, sh - 1);
                            s.on_motion();
                        }
                        ev::REL_WHEEL => s.on_wheel(e.value),
                        _ => {}
                    },
                    ev::EV_SYN => {
                        if pending_abs != (None, None) {
                            s.cx = pending_abs.0.unwrap_or(s.cx);
                            s.cy = pending_abs.1.unwrap_or(s.cy);
                            pending_abs = (None, None);
                            s.on_motion();
                        }
                    }
                    ev::EV_KEY => {
                        let button = match e.code {
                            ev::BTN_LEFT | ev::BTN_TOUCH => Some(wsproto::button::LEFT),
                            ev::BTN_RIGHT => Some(wsproto::button::RIGHT),
                            ev::BTN_MIDDLE => Some(wsproto::button::MIDDLE),
                            _ => None,
                        };
                        match button {
                            Some(b) => {
                                if pending_abs != (None, None) {
                                    s.cx = pending_abs.0.unwrap_or(s.cx);
                                    s.cy = pending_abs.1.unwrap_or(s.cy);
                                    pending_abs = (None, None);
                                    s.on_motion();
                                }
                                if e.value != 2 {
                                    s.on_button(b, e.value != 0)
                                }
                            }
                            None => s.on_key(e.code, e.value),
                        }
                    }
                    _ => {}
                }
            }
        }
        // Client messages.
        for (k, &ci) in order.iter().enumerate() {
            let r = set[client_base + k].revents;
            if r & abi::poll::POLLOUT != 0 {
                if let Some(c) = s.clients[ci].as_mut() {
                    c.flush();
                }
            }
            if r & !abi::poll::POLLOUT != 0 {
                s.read_client(ci);
            }
        }
        s.drop_dead_clients();
        s.flush_motion();
        if s.cursor_moved {
            s.cursor_moved = false;
            let _ = s.fb.move_cursor(s.cx as u32, s.cy as u32);
        }
        if s.list_dirty {
            s.list_dirty = false;
            s.send_window_list();
        }
        s.compose();
        s.frames_done();
    }
}
