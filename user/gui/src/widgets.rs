//! Small widgets: buttons, text fields, lists, scroll bars and menus.
//!
//! Widgets keep their own state and rectangle (window coordinates). The
//! program calls `event` with each window event and `draw` when redrawing.

use crate::theme::*;
use alloc::string::String;
use alloc::vec::Vec;
use gfx::font::{MONO, SANS, SANS_BOLD};
use gfx::{Canvas, Rect};
use wsproto::{button, pointer, Msg};

/// Pointer position of an event, if it is a pointer event.
pub fn pointer_pos(m: &Msg) -> Option<(i32, i32)> {
    match m {
        Msg::Pointer { x, y, .. } => Some((*x, *y)),
        _ => None,
    }
}

/// Whether the event is a left-button press at a point inside `r`.
pub fn clicked_in(m: &Msg, r: Rect) -> bool {
    matches!(m, Msg::Pointer { kind: pointer::DOWN, button: button::LEFT, x, y, .. } if r.contains(*x, *y))
}

/// Detects double clicks.
#[derive(Default)]
pub struct ClickTracker {
    last_ms: u64,
    last_pos: (i32, i32),
}

impl ClickTracker {
    /// Feed every left press; returns true for the second press of a double
    /// click.
    pub fn press(&mut self, x: i32, y: i32) -> bool {
        let now = crate::now_ms();
        let double = now - self.last_ms < 450
            && (x - self.last_pos.0).abs() < 5
            && (y - self.last_pos.1).abs() < 5;
        self.last_ms = if double { 0 } else { now };
        self.last_pos = (x, y);
        double
    }
}

/// Draws a push button.
pub fn draw_button(
    c: &mut Canvas,
    r: Rect,
    label: &str,
    hover: bool,
    pressed: bool,
    primary: bool,
) {
    let (bg, fg, border) = if primary {
        let bg = if pressed { TITLE_ACTIVE_BOTTOM } else { ACCENT };
        (bg, TEXT_ON_ACCENT, bg)
    } else if pressed {
        (BUTTON_PRESSED, TEXT, BORDER_STRONG)
    } else if hover {
        (BUTTON_HOVER, TEXT, BORDER_STRONG)
    } else {
        (BUTTON_BG, TEXT, BORDER)
    };
    c.fill_round_rect(r, RADIUS, border);
    c.fill_round_rect(r.inset(1), RADIUS - 1, bg);
    c.text_centered(SANS, r, label, fg);
}

pub struct Button {
    pub rect: Rect,
    pub label: String,
    pub primary: bool,
    hover: bool,
    pressed: bool,
}

impl Button {
    pub fn new(label: &str) -> Button {
        Button {
            rect: Rect::default(),
            label: String::from(label),
            primary: false,
            hover: false,
            pressed: false,
        }
    }

    /// Natural width for the label.
    pub fn width(&self) -> i32 {
        SANS.width(&self.label) as i32 + 24
    }

    /// Handles an event; returns (clicked, needs redraw).
    pub fn event(&mut self, m: &Msg) -> (bool, bool) {
        let Msg::Pointer {
            kind,
            x,
            y,
            button: b,
            ..
        } = m
        else {
            return (false, false);
        };
        let inside = self.rect.contains(*x, *y);
        let before = (self.hover, self.pressed);
        let mut clicked = false;
        match *kind {
            pointer::DOWN if *b == button::LEFT && inside => self.pressed = true,
            pointer::UP if *b == button::LEFT => {
                clicked = self.pressed && inside;
                self.pressed = false;
            }
            pointer::LEAVE => {
                self.pressed = false;
                self.hover = false;
            }
            _ => {}
        }
        if *kind != pointer::LEAVE {
            self.hover = inside;
        }
        (clicked, before != (self.hover, self.pressed))
    }

    pub fn draw(&self, c: &mut Canvas) {
        draw_button(
            c,
            self.rect,
            &self.label,
            self.hover,
            self.pressed,
            self.primary,
        );
    }
}

/// A one-line text input.
pub struct TextField {
    pub rect: Rect,
    pub text: String,
    /// Cursor position in bytes.
    pub cursor: usize,
    pub focused: bool,
    scroll: i32,
}

/// What a key did to a text field.
#[derive(PartialEq, Eq, Debug)]
pub enum FieldAction {
    None,
    Changed,
    Submit,
    Moved,
}

impl TextField {
    pub fn new(text: &str) -> TextField {
        TextField {
            rect: Rect::default(),
            text: String::from(text),
            cursor: text.len(),
            focused: false,
            scroll: 0,
        }
    }

    pub fn set_text(&mut self, t: &str) {
        self.text = String::from(t);
        self.cursor = self.text.len();
    }

