//! textpad: a graphical text editor.
//!
//!   textpad [file]
//! Ctrl+S saves, Ctrl+O focuses the file name, Ctrl+N starts a new file.
#![no_std]
#![no_main]

extern crate alloc;

use abi::input::key;
use gfx::font::{MONO, SANS};
use gfx::{rgb, Rect};
use gui::theme::*;
use gui::widgets::{draw_scrollbar, Button, FieldAction, TextField};
use gui::{flags, Display, Msg, Window};
use ulib::prelude::*;
use wsproto::{button, modifiers, pointer};

const TOOLBAR: i32 = 40;
const STATUS: i32 = 24;
const GUTTER: i32 = 44;
const CW: i32 = 8;
const LH: i32 = 16;

struct Editor {
    win: Window,
    lines: Vec<String>,
    /// Cursor: line and byte offset.
    row: usize,
    col: usize,
    top: usize,
    left: usize,
    path: TextField,
    open: Button,
    save: Button,
    modified: bool,
    status: String,
    text_focus: bool,
}

fn char_index(s: &str, byte: usize) -> usize {
    s[..byte.min(s.len())].chars().count()
}

fn byte_index(s: &str, chars: usize) -> usize {
    s.char_indices().nth(chars).map_or(s.len(), |(i, _)| i)
}

impl Editor {
    fn text_rect(&self) -> Rect {
        let (w, h) = (self.win.width as i32, self.win.height as i32);
        Rect::new(0, TOOLBAR, w - 12, h - TOOLBAR - STATUS)
    }

    fn visible_rows(&self) -> usize {
        (self.text_rect().h / LH).max(1) as usize
    }

    fn visible_cols(&self) -> usize {
        ((self.text_rect().w - GUTTER - 8) / CW).max(1) as usize
    }

    fn layout(&mut self) {
        let w = self.win.width as i32;
        self.open.rect = Rect::new(w - 152, 6, 68, BUTTON_H);
        self.save.rect = Rect::new(w - 78, 6, 70, BUTTON_H);
        self.path.rect = Rect::new(8, 6, w - 168, BUTTON_H);
    }

    fn update_title(&self) {
        let name = if self.path.text.is_empty() {
            "Untitled"
        } else {
            fs::basename(&self.path.text)
        };
        let m = if self.modified { "*" } else { "" };
        self.win.set_title(&format!("{m}{name} — Text Editor"));
    }

    fn load(&mut self, path: &str) {
        match fs::read(path) {
            Ok(data) => {
                let text = String::from_utf8_lossy(&data).replace('\t', "    ");
                self.lines = text.split('\n').map(String::from).collect();
                if self.lines.len() > 1 && self.lines.last().is_some_and(|l| l.is_empty()) {
                    self.lines.pop();
                }
                self.status = format!("Opened {path} ({} lines)", self.lines.len());
            }
            Err(e) if e.0 == abi::errno::ENOENT => {
                self.lines = vec![String::new()];
                self.status = format!("New file {path}");
            }
            Err(e) => {
                self.status = format!("{path}: {e}");
                return;
            }
        }
        self.path.set_text(path);
        self.row = 0;
        self.col = 0;
        self.top = 0;
        self.left = 0;
        self.modified = false;
        self.update_title();
    }

    fn save(&mut self) {
        let path = self.path.text.clone();
        if path.is_empty() {
            self.status = String::from("Type a file name first");
            self.path.focused = true;
            self.text_focus = false;
            return;
        }
        let mut data = self.lines.join("\n");
        data.push('\n');
        match fs::write(&path, data.as_bytes()) {
            Ok(()) => {
                self.modified = false;
                self.status = format!("Saved {path} ({} bytes)", data.len());
            }
            Err(e) => self.status = format!("Cannot save {path}: {e}"),
        }
        self.update_title();
    }

    fn clamp(&mut self) {
        self.row = self.row.min(self.lines.len() - 1);
        self.col = self.col.min(self.lines[self.row].len());
        while !self.lines[self.row].is_char_boundary(self.col) {
            self.col -= 1;
        }
        let vr = self.visible_rows();
        if self.row < self.top {
            self.top = self.row;
        } else if self.row >= self.top + vr {
            self.top = self.row + 1 - vr;
        }
        let cc = char_index(&self.lines[self.row], self.col);
        let vc = self.visible_cols();
        if cc < self.left {
            self.left = cc;
        } else if cc >= self.left + vc {
            self.left = cc + 1 - vc;
        }
    }

    fn edit(&mut self) {
        if !self.modified {
            self.modified = true;
            self.update_title();
        }
    }

