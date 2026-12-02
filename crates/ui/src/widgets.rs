//! Basic widgets.

use crate::text::{Edit, Pos, TextBuf};
use crate::*;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use gfx::font::{Font, MONO, SANS, SANS_BOLD, SANS_LARGE};
use gfx::{Color, Image, Surface};

// ---------------------------------------------------------------------------

/// Text. Long text is cut with "…" unless `wrap` is set.
pub struct Label {
    pub text: String,
    pub font: &'static Font,
    pub color: Option<Color>,
    pub muted: bool,
    pub wrap: bool,
    pub align_right: bool,
    pub center: bool,
}

impl Label {
    pub fn new(text: &str) -> Label {
        Label {
            text: String::from(text),
            font: SANS,
            color: None,
            muted: false,
            wrap: false,
            align_right: false,
            center: false,
        }
    }
    pub fn bold(mut self) -> Label {
        self.font = SANS_BOLD;
        self
    }
    pub fn heading(mut self) -> Label {
        self.font = SANS_LARGE;
        self
    }
    pub fn mono(mut self) -> Label {
        self.font = MONO;
        self
    }
    pub fn muted(mut self) -> Label {
        self.muted = true;
        self
    }
    pub fn wrapped(mut self) -> Label {
        self.wrap = true;
        self
    }
    pub fn centered(mut self) -> Label {
        self.center = true;
        self
    }
    pub fn set(&mut self, t: &str) {
        self.text = String::from(t);
    }

    /// Lines after word wrapping to `w` pixels.
    fn wrap_lines(&self, w: i32) -> Vec<String> {
        let mut out = Vec::new();
        for para in self.text.split('\n') {
            let mut line = String::new();
            for word in para.split(' ') {
                let cand = if line.is_empty() {
                    String::from(word)
                } else {
                    format!("{line} {word}")
                };
                if self.font.width(&cand) as i32 > w && !line.is_empty() {
                    out.push(core::mem::take(&mut line));
                    line = String::from(word);
                } else {
                    line = cand;
                }
            }
            out.push(line);
        }
        out
    }
}

impl Widget for Label {
    fn measure(&self, _t: &Theme) -> Size {
        if self.wrap {
            let lines = self.wrap_lines(360);
            let w = lines
                .iter()
                .map(|l| self.font.width(l) as i32)
                .max()
                .unwrap_or(0);
            return size(w.min(360), lines.len() as i32 * self.font.height as i32);
        }
        let lines: Vec<&str> = self.text.split('\n').collect();
        let w = lines
            .iter()
            .map(|l| self.font.width(l) as i32)
            .max()
            .unwrap_or(0);
        size(w, lines.len() as i32 * self.font.height as i32)
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let col = self.color.unwrap_or(if !p.enabled {
            p.theme.text_disabled
        } else if self.muted {
            p.theme.text_muted
        } else {
            p.theme.text
        });
        let lines = if self.wrap {
            self.wrap_lines(r.w)
        } else {
            self.text.split('\n').map(String::from).collect()
        };
        let lh = self.font.height as i32;
        let total = lh * lines.len() as i32;
        let mut y = r.y + (r.h - total).max(0) / 2;
        for l in lines {
            let w = self.font.width(&l) as i32;
            let x = if self.center {
                r.x + (r.w - w).max(0) / 2
            } else if self.align_right {
                r.right() - w
            } else {
                r.x
            };
            c.text_clipped(self.font, Rect::new(x, y, r.right() - x, lh), &l, col);
            y += lh;
        }
    }
}

// ---------------------------------------------------------------------------

/// A push button with text and/or an icon image.
pub struct Button {
    pub label: String,
    pub primary: bool,
    pub icon: Option<Surface>,
    /// Command emitted besides `Clicked` (for toolbars).
    pub command: Option<u32>,
    /// Flat look (toolbars).
    pub flat: bool,
    pub toggled: Option<bool>,
}

impl Button {
    pub fn new(label: &str) -> Button {
        Button {
            label: String::from(label),
            primary: false,
            icon: None,
            command: None,
            flat: false,
            toggled: None,
        }
    }
    pub fn primary(mut self) -> Button {
        self.primary = true;
        self
    }
    pub fn flat(mut self) -> Button {
        self.flat = true;
        self
    }
    pub fn icon(mut self, s: Surface) -> Button {
        self.icon = Some(s);
        self
    }
    pub fn command(mut self, c: u32) -> Button {
        self.command = Some(c);
        self
    }
    /// A two-state button.
    pub fn toggle(mut self, on: bool) -> Button {
        self.toggled = Some(on);
        self
    }
}

impl Widget for Button {
    fn measure(&self, t: &Theme) -> Size {
        let tw = SANS.width(&self.label) as i32;
        let iw = self
            .icon
            .as_ref()
            .map_or(0, |i| i.width as i32 + if tw > 0 { 6 } else { 0 });
        let pad = if self.flat && tw == 0 { 12 } else { 24 };
        size((tw + iw + pad).max(t.control_h), t.control_h)
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        let on = self.toggled == Some(true);
        let (bg, fg, border) = if !p.enabled {
            (t.button, t.text_disabled, t.border)
        } else if self.primary {
            let bg = if p.pressed { t.focus_ring } else { t.accent };
            (bg, t.on_accent, bg)
        } else if p.pressed || on {
            (t.button_pressed, t.text, t.border_strong)
        } else if p.hovered {
            (t.button_hover, t.text, t.border_strong)
        } else {
            (t.button, t.text, t.border)
        };
        if self.flat {
            if p.hovered || p.pressed || on {
                c.fill_round_rect(
                    r,
                    t.radius,
                    if on && !p.hovered { t.accent_soft } else { bg },
                );
            }
        } else {
            c.fill_round_rect(r, t.radius, border);
            c.fill_round_rect(r.inset(1), t.radius - 1, bg);
        }
        let tw = SANS.width(&self.label) as i32;
        let iw = self.icon.as_ref().map_or(0, |i| i.width as i32);
        let gap = if tw > 0 && iw > 0 { 6 } else { 0 };
        let mut x = r.x + (r.w - tw - iw - gap) / 2;
        if let Some(i) = &self.icon {
            c.blit_alpha(&i.view(), x, r.y + (r.h - i.height as i32) / 2);
            x += iw + gap;
        }
        c.text(SANS, x, r.y + (r.h - 16) / 2, &self.label, fg);
    }