    fn prev(&self) -> usize {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next(&self) -> usize {
        self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }

    pub fn event(&mut self, m: &Msg) -> FieldAction {
        use abi::input::key;
        match m {
            Msg::Pointer {
                kind: pointer::DOWN,
                x,
                y,
                ..
            } => {
                let inside = self.rect.contains(*x, *y);
                if inside {
                    // Place the cursor at the click.
                    let rel = x - self.rect.x - 6 + self.scroll;
                    let mut best = 0;
                    let mut w = 0;
                    for (i, ch) in self.text.char_indices() {
                        let a = SANS.advance(ch) as i32;
                        if w + a / 2 > rel {
                            break;
                        }
                        w += a;
                        best = i + ch.len_utf8();
                    }
                    self.cursor = best;
                }
                if inside != self.focused || inside {
                    self.focused = inside;
                    return FieldAction::Moved;
                }
                FieldAction::None
            }
            Msg::Key {
                state,
                code,
                ch,
                modifiers,
                ..
            } if self.focused && *state != 0 => {
                let ctrl = modifiers & wsproto::modifiers::CTRL != 0;
                match *code {
                    key::BACKSPACE if self.cursor > 0 => {
                        let p = self.prev();
                        self.text.replace_range(p..self.cursor, "");
                        self.cursor = p;
                        FieldAction::Changed
                    }
                    key::DELETE if self.cursor < self.text.len() => {
                        let n = self.next();
                        self.text.replace_range(self.cursor..n, "");
                        FieldAction::Changed
                    }
                    key::LEFT => {
                        self.cursor = self.prev();
                        FieldAction::Moved
                    }
                    key::RIGHT => {
                        self.cursor = self.next();
                        FieldAction::Moved
                    }
                    key::HOME => {
                        self.cursor = 0;
                        FieldAction::Moved
                    }
                    key::END => {
                        self.cursor = self.text.len();
                        FieldAction::Moved
                    }
                    key::ENTER => FieldAction::Submit,
                    _ => match char::from_u32(*ch) {
                        Some(c) if !ctrl && (c >= ' ') && c != '\x7f' => {
                            self.text.insert(self.cursor, c);
                            self.cursor += c.len_utf8();
                            FieldAction::Changed
                        }
                        _ => FieldAction::None,
                    },
                }
            }
            _ => FieldAction::None,
        }
    }

    pub fn draw(&mut self, c: &mut Canvas) {
        let r = self.rect;
        c.fill_round_rect(r, RADIUS, if self.focused { ACCENT } else { BORDER });
        c.fill_round_rect(r.inset(1), RADIUS - 1, PANEL_BG);
        let inner = r.inset(6);
        let cx = SANS.width(&self.text[..self.cursor]) as i32;
        if cx - self.scroll > inner.w - 2 {
            self.scroll = cx - inner.w + 2;
        } else if cx < self.scroll {
            self.scroll = cx;
        }
        let saved = c.push_clip(inner.inset(-2));
        let ty = r.y + (r.h - SANS.height as i32) / 2;
        c.text(SANS, inner.x - self.scroll, ty, &self.text, TEXT);
        if self.focused {
            c.fill_rect(Rect::new(inner.x - self.scroll + cx, ty + 1, 1, 14), ACCENT);
        }
        c.restore(saved);
    }
}

/// Vertical scroll bar: draws the thumb for `pos` of `total` rows with
/// `visible` showing. Returns the thumb rectangle.
pub fn draw_scrollbar(
    c: &mut Canvas,
    track: Rect,
    total: usize,
    visible: usize,
    pos: usize,
) -> Rect {
    c.fill_rect(track, rgb_track());
    if total <= visible || total == 0 {
        return Rect::default();
    }
    let h = ((track.h as i64 * visible as i64 / total as i64) as i32).max(20);
    let range = (total - visible).max(1) as i64;
    let y = track.y + ((track.h - h) as i64 * pos as i64 / range) as i32;
    let thumb = Rect::new(track.x + 2, y + 2, track.w - 4, h - 4);
    c.fill_round_rect(thumb, 3, BORDER_STRONG);
    thumb
}

fn rgb_track() -> gfx::Color {
    gfx::rgb(0xee, 0xf0, 0xf3)
}

/// One row of a list: text plus an optional icon colour and detail text.
#[derive(Clone)]
pub struct ListItem {
    pub text: String,
    pub detail: String,
    pub icon: Option<gfx::Color>,
    pub bold: bool,
}

impl ListItem {
    pub fn new(text: &str) -> ListItem {
        ListItem {
            text: String::from(text),
            detail: String::new(),
            icon: None,
            bold: false,
        }
    }
}

/// What happened in a list.
#[derive(PartialEq, Eq, Debug)]
pub enum ListAction {
    None,
    /// Selection changed (redraw).
    Selected(usize),
    /// Double click or Enter on a row.
    Activated(usize),
    /// Scrolled (redraw).
    Scrolled,
}

/// A scrollable list with selection.
pub struct ListView {
    pub rect: Rect,
    pub items: Vec<ListItem>,
    pub selected: Option<usize>,
    pub top: usize,
    pub row_h: i32,
    clicks: ClickTracker,
    dragging_thumb: Option<i32>,
}

impl ListView {
    pub fn new() -> ListView {
        ListView {
            rect: Rect::default(),
            items: Vec::new(),
            selected: None,
            top: 0,
            row_h: ROW_H,
            clicks: ClickTracker::default(),
            dragging_thumb: None,
        }
    }