    fn key(&mut self, code: u16, mods: u8, ch: u32) {
        let ctrl = mods & modifiers::CTRL != 0;
        let line_len = |s: &Self| s.lines[s.row].len();
        match code {
            key::LEFT => {
                if self.col > 0 {
                    let l = &self.lines[self.row];
                    self.col = l[..self.col]
                        .char_indices()
                        .next_back()
                        .map_or(0, |(i, _)| i);
                } else if self.row > 0 {
                    self.row -= 1;
                    self.col = line_len(self);
                }
            }
            key::RIGHT => {
                if self.col < line_len(self) {
                    let c = self.lines[self.row][self.col..].chars().next().unwrap();
                    self.col += c.len_utf8();
                } else if self.row + 1 < self.lines.len() {
                    self.row += 1;
                    self.col = 0;
                }
            }
            key::UP | key::DOWN | key::PAGEUP | key::PAGEDOWN => {
                let cc = char_index(&self.lines[self.row], self.col);
                let n = if code == key::PAGEUP || code == key::PAGEDOWN {
                    self.visible_rows()
                } else {
                    1
                };
                self.row = if code == key::UP || code == key::PAGEUP {
                    self.row.saturating_sub(n)
                } else {
                    (self.row + n).min(self.lines.len() - 1)
                };
                self.col = byte_index(&self.lines[self.row], cc);
            }
            key::HOME => {
                if ctrl {
                    self.row = 0;
                }
                self.col = 0;
            }
            key::END => {
                if ctrl {
                    self.row = self.lines.len() - 1;
                }
                self.col = line_len(self);
            }
            key::ENTER => {
                let rest = self.lines[self.row].split_off(self.col);
                let indent: String = self.lines[self.row]
                    .chars()
                    .take_while(|c| *c == ' ')
                    .collect();
                self.row += 1;
                self.col = indent.len();
                self.lines.insert(self.row, indent + &rest);
                self.edit();
            }
            key::BACKSPACE => {
                if self.col > 0 {
                    let l = &mut self.lines[self.row];
                    let p = l[..self.col]
                        .char_indices()
                        .next_back()
                        .map_or(0, |(i, _)| i);
                    l.replace_range(p..self.col, "");
                    self.col = p;
                    self.edit();
                } else if self.row > 0 {
                    let cur = self.lines.remove(self.row);
                    self.row -= 1;
                    self.col = self.lines[self.row].len();
                    self.lines[self.row].push_str(&cur);
                    self.edit();
                }
            }
            key::DELETE => {
                if self.col < line_len(self) {
                    let l = &mut self.lines[self.row];
                    let n = l[self.col..].chars().next().unwrap().len_utf8();
                    l.replace_range(self.col..self.col + n, "");
                    self.edit();
                } else if self.row + 1 < self.lines.len() {
                    let next = self.lines.remove(self.row + 1);
                    self.lines[self.row].push_str(&next);
                    self.edit();
                }
            }
            key::TAB => {
                let n = 4 - char_index(&self.lines[self.row], self.col) % 4;
                for _ in 0..n {
                    self.lines[self.row].insert(self.col, ' ');
                    self.col += 1;
                }
                self.edit();
            }
            _ if ctrl => match char::from_u32(ch).map(|c| c.to_ascii_lowercase()) {
                Some('s') => self.save(),
                Some('o') => {
                    self.path.focused = true;
                    self.text_focus = false;
                }
                Some('n') => {
                    self.lines = vec![String::new()];
                    self.path.set_text("");
                    self.row = 0;
                    self.col = 0;
                    self.modified = false;
                    self.update_title();
                }
                _ => {}
            },
            _ => match char::from_u32(ch) {
                Some(c) if c >= ' ' && c != '\x7f' => {
                    self.lines[self.row].insert(self.col, c);
                    self.col += c.len_utf8();
                    self.edit();
                }
                _ => {}
            },
        }
        self.clamp();
    }

    fn click(&mut self, x: i32, y: i32) {
        let t = self.text_rect();
        let row = self.top + ((y - t.y) / LH).max(0) as usize;
        self.row = row.min(self.lines.len() - 1);
        let cc = self.left + ((x - GUTTER - 4 + CW / 2) / CW).max(0) as usize;
        self.col = byte_index(&self.lines[self.row], cc);
        self.clamp();
    }