    fn focusable(&self) -> bool {
        !self.flat
    }

    fn cursor(&self, _: i32, _: i32, _: Rect) -> u8 {
        cursor::HAND
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        let fire = |b: &mut Button, cx: &mut Cx| {
            if let Some(on) = b.toggled.as_mut() {
                *on = !*on;
                let v = *on;
                cx.emit(Action::Toggled(cx.id, v));
            }
            cx.emit(Action::Clicked(cx.id));
            if let Some(c) = b.command {
                cx.emit(Action::Command(c));
            }
            cx.repaint();
        };
        match *e {
            Event::Down {
                button: button::LEFT,
                ..
            } => {
                cx.capture();
                cx.repaint();
                true
            }
            Event::Up {
                x,
                y,
                button: button::LEFT,
            } => {
                if r.contains(x, y) {
                    fire(self, cx);
                }
                cx.repaint();
                true
            }
            Event::Key { code: 28 | 57, .. } => {
                fire(self, cx);
                true
            }
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------

/// A check box with a label.
pub struct CheckBox {
    pub label: String,
    pub checked: bool,
}

impl CheckBox {
    pub fn new(label: &str, checked: bool) -> CheckBox {
        CheckBox {
            label: String::from(label),
            checked,
        }
    }
}

fn check_mark(c: &mut Canvas, b: Rect, col: Color) {
    let (x, y) = (b.x + 3, b.y + b.h / 2);
    for i in 0..3 {
        c.line(x + i, y + i - 1, x + 3, y + 2 + i, col);
    }
    for i in 0..3 {
        c.line(x + 3, y + 2 + i, b.right() - 3, b.y + 3 + i, col);
    }
}

impl Widget for CheckBox {
    fn measure(&self, t: &Theme) -> Size {
        size(SANS.width(&self.label) as i32 + 24, t.row_h)
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        let b = Rect::new(r.x, r.y + (r.h - 16) / 2, 16, 16);
        if self.checked {
            c.fill_round_rect(b, 3, if p.enabled { t.accent } else { t.border });
            check_mark(c, b, t.on_accent);
        } else {
            c.fill_round_rect(b, 3, if p.hovered { t.accent } else { t.border_strong });
            c.fill_round_rect(b.inset(1), 2, t.field);
        }
        let fg = if p.enabled { t.text } else { t.text_disabled };
        c.text(SANS, r.x + 24, r.y + (r.h - 16) / 2, &self.label, fg);
    }

    fn focusable(&self) -> bool {
        true
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        let hit = match *e {
            Event::Down {
                button: button::LEFT,
                ..
            } => {
                cx.capture();
                return true;
            }
            Event::Up {
                x,
                y,
                button: button::LEFT,
            } => r.contains(x, y),
            Event::Key { code: 57, .. } => true,
            _ => false,
        };
        if hit {
            self.checked = !self.checked;
            cx.emit(Action::Toggled(cx.id, self.checked));
            cx.repaint();
        }
        hit
    }
}

// ---------------------------------------------------------------------------

/// A group of mutually exclusive options (vertical).
pub struct RadioGroup {
    pub options: Vec<String>,
    pub selected: usize,
}

impl RadioGroup {
    pub fn new(options: &[&str], selected: usize) -> RadioGroup {
        RadioGroup {
            options: options.iter().map(|s| String::from(*s)).collect(),
            selected,
        }
    }
}

impl Widget for RadioGroup {
    fn measure(&self, t: &Theme) -> Size {
        let w = self
            .options
            .iter()
            .map(|o| SANS.width(o) as i32)
            .max()
            .unwrap_or(0);
        size(w + 24, t.row_h * self.options.len() as i32)
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        for (i, o) in self.options.iter().enumerate() {
            let y = r.y + i as i32 * t.row_h;
            let b = Rect::new(r.x, y + (t.row_h - 16) / 2, 16, 16);
            let sel = i == self.selected;
            c.fill_round_rect(b, 8, if sel { t.accent } else { t.border_strong });
            c.fill_round_rect(
                b.inset(if sel { 4 } else { 1 }),
                8,
                if sel { t.on_accent } else { t.field },
            );
            c.text(
                SANS,
                r.x + 24,
                y + (t.row_h - 16) / 2,
                o,
                if p.enabled { t.text } else { t.text_disabled },
            );
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        let new = match *e {
            Event::Down {
                y,
                button: button::LEFT,
                ..
            } => {
                Some(((y - r.y) / cx.theme.row_h).clamp(0, self.options.len() as i32 - 1) as usize)
            }
            Event::Key { code: 103, .. } => Some(self.selected.saturating_sub(1)),
            Event::Key { code: 108, .. } => Some((self.selected + 1).min(self.options.len() - 1)),
            _ => None,
        };
        match new {
            Some(n) => {
                if n != self.selected {
                    self.selected = n;
                    cx.emit(Action::Selected(cx.id, n));
                    cx.repaint();
                }
                true
            }
            None => false,
        }
    }
}

// ---------------------------------------------------------------------------

/// An on/off switch.
pub struct Switch {
    pub on: bool,
}

impl Switch {
    pub fn new(on: bool) -> Switch {
        Switch { on }
    }
}

impl Widget for Switch {
    fn measure(&self, t: &Theme) -> Size {
        size(40, t.row_h)
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        let track = Rect::new(r.x, r.y + (r.h - 20) / 2, 38, 20);
        c.fill_round_rect(track, 10, if self.on { t.accent } else { t.border_strong });
        let kx = if self.on {
            track.right() - 18
        } else {
            track.x + 2
        };
        c.fill_round_rect(Rect::new(kx, track.y + 2, 16, 16), 8, rgb_white());
    }

    fn focusable(&self) -> bool {
        true
    }

    fn event(&mut self, e: &Event, _r: Rect, cx: &mut Cx) -> bool {
        if matches!(
            e,
            Event::Down {
                button: button::LEFT,
                ..
            } | Event::Key { code: 57, .. }
        ) {
            self.on = !self.on;
            cx.emit(Action::Toggled(cx.id, self.on));
            cx.repaint();
            return true;
        }
        false
    }
}

fn rgb_white() -> Color {
    gfx::rgb(0xff, 0xff, 0xff)
}

// ---------------------------------------------------------------------------

/// A horizontal slider over `min..=max`.
pub struct Slider {
    pub min: i32,
    pub max: i32,
    pub value: i32,
    pub step: i32,
    drag: bool,
}

impl Slider {
    pub fn new(min: i32, max: i32, value: i32) -> Slider {
        Slider {
            min,
            max: max.max(min + 1),
            value: value.clamp(min, max),
            step: 1,
            drag: false,
        }
    }

    fn knob_x(&self, r: Rect) -> i32 {
        let w = r.w - 16;
        r.x + 8 + ((self.value - self.min) as i64 * w as i64 / (self.max - self.min) as i64) as i32
    }

    fn set_from_x(&mut self, x: i32, r: Rect) -> bool {
        let w = (r.w - 16).max(1);
        let v = self.min
            + (((x - r.x - 8).clamp(0, w) as i64 * (self.max - self.min) as i64 + w as i64 / 2)
                / w as i64) as i32;
        let v = (v / self.step.max(1)) * self.step.max(1);
        let v = v.clamp(self.min, self.max);
        let changed = v != self.value;
        self.value = v;
        changed
    }
}

impl Widget for Slider {
    fn measure(&self, t: &Theme) -> Size {
        size(160, t.row_h)
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        let cy = r.y + r.h / 2;
        let kx = self.knob_x(r);
        c.fill_round_rect(Rect::new(r.x + 8, cy - 2, r.w - 16, 4), 2, t.track);
        c.fill_round_rect(Rect::new(r.x + 8, cy - 2, kx - r.x - 8, 4), 2, t.accent);
        c.fill_round_rect(
            Rect::new(kx - 8, cy - 8, 16, 16),
            8,
            if p.pressed { t.accent } else { t.border_strong },
        );
        c.fill_round_rect(Rect::new(kx - 6, cy - 6, 12, 12), 6, rgb_white());
    }

    fn focusable(&self) -> bool {
        true
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        let changed = match *e {
            Event::Down {
                x,
                button: button::LEFT,
                ..
            } => {
                self.drag = true;
                cx.capture();
                self.set_from_x(x, r)
            }
            Event::Move { x, buttons, .. } if self.drag => {
                if buttons == 0 {
                    self.drag = false;
                    false
                } else {
                    self.set_from_x(x, r)
                }
            }
            Event::Up { .. } if self.drag => {
                self.drag = false;
                false
            }
            Event::Key {
                code: 105 | 106, ..
            }
            | Event::Wheel { .. } => {
                let up = matches!(*e, Event::Key { code: 106, .. })
                    || matches!(*e, Event::Wheel { delta, .. } if delta > 0);
                let old = self.value;
                self.value = (self.value + if up { self.step } else { -self.step })
                    .clamp(self.min, self.max);
                old != self.value
            }
            _ => return false,
        };
        if changed {
            cx.emit(Action::Changed(cx.id));
        }
        cx.repaint();
        true
    }
}

// ---------------------------------------------------------------------------

/// A number field with − and + buttons.
pub struct SpinBox {
    pub min: i64,
    pub max: i64,
    pub value: i64,
    pub step: i64,
}

impl SpinBox {
    pub fn new(min: i64, max: i64, value: i64) -> SpinBox {
        SpinBox {
            min,
            max,
            value: value.clamp(min, max),
            step: 1,
        }
    }

    fn set(&mut self, v: i64, cx: &mut Cx) {
        let v = v.clamp(self.min, self.max);
        if v != self.value {
            self.value = v;
            cx.emit(Action::Changed(cx.id));
        }
        cx.repaint();
    }
}

impl Widget for SpinBox {
    fn measure(&self, t: &Theme) -> Size {
        let w = SANS
            .width(&format!("{}", self.max))
            .max(SANS.width(&format!("{}", self.min))) as i32;
        size(w + 16 + 2 * t.control_h, t.control_h)
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        c.fill_round_rect(r, t.radius, if p.focused { t.accent } else { t.border });
        c.fill_round_rect(r.inset(1), t.radius - 1, t.field);
        let b = t.control_h;
        let minus = Rect::new(r.right() - 2 * b, r.y, b, r.h);
        let plus = Rect::new(r.right() - b, r.y, b, r.h);
        c.fill_rect(Rect::new(minus.x, r.y + 1, 1, r.h - 2), t.border);
        c.fill_rect(Rect::new(plus.x, r.y + 1, 1, r.h - 2), t.border);
        c.text_centered(SANS_BOLD, minus, "−", t.text);
        c.text_centered(SANS_BOLD, plus, "+", t.text);
        c.text_clipped(
            SANS,
            Rect::new(r.x + 8, r.y, r.w - 2 * b - 12, r.h),
            &format!("{}", self.value),
            t.text,
        );
    }

    fn focusable(&self) -> bool {
        true
    }

    fn own_focus_ring(&self) -> bool {
        true
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        let b = cx.theme.control_h;
        match *e {
            Event::Down {
                x,
                button: button::LEFT,
                ..
            } => {
                if x >= r.right() - b {
                    self.set(self.value + self.step, cx);
                } else if x >= r.right() - 2 * b {
                    self.set(self.value - self.step, cx);
                }
                true
            }
            Event::Wheel { delta, .. } => {
                self.set(self.value + delta.signum() as i64 * self.step, cx);
                true
            }
            Event::Key { code: 103, .. } | Event::Key { code: 106, .. } => {
                self.set(self.value + self.step, cx);
                true
            }
            Event::Key { code: 108, .. } | Event::Key { code: 105, .. } => {
                self.set(self.value - self.step, cx);
                true
            }
            Event::Key { code: 14, .. } => {
                self.set(self.value / 10, cx);
                true
            }
            Event::Key {
                ch: Some(c @ '0'..='9'),
                ..
            } => {
                let d = c as i64 - '0' as i64;
                let v = self
                    .value
                    .saturating_mul(10)
                    .saturating_add(if self.value < 0 { -d } else { d });
                self.set(v, cx);
                true
            }
            Event::Key { ch: Some('-'), .. } => {
                self.set(-self.value, cx);
                true
            }
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------

/// A progress bar (value in 0..=1000, or busy when `None`).
pub struct ProgressBar {
    pub value: Option<u32>,
    pub phase: u32,
}

impl ProgressBar {
    pub fn new(value: Option<u32>) -> ProgressBar {
        ProgressBar { value, phase: 0 }
    }
}

impl Widget for ProgressBar {
    fn measure(&self, _t: &Theme) -> Size {
        size(160, 10)
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        let bar = Rect::new(r.x, r.y + (r.h - 8) / 2, r.w, 8);
        c.fill_round_rect(bar, 4, t.track);
        match self.value {
            Some(v) => {
                let w = (bar.w as i64 * v.min(1000) as i64 / 1000) as i32;
                c.fill_round_rect(Rect::new(bar.x, bar.y, w, bar.h), 4, t.accent);
            }
            None => {
                let w = bar.w / 4;
                let x = bar.x + (self.phase as i32 * 7) % (bar.w + w) - w;
                let seg = Rect::new(x, bar.y, w, bar.h).intersect(&bar);
                c.fill_round_rect(seg, 4, t.accent);
            }
        }
    }
}

// ---------------------------------------------------------------------------

/// A horizontal or vertical line.
pub struct Separator {
    pub vertical: bool,
}

impl Separator {
    pub fn horizontal() -> Separator {
        Separator { vertical: false }
    }
    pub fn vertical() -> Separator {
        Separator { vertical: true }
    }
}

impl Widget for Separator {
    fn measure(&self, _t: &Theme) -> Size {
        if self.vertical {
            size(9, 1)
        } else {
            size(1, 9)
        }
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let l = if self.vertical {
            Rect::new(r.x + r.w / 2, r.y + 2, 1, r.h - 4)
        } else {
            Rect::new(r.x, r.y + r.h / 2, r.w, 1)
        };
        c.fill_rect(l, p.theme.border);
    }
}

/// Empty space that stretches.
pub struct Spacer;

impl Widget for Spacer {
    fn measure(&self, _t: &Theme) -> Size {
        size(0, 0)
    }
    fn paint(&self, _: &mut Canvas, _: Rect, _: &Paint) {}
}

// ---------------------------------------------------------------------------

/// A titled frame around one child.
pub struct GroupBox {
    pub title: String,
    pub child: [Node; 1],
}

impl GroupBox {
    pub fn new(title: &str, child: Node) -> GroupBox {
        GroupBox {
            title: String::from(title),
            child: [child],
        }
    }
}

impl Widget for GroupBox {
    fn measure(&self, t: &Theme) -> Size {
        let s = self.child[0].measure(t);
        size(
            s.w.max(SANS_BOLD.width(&self.title) as i32 + 16) + 2 * t.pad,
            s.h + 24 + t.pad,
        )
    }

    fn layout(&mut self, r: Rect, t: &Theme) {
        let inner = Rect::new(r.x + t.pad, r.y + 24, r.w - 2 * t.pad, r.h - 24 - t.pad);
        self.child[0].set_rect(inner, t);
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        let frame = Rect::new(r.x, r.y + 8, r.w, r.h - 8);
        c.fill_round_rect(frame, t.radius, t.border);
        c.fill_round_rect(frame.inset(1), t.radius - 1, t.panel);
        let tw = SANS_BOLD.width(&self.title) as i32;
        c.fill_rect(Rect::new(r.x + 8, r.y, tw + 8, 16), t.panel);
        c.text(SANS_BOLD, r.x + 12, r.y, &self.title, t.text);
    }

    fn children(&self) -> &[Node] {
        &self.child
    }

    fn children_mut(&mut self) -> &mut [Node] {
        &mut self.child
    }
}

// ---------------------------------------------------------------------------

/// Shows an image, scaled down to fit (never up unless `zoom` is set).
pub struct ImageView {
    pub image: Option<Surface>,
    /// Percent; `None` = fit.
    pub zoom: Option<u32>,
    pub background: Option<Color>,
}

impl ImageView {
    pub fn new(image: Option<Surface>) -> ImageView {
        ImageView {
            image,
            zoom: None,
            background: None,
        }
    }
}

impl Widget for ImageView {
    fn measure(&self, _t: &Theme) -> Size {
        self.image
            .as_ref()
            .map_or(size(16, 16), |i| size(i.width as i32, i.height as i32))
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        if let Some(bg) = self.background {
            c.fill_rect(r, bg);
        }
        let Some(img) = &self.image else { return };
        let (iw, ih) = (img.width as i32, img.height as i32);
        let pct = match self.zoom {
            Some(z) => z as i32,
            None => (r.w * 100 / iw.max(1)).min(r.h * 100 / ih.max(1)).min(100),
        };
        let (w, h) = ((iw * pct / 100).max(1), (ih * pct / 100).max(1));
        let dst = Rect::new(r.x + (r.w - w) / 2, r.y + (r.h - h) / 2, w, h);
        if pct == 100 {
            c.blit_alpha(&img.view(), dst.x, dst.y);
        } else {
            c.blit_scaled(&img.view(), dst);
        }
        let _ = p;
    }
}

/// A drawing area the program paints into (`surface`); input on it is
/// reported as `Action::Input`. Call `Ui::get_mut` to draw, which repaints.
pub struct DrawArea {
    pub surface: Surface,
    pub focus: bool,
    pub cursor: u8,
}

impl DrawArea {
    pub fn new(w: u32, h: u32) -> DrawArea {
        DrawArea {
            surface: Surface::new(w.max(1), h.max(1), 0),
            focus: true,
            cursor: cursor::ARROW,
        }
    }

    pub fn image(&self) -> Image<'_> {
        self.surface.view()
    }
}

impl Widget for DrawArea {
    fn measure(&self, _t: &Theme) -> Size {
        size(self.surface.width as i32, self.surface.height as i32)
    }

    fn layout(&mut self, r: Rect, _t: &Theme) {
        if (r.w, r.h) != (self.surface.width as i32, self.surface.height as i32)
            && r.w > 0
            && r.h > 0
        {
            let mut s = Surface::new(r.w as u32, r.h as u32, 0);
            s.canvas().blit(&self.surface.view(), 0, 0);
            self.surface = s;
        }
    }

    fn paint(&self, c: &mut Canvas, r: Rect, _p: &Paint) {
        c.blit(&self.surface.view(), r.x, r.y);
    }

    fn focusable(&self) -> bool {
        self.focus
    }

    fn own_focus_ring(&self) -> bool {
        true
    }

    fn cursor(&self, _: i32, _: i32, _: Rect) -> u8 {
        self.cursor
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        // Report in surface coordinates.
        let local = match e.clone() {
            Event::Move { x, y, buttons } => Event::Move {
                x: x - r.x,
                y: y - r.y,
                buttons,
            },
            Event::Down {
                x,
                y,
                button,
                clicks,
            } => {
                cx.capture();
                Event::Down {
                    x: x - r.x,
                    y: y - r.y,
                    button,
                    clicks,
                }
            }
            Event::Up { x, y, button } => Event::Up {
                x: x - r.x,
                y: y - r.y,
                button,
            },
            Event::Wheel { x, y, delta } => Event::Wheel {
                x: x - r.x,
                y: y - r.y,
                delta,
            },
            Event::Key { code: 15, .. } => return false, // Tab moves focus
            other => other,
        };
        cx.emit(Action::Input(cx.id, local));
        true
    }
}

// ---------------------------------------------------------------------------

/// Makes a non-empty mouse selection the primary selection.
fn emit_selection(buf: &TextBuf, cx: &mut Cx) {
    let t = buf.selected_text();
    if !t.is_empty() {
        cx.emit(Action::Selection(t));
    }
}

/// The text to insert for dropped data: text as is, files as their paths.
fn drop_text(mime: &str, data: &[u8]) -> Option<String> {
    let s = String::from_utf8_lossy(data);
    match mime {
        crate::mime::TEXT => Some(s.into_owned()),
        crate::mime::URI_LIST => {
            let paths: Vec<&str> = s
                .lines()
                .filter_map(|l| l.trim().strip_prefix("file://"))
                .collect();
            Some(paths.join(" "))
        }
        _ => None,
    }
}

/// Colours a line: returns spans (byte start, byte end, colour).
pub type Highlighter = fn(&str) -> Vec<(usize, usize, Color)>;

/// A one-line text input.
pub struct TextField {
    pub buf: TextBuf,
    pub placeholder: String,
    pub password: bool,
    scroll: i32,
    drag: bool,
}

impl TextField {
    pub fn new(text: &str) -> TextField {
        TextField {
            buf: TextBuf::with_text(text, false),
            placeholder: String::new(),
            password: false,
            scroll: 0,
            drag: false,
        }
    }
    pub fn placeholder(mut self, p: &str) -> TextField {
        self.placeholder = String::from(p);
        self
    }
    pub fn password(mut self) -> TextField {
        self.password = true;
        self
    }
    pub fn text(&self) -> String {
        self.buf.text()
    }
    pub fn set_text(&mut self, t: &str) {
        self.buf.set_text(t);
    }

    fn shown(&self) -> String {
        if self.password {
            self.buf.line(0).chars().map(|_| '•').collect()
        } else {
            self.buf.line(0).to_string()
        }
    }

    /// x offset (from the text start) of byte column `col`.
    fn x_of(&self, col: usize) -> i32 {
        let l = self.buf.line(0);
        let chars = l[..col].chars().count();
        let s: String = self.shown().chars().take(chars).collect();
        SANS.width(&s) as i32
    }

    fn col_at(&self, x: i32) -> Pos {
        let shown = self.shown();
        let mut w = 0;
        let mut chars = 0;
        for ch in shown.chars() {
            let a = SANS.advance(ch) as i32;
            if w + a / 2 > x {
                break;
            }
            w += a;
            chars += 1;
        }
        self.buf.pos_at(0, chars)
    }

    fn scroll_to_cursor(&mut self, inner_w: i32) {
        let cx = self.x_of(self.buf.cur.col);
        if cx - self.scroll > inner_w - 2 {
            self.scroll = cx - inner_w + 2;
        } else if cx < self.scroll {
            self.scroll = cx;
        }
    }
}

/// Clipboard and editing keys shared by text widgets. Returns true if
/// handled.
fn clipboard_keys(buf: &mut TextBuf, code: u16, mods: u8, cx: &mut Cx) -> Option<bool> {
    if mods & mods::CTRL == 0 {
        return None;
    }
    match code {
        46 => {
            // C
            let s = buf.selected_text();
            if !s.is_empty() {
                cx.emit(Action::Copy(s));
            }
            Some(false)
        }
        45 => {
            // X
            let s = buf.selected_text();
            if !s.is_empty() && !buf.read_only {
                cx.emit(Action::Copy(s));
                buf.delete_selection();
                return Some(true);
            }
            Some(false)
        }
        47 if !buf.read_only => {
            // V
            cx.emit(Action::PasteRequest(cx.id));
            Some(false)
        }
        _ => None,
    }
}

impl Widget for TextField {
    fn measure(&self, t: &Theme) -> Size {
        size(160, t.control_h)
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        let border = if p.focused && p.active {
            t.accent
        } else {
            t.border
        };
        c.fill_round_rect(r, t.radius, border);
        c.fill_round_rect(
            r.inset(1),
            t.radius - 1,
            if p.enabled { t.field } else { t.window },
        );
        let inner = r.inset(6);
        let saved = c.push_clip(inner.inset(-1));
        let ty = r.y + (r.h - 16) / 2;
        let x0 = inner.x - self.scroll;
        if self.buf.is_empty() && !p.focused {
            c.text(SANS, inner.x, ty, &self.placeholder, t.text_muted);
        }
        if p.focused {
            if let Some((a, b)) = self.buf.selection() {
                let (xa, xb) = (self.x_of(a.col), self.x_of(b.col));
                c.fill_rect(Rect::new(x0 + xa, ty, xb - xa, 16), t.selection);
            }
        }
        c.text(
            SANS,
            x0,
            ty,
            &self.shown(),
            if p.enabled { t.text } else { t.text_disabled },
        );
        if p.focused && p.active {
            let cx = x0 + self.x_of(self.buf.cur.col);
            c.fill_rect(Rect::new(cx, ty, 1, 16), t.accent);
        }
        c.restore(saved);
    }

    fn focusable(&self) -> bool {
        true
    }

    fn own_focus_ring(&self) -> bool {
        true
    }

    fn cursor(&self, _: i32, _: i32, _: Rect) -> u8 {
        cursor::IBEAM
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        let inner = r.inset(6);
        let used = match e {
            Event::Down {
                x,
                button: button::LEFT,
                clicks,
                ..
            } => {
                let p = self.col_at(x - inner.x + self.scroll);
                match clicks {
                    2 => {
                        self.buf.select_word(p);
                        emit_selection(&self.buf, cx);
                    }
                    3 => {
                        self.buf.select_all();
                        emit_selection(&self.buf, cx);
                    }
                    _ => {
                        self.buf.move_to(p, false);
                        self.drag = true;
                        cx.capture();
                    }
                }
                cx.request_focus();
                true
            }
            Event::Move { x, buttons, .. } if self.drag => {
                if *buttons == 0 {
                    self.drag = false;
                } else {
                    let p = self.col_at(x - inner.x + self.scroll);
                    self.buf.move_to(p, true);
                }
                true
            }
            Event::Up { .. } => {
                if core::mem::take(&mut self.drag) {
                    emit_selection(&self.buf, cx);
                }
                true
            }
            Event::Down {
                x,
                button: button::MIDDLE,
                ..
            } => {
                let p = self.col_at(x - inner.x + self.scroll);
                self.buf.move_to(p, false);
                cx.request_focus();
                cx.emit(Action::PastePrimary(cx.id));
                true
            }
            Event::Drop { x, mime, data, .. } => {
                let Some(text) = drop_text(mime, data) else {
                    return false;
                };
                let p = self.col_at(x - inner.x + self.scroll);
                self.buf.move_to(p, false);
                self.buf.insert(&text.replace('\n', " "));
                cx.request_focus();
                cx.emit(Action::Changed(cx.id));
                true
            }
            Event::Paste(s) => {
                self.buf.insert(s);
                cx.emit(Action::Changed(cx.id));
                true
            }
            Event::Key { code, ch, mods } => {
                if let Some(changed) = clipboard_keys(&mut self.buf, *code, *mods, cx) {
                    if changed {
                        cx.emit(Action::Changed(cx.id));
                    }
                    cx.repaint();
                    return true;
                }
                match self.buf.key(*code, *ch, *mods, 1) {
                    Edit::None => return false,
                    Edit::Moved => {}
                    Edit::Changed => cx.emit(Action::Changed(cx.id)),
                    Edit::Submit => cx.emit(Action::Submitted(cx.id)),
                }
                true
            }
            _ => false,
        };
        if used {
            self.scroll_to_cursor(inner.w);
            cx.repaint();
        }
        used
    }
}

// ---------------------------------------------------------------------------

/// A multi-line monospace text editor with scrolling and optional line
/// numbers.
pub struct TextArea {
    pub buf: TextBuf,
    pub line_numbers: bool,
    pub top: usize,
    pub left: usize,
    /// Optional colouring: returns colour spans (byte start, end, colour)
    /// for a line.
    pub highlight: Option<Highlighter>,
    /// Dropped files are inserted as paths (otherwise the program gets
    /// them as `Action::Dropped`).
    pub drop_paths: bool,
    drag: bool,
    rows: usize,
    cols: usize,
}

const CW: i32 = 8;
const LH: i32 = 16;

impl TextArea {
    pub fn new(text: &str) -> TextArea {
        TextArea {
            buf: TextBuf::with_text(text, true),
            line_numbers: false,
            top: 0,
            left: 0,
            highlight: None,
            drop_paths: true,
            drag: false,
            rows: 1,
            cols: 1,
        }
    }

    pub fn text(&self) -> String {
        self.buf.text()
    }

    pub fn set_text(&mut self, t: &str) {
        self.buf.set_text(t);
        self.buf.move_to(Pos::new(0, 0), false);
        self.top = 0;
        self.left = 0;
    }

    fn gutter(&self) -> i32 {
        if self.line_numbers {
            let digits = format!("{}", self.buf.line_count()).len().max(3) as i32;
            digits * CW + 12
        } else {
            4
        }
    }

    fn text_rect(&self, r: Rect) -> Rect {
        Rect::new(
            r.x + self.gutter(),
            r.y + 2,
            r.w - self.gutter() - 12,
            r.h - 4,
        )
    }

    /// Keeps the cursor on screen.
    pub fn reveal(&mut self) {
        let cur = self.buf.cur;
        if cur.line < self.top {
            self.top = cur.line;
        } else if cur.line >= self.top + self.rows {
            self.top = cur.line + 1 - self.rows;
        }
        let cc = self.buf.char_col(cur);
        if cc < self.left {
            self.left = cc;
        } else if cc >= self.left + self.cols {
            self.left = cc + 1 - self.cols;
        }
    }

    fn pos_at(&self, x: i32, y: i32, r: Rect) -> Pos {
        let tr = self.text_rect(r);
        let line = self.top as i32 + ((y - tr.y) / LH).max(0);
        let col = self.left as i32 + ((x - tr.x + CW / 2) / CW).max(0);
        self.buf.pos_at(line as usize, col as usize)
    }

    pub fn goto_line(&mut self, line: usize) {
        self.buf.move_to(Pos::new(line, 0), false);
        self.top = line.saturating_sub(self.rows / 2);
    }
}

impl Widget for TextArea {
    fn measure(&self, _t: &Theme) -> Size {
        size(320, 200)
    }

    fn layout(&mut self, r: Rect, _t: &Theme) {
        let tr = self.text_rect(r);
        self.rows = (tr.h / LH).max(1) as usize;
        self.cols = (tr.w / CW).max(1) as usize;
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        c.fill_rect(r, t.field);
        let tr = self.text_rect(r);
        if self.line_numbers {
            c.fill_rect(Rect::new(r.x, r.y, self.gutter() - 4, r.h), t.window);
        }
        let sel = self.buf.selection();
        let cur = self.buf.cur;
        for i in 0..=self.rows {
            let n = self.top + i;
            if n >= self.buf.line_count() {
                break;
            }
            let y = tr.y + i as i32 * LH;
            if self.line_numbers {
                let s = format!("{}", n + 1);
                let w = MONO.width(&s) as i32;
                c.text(
                    MONO,
                    r.x + self.gutter() - 8 - w,
                    y,
                    &s,
                    if n == cur.line { t.text } else { t.text_muted },
                );
            }
            let line = self.buf.line(n);
            let saved = c.push_clip(tr);
            if let Some((a, b)) = sel {
                if n >= a.line && n <= b.line {
                    let ca = if n == a.line { self.buf.char_col(a) } else { 0 };
                    let cb = if n == b.line {
                        self.buf.char_col(b)
                    } else {
                        line.chars().count() + 1
                    };
                    let x0 = tr.x + (ca as i32 - self.left as i32) * CW;
                    c.fill_rect(Rect::new(x0, y, (cb - ca) as i32 * CW, LH), t.selection);
                }
            }
            let spans = self.highlight.map(|h| h(line)).unwrap_or_default();
            let mut x = tr.x - self.left as i32 * CW;
            for (bi, ch) in line.char_indices() {
                if x >= tr.x - CW && x < tr.right() {
                    let col = spans
                        .iter()
                        .find(|(s, e, _)| bi >= *s && bi < *e)
                        .map_or(t.text, |s| s.2);
                    if ch != ' ' {
                        c.draw_char(MONO, x, y, ch, col);
                    }
                }
                x += CW;
            }
            if n == cur.line && p.focused && p.active {
                let cx = tr.x + (self.buf.char_col(cur) as i32 - self.left as i32) * CW;
                c.fill_rect(Rect::new(cx, y, 2, LH), t.accent);
            }
            c.restore(saved);
        }
        // Scroll bar.
        let track = Rect::new(r.right() - 12, r.y, 12, r.h);
        c.fill_rect(track, t.track);
        let total = self.buf.line_count().max(1);
        if total > self.rows {
            let h = ((track.h as i64 * self.rows as i64 / total as i64) as i32).max(20);
            let range = (total - self.rows).max(1);
            let y =
                track.y + ((track.h - h) as i64 * self.top.min(range) as i64 / range as i64) as i32;
            c.fill_round_rect(Rect::new(track.x + 2, y, 8, h), 3, t.border_strong);
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn own_focus_ring(&self) -> bool {
        true
    }

    fn cursor(&self, x: i32, _: i32, r: Rect) -> u8 {
        if x >= r.right() - 12 {
            cursor::ARROW
        } else {
            cursor::IBEAM
        }
    }

    fn event(&mut self, e: &Event, r: Rect, cx: &mut Cx) -> bool {
        let used = match e {
            Event::Down {
                x,
                y,
                button: button::LEFT,
                clicks,
            } => {
                if *x >= r.right() - 12 {
                    let total = self.buf.line_count();
                    self.top =
                        (((y - r.y).max(0) as i64 * total as i64) / r.h.max(1) as i64) as usize;
                    self.top = self.top.min(total.saturating_sub(self.rows));
                    cx.repaint();
                    return true;
                }
                let p = self.pos_at(*x, *y, r);
                match clicks {
                    2 => {
                        self.buf.select_word(p);
                        emit_selection(&self.buf, cx);
                    }
                    3 => {
                        self.buf.select_line(p.line);
                        emit_selection(&self.buf, cx);
                    }
                    _ => {
                        self.buf.move_to(p, false);
                        self.drag = true;
                        cx.capture();
                    }
                }
                cx.request_focus();
                true
            }
            Event::Move { x, y, buttons } if self.drag => {
                if *buttons == 0 {
                    self.drag = false;
                } else {
                    let p = self.pos_at(*x, *y, r);
                    self.buf.move_to(p, true);
                    self.reveal();
                }
                true
            }
            Event::Up { .. } => {
                if core::mem::take(&mut self.drag) {
                    emit_selection(&self.buf, cx);
                }
                true
            }
            Event::Down {
                x,
                y,
                button: button::MIDDLE,
                ..
            } => {
                let p = self.pos_at(*x, *y, r);
                self.buf.move_to(p, false);
                cx.request_focus();
                cx.emit(Action::PastePrimary(cx.id));
                true
            }
            Event::Drop { x, y, mime, data } => {
                if mime == crate::mime::URI_LIST && !self.drop_paths {
                    return false;
                }
                let Some(text) = drop_text(mime, data) else {
                    return false;
                };
                let p = self.pos_at(*x, *y, r);
                self.buf.move_to(p, false);
                self.buf.insert(&text);
                self.reveal();
                cx.request_focus();
                cx.emit(Action::Changed(cx.id));
                true
            }
            Event::Wheel { delta, .. } => {
                let max = self.buf.line_count().saturating_sub(self.rows);
                self.top = if *delta > 0 {
                    self.top.saturating_sub(3 * *delta as usize)
                } else {
                    (self.top + 3 * delta.unsigned_abs() as usize).min(max)
                };
                cx.repaint();
                return true;
            }
            Event::Paste(s) => {
                self.buf.insert(s);
                cx.emit(Action::Changed(cx.id));
                self.reveal();
                true
            }
            Event::Key { code, ch, mods } => {
                if let Some(changed) = clipboard_keys(&mut self.buf, *code, *mods, cx) {
                    if changed {
                        cx.emit(Action::Changed(cx.id));
                    }
                    cx.repaint();
                    return true;
                }
                if *code == 15 && self.buf.read_only {
                    return false;
                }
                match self.buf.key(*code, *ch, *mods, self.rows.saturating_sub(1)) {
                    Edit::None => return false,
                    Edit::Moved | Edit::Submit => {}
                    Edit::Changed => cx.emit(Action::Changed(cx.id)),
                }
                self.reveal();
                true
            }
            _ => false,
        };
        if used {
            cx.repaint();
        }
        used
    }
}

/// Status bar text at the bottom of a window.
pub struct StatusBar {
    pub left: String,
    pub right: String,
}

impl StatusBar {
    pub fn new(left: &str) -> StatusBar {
        StatusBar {
            left: String::from(left),
            right: String::new(),
        }
    }
}

impl Widget for StatusBar {
    fn measure(&self, _t: &Theme) -> Size {
        size(100, 24)
    }

    fn paint(&self, c: &mut Canvas, r: Rect, p: &Paint) {
        let t = p.theme;
        c.fill_rect(r, t.window);
        c.fill_rect(Rect::new(r.x, r.y, r.w, 1), t.border);
        let rw = SANS.width(&self.right) as i32;
        c.text_clipped(
            SANS,
            Rect::new(r.x + 8, r.y, r.w - rw - 24, r.h),
            &self.left,
            t.text_muted,
        );
        c.text(
            SANS,
            r.right() - rw - 8,
            r.y + (r.h - 16) / 2,
            &self.right,
            t.text_muted,
        );
    }
}

/// A toolbar: a row of flat buttons and separators on a panel background.
pub fn toolbar(items: Vec<Node>) -> Flex {
    let mut f = Flex::new(false, items).spacing(2).padding(4);
    f.panel = true;
    f
}