    pub fn set_items(&mut self, items: Vec<ListItem>) {
        self.items = items;
        self.selected = if self.items.is_empty() { None } else { Some(0) };
        self.top = 0;
    }

    fn visible(&self) -> usize {
        (self.rect.h / self.row_h).max(1) as usize
    }

    fn max_top(&self) -> usize {
        self.items.len().saturating_sub(self.visible())
    }

    fn ensure_visible(&mut self, i: usize) {
        if i < self.top {
            self.top = i;
        } else if i >= self.top + self.visible() {
            self.top = i + 1 - self.visible();
        }
    }

    fn select(&mut self, i: usize) -> ListAction {
        if self.items.is_empty() {
            return ListAction::None;
        }
        let i = i.min(self.items.len() - 1);
        self.ensure_visible(i);
        self.selected = Some(i);
        ListAction::Selected(i)
    }

    fn scrollbar(&self) -> Rect {
        Rect::new(self.rect.right() - 12, self.rect.y, 12, self.rect.h)
    }

    pub fn event(&mut self, m: &Msg) -> ListAction {
        use abi::input::key;
        match m {
            Msg::Pointer {
                kind: pointer::DOWN,
                button: button::LEFT,
                x,
                y,
                ..
            } if self.rect.contains(*x, *y) => {
                if self.items.len() > self.visible() && self.scrollbar().contains(*x, *y) {
                    self.dragging_thumb = Some(*y);
                    return self.scroll_to_y(*y);
                }
                let row = self.top + ((y - self.rect.y) / self.row_h) as usize;
                if row >= self.items.len() {
                    return ListAction::None;
                }
                let double = self.clicks.press(*x, *y);
                self.selected = Some(row);
                if double {
                    ListAction::Activated(row)
                } else {
                    ListAction::Selected(row)
                }
            }
            Msg::Pointer {
                kind: pointer::MOVE,
                y,
                buttons,
                ..
            } if self.dragging_thumb.is_some() => {
                if buttons & button::LEFT == 0 {
                    self.dragging_thumb = None;
                    return ListAction::None;
                }
                self.scroll_to_y(*y)
            }
            Msg::Pointer {
                kind: pointer::UP, ..
            } => {
                self.dragging_thumb = None;
                ListAction::None
            }
            Msg::Pointer {
                kind: pointer::WHEEL,
                wheel,
                x,
                y,
                ..
            } if self.rect.contains(*x, *y) => {
                let step = 3 * wheel.unsigned_abs() as usize;
                let old = self.top;
                self.top = if *wheel > 0 {
                    self.top.saturating_sub(step)
                } else {
                    (self.top + step).min(self.max_top())
                };
                if old != self.top {
                    ListAction::Scrolled
                } else {
                    ListAction::None
                }
            }
            Msg::Key { state, code, .. } if *state != 0 => {
                let sel = self.selected.unwrap_or(0);
                match *code {
                    key::UP => self.select(sel.saturating_sub(1)),
                    key::DOWN => self.select(if self.selected.is_none() { 0 } else { sel + 1 }),
                    key::PAGEUP => self.select(sel.saturating_sub(self.visible())),
                    key::PAGEDOWN => self.select(sel + self.visible()),
                    key::HOME => self.select(0),
                    key::END => self.select(self.items.len().saturating_sub(1)),
                    key::ENTER => match self.selected {
                        Some(i) => ListAction::Activated(i),
                        None => ListAction::None,
                    },
                    _ => ListAction::None,
                }
            }
            _ => ListAction::None,
        }
    }

    fn scroll_to_y(&mut self, y: i32) -> ListAction {
        let t = self.scrollbar();
        let frac = ((y - t.y) as i64).clamp(0, t.h as i64);
        self.top = ((frac * (self.max_top() as i64 + 1)) / t.h.max(1) as i64) as usize;
        self.top = self.top.min(self.max_top());
        ListAction::Scrolled
    }

