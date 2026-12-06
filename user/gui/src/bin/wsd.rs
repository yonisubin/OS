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
use gui::deco::Deco;
use gui::notify::Toast;
use gui::overlay::{self, MenuEntry, Prompt};
use gui::theme::*;
use ui::wm::{self, Snap};
use ulib::fb::Framebuffer;
use ulib::fs::File;
use ulib::input::InputDevice;
use ulib::prelude::*;
use ulib::shm::SharedMem;
use wsproto::{flags, modifiers as mods, pointer, Msg, WindowInfo, WORKSPACES};

const SHADOW: i32 = 8;
const BTN_W: i32 = 30;
/// Resize zone beyond the frame and within it.
const GRIP: i32 = 6;
const GRIP_IN: i32 = 2;
/// Corner zones reach this far along the sides.
const CORNER: i32 = 16;
/// Pointer distance from a screen edge that snaps a moved window.
const SNAP_MARGIN: i32 = 3;
/// A second close after this long without a reply offers to force quit.
const HANG_MS: u64 = 4000;

// Key codes not named in `abi::input::key`.
const KEY_D: u16 = 32;
const KEY_F7: u16 = 65;
const KEY_F8: u16 = 66;
const KEY_F11: u16 = 87;
const KEY_RIGHTMETA: u16 = 126;
const KEY_L: u16 = 38;
const KEY_SYSRQ: u16 = 99;

/// The lock screen while it is shown.
struct LockState {
    typed: String,
    msg: String,
    clock: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    Content,
    Title,
    Close,
    Maximize,
    Minimize,
    /// A frame edge or corner (`wm::edges` bits).
    Resize(u8),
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
    /// When the client last sent a message (ms since boot).
    last_msg: u64,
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
            last_msg: ulib::time::uptime_ms(),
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
    /// Workspace the window is on (special windows show on all).
    ws: u8,
    /// Kept above ordinary windows.
    on_top: bool,
    /// Rolled up: only the title bar shows.
    shaded: bool,
    /// Fullscreen, with the geometry to return to.
    full: Option<Rect>,
    /// Snapped (half screen or maximized); `restore` holds the old geometry.
    snap: Option<Snap>,
    /// A `Configure` was sent and the client has not answered with a buffer.
    configuring: bool,
    /// When the user first asked to close it (unanswered).
    close_asked: Option<u64>,
}

