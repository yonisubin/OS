//! A window whose contents are a `ui::Ui` widget tree: translates window
//! server events into toolkit events, keeps the window size and the tree in
//! step, paints only what changed, and paces frames with `FrameDone`.

use crate::{Display, Msg, Window};
use alloc::string::String;
use alloc::vec::Vec;
use ui::{Action, Event, Ui};
use ulib::sys::SysResult;
use wsproto::mime;
use wsproto::pointer;
use wsproto::selection::{CLIPBOARD, PRIMARY};

/// Clipboard data as text to paste, if it is text.
pub fn clip_text(mime: &str, data: &[u8]) -> Option<String> {
    match mime {
        mime::TEXT => Some(String::from_utf8_lossy(data).into_owned()),
        mime::URI_LIST => {
            let s = String::from_utf8_lossy(data);
            Some(wsproto::parse_uri_list(&s).join(" "))
        }
        _ => None,
    }
}

pub struct UiWindow {
    pub win: Window,
    pub ui: Ui,
    /// A frame was presented and the server has not shown it yet.
    frame_pending: bool,
    cursor: u8,
    /// The user asked to close the window.
    pub close_requested: bool,
    /// Paste requests waiting for `ClipData`: (serial, widget).
    pastes: Vec<(u32, ui::Id)>,
    /// Last pointer position (to end a drag cleanly).
    pointer: (i32, i32),
}

impl UiWindow {
    /// Creates a window sized `w` x `h` (0 = the tree's preferred size).
    pub fn new(
        d: &mut Display,
        title: &str,
        w: u32,
        h: u32,
        flags: u32,
        ui: Ui,
    ) -> SysResult<UiWindow> {
        Self::with_parent(d, title, w, h, flags, 0, ui)
    }

    /// A dialog belonging to window `parent`.
    #[allow(clippy::too_many_arguments)]
    pub fn with_parent(
        d: &mut Display,
        title: &str,
        w: u32,
        h: u32,
        flags: u32,
        parent: u32,
        mut ui: Ui,
    ) -> SysResult<UiWindow> {
        apply_settings(&mut ui);
        let pref = ui.preferred_size();
        let w = if w == 0 { pref.w.max(120) as u32 } else { w };
        let h = if h == 0 { pref.h.max(40) as u32 } else { h };
        let win = d.create_child(title, -1, -1, w, h, flags, parent)?;
        ui.resize(w as i32, h as i32);
        let mut u = UiWindow {
            win,
            ui,
            frame_pending: false,
            cursor: ui::cursor::ARROW,
            close_requested: false,
            pastes: Vec::new(),
            pointer: (0, 0),
        };
        u.render();
        Ok(u)
    }

    pub fn id(&self) -> u32 {
        self.win.id
    }

    /// Handles a message; returns false if it was for another window.
    pub fn handle(&mut self, m: &Msg) -> bool {
        // Settings changed: every window follows (so not consumed).
        if let Msg::ConfigChanged = m {
            apply_settings(&mut self.ui);
            self.frame_pending = false;
            return false;
        }
        // Clipboard answers are matched by serial, not window.
        if let Msg::ClipData {
            serial,
            mime,
            chunk,
            ..
        } = m
        {
            let Some(i) = self.pastes.iter().position(|p| p.0 == *serial) else {
                return false;
            };
            let (_, wid) = self.pastes.remove(i);
            if let Some(text) = clip_text(mime, chunk) {
                self.ui.paste(wid, &text);
            }
            return true;
        }
        let id = match m {
            Msg::DropData { id, .. }
            | Msg::DragOver { id, .. }
            | Msg::DragLeave { id }
            | Msg::DragEnded { id, .. } => *id,
            Msg::Configure { id, .. }
            | Msg::Key { id, .. }
            | Msg::Pointer { id, .. }
            | Msg::Focus { id, .. }
            | Msg::CloseRequest { id }
            | Msg::FrameDone { id } => *id,
            _ => return false,
        };
        if id != self.win.id {
            return false;
        }
        self.ui.set_time(crate::now_ms());
        match m {
            Msg::Configure { w, h, .. } => {
                if self.win.resize(*w, *h).is_ok() {
                    self.ui.resize(*w as i32, *h as i32);
                    // A new buffer must be drawn completely, now.
                    self.frame_pending = false;
                }
            }
            Msg::FrameDone { .. } => self.frame_pending = false,
            Msg::DropData {
                x, y, mime, chunk, ..
            } => self.ui.drop_at(*x, *y, mime, chunk),
            Msg::DragEnded { .. } => {
                // The drag took over the pointer: release the widget that
                // started it.
                let (x, y) = self.pointer;
                self.ui.handle(Event::Up {
                    x,
                    y,
                    button: wsproto::button::LEFT,
                });
            }
            Msg::Focus { focused, .. } => self.ui.set_active(*focused),
            Msg::CloseRequest { .. } => self.close_requested = true,
            Msg::Key {
                code,
                state,
                modifiers,
                ch,
                ..
            } if *state != 0 => {
                let ch = char::from_u32(*ch).filter(|c| *c != '\0');
                self.ui.handle(Event::Key {
                    code: *code,
                    ch,
                    mods: *modifiers,
                });
            }
            Msg::Pointer {
                kind,
                x,
                y,
                button,
                buttons,
                wheel,
                modifiers,
                ..
            } => {
                self.pointer = (*x, *y);
                self.ui.set_mods(ui_mods(*modifiers));
                let e = match *kind {
                    pointer::MOVE => Event::Move {
                        x: *x,
                        y: *y,
                        buttons: *buttons,
                    },
                    pointer::DOWN => Event::Down {
                        x: *x,
                        y: *y,
                        button: *button,
                        clicks: 1,
                    },
                    pointer::UP => Event::Up {
                        x: *x,
                        y: *y,
                        button: *button,
                    },
                    pointer::WHEEL => Event::Wheel {
                        x: *x,
                        y: *y,
                        delta: *wheel,
                    },
                    _ => Event::Leave,
                };
                self.ui.handle(e);
            }
            _ => {}
        }
        true
    }