    pub fn draw(&self, c: &mut Canvas) {
        let r = self.rect;
        c.fill_rect(r, PANEL_BG);
        let saved = c.push_clip(r);
        let rows = self.visible() + 1;
        let text_w = r.w - 16;
        for i in 0..rows {
            let idx = self.top + i;
            let Some(item) = self.items.get(idx) else {
                break;
            };
            let row = Rect::new(r.x, r.y + i as i32 * self.row_h, text_w + 4, self.row_h);
            let sel = self.selected == Some(idx);
            if sel {
                c.fill_rect(row, SELECTION);
            }
            let mut x = row.x + 8;
            if let Some(col) = item.icon {
                let ir = Rect::new(x, row.y + (self.row_h - 14) / 2, 14, 14);
                c.fill_round_rect(ir, 3, col);
                x += 22;
            }
            let dw = if item.detail.is_empty() {
                0
            } else {
                SANS.width(&item.detail) as i32 + 12
            };
            let font = if item.bold { SANS_BOLD } else { SANS };
            c.text_clipped(
                font,
                Rect::new(x, row.y, row.right() - x - dw - 4, row.h),
                &item.text,
                TEXT,
            );
            if dw > 0 {
                c.text_clipped(
                    SANS,
                    Rect::new(row.right() - dw, row.y, dw - 4, row.h),
                    &item.detail,
                    TEXT_MUTED,
                );
            }
        }
        c.restore(saved);
        if self.items.len() > self.visible() {
            draw_scrollbar(
                c,
                self.scrollbar(),
                self.items.len(),
                self.visible(),
                self.top,
            );
        }
    }
}

impl Default for ListView {
    fn default() -> Self {
        Self::new()
    }
}

/// A drop-down menu drawn inside the window (no separate pop-up window).
pub struct Menu {
    pub items: Vec<String>,
    /// Top-left corner, or None when closed.
    pub at: Option<(i32, i32)>,
    hover: Option<usize>,
}

impl Menu {
    pub fn new(items: &[&str]) -> Menu {
        Menu {
            items: items.iter().map(|s| String::from(*s)).collect(),
            at: None,
            hover: None,
        }
    }

    pub fn rect(&self) -> Rect {
        let (x, y) = self.at.unwrap_or((0, 0));
        let w = self
            .items
            .iter()
            .map(|s| SANS.width(s) as i32)
            .max()
            .unwrap_or(0)
            + 32;
        Rect::new(x, y, w.max(120), self.items.len() as i32 * ROW_H + 8)
    }

    pub fn open(&mut self, x: i32, y: i32) {
        self.at = Some((x, y));
        self.hover = None;
    }

    pub fn is_open(&self) -> bool {
        self.at.is_some()
    }

    /// Returns Some(Some(i)) when item i is chosen, Some(None) when the menu
    /// closed or changed (redraw), None when the event was not for it.
    pub fn event(&mut self, m: &Msg) -> Option<Option<usize>> {
        self.at?;
        let r = self.rect();
        let row = |y: i32| ((y - r.y - 4) / ROW_H) as usize;
        match m {
            Msg::Pointer {
                kind: pointer::MOVE,
                x,
                y,
                ..
            } => {
                let h = (r.contains(*x, *y) && row(*y) < self.items.len()).then(|| row(*y));
                if h != self.hover {
                    self.hover = h;
                    return Some(None);
                }
                None
            }
            Msg::Pointer {
                kind: pointer::DOWN,
                x,
                y,
                ..
            } => {
                self.at = None;
                if r.contains(*x, *y) && row(*y) < self.items.len() {
                    Some(Some(row(*y)))
                } else {
                    Some(None)
                }
            }
            Msg::Key {
                code: abi::input::key::ESC,
                state: 1,
                ..
            } => {
                self.at = None;
                Some(None)
            }
            _ => None,
        }
    }

    pub fn draw(&self, c: &mut Canvas) {
        if self.at.is_none() {
            return;
        }
        let r = self.rect();
        c.shadow(r, 6, 120);
        c.fill_rect(r, BORDER);
        c.fill_rect(r.inset(1), PANEL_BG);
        for (i, s) in self.items.iter().enumerate() {
            let row = Rect::new(r.x + 4, r.y + 4 + i as i32 * ROW_H, r.w - 8, ROW_H);
            let fg = if self.hover == Some(i) {
                c.fill_round_rect(row, 3, ACCENT);
                TEXT_ON_ACCENT
            } else {
                TEXT
            };
            c.text_clipped(SANS, Rect::new(row.x + 10, row.y, row.w - 12, row.h), s, fg);
        }
    }
}

/// Draws a labelled value (used in info panels).
pub fn draw_label(c: &mut Canvas, x: i32, y: i32, label: &str, value: &str) {
    let w = c.text(SANS_BOLD, x, y, label, TEXT);
    c.text(SANS, x + w + 6, y, value, TEXT_MUTED);
}

/// Monospace text helper.
pub fn draw_mono(c: &mut Canvas, x: i32, y: i32, s: &str, col: gfx::Color) -> i32 {
    c.text(MONO, x, y, s, col)
}