    fn draw(&mut self) {
        let (w, h) = (self.win.width as i32, self.win.height as i32);
        let t = self.text_rect();
        let vr = self.visible_rows();
        let (top, left, row, col) = (self.top, self.left, self.row, self.col);
        let cursor_cc = char_index(&self.lines[row], col);
        let status = format!(
            "{}    Line {}, column {}    {} lines",
            self.status,
            row + 1,
            cursor_cc + 1,
            self.lines.len()
        );
        let lines: Vec<String> = self.lines[top..(top + vr + 1).min(self.lines.len())].to_vec();
        let total = self.lines.len();
        let focus = self.text_focus;
        let mut c = self.win.canvas();
        c.fill_rect(Rect::new(0, 0, w, TOOLBAR), WINDOW_BG);
        c.fill_rect(Rect::new(0, TOOLBAR - 1, w, 1), BORDER);
        self.path.draw(&mut c);
        self.open.draw(&mut c);
        self.save.draw(&mut c);
        c.fill_rect(t, PANEL_BG);
        c.fill_rect(Rect::new(0, t.y, GUTTER, t.h), rgb(0xf0, 0xf2, 0xf5));
        let saved = c.push_clip(t);
        for (i, line) in lines.iter().enumerate() {
            let y = t.y + i as i32 * LH;
            let n = top + i;
            if n == row {
                c.fill_rect(
                    Rect::new(GUTTER, y, t.w - GUTTER, LH),
                    rgb(0xf3, 0xf7, 0xff),
                );
            }
            let num = format!("{:>4}", n + 1);
            c.text(MONO, 4, y, &num, if n == row { TEXT } else { TEXT_MUTED });
            let vis: String = line
                .chars()
                .skip(left)
                .take(((t.w - GUTTER) / CW + 1) as usize)
                .collect();
            c.text(MONO, GUTTER + 4, y, &vis, TEXT);
            if n == row && focus && cursor_cc >= left {
                let cx = GUTTER + 4 + (cursor_cc - left) as i32 * CW;
                c.fill_rect(Rect::new(cx, y, 2, LH), ACCENT);
            }
        }
        c.restore(saved);
        draw_scrollbar(&mut c, Rect::new(w - 12, t.y, 12, t.h), total, vr, top);
        let sb = Rect::new(0, h - STATUS, w, STATUS);
        c.fill_rect(sb, WINDOW_BG);
        c.fill_rect(Rect::new(0, sb.y, w, 1), BORDER);
        c.text_clipped(SANS, Rect::new(8, sb.y, w - 16, sb.h), &status, TEXT_MUTED);
        self.win.present_all();
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let Ok(mut d) = Display::connect() else {
        eprintln!("textpad: no window server");
        return 1;
    };
    let win = d
        .create_window(
            "Text Editor",
            -1,
            -1,
            560,
            440,
            flags::DECORATED | flags::RESIZABLE,
        )
        .unwrap();
    gui::apps::set_window_icon(&win, gui::apps::Icon::Editor);
    let mut e = Editor {
        win,
        lines: vec![String::new()],
        row: 0,
        col: 0,
        top: 0,
        left: 0,
        path: TextField::new(""),
        open: Button::new("Open"),
        save: Button::new("Save"),
        modified: false,
        status: String::from("Ctrl+S save · Ctrl+O open · Ctrl+N new"),
        text_focus: true,
    };
    e.save.primary = true;
    e.layout();
    if let Some(p) = env::args().get(1).cloned() {
        e.load(&p);
    } else {
        e.update_title();
    }
    e.draw();
    loop {
        d.wait(&[], -1);
        if d.closed() {
            return 0;
        }
        let mut redraw = false;
        while let Some(m) = d.next_event() {
            match &m {
                Msg::CloseRequest { .. } => return 0,
                Msg::Configure { w, h, .. } => {
                    let _ = e.win.resize(*w, *h);
                    e.layout();
                    e.clamp();
                    redraw = true;
                    continue;
                }
                _ => {}
            }
            let (open, r1) = e.open.event(&m);
            let (save, r2) = e.save.event(&m);
            redraw |= r1 || r2;
            if open {
                let p = e.path.text.clone();
                e.load(&p);
                redraw = true;
            }
            if save {
                e.save();
                redraw = true;
            }
            match e.path.event(&m) {
                FieldAction::Submit => {
                    let p = e.path.text.clone();
                    e.load(&p);
                    e.path.focused = false;
                    e.text_focus = true;
                    redraw = true;
                    continue;
                }
                FieldAction::None => {}
                _ => redraw = true,
            }
            match m {
                Msg::Pointer {
                    kind: pointer::DOWN,
                    button: button::LEFT,
                    x,
                    y,
                    ..
                } => {
                    if e.text_rect().contains(x, y) {
                        e.text_focus = true;
                        e.path.focused = false;
                        e.click(x, y);
                    } else if e.path.focused {
                        e.text_focus = false;
                    }
                    redraw = true;
                }
                Msg::Pointer {
                    kind: pointer::WHEEL,
                    wheel,
                    ..
                } => {
                    let max = e.lines.len().saturating_sub(e.visible_rows());
                    e.top = if wheel > 0 {
                        e.top.saturating_sub(3)
                    } else {
                        (e.top + 3).min(max)
                    };
                    redraw = true;
                }
                Msg::Key {
                    code,
                    state,
                    modifiers,
                    ch,
                    ..
                } if state != 0 && e.text_focus => {
                    e.key(code, modifiers, ch);
                    redraw = true;
                }
                Msg::Key {
                    code,
                    state,
                    modifiers,
                    ch,
                    ..
                } if state != 0 && modifiers & wsproto::modifiers::CTRL != 0 => {
                    if char::from_u32(ch) == Some('s') {
                        e.save();
                        redraw = true;
                    }
                    let _ = code;
                }
                _ => {}
            }
        }
        if redraw {
            e.draw();
        }
    }
}