    /// Takes the actions, handling the clipboard ones itself.
    pub fn take_actions(&mut self) -> Vec<Action> {
        let acts = self.ui.take_actions();
        let mut out = Vec::new();
        for a in acts {
            match a {
                Action::Copy(s) => {
                    let _ = self.win.set_selection(CLIPBOARD, mime::TEXT, s.as_bytes());
                }
                Action::Selection(s) => {
                    let _ = self.win.set_selection(PRIMARY, mime::TEXT, s.as_bytes());
                }
                Action::PasteRequest(id) => self.paste(CLIPBOARD, id),
                Action::PastePrimary(id) => self.paste(PRIMARY, id),
                other => out.push(other),
            }
        }
        out
    }

    /// Pastes selection `sel` into widget `id` when it arrives.
    pub fn paste(&mut self, sel: u8, id: ui::Id) {
        if let Ok(serial) = self.win.request_selection(sel) {
            self.pastes.push((serial, id));
        }
    }

    /// Starts dragging `data` (call on `Action::DragStart`).
    pub fn start_drag(&mut self, mime: &str, data: &[u8]) {
        let _ = self.win.start_drag(mime, data);
    }

    /// Paints and presents what changed (unless a frame is still pending).
    pub fn render(&mut self) {
        if self.cursor != self.ui.cursor() {
            self.cursor = self.ui.cursor();
            self.win.set_cursor(self.cursor);
        }
        if self.frame_pending || !self.ui.dirty() {
            return;
        }
        let rects = {
            let mut c = self.win.canvas();
            self.ui.paint(&mut c)
        };
        if !rects.is_empty() {
            self.win.present(&rects);
            self.frame_pending = true;
        }
    }

    /// How long `Display::wait` may block (-1 = until an event).
    pub fn timeout(&self) -> i32 {
        if self.ui.wants_tick() {
            250
        } else {
            -1
        }
    }

    /// Call after waiting (shows tooltips).
    pub fn tick(&mut self) {
        self.ui.tick(crate::now_ms());
    }
}

/// Runs a single-window program: `on_action` gets each action and returns
/// false to quit. Closing the window quits.
pub fn run(
    d: &mut Display,
    w: &mut UiWindow,
    mut on_action: impl FnMut(&mut UiWindow, Action) -> bool,
) {
    loop {
        w.render();
        let t = w.timeout();
        d.wait(&[], t);
        if d.closed() {
            return;
        }
        while let Some(m) = d.next_event() {
            w.handle(&m);
        }
        w.tick();
        for a in w.take_actions() {
            if !on_action(w, a) {
                return;
            }
        }
        if w.close_requested {
            return;
        }
    }
}

/// Window-server modifier bits as toolkit ones.
fn ui_mods(m: u8) -> u8 {
    use wsproto::modifiers as w;
    let mut out = 0;
    for (from, to) in [
        (w::SHIFT, ui::mods::SHIFT),
        (w::CTRL, ui::mods::CTRL),
        (w::ALT, ui::mods::ALT),
    ] {
        if m & from != 0 {
            out |= to;
        }
    }
    out
}

/// The desktop settings' theme and double-click time for a tree.
pub fn apply_settings(ui: &mut Ui) {
    let a = crate::config::appearance();
    ui.double_click_ms = a.double_click_ms as u64;
    let t = a.theme();
    if ui.theme != t {
        ui.set_theme(t);
    }
}