impl Win {
    fn decorated(&self) -> bool {
        self.flags & flags::DECORATED != 0 && self.full.is_none()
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
            let h = if self.shaded { 0 } else { self.h as i32 };
            Rect::new(
                self.x - BORDER_W,
                self.y - TITLE_H - BORDER_W,
                self.w as i32 + 2 * BORDER_W,
                h + TITLE_H + 2 * BORDER_W,
            )
        } else {
            self.content()
        }
    }

    /// The area the window paints without transparency.
    fn opaque(&self) -> Rect {
        self.frame()
    }

    fn maximized(&self) -> bool {
        self.snap == Some(Snap::Maximize)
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

/// Whether a window is on screen (not minimized, on the current workspace).
fn shown(w: &Win, ws: u8) -> bool {
    !w.minimized && (w.special() || w.ws == ws)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragKind {
    Move,
    /// Edges being dragged.
    Resize(u8),
}

struct Drag {
    wid: u32,
    kind: DragKind,
    start: (i32, i32),
    orig: Rect,
    /// Target content rectangle.
    target: Rect,
    /// A snapped window returns to this size once the move starts.
    unsnap: Option<Rect>,
    /// Snap the move would end in, and its frame (previewed).
    preview: Option<(Snap, Rect)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuAct {
    Restore,
    Maximize,
    Minimize,
    Move,
    Resize,
    OnTop,
    Shade,
    Fullscreen,
    ToWorkspace(u8),
    Close,
}

/// The window menu (right click on a title bar, or Alt+Space).
struct WinMenu {
    wid: u32,
    rect: Rect,
    items: Vec<MenuEntry>,
    acts: Vec<Option<MenuAct>>,
    hot: Option<usize>,
}

/// The Alt+Tab switcher: windows in most-recent order.
struct Switcher {
    list: Vec<u32>,
    sel: usize,
    rect: Rect,
}

/// Keyboard move (Alt+F7) or resize (Alt+F8).
struct KbdOp {
    wid: u32,
    resize: bool,
    orig: Rect,
    target: Rect,
}

/// "Not responding" prompt for a window.
struct HangPrompt {
    wid: u32,
    client: usize,
    prompt: Prompt,
    sel: usize,
    rect: Rect,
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
    /// Workspace shown.
    ws: u8,
    /// Super is down and no other key was pressed since.
    meta_alone: bool,
    menu: Option<WinMenu>,
    switcher: Option<Switcher>,
    kbd: Option<KbdOp>,
    hang: Option<HangPrompt>,
    /// Remembered placement per application (`wm::app_key`).
    geom: Vec<(String, Rect)>,
    /// Windows minimized by "show desktop" (Super+D).
    desktop_hidden: Vec<u32>,
    /// Decoration colours and pointer options from the settings.
    deco: gui::deco::Deco,
    left_handed: bool,
    natural_scroll: bool,
    /// Notifications on screen, oldest first.
    toasts: Vec<Toast>,
    next_toast: u32,
    /// "Do not disturb": only critical notifications are shown.
    quiet: bool,
    lock: Option<LockState>,
    /// Whose session this is (asked for the password when locked).
    session_user: String,
    last_input: u64,
    /// Idle time before the screen blanks / locks (0 = never).
    blank_ms: u64,
    lock_idle_ms: u64,
    blanked: bool,
    /// Logging out: leave the main loop.
    quit: bool,
    /// The desktop settings (clock format for the lock screen).
    look: ui::config::Appearance,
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
            if shown(w, self.ws) {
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
        // Fullscreen windows (and their dialogs) go above the panel;
        // always-on-top ones above ordinary windows.
        let root = self.root_of(wid);
        let (full, top) = self
            .win(root)
            .map_or((false, false), |r| (r.full.is_some(), r.on_top));
        let w = self.wins.remove(i);
        let pos = if w.flags & flags::BACKGROUND != 0 {
            0
        } else if w.special() {
            self.wins.len()
        } else if full {
            self.wins
                .iter()
                .position(|o| o.flags & flags::POPUP != 0)
                .unwrap_or(self.wins.len())
        } else {
            self.wins
                .iter()
                .position(|o| {
                    o.flags & (flags::PANEL | flags::POPUP) != 0
                        || o.full.is_some()
                        || (!top && o.on_top && o.parent.is_none())
                })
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
        if let Some(w) = self.win(wid) {
            if !w.special() && w.ws != self.ws {
                let ws = w.ws;
                self.switch_workspace(ws);
            }
        }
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
            .find(|w| !w.special() && shown(w, self.ws))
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
        let max = self.win(wid).is_some_and(|w| w.maximized());
        self.snap_to(wid, if max { None } else { Some(Snap::Maximize) });
    }

    /// Snaps a window to half the screen or maximizes it; `None` restores.
    fn snap_to(&mut self, wid: u32, snap: Option<Snap>) {
        let area = self.work_area();
        let Some(i) = self.index(wid) else { return };
        let w = &mut self.wins[i];
        if !w.resizable() || w.full.is_some() {
            return;
        }
        if snap == Some(Snap::Maximize) && w.max != (0, 0) {
            return;
        }
        if w.shaded {
            w.shaded = false;
        }
        let target = match snap {
            None => match w.restore.take() {
                Some(r) => r,
                None => return,
            },
            Some(s) => {
                if w.restore.is_none() {
                    w.restore = Some(w.content());
                }
                let c = wm::content_of(wm::snap_frame(area, s), TITLE_H, BORDER_W);
                let (cw, ch) = w.clamp_size(c.w, c.h);
                Rect::new(c.x, c.y, cw, ch)
            }
        };
        w.snap = snap;
        self.damage_win(wid);
        self.reshape(wid, target);
    }

    fn toggle_fullscreen(&mut self, wid: u32) {
        let Some(i) = self.index(wid) else { return };
        let w = &mut self.wins[i];
        if !w.resizable() || w.special() {
            return;
        }
        let target = match w.full.take() {
            Some(r) => r,
            None => {
                w.full = Some(w.content());
                w.shaded = false;
                Rect::new(0, 0, self.sw, self.sh)
            }
        };
        self.damage.add(Rect::new(0, 0, self.sw, self.sh));
        self.reshape(wid, target);
        self.raise(wid);
    }

    fn toggle_shade(&mut self, wid: u32) {
        let Some(i) = self.index(wid) else { return };
        if !self.wins[i].decorated() {
            return;
        }
        self.damage_win(wid);
        let w = &mut self.wins[i];
        w.shaded = !w.shaded;
        self.damage_win(wid);
    }

    fn toggle_on_top(&mut self, wid: u32) {
        if let Some(i) = self.index(wid) {
            self.wins[i].on_top = !self.wins[i].on_top;
            self.raise(wid);
        }
    }

    // ---- workspaces ----

    fn switch_workspace(&mut self, ws: u8) {
        if ws == self.ws || ws >= WORKSPACES {
            return;
        }
        self.ws = ws;
        self.close_overlays();
        self.damage.add(Rect::new(0, 0, self.sw, self.sh));
        self.focus_top();
        self.list_dirty = true;
        self.pending_move = true;
    }

    /// Moves a window (with its dialogs) to another workspace.
    fn move_to_workspace(&mut self, wid: u32, ws: u8) {
        if ws >= WORKSPACES {
            return;
        }
        let root = self.root_of(wid);
        if self.win(root).is_none_or(|w| w.special()) {
            return;
        }
        let family: Vec<u32> = self
            .wins
            .iter()
            .filter(|w| self.root_of(w.wid) == root)
            .map(|w| w.wid)
            .collect();
        for f in family {
            self.damage_win(f);
            if let Some(i) = self.index(f) {
                self.wins[i].ws = ws;
            }
            self.damage_win(f);
        }
        if self.focus.is_some_and(|f| self.root_of(f) == root) && ws != self.ws {
            self.focus_top();
        }
        self.list_dirty = true;
    }

    /// Super+D: minimizes the windows shown, or brings them back.
    fn show_desktop(&mut self) {
        let visible: Vec<u32> = self
            .wins
            .iter()
            .filter(|w| !w.special() && w.parent.is_none() && shown(w, self.ws))
            .map(|w| w.wid)
            .collect();
        if !visible.is_empty() {
            for &w in &visible {
                self.minimize(w);
            }
            self.desktop_hidden = visible;
        } else {
            for w in core::mem::take(&mut self.desktop_hidden) {
                if self.win(w).is_some_and(|x| x.ws == self.ws && x.minimized) {
                    self.activate(w);
                }
            }
        }
    }

    fn close_overlays(&mut self) {
        if let Some(m) = self.menu.take() {
            self.damage.add(m.rect.inset(-8));
        }
        if let Some(s) = self.switcher.take() {
            self.damage.add(s.rect.inset(-12));
        }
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
            w.configuring = true;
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
        let now = ulib::time::uptime_ms();
        let Some(i) = self.index(wid) else { return };
        let ci = self.wins[i].client;
        let last = self.clients[ci].as_ref().map_or(0, |c| c.last_msg);
        match self.wins[i].close_asked {
            // Asked before, long enough ago, and not a word since.
            Some(t) if now.saturating_sub(t) >= HANG_MS && last < t => {
                return self.open_hang_prompt(wid);
            }
            Some(t) if last < t => {}
            _ => self.wins[i].close_asked = Some(now),
        }
        self.send_win(wid, |id| Msg::CloseRequest { id });
    }

    fn open_hang_prompt(&mut self, wid: u32) {
        let Some(w) = self.win(wid) else { return };
        let title = if w.title.is_empty() {
            String::from("This window")
        } else {
            format!("“{}”", w.title)
        };
        let rect = overlay::prompt_rect(Rect::new(0, 0, self.sw, self.sh));
        self.hang = Some(HangPrompt {
            wid,
            client: w.client,
            prompt: Prompt {
                title: String::from("Not responding"),
                text: format!(
                    "{title} is not responding.\nForce it to quit? Unsaved work\nwill be lost."
                ),
                buttons: vec!["Wait", "Force Quit"],
            },
            sel: 0,
            rect,
        });
        self.damage.add(rect.inset(-12));
    }

    fn answer_hang(&mut self, force: bool) {
        let Some(h) = self.hang.take() else { return };
        self.damage.add(h.rect.inset(-12));
        if let Some(i) = self.index(h.wid) {
            self.wins[i].close_asked = None;
        }
        if !force {
            return;
        }
        if let Some(c) = self.clients.get_mut(h.client).and_then(|c| c.as_mut()) {
            if let Ok((pid, _, _)) = ulib::net::peer_cred(c.sock.fd()) {
                if pid > 1 {
                    let _ = sys::kill(pid as i32, abi::signal::SIGKILL);
                }
            }
            c.dead = true;
        }
    }

    fn remove_window(&mut self, wid: u32) {
        self.damage_win(wid);
        // Remember where ordinary windows were, per application.
        if let Some(w) = self.win(wid) {
            if w.decorated() && !w.special() && w.parent.is_none() && w.restore.is_none() {
                let key = String::from(wm::app_key(&w.title));
                let r = w.content();
                match self.geom.iter_mut().find(|g| g.0 == key) {
                    Some(g) => g.1 = r,
                    None => {
                        if self.geom.len() >= 32 {
                            self.geom.remove(0);
                        }
                        self.geom.push((key, r));
                    }
                }
            }
        }
        if self.menu.as_ref().is_some_and(|m| m.wid == wid) {
            self.close_overlays();
        }
        if let Some(sw) = &mut self.switcher {
            sw.list.retain(|&w| w != wid);
            sw.sel = sw.sel.min(sw.list.len().saturating_sub(1));
            let r = sw.rect;
            self.damage.add(r.inset(-12));
            if self.switcher.as_ref().is_some_and(|s| s.list.is_empty()) {
                self.switcher = None;
            }
        }
        if self.kbd.as_ref().is_some_and(|k| k.wid == wid) {
            self.kbd = None;
        }
        if self.hang.as_ref().is_some_and(|h| h.wid == wid) {
            self.answer_hang(false);
        }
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
        let windows = self.window_infos();
        for p in self.panels() {
            self.send_list(p, windows.clone());
        }
    }

    fn window_infos(&self) -> Vec<WindowInfo> {
        self.wins
            .iter()
            .filter(|w| !w.special() && w.parent.is_none())
            .map(|w| WindowInfo {
                wid: w.wid,
                title: w.title.clone(),
                focused: self.focus == Some(w.wid)
                    || self.focus.is_some_and(|f| self.root_of(f) == w.wid),
                minimized: w.minimized,
                icon: w.icon.clone(),
                workspace: w.ws,
                x: w.x,
                y: w.y,
                w: w.w,
                h: w.h,
            })
            .collect()
    }

    fn send_list(&mut self, ci: usize, windows: Vec<WindowInfo>) {
        self.send(ci, &Msg::WindowList { windows });
        let current = self.ws;
        self.send(
            ci,
            &Msg::Workspace {
                current,
                count: WORKSPACES,
            },
        );
    }

    fn panels(&self) -> Vec<usize> {
        self.clients
            .iter()
            .enumerate()
            .filter(|(_, c)| c.as_ref().is_some_and(|c| c.panel))
            .map(|(i, _)| i)
            .collect()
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
                DragKind::Resize(e) => resize_cursor(e),
            },
            _ if self.kbd.is_some() => {
                if self.kbd.as_ref().is_some_and(|k| k.resize) {
                    cur::RESIZE_DIAG
                } else {
                    cur::MOVE
                }
            }
            _ if self.menu.is_some() || self.hang.is_some() || self.switcher.is_some() => {
                cur::ARROW
            }
            _ if self.grab.is_some() => self
                .grab
                .and_then(|g| self.win(g))
                .map_or(cur::ARROW, |w| w.cursor),
            (None, Some((wid, Part::Content))) => self.win(wid).map_or(cur::ARROW, |w| w.cursor),
            (None, Some((_, Part::Resize(e)))) => resize_cursor(e),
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
            if !shown(w, self.ws) {
                continue;
            }
            let f = w.frame();
            if w.resizable() && w.restore.is_none() && w.decorated() && !w.shaded {
                let e = wm::edges_at(f, x, y, GRIP_IN, GRIP, CORNER);
                if e != 0 {
                    return Some((w.wid, Part::Resize(e)));
                }
            }
            if !f.contains(x, y) {
                continue;
            }
            if !w.shaded && w.content().contains(x, y) {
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
        if self.lock.is_some() {
            return;
        }
        if self.drag.is_some() {
            self.drag_motion();
            return;
        }
        self.pending_move = true;
    }

    fn drag_motion(&mut self) {
        let area = self.work_area();
        let screen = Rect::new(0, 0, self.sw, self.sh);
        let (cx, cy) = (self.cx, self.cy);
        let Some(d) = &self.drag else { return };
        let (dx, dy) = (cx - d.start.0, cy - d.start.1);
        match d.kind {
            DragKind::Move => {
                // A snapped window first returns to its own size, keeping
                // the pointer at the same place along the title bar.
                if let Some(r) = d.unsnap {
                    if dx.abs() + dy.abs() < 6 {
                        return;
                    }
                    let (wid, orig) = (d.wid, d.orig);
                    let fx = ((cx - orig.x) as i64 * r.w as i64 / orig.w.max(1) as i64) as i32;
                    let nr = Rect::new(cx - fx, orig.y, r.w, r.h);
                    if let Some(i) = self.index(wid) {
                        self.wins[i].restore = None;
                        self.wins[i].snap = None;
                    }
                    self.reshape(wid, nr);
                    if let Some(d) = &mut self.drag {
                        d.unsnap = None;
                        d.orig = nr;
                        d.target = nr;
                        d.start = (cx, cy);
                    }
                    return;
                }
                let resizable = self
                    .win(d.wid)
                    .is_some_and(|w| w.resizable() && w.max == (0, 0));
                let preview = wm::snap_zone(screen, cx, cy, SNAP_MARGIN)
                    .filter(|_| resizable)
                    .map(|s| (s, wm::snap_frame(area, s)));
                let Some(d) = &mut self.drag else { return };
                d.target = d.orig.offset(dx, dy);
                let old = d.preview.map(|p| p.1);
                d.preview = preview;
                if old != preview.map(|p| p.1) {
                    for r in [old, preview.map(|p| p.1)].into_iter().flatten() {
                        self.damage.add(r);
                    }
                }
            }
            DragKind::Resize(e) => {
                let (orig, wid) = (d.orig, d.wid);
                let t = match self.win(wid) {
                    Some(w) => wm::resize(orig, e, dx, dy, |a, b| w.clamp_size(a, b)),
                    None => return,
                };
                if let Some(d) = &mut self.drag {
                    d.target = t;
                }
            }
        }
    }

    fn flush_motion(&mut self) {
        if let Some(d) = &self.drag {
            let (wid, t, kind) = (d.wid, d.target, d.kind);
            if let Some(w) = self.win(wid) {
                match kind {
                    DragKind::Move if (w.x, w.y) != (t.x, t.y) => {
                        let r = Rect::new(t.x, t.y, w.w as i32, w.h as i32);
                        self.reshape(wid, r);
                    }
                    // Live resize, one Configure at a time.
                    DragKind::Resize(_) if !w.configuring && w.content() != t => {
                        self.reshape(wid, t);
                    }
                    _ => {}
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
        if let Some(m) = &self.menu {
            let hot = overlay::menu_item_at(&m.items, m.rect, self.cx, self.cy);
            if hot != m.hot {
                let r = m.rect;
                if let Some(m) = &mut self.menu {
                    m.hot = hot;
                }
                self.damage.add(r);
            }
            self.update_cursor(None);
            return;
        }
        if self.hang.is_some() || self.switcher.is_some() {
            self.update_cursor(None);
            return;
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
        if self.lock.is_some() {
            return;
        }
        if down && self.grab.is_none() && self.drag.is_none() {
            if let Some(i) = self.toast_at(self.cx, self.cy) {
                return self.dismiss_toast(i);
            }
        }
        if self.dnd.is_some() {
            if !down && self.buttons == 0 {
                self.dnd_finish(true);
            }
            return;
        }
        // Server-drawn overlays take the pointer while open.
        if let Some(h) = &self.hang {
            if down {
                if let Some(b) = overlay::prompt_button_at(&h.prompt, h.rect, self.cx, self.cy) {
                    self.answer_hang(b == 1);
                }
            }
            return;
        }
        if self.switcher.is_some() {
            return;
        }
        if let Some(m) = &self.menu {
            if down {
                match overlay::menu_item_at(&m.items, m.rect, self.cx, self.cy) {
                    Some(i) => {
                        let (wid, act) = (m.wid, m.acts[i]);
                        self.close_overlays();
                        if let Some(a) = act {
                            self.menu_action(wid, a);
                        }
                    }
                    None if m.rect.contains(self.cx, self.cy) => {}
                    None => self.close_overlays(),
                }
            }
            self.pending_move = true;
            return;
        }
        if self.kbd.is_some() {
            if down {
                self.kbd = None; // a click ends keyboard move/resize
                self.pending_move = true;
            }
            return;
        }
        if !down {
            if let Some(d) = self.drag.take() {
                match d.kind {
                    DragKind::Resize(_) => self.reshape(d.wid, d.target),
                    DragKind::Move => {
                        if let Some((s, r)) = d.preview {
                            self.damage.add(r);
                            if let Some(i) = self.index(d.wid) {
                                // Snap from where the move started.
                                if self.wins[i].restore.is_none() {
                                    self.wins[i].restore = Some(d.orig);
                                }
                            }
                            self.snap_to(d.wid, Some(s));
                        }
                    }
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
        let Some((wid, mut part)) = self.hit(self.cx, self.cy) else {
            return;
        };
        let (flags, content, restore) = match self.win(wid) {
            Some(w) => (w.flags, w.content(), w.restore.filter(|_| w.snap.is_some())),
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
        // Alt+drag moves a window from anywhere in it.
        if part == Part::Content
            && self.alt
            && button == wsproto::button::LEFT
            && flags & flags::DECORATED != 0
        {
            part = Part::Title;
            self.title_clicks = gui::widgets::ClickTracker::default();
        }
        let left = button == wsproto::button::LEFT;
        match part {
            Part::Content => {
                self.grab = Some(wid);
                self.pointer_event(wid, pointer::DOWN, button, 0);
            }
            Part::Close if left => self.close_request(wid),
            Part::Minimize if left => self.minimize(wid),
            Part::Maximize if left => self.toggle_maximize(wid),
            Part::Title | Part::Close | Part::Minimize | Part::Maximize
                if button == wsproto::button::RIGHT =>
            {
                self.open_menu(wid, self.cx, self.cy);
            }
            Part::Title if button == wsproto::button::MIDDLE => self.toggle_shade(wid),
            Part::Title if left => {
                if self.title_clicks.press(self.cx, self.cy) {
                    self.toggle_maximize(wid);
                } else {
                    self.drag = Some(Drag {
                        wid,
                        kind: DragKind::Move,
                        start: (self.cx, self.cy),
                        orig: content,
                        target: content,
                        unsnap: restore,
                        preview: None,
                    });
                }
            }
            Part::Resize(e) if left => {
                self.drag = Some(Drag {
                    wid,
                    kind: DragKind::Resize(e),
                    start: (self.cx, self.cy),
                    orig: content,
                    target: content,
                    unsnap: None,
                    preview: None,
                });
            }
            _ => {}
        }
        if self.drag.is_some() {
            self.update_cursor(None);
        }
    }

    // ---- window menu, switcher, keyboard move ----

    fn open_menu(&mut self, wid: u32, x: i32, y: i32) {
        let Some(w) = self.win(wid) else { return };
        if !w.decorated() && w.full.is_none() {
            return;
        }
        let resizable = w.resizable();
        let mut items = Vec::new();
        let mut acts = Vec::new();
        let mut add = |e: MenuEntry, a: Option<MenuAct>| {
            items.push(e);
            acts.push(a);
        };
        let entry = |label: &str, key: &'static str, enabled: bool, checked: bool| {
            let mut e = MenuEntry::new(label, key);
            e.enabled = enabled;
            e.checked = checked;
            e
        };
        if w.restore.is_some() {
            add(
                entry("Restore", "Super+↓", true, false),
                Some(MenuAct::Restore),
            );
        } else {
            add(
                entry("Maximize", "Super+↑", resizable && w.max == (0, 0), false),
                Some(MenuAct::Maximize),
            );
        }
        add(entry("Minimize", "", true, false), Some(MenuAct::Minimize));
        let free = w.restore.is_none() && w.full.is_none();
        add(entry("Move", "Alt+F7", free, false), Some(MenuAct::Move));
        add(
            entry("Resize", "Alt+F8", free && resizable, false),
            Some(MenuAct::Resize),
        );
        add(MenuEntry::separator(), None);
        add(
            entry("Always on Top", "", true, w.on_top),
            Some(MenuAct::OnTop),
        );
        add(
            entry("Shade", "", w.full.is_none(), w.shaded),
            Some(MenuAct::Shade),
        );
        add(
            entry("Fullscreen", "F11", resizable, w.full.is_some()),
            Some(MenuAct::Fullscreen),
        );
        add(MenuEntry::separator(), None);
        for n in 0..WORKSPACES {
            add(
                entry(
                    &format!("Move to Workspace {}", n + 1),
                    "",
                    n != w.ws,
                    n == w.ws,
                ),
                Some(MenuAct::ToWorkspace(n)),
            );
        }
        add(MenuEntry::separator(), None);
        add(entry("Close", "Alt+F4", true, false), Some(MenuAct::Close));
        let rect = overlay::menu_rect(&items, x, y, Rect::new(0, 0, self.sw, self.sh));
        self.close_overlays();
        self.menu = Some(WinMenu {
            wid,
            rect,
            items,
            acts,
            hot: None,
        });
        self.damage.add(rect.inset(-8));
        self.pending_move = true;
    }

    fn menu_action(&mut self, wid: u32, a: MenuAct) {
        match a {
            MenuAct::Restore => self.snap_to(wid, None),
            MenuAct::Maximize => self.snap_to(wid, Some(Snap::Maximize)),
            MenuAct::Minimize => self.minimize(wid),
            MenuAct::Move => self.start_kbd(wid, false),
            MenuAct::Resize => self.start_kbd(wid, true),
            MenuAct::OnTop => self.toggle_on_top(wid),
            MenuAct::Shade => self.toggle_shade(wid),
            MenuAct::Fullscreen => self.toggle_fullscreen(wid),
            MenuAct::ToWorkspace(n) => self.move_to_workspace(wid, n),
            MenuAct::Close => self.close_request(wid),
        }
    }

    fn start_kbd(&mut self, wid: u32, resize: bool) {
        let Some(w) = self.win(wid) else { return };
        if w.restore.is_some() || w.full.is_some() || (resize && !w.resizable()) {
            return;
        }
        let r = w.content();
        self.kbd = Some(KbdOp {
            wid,
            resize,
            orig: r,
            target: r,
        });
        self.update_cursor(None);
    }

    /// Keys while moving or resizing from the keyboard.
    fn kbd_key(&mut self, code: u16) {
        let Some(k) = &mut self.kbd else { return };
        let step = if self.shift { 1 } else { 16 };
        let (dx, dy) = match code {
            key::LEFT => (-step, 0),
            key::RIGHT => (step, 0),
            key::UP => (0, -step),
            key::DOWN => (0, step),
            key::ENTER => {
                self.kbd = None;
                self.pending_move = true;
                return;
            }
            key::ESC => {
                let (wid, r) = (k.wid, k.orig);
                self.kbd = None;
                self.reshape(wid, r);
                self.pending_move = true;
                return;
            }
            _ => return,
        };
        let (wid, resize, t) = (k.wid, k.resize, k.target);
        let nt = if resize {
            let Some(w) = self.win(wid) else { return };
            let (nw, nh) = w.clamp_size(t.w + dx, t.h + dy);
            Rect::new(t.x, t.y, nw, nh)
        } else {
            t.offset(dx, dy)
        };
        if let Some(k) = &mut self.kbd {
            k.target = nt;
        }
        self.reshape(wid, nt);
    }

    fn open_switcher(&mut self, back: bool) {
        if let Some(sw) = &mut self.switcher {
            let n = sw.list.len();
            sw.sel = if back {
                (sw.sel + n - 1) % n
            } else {
                (sw.sel + 1) % n
            };
            let r = sw.rect;
            self.damage.add(r);
            return;
        }
        let list: Vec<u32> = self
            .wins
            .iter()
            .rev()
            .filter(|w| !w.special() && w.parent.is_none() && w.ws == self.ws)
            .map(|w| w.wid)
            .collect();
        if list.is_empty() {
            return;
        }
        let n = list.len();
        let sel = if n > 1 {
            if back {
                n - 1
            } else {
                1
            }
        } else {
            0
        };
        let (_, rect) = overlay::switcher_rect(Rect::new(0, 0, self.sw, self.sh), n);
        self.close_overlays();
        self.switcher = Some(Switcher { list, sel, rect });
        self.damage.add(rect.inset(-12));
        self.update_cursor(None);
    }

    fn finish_switcher(&mut self, commit: bool) {
        let Some(sw) = self.switcher.take() else {
            return;
        };
        self.damage.add(sw.rect.inset(-12));
        if commit {
            if let Some(&w) = sw.list.get(sw.sel) {
                self.activate(w);
            }
        }
        self.pending_move = true;
    }

    /// Super+arrows: snap, maximize, restore, minimize.
    fn super_arrow(&mut self, code: u16) {
        let Some(f) = self.focus else { return };
        let wid = self.root_of(f);
        let Some(w) = self.win(wid) else { return };
        if w.special() {
            return;
        }
        let snap = w.snap;
        match code {
            key::LEFT if snap == Some(Snap::Right) => self.snap_to(wid, None),
            key::RIGHT if snap == Some(Snap::Left) => self.snap_to(wid, None),
            key::LEFT => self.snap_to(wid, Some(Snap::Left)),
            key::RIGHT => self.snap_to(wid, Some(Snap::Right)),
            key::UP => self.snap_to(wid, Some(Snap::Maximize)),
            key::DOWN if snap.is_some() => self.snap_to(wid, None),
            key::DOWN => self.minimize(wid),
            _ => {}
        }
    }

    /// Reads the desktop settings (decorations, pointer options).
    fn load_config(&mut self) {
        let a = gui::config::appearance();
        self.look = a.clone();
        self.deco = gui::deco::Deco::from_appearance(&a);
        self.left_handed = a.left_handed;
        self.natural_scroll = a.natural_scroll;
        let ini = gui::config::load(gui::config::DESKTOP);
        self.quiet = ini.get_bool("notifications", "dnd", false);
        let min = |k: &str, d: i64| ini.get_int("session", k, d).max(0) as u64 * 60_000;
        self.blank_ms = min("blank_after_min", 15);
        self.lock_idle_ms = min("lock_after_min", 0);
    }

    // ---- notifications ----

    fn screen(&self) -> Rect {
        Rect::new(0, 0, self.sw, self.sh)
    }

    fn damage_toasts(&mut self) {
        let rects = gui::notify::toast_rects(self.screen(), &self.toasts);
        for r in rects {
            self.damage
                .add(Rect::new(r.x - 10, r.y - 10, r.w + 20, r.h + 20));
        }
    }

    fn notify(&mut self, app: String, title: String, body: String, urgency: u8, timeout: u32) {
        for p in self.panels() {
            let m = Msg::Notification {
                app: app.clone(),
                title: title.clone(),
                body: body.clone(),
                urgency,
            };
            self.send(p, &m);
        }
        if self.quiet && urgency < gui::notify::urgency::CRITICAL {
            return;
        }
        self.damage_toasts();
        let expires = if timeout == 0 {
            0
        } else {
            ulib::time::uptime_ms() + timeout as u64
        };
        self.toasts.push(Toast {
            id: self.next_toast,
            app,
            title,
            body,
            urgency,
            expires,
        });
        self.next_toast += 1;
        // At most five at once.
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
        self.damage_toasts();
    }

    fn toast_at(&self, x: i32, y: i32) -> Option<usize> {
        gui::notify::toast_rects(self.screen(), &self.toasts)
            .iter()
            .position(|r| r.contains(x, y))
    }

    fn dismiss_toast(&mut self, i: usize) {
        self.damage_toasts();
        self.toasts.remove(i);
        self.damage_toasts();
    }

    /// Called about once a second: expires toasts, blanks or locks an
    /// idle screen.
    fn housekeeping(&mut self) {
        let now = ulib::time::uptime_ms();
        if self
            .toasts
            .iter()
            .any(|t| t.expires != 0 && t.expires <= now)
        {
            self.damage_toasts();
            self.toasts.retain(|t| t.expires == 0 || t.expires > now);
            self.damage_toasts();
        }
        let idle = now.saturating_sub(self.last_input);
        if self.lock_idle_ms > 0 && idle >= self.lock_idle_ms && self.lock.is_none() {
            self.lock_screen();
        }
        if self.blank_ms > 0 && idle >= self.blank_ms && !self.blanked {
            self.blanked = true;
            self.damage.add(self.screen());
        }
        // Keep the lock screen's clock current.
        let clock = self.clock_text();
        if let Some(l) = &mut self.lock {
            if l.clock != clock {
                l.clock = clock;
                self.damage.add(self.screen());
            }
        }
    }

    fn clock_text(&self) -> String {
        let (_, _, _, h, m, s, _) = ulib::time::civil(ulib::time::now());
        self.look.clock(h, m, s)
    }

    /// Any input: the screen wakes up.
    fn input_seen(&mut self) {
        self.last_input = ulib::time::uptime_ms();
        if self.blanked {
            self.blanked = false;
            self.damage.add(self.screen());
        }
    }

    // ---- lock screen ----

    fn lock_screen(&mut self) {
        if self.lock.is_some() {
            return;
        }
        self.close_overlays();
        self.lock = Some(LockState {
            typed: String::new(),
            msg: String::from("Type your password and press Enter"),
            clock: self.clock_text(),
        });
        println!("wsd: locked");
        self.damage.add(self.screen());
    }

    fn lock_key(&mut self, code: u16) {
        let (shift, caps) = (self.shift, self.caps);
        let user = self.session_user.clone();
        let Some(l) = &mut self.lock else { return };
        match code {
            key::ENTER => {
                if apps::users::check_password(&user, &l.typed) {
                    self.lock = None;
                    println!("wsd: unlocked");
                } else {
                    l.typed.clear();
                    l.msg = String::from("Wrong password, try again");
                }
            }
            key::BACKSPACE => {
                l.typed.pop();
            }
            key::ESC => l.typed.clear(),
            _ => {
                if let Some(c) = wsproto::keymap::to_char(code, shift, caps) {
                    if !c.is_control() && l.typed.len() < 128 {
                        l.typed.push(c);
                    }
                }
            }
        }
        self.damage.add(self.screen());
    }

    // ---- screenshots ----

    /// Whether a client may take screenshots: root or the session's user.
    fn may_capture(&self, ci: usize) -> bool {
        let Some(c) = self.clients[ci].as_ref() else {
            return false;
        };
        match ulib::net::peer_cred(c.sock.fd()) {
            Ok((_, 0, _)) => true,
            Ok((_, uid, _)) => {
                apps::users::by_name(&self.session_user).is_some_and(|u| u.uid == uid)
            }
            Err(_) => false,
        }
    }

    /// Saves the screen or the focused window as a PPM file.
    fn capture(&mut self, path: &str, window: bool) -> Result<String, String> {
        // Draw everything first, so the picture is current.
        self.compose();
        let screen = self.screen();
        let r = if window {
            let f = self
                .focus
                .ok_or_else(|| String::from("no window is focused"))?;
            let w = self
                .win(f)
                .ok_or_else(|| String::from("no window is focused"))?;
            w.frame().intersect(&screen)
        } else {
            screen
        };
        let user = apps::users::by_name(&self.session_user);
        let path = if path.is_empty() {
            let home = user
                .as_ref()
                .map_or(String::from("/root"), |u| u.home.clone());
            let dir = fs::join(&home, "Pictures");
            if fs::mkdir(&dir, 0o755).is_ok() {
                if let Some(u) = &user {
                    let _ = fs::chown(&dir, u.uid, u.gid);
                }
            }
            let (y, mo, d, h, mi, s, _) = ulib::time::civil(ulib::time::now());
            fs::join(
                &dir,
                &format!("Screenshot-{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}.ppm"),
            )
        } else {
            String::from(path)
        };
        let stride = (self.fb.info.stride / 4) as usize;
        let px = self.fb.pixels();
        let mut out = format!("P6\n{} {}\n255\n", r.w, r.h).into_bytes();
        out.reserve((r.w * r.h * 3) as usize);
        for y in r.y..r.bottom() {
            let row = y as usize * stride;
            for x in r.x..r.right() {
                let p = px[row + x as usize];
                out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
            }
        }
        fs::write(&path, &out).map_err(|e| format!("{path}: {e}"))?;
        if let Some(u) = &user {
            let _ = fs::chown(&path, u.uid, u.gid);
        }
        Ok(path)
    }

    /// Print Screen (Alt: the focused window).
    fn screenshot_key(&mut self, window: bool) {
        let (title, body) = match self.capture("", window) {
            Ok(p) => (String::from("Screenshot saved"), p),
            Err(e) => (String::from("No screenshot"), e),
        };
        self.notify(String::new(), title, body, 1, gui::notify::DEFAULT_MS);
    }

    /// A client changed the settings: apply them and tell every client.
    fn reload_config(&mut self) {
        self.load_config();
        for ci in 0..self.clients.len() {
            if self.clients[ci].is_some() {
                self.send(ci, &Msg::ConfigChanged);
            }
        }
        self.damage.add(Rect::new(0, 0, self.sw, self.sh));
    }

    fn on_wheel(&mut self, delta: i32) {
        if self.lock.is_some() {
            return;
        }
        let delta = if self.natural_scroll { -delta } else { delta };
        self.flush_motion();
        if let Some((wid, Part::Content)) = self.hit(self.cx, self.cy) {
            self.pointer_event(wid, pointer::WHEEL, 0, delta);
        }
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
        let modifier = matches!(
            code,
            key::LEFTSHIFT
                | key::RIGHTSHIFT
                | key::LEFTCTRL
                | key::RIGHTCTRL
                | key::LEFTALT
                | key::RIGHTALT
                | key::LEFTMETA
                | KEY_RIGHTMETA
        );
        match code {
            key::LEFTSHIFT | key::RIGHTSHIFT => self.shift = down,
            key::LEFTCTRL | key::RIGHTCTRL => self.ctrl = down,
            key::LEFTALT | key::RIGHTALT => {
                self.alt = down;
                if !down {
                    self.finish_switcher(true);
                }
            }
            key::LEFTMETA | KEY_RIGHTMETA => {
                self.meta = down;
                if value == 1 {
                    self.meta_alone = true;
                } else if value == 0 {
                    // Super alone (pressed and released) opens the menu.
                    let alone = core::mem::take(&mut self.meta_alone);
                    if alone
                        && self.menu.is_none()
                        && self.switcher.is_none()
                        && self.lock.is_none()
                    {
                        self.panel_hotkey(key::LEFTMETA);
                    }
                }
            }
            key::CAPSLOCK if value == 1 => self.caps = !self.caps,
            _ => {}
        }
        if value == 1 && !modifier {
            self.meta_alone = false;
        }
        // The lock screen takes every key.
        if self.lock.is_some() {
            if value >= 1 && !modifier {
                self.lock_key(code);
            }
            return;
        }
        if value == 1 && code == KEY_SYSRQ {
            return self.screenshot_key(self.alt);
        }
        // Overlays take the keyboard while open.
        if let Some(h) = &mut self.hang {
            if value >= 1 {
                match code {
                    key::LEFT | key::RIGHT | key::TAB => {
                        h.sel = 1 - h.sel;
                        let r = h.rect;
                        self.damage.add(r);
                    }
                    key::ENTER | key::SPACE => {
                        let force = h.sel == 1;
                        self.answer_hang(force);
                    }
                    key::ESC => self.answer_hang(false),
                    _ => {}
                }
            }
            return;
        }
        if let Some(m) = &mut self.menu {
            if value >= 1 {
                match code {
                    key::UP | key::DOWN => {
                        let dir = if code == key::UP { -1 } else { 1 };
                        m.hot = overlay::menu_step(&m.items, m.hot, dir);
                        let r = m.rect;
                        self.damage.add(r);
                    }
                    key::ENTER | key::SPACE => {
                        if let Some(a) = m.hot.and_then(|h| m.acts[h]) {
                            let wid = m.wid;
                            self.close_overlays();
                            self.menu_action(wid, a);
                        }
                    }
                    key::ESC => self.close_overlays(),
                    _ => {}
                }
            }
            return;
        }
        if self.switcher.is_some() {
            if value >= 1 {
                match code {
                    key::TAB => self.open_switcher(self.shift),
                    key::RIGHT => self.open_switcher(false),
                    key::LEFT => self.open_switcher(true),
                    key::ESC => self.finish_switcher(false),
                    key::ENTER => self.finish_switcher(true),
                    _ => {}
                }
            }
            return;
        }
        if self.kbd.is_some() {
            if value >= 1 {
                self.kbd_key(code);
            }
            return;
        }
        // Super shortcuts.
        if value >= 1 && self.meta && !self.ctrl && !self.alt {
            match code {
                key::LEFT | key::RIGHT | key::UP | key::DOWN => return self.super_arrow(code),
                KEY_D if value == 1 => return self.show_desktop(),
                KEY_L if value == 1 => return self.lock_screen(),
                _ => {}
            }
        }
        if value >= 1 && self.ctrl && self.alt && matches!(code, key::LEFT | key::RIGHT) {
            let n = WORKSPACES as i32;
            let d = if code == key::LEFT { -1 } else { 1 };
            let ws = (self.ws as i32 + d).rem_euclid(n) as u8;
            if self.shift {
                // Take the focused window along.
                if let Some(f) = self.focus {
                    let root = self.root_of(f);
                    self.move_to_workspace(root, ws);
                    self.switch_workspace(ws);
                    self.activate(root);
                    return;
                }
            }
            return self.switch_workspace(ws);
        }
        if value == 1 && self.alt && !self.ctrl {
            match code {
                key::TAB => return self.open_switcher(self.shift),
                key::F4 => {
                    if let Some(f) = self.focus {
                        self.close_request(f);
                    }
                    return;
                }
                KEY_F7 | KEY_F8 => {
                    if let Some(f) = self.focus {
                        self.start_kbd(self.root_of(f), code == KEY_F8);
                    }
                    return;
                }
                key::SPACE => {
                    if let Some(f) = self.focus {
                        if let Some(t) = self.win(f).map(|w| w.title_bar()) {
                            self.open_menu(f, t.x, t.bottom());
                        }
                    }
                    return;
                }
                _ => {}
            }
        }
        if value == 1 && code == KEY_F11 && !self.ctrl && !self.alt && !self.shift {
            if let Some(f) = self.focus {
                if self
                    .win(f)
                    .is_some_and(|w| w.resizable() && w.parent.is_none())
                {
                    return self.toggle_fullscreen(f);
                }
            }
        }
        if value == 1 && self.alt && self.ctrl && !modifier {
            return self.panel_hotkey(code);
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
                // Where this application's window was last (if none is open).
                let key = wm::app_key(&title);
                let remembered = (decorated
                    && parent == 0
                    && fl & (flags::PANEL | flags::BACKGROUND | flags::POPUP) == 0
                    && !self.wins.iter().any(|o| wm::app_key(&o.title) == key))
                .then(|| self.geom.iter().find(|g| g.0 == key).map(|g| g.1))
                .flatten()
                .filter(|r| {
                    let a = self.work_area();
                    r.x >= a.x
                        && r.y >= a.y + TITLE_H
                        && r.x < a.right() - 40
                        && r.y < a.bottom() - 20
                });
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
                } else if let (true, Some(r)) = (x < 0 || y < 0, remembered) {
                    (r.x, r.y)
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
                    ws: parent.and_then(|p| self.win(p.0)).map_or(self.ws, |p| p.ws),
                    on_top: false,
                    shaded: false,
                    full: None,
                    snap: None,
                    configuring: false,
                    close_asked: None,
                });
                self.send(ci, &Msg::Created { id, wid });
                // A remembered size for resizable windows.
                if let Some(r) = remembered.filter(|_| fl & flags::RESIZABLE != 0) {
                    let (cw, ch) = self.win(wid).map_or((r.w, r.h), |w| w.clamp_size(r.w, r.h));
                    let (ww, wh) = (cw.min(self.sw - 2 * BORDER_W), ch.min(self.sh - TITLE_H));
                    self.reshape(wid, Rect::new(r.x, r.y, ww, wh));
                }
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
                win.configuring = false;
                self.damage_win(wid);
            }
            Msg::Damage { id, rects } => {
                if let Some(w) = self.wins.iter_mut().find(|x| x.client == ci && x.cid == id) {
                    // Answered with FrameDone after the next composite.
                    w.frame_owed = true;
                    if !shown(w, self.ws) || w.shaded {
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
            Msg::SetWorkspace { ws, wid: 0 } => self.switch_workspace(ws),
            Msg::SetWorkspace { ws, wid } => self.move_to_workspace(wid, ws),
            Msg::ListWindows => {
                let w = self.window_infos();
                self.send_list(ci, w);
            }
            Msg::ReloadConfig => self.reload_config(),
            Msg::Notify {
                app,
                title,
                body,
                urgency,
                timeout_ms,
            } => self.notify(app, title, body, urgency, timeout_ms),
            Msg::Lock => self.lock_screen(),
            Msg::Logout => self.quit = true,
            Msg::Capture { path, window } => {
                let r = if self.may_capture(ci) {
                    self.capture(&path, window)
                } else {
                    Err(String::from("permission denied"))
                };
                let m = match r {
                    Ok(p) => Msg::CaptureDone { ok: true, text: p },
                    Err(e) => Msg::CaptureDone { ok: false, text: e },
                };
                self.send(ci, &m);
            }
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
                Some(Ok(m)) => {
                    c.last_msg = ulib::time::uptime_ms();
                    self.handle(ci, m)
                }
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
        // The switcher shows live thumbnails: redraw it with any change.
        if let (Some(sw), false) = (&self.switcher, self.damage.is_empty()) {
            let r = sw.rect;
            self.damage.add(r);
        }
        if self.damage.is_empty() {
            return;
        }
        let rects = self.damage.take();
        let screen = Rect::new(0, 0, self.sw, self.sh);
        let (sw, sh, stride) = (self.sw as u32, self.sh as u32, self.fb.info.stride / 4);
        let ws = self.ws;
        let toast_rects = gui::notify::toast_rects(screen, &self.toasts);
        // Thumbnails for the switcher, made once per frame.
        let thumbs: Vec<(u32, Vec<u32>, u32, u32)> = match &self.switcher {
            Some(s) if rects.iter().any(|r| r.overlaps(&s.rect)) => s
                .list
                .iter()
                .map(|&wid| {
                    let Some(w) = self.wins.iter().find(|w| w.wid == wid) else {
                        return (wid, Vec::new(), 0, 0);
                    };
                    let (tw, th) = wm::fit(w.w, w.h, overlay::THUMB_W, overlay::THUMB_H);
                    match &w.shm {
                        Some(shm) if shm.len >= (w.w * w.h * 4) as usize => {
                            let px = &shm.pixels_ref()[..(w.w * w.h) as usize];
                            (wid, wm::thumbnail(px, w.w, w.h, w.w, tw, th), tw, th)
                        }
                        _ => (wid, alloc::vec![WINDOW_BG; (tw * th) as usize], tw, th),
                    }
                })
                .collect(),
            _ => Vec::new(),
        };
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
                // Occlusion: skip windows (and the background) entirely
                // hidden behind an opaque window above them.
                let vis: Vec<&Win> = self
                    .wins
                    .iter()
                    .filter(|w| shown(w, ws) && w.outer().overlaps(&r))
                    .collect();
                let mut skip = alloc::vec![false; vis.len()];
                let mut opaque: Vec<Rect> = Vec::new();
                for i in (0..vis.len()).rev() {
                    if wm::covered(r.intersect(&vis[i].outer()), &opaque) {
                        skip[i] = true;
                    } else {
                        opaque.push(vis[i].opaque().intersect(&r));
                    }
                }
                if !wm::covered(r, &opaque) {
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
                }
                for (i, w) in vis.iter().enumerate() {
                    if !skip[i] {
                        draw_window(&mut c, w, self.focus == Some(w.wid), self.hot, &self.deco);
                    }
                }
                if let Some((_, p)) = self.drag.as_ref().and_then(|d| d.preview) {
                    overlay::draw_snap_preview(&mut c, p);
                }
                if let Some(k) = &self.kbd {
                    let o = outline(k.target);
                    c.stroke_rect(o, ACCENT);
                    c.stroke_rect(o.inset(1), ACCENT);
                }
                if let Some(m) = &self.menu {
                    overlay::draw_menu(&mut c, m.rect, &m.items, m.hot);
                }
                if let Some(s) = &self.switcher {
                    let entries: Vec<overlay::SwitchEntry> = s
                        .list
                        .iter()
                        .map(|&wid| {
                            let w = self.wins.iter().find(|w| w.wid == wid);
                            let t = thumbs.iter().find(|t| t.0 == wid);
                            overlay::SwitchEntry {
                                title: w.map_or("", |w| w.title.as_str()),
                                icon: w.map_or(&[][..], |w| &w.icon[..]),
                                thumb: t.map_or(Vec::new(), |t| t.1.clone()),
                                tw: t.map_or(0, |t| t.2),
                                th: t.map_or(0, |t| t.3),
                            }
                        })
                        .collect();
                    overlay::draw_switcher(&mut c, screen, &entries, s.sel);
                }
                if let Some(h) = &self.hang {
                    overlay::draw_prompt(&mut c, h.rect, &h.prompt, h.sel);
                }
                for (t, tr) in self.toasts.iter().zip(&toast_rects) {
                    if tr.inset(-10).overlaps(&r) {
                        gui::notify::draw_toast(&mut c, *tr, t, &self.deco);
                    }
                }
                if let Some(l) = &self.lock {
                    gui::notify::draw_lock(
                        &mut c,
                        screen,
                        &self.session_user,
                        &l.clock,
                        l.typed.chars().count(),
                        &l.msg,
                    );
                }
                if self.blanked {
                    c.fill_rect(screen, 0);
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

/// The pointer shape for resizing by some edges.
fn resize_cursor(e: u8) -> u8 {
    use wsproto::cursor as cur;
    match wm::resize_shape(e) {
        wm::ResizeShape::Horizontal => cur::RESIZE_H,
        wm::ResizeShape::Vertical => cur::RESIZE_V,
        wm::ResizeShape::Diagonal => cur::RESIZE_DIAG,
        wm::ResizeShape::AntiDiagonal => cur::RESIZE_DIAG2,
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

fn draw_window(c: &mut Canvas, w: &Win, focused: bool, hot: Option<(u32, Part)>, d: &Deco) {
    if w.decorated() {
        let f = w.frame();
        c.shadow(f, SHADOW, if focused { 150 } else { 90 });
        c.fill_rect(f, if focused { d.border_focused } else { d.border });
        let t = w.title_bar();
        if focused {
            c.fill_gradient(t, d.active_top, d.active_bottom);
        } else {
            c.fill_gradient(t, d.inactive_top, d.inactive_bottom);
        }
        let fg = if focused {
            d.text_active
        } else {
            d.text_inactive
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
                    d.button_hot
                };
                c.fill_rect(
                    b,
                    if focused || p == Part::Close {
                        col
                    } else {
                        d.border_focused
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
                    let r = if w.maximized() {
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
    if w.shaded {
        return;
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
        _ => c.fill_rect(content, d.window_bg),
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
        ws: 0,
        meta_alone: false,
        menu: None,
        switcher: None,
        kbd: None,
        hang: None,
        geom: Vec::new(),
        desktop_hidden: Vec::new(),
        deco: Default::default(),
        left_handed: false,
        natural_scroll: false,
        toasts: Vec::new(),
        next_toast: 1,
        quiet: false,
        lock: None,
        session_user: String::from(env::var("GUI_USER").unwrap_or("root")),
        last_input: ulib::time::uptime_ms(),
        blank_ms: 0,
        lock_idle_ms: 0,
        blanked: false,
        quit: false,
        look: Default::default(),
    };
    s.load_config();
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
        s.housekeeping();
        if s.quit {
            println!("wsd: session ended");
            return 0;
        }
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
            s.input_seen();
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
                            ev::BTN_TOUCH => Some(wsproto::button::LEFT),
                            ev::BTN_LEFT if s.left_handed => Some(wsproto::button::RIGHT),
                            ev::BTN_RIGHT if s.left_handed => Some(wsproto::button::LEFT),
                            ev::BTN_LEFT => Some(wsproto::button::LEFT),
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
