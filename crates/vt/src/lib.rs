//! A terminal screen model driven by VT100/ANSI escape sequences (the
//! xterm subset that Rux32 programs use): cursor movement, erasing,
//! scrolling regions, insert/delete, SGR colours (16, 256 and RGB),
//! the alternate screen, and cursor position reports.
//!
//! Feed program output with [`Terminal::feed`]; draw from [`Terminal::cell`]
//! and the dirty-row flags; send [`Terminal::take_replies`] back to the
//! program.

#![no_std]

extern crate alloc;

use alloc::collections::VecDeque;
use alloc::vec;
use alloc::vec::Vec;

/// A colour: palette index (0–255) or RGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Default,
    Index(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attr {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub underline: bool,
    pub inverse: bool,
}

impl Default for Attr {
    fn default() -> Attr {
        Attr {
            fg: Color::Default,
            bg: Color::Default,
            bold: false,
            underline: false,
            inverse: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub attr: Attr,
}

impl Default for Cell {
    fn default() -> Cell {
        Cell {
            ch: ' ',
            attr: Attr::default(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Ground,
    Escape,
    Csi,
    Osc,
    OscEsc,
    Charset,
}

/// Lines kept above the screen.
pub const SCROLLBACK: usize = 1000;

pub struct Terminal {
    pub cols: usize,
    pub rows: usize,
    grid: Vec<Cell>,
    /// Saved main screen while the alternate screen is active.
    alt_saved: Option<(Vec<Cell>, usize, usize)>,
    pub scrollback: VecDeque<Vec<Cell>>,
    pub cx: usize,
    pub cy: usize,
    /// Pending wrap: the cursor is past the last column.
    wrap_next: bool,
    pub attr: Attr,
    top: usize,
    bottom: usize,
    saved: (usize, usize, Attr),
    pub cursor_visible: bool,
    autowrap: bool,
    /// Application cursor keys (DECCKM): arrows send ESC O x.
    pub app_cursor: bool,
    state: State,
    params: Vec<u32>,
    private: bool,
    utf8: Vec<u8>,
    replies: Vec<u8>,
    dirty: Vec<bool>,
    pub title: Option<alloc::string::String>,
    osc: Vec<u8>,
    pub bell: bool,
}

impl Terminal {
    pub fn new(cols: usize, rows: usize) -> Terminal {
        let (cols, rows) = (cols.max(2), rows.max(2));
        Terminal {
            cols,
            rows,
            grid: vec![Cell::default(); cols * rows],
            alt_saved: None,
            scrollback: VecDeque::new(),
            cx: 0,
            cy: 0,
            wrap_next: false,
            attr: Attr::default(),
            top: 0,
            bottom: rows - 1,
            saved: (0, 0, Attr::default()),
            cursor_visible: true,
            autowrap: true,
            app_cursor: false,
            state: State::Ground,
            params: Vec::new(),
            private: false,
            utf8: Vec::new(),
            replies: Vec::new(),
            dirty: vec![true; rows],
            title: None,
            osc: Vec::new(),
            bell: false,
        }
    }

    pub fn cell(&self, x: usize, y: usize) -> Cell {
        self.grid[y * self.cols + x]
    }

    /// The text of screen row `y` (trailing spaces removed).
    pub fn row_text(&self, y: usize) -> alloc::string::String {
        let s: alloc::string::String = (0..self.cols).map(|x| self.cell(x, y).ch).collect();
        alloc::string::String::from(s.trim_end())
    }

    pub fn is_dirty(&self, y: usize) -> bool {
        self.dirty[y]
    }

    pub fn clear_dirty(&mut self) {
        self.dirty.iter_mut().for_each(|d| *d = false);
    }

    pub fn mark_all_dirty(&mut self) {
        self.dirty.iter_mut().for_each(|d| *d = true);
    }

    /// Bytes the terminal answers with (cursor position reports).
    pub fn take_replies(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.replies)
    }

    pub fn alt_screen(&self) -> bool {
        self.alt_saved.is_some()
    }

    /// Resizes, keeping the bottom-left text and the cursor in view.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.max(2), rows.max(2));
        if (cols, rows) == (self.cols, self.rows) {
            return;
        }
        // Rows pushed off the top go to the scrollback.
        let shift = (self.cy + 1).saturating_sub(rows);
        let mut g = vec![Cell::default(); cols * rows];
        for y in 0..self.rows {
            let line = &self.grid[y * self.cols..(y + 1) * self.cols];
            if y < shift {
                if self.alt_saved.is_none() {
                    self.push_scrollback(line.to_vec());
                }
                continue;
            }
            let ny = y - shift;
            if ny >= rows {
                break;
            }
            for x in 0..cols.min(self.cols) {
                g[ny * cols + x] = line[x];
            }
        }
        self.grid = g;
        self.cols = cols;
        self.rows = rows;
        self.cy -= shift;
        self.cx = self.cx.min(cols - 1);
        self.top = 0;
        self.bottom = rows - 1;
        self.dirty = vec![true; rows];
        self.wrap_next = false;
        if let Some((saved, _, _)) = &mut self.alt_saved {
            *saved = vec![Cell::default(); cols * rows];
        }
    }

    fn push_scrollback(&mut self, line: Vec<Cell>) {
        if self.scrollback.len() >= SCROLLBACK {
            self.scrollback.pop_front();
        }
        self.scrollback.push_back(line);
    }

    fn blank(&self) -> Cell {
        Cell {
            ch: ' ',
            attr: Attr {
                bg: self.attr.bg,
                ..Attr::default()
            },
        }
    }

    fn scroll_up(&mut self, n: usize) {
        self.scroll_up_keep(n, true);
    }

    /// Scrolls the region up; lines leaving the top of the screen go to the
    /// scrollback when `keep` (not for deleted lines or the alt screen).
    fn scroll_up_keep(&mut self, n: usize, keep: bool) {
        let (t, b, c) = (self.top, self.bottom, self.cols);
        for _ in 0..n {
            if keep && t == 0 && self.alt_saved.is_none() {
                let line = self.grid[0..c].to_vec();
                self.push_scrollback(line);
            }
            self.grid.copy_within((t + 1) * c..(b + 1) * c, t * c);
            let blank = self.blank();
            self.grid[b * c..(b + 1) * c].fill(blank);
        }
        for y in t..=b {
            self.dirty[y] = true;
        }
    }

    fn scroll_down(&mut self, n: usize) {
        let (t, b, c) = (self.top, self.bottom, self.cols);
        for _ in 0..n {
            self.grid.copy_within(t * c..b * c, (t + 1) * c);
            let blank = self.blank();
            self.grid[t * c..(t + 1) * c].fill(blank);
        }
        for y in t..=b {
            self.dirty[y] = true;
        }
    }

    fn newline(&mut self) {
        if self.cy == self.bottom {
            self.scroll_up(1);
        } else if self.cy + 1 < self.rows {
            self.cy += 1;
        }
    }

    fn put(&mut self, ch: char) {
        if self.wrap_next {
            self.wrap_next = false;
            self.cx = 0;
            self.newline();
        }
        let i = self.cy * self.cols + self.cx;
        self.grid[i] = Cell {
            ch,
            attr: self.attr,
        };
        self.dirty[self.cy] = true;
        if self.cx + 1 >= self.cols {
            if self.autowrap {
                self.wrap_next = true;
            }
        } else {
            self.cx += 1;
        }
    }

    fn erase(&mut self, from: usize, to: usize) {
        let blank = self.blank();
        for i in from..to.min(self.grid.len()) {
            self.grid[i] = blank;
            self.dirty[i / self.cols] = true;
        }
    }

    pub fn feed(&mut self, data: &[u8]) {
        for &b in data {
            self.byte(b);
        }
    }

    fn byte(&mut self, b: u8) {
        match self.state {
            State::Ground => self.ground(b),
            State::Escape => self.escape(b),
            State::Csi => self.csi(b),
            State::Osc => match b {
                7 => self.end_osc(),
                0x1b => self.state = State::OscEsc,
                _ if self.osc.len() < 256 => self.osc.push(b),
                _ => {}
            },
            State::OscEsc => self.end_osc(),
            State::Charset => self.state = State::Ground,
        }
    }

    fn end_osc(&mut self) {
        self.state = State::Ground;
        let s = alloc::string::String::from_utf8_lossy(&self.osc).into_owned();
        self.osc.clear();
        if let Some(t) = s.strip_prefix("0;").or_else(|| s.strip_prefix("2;")) {
            self.title = Some(alloc::string::String::from(t));
        }
    }

    fn ground(&mut self, b: u8) {
        if !self.utf8.is_empty() || b >= 0x80 {
            if b & 0xc0 == 0x80 && !self.utf8.is_empty() {
                self.utf8.push(b);
            } else {
                self.utf8.clear();
                if b >= 0xc0 {
                    self.utf8.push(b);
                } else {
                    self.put('?');
                }
                return;
            }
            let need = match self.utf8[0] {
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                _ => 4,
            };
            if self.utf8.len() == need {
                let ch = core::str::from_utf8(&self.utf8)
                    .ok()
                    .and_then(|s| s.chars().next())
                    .unwrap_or('?');
                self.utf8.clear();
                self.put(ch);
            }
            return;
        }
        match b {
            0x1b => self.state = State::Escape,
            b'\r' => {
                self.cx = 0;
                self.wrap_next = false;
            }
            b'\n' | 0x0b | 0x0c => {
                self.wrap_next = false;
                self.newline();
            }
            8 => {
                self.wrap_next = false;
                self.cx = self.cx.saturating_sub(1);
            }
            b'\t' => {
                self.cx = ((self.cx / 8 + 1) * 8).min(self.cols - 1);
            }
            7 => self.bell = true,
            0x20..=0x7e => self.put(b as char),
            _ => {}
        }
    }

    fn escape(&mut self, b: u8) {
        self.state = State::Ground;
        match b {
            b'[' => {
                self.state = State::Csi;
                self.params.clear();
                self.params.push(0);
                self.private = false;
            }
            b']' => self.state = State::Osc,
            b'(' | b')' => self.state = State::Charset,
            b'7' => self.saved = (self.cx, self.cy, self.attr),
            b'8' => {
                (self.cx, self.cy, self.attr) = self.saved;
                self.wrap_next = false;
            }
            b'D' => self.newline(),
            b'E' => {
                self.cx = 0;
                self.newline();
            }
            b'M' => {
                if self.cy == self.top {
                    self.scroll_down(1);
                } else {
                    self.cy = self.cy.saturating_sub(1);
                }
            }
            b'c' => {
                let (c, r) = (self.cols, self.rows);
                *self = Terminal::new(c, r);
            }
            _ => {}
        }
    }

    fn param(&self, i: usize, default: u32) -> u32 {
        match self.params.get(i) {
            Some(&0) | None => default,
            Some(&v) => v,
        }
    }

    fn csi(&mut self, b: u8) {
        match b {
            b'0'..=b'9' => {
                let last = self.params.last_mut().unwrap();
                *last = last.saturating_mul(10).saturating_add((b - b'0') as u32);
                return;
            }
            b';' | b':' => {
                if self.params.len() < 16 {
                    self.params.push(0);
                }
                return;
            }
            b'?' | b'>' | b'=' => {
                self.private = true;
                return;
            }
            0x20..=0x2f => return, // intermediates
            _ => {}
        }
        self.state = State::Ground;
        let n = self.param(0, 1) as usize;
        let (rows, cols) = (self.rows, self.cols);
        if !matches!(b, b'm') {
            self.wrap_next = false;
        }
        match b {
            b'A' => {
                self.cy =
                    self.cy
                        .saturating_sub(n)
                        .max(if self.cy >= self.top { self.top } else { 0 })
            }
            b'B' | b'e' => {
                self.cy = (self.cy + n).min(if self.cy <= self.bottom {
                    self.bottom
                } else {
                    rows - 1
                })
            }
            b'C' | b'a' => self.cx = (self.cx + n).min(cols - 1),
            b'D' => self.cx = self.cx.saturating_sub(n),
            b'E' => {
                self.cy = (self.cy + n).min(rows - 1);
                self.cx = 0;
            }
            b'F' => {
                self.cy = self.cy.saturating_sub(n);
                self.cx = 0;
            }
            b'G' | b'`' => self.cx = (n - 1).min(cols - 1),
            b'd' => self.cy = (n - 1).min(rows - 1),
            b'H' | b'f' => {
                self.cy = (self.param(0, 1) as usize - 1).min(rows - 1);
                self.cx = (self.param(1, 1) as usize - 1).min(cols - 1);
            }
            b'J' => {
                let cur = self.cy * cols + self.cx;
                match self.param(0, 0) {
                    0 => self.erase(cur, rows * cols),
                    1 => self.erase(0, cur + 1),
                    2 | 3 => self.erase(0, rows * cols),
                    _ => {}
                }
            }
            b'K' => {
                let row = self.cy * cols;
                match self.param(0, 0) {
                    0 => self.erase(row + self.cx, row + cols),
                    1 => self.erase(row, row + self.cx + 1),
                    2 => self.erase(row, row + cols),
                    _ => {}
                }
            }
            b'X' => {
                let i = self.cy * cols + self.cx;
                self.erase(i, i + n.min(cols - self.cx));
            }
            b'P' => {
                let row = self.cy * cols;
                let n = n.min(cols - self.cx);
                self.grid
                    .copy_within(row + self.cx + n..row + cols, row + self.cx);
                self.erase(row + cols - n, row + cols);
            }
            b'@' => {
                let row = self.cy * cols;
                let n = n.min(cols - self.cx);
                self.grid
                    .copy_within(row + self.cx..row + cols - n, row + self.cx + n);
                self.erase(row + self.cx, row + self.cx + n);
            }
            b'L' | b'M' if self.cy >= self.top && self.cy <= self.bottom => {
                let saved = self.top;
                self.top = self.cy;
                let n = n.min(self.bottom - self.cy + 1);
                if b == b'L' {
                    self.scroll_down(n);
                } else {
                    self.scroll_up_keep(n, false);
                }
                self.top = saved;
            }
            b'S' => self.scroll_up(n),
            b'T' => self.scroll_down(n),
            b'r' => {
                let t = self.param(0, 1) as usize - 1;
                let bt = self.param(1, rows as u32) as usize - 1;
                if t < bt && bt < rows {
                    self.top = t;
                    self.bottom = bt;
                    self.cx = 0;
                    self.cy = 0;
                }
            }
            b's' => self.saved = (self.cx, self.cy, self.attr),
            b'u' => (self.cx, self.cy, self.attr) = self.saved,
            b'm' => self.sgr(),
            b'n' => match self.param(0, 0) {
                6 => {
                    let r = alloc::format!("\x1b[{};{}R", self.cy + 1, self.cx + 1);
                    self.replies.extend_from_slice(r.as_bytes());
                }
                5 => self.replies.extend_from_slice(b"\x1b[0n"),
                _ => {}
            },
            b'c' if !self.private => self.replies.extend_from_slice(b"\x1b[?1;2c"),
            b'h' | b'l' => {
                let on = b == b'h';
                if self.private {
                    for i in 0..self.params.len() {
                        match self.params[i] {
                            1 => self.app_cursor = on,
                            7 => self.autowrap = on,
                            25 => self.cursor_visible = on,
                            47 | 1047 | 1049 => self.set_alt(on),
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
        self.dirty[self.cy] = true;
    }

    fn set_alt(&mut self, on: bool) {
        if on && self.alt_saved.is_none() {
            let blank = vec![Cell::default(); self.cols * self.rows];
            let main = core::mem::replace(&mut self.grid, blank);
            self.alt_saved = Some((main, self.cx, self.cy));
        } else if !on {
            if let Some((main, x, y)) = self.alt_saved.take() {
                self.grid = main;
                self.cx = x.min(self.cols - 1);
                self.cy = y.min(self.rows - 1);
            }
        }
        self.top = 0;
        self.bottom = self.rows - 1;
        self.mark_all_dirty();
    }

    fn sgr(&mut self) {
        let p = self.params.clone();
        let mut i = 0;
        while i < p.len() {
            match p[i] {
                0 => self.attr = Attr::default(),
                1 => self.attr.bold = true,
                4 => self.attr.underline = true,
                7 => self.attr.inverse = true,
                22 => self.attr.bold = false,
                24 => self.attr.underline = false,
                27 => self.attr.inverse = false,
                v @ 30..=37 => self.attr.fg = Color::Index((v - 30) as u8),
                39 => self.attr.fg = Color::Default,
                v @ 40..=47 => self.attr.bg = Color::Index((v - 40) as u8),
                49 => self.attr.bg = Color::Default,
                v @ 90..=97 => self.attr.fg = Color::Index((v - 90 + 8) as u8),
                v @ 100..=107 => self.attr.bg = Color::Index((v - 100 + 8) as u8),
                v @ (38 | 48) => {
                    let c = match p.get(i + 1) {
                        Some(5) => {
                            let c = Color::Index(*p.get(i + 2).unwrap_or(&0) as u8);
                            i += 2;
                            c
                        }
                        Some(2) => {
                            let g = |k: usize| *p.get(i + k).unwrap_or(&0) as u8;
                            let c = Color::Rgb(g(2), g(3), g(4));
                            i += 4;
                            c
                        }
                        _ => Color::Default,
                    };
                    if v == 38 {
                        self.attr.fg = c;
                    } else {
                        self.attr.bg = c;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
}

/// The xterm palette as `0xRRGGBB`.
pub fn palette(i: u8) -> u32 {
    const BASE: [u32; 16] = [
        0x1e2228, 0xe5534b, 0x57ab5a, 0xc69026, 0x539bf5, 0xb083f0, 0x39c5cf, 0xc9d1d9, 0x636e7b,
        0xff7b72, 0x7ee787, 0xe3b341, 0x79c0ff, 0xd2a8ff, 0x56d4dd, 0xffffff,
    ];
    match i {
        0..=15 => BASE[i as usize],
        16..=231 => {
            let i = i - 16;
            let v = |c: u8| if c == 0 { 0 } else { 55 + 40 * c as u32 };
            v(i / 36) << 16 | v(i / 6 % 6) << 8 | v(i % 6)
        }
        _ => {
            let g = 8 + 10 * (i - 232) as u32;
            g << 16 | g << 8 | g
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(s: &str) -> Terminal {
        let mut t = Terminal::new(10, 4);
        t.feed(s.as_bytes());
        t
    }

    #[test]
    fn text_wraps_and_scrolls() {
        let t = term("hello\r\nworld 1234567890");
        assert_eq!(t.row_text(0), "hello");
        assert_eq!(t.row_text(1), "world 1234");
        assert_eq!(t.row_text(2), "567890");
        let t = term("1\n\r2\n\r3\n\r4\n\r5");
        assert_eq!(t.row_text(0), "2");
        assert_eq!(t.row_text(3), "5");
        assert_eq!(t.scrollback.len(), 1);
    }

    #[test]
    fn cursor_movement_and_erase() {
        let t = term("abcdef\x1b[3D\x1b[K");
        assert_eq!(t.row_text(0), "abc");
        let t = term("x\x1b[3;5HY");
        assert_eq!(t.cell(4, 2).ch, 'Y');
        let t = term("aaaa\r\nbbbb\x1b[1;2H\x1b[J");
        assert_eq!(t.row_text(0), "a");
        assert_eq!(t.row_text(1), "");
        let t = term("abcd\x1b[1;2H\x1b[P");
        assert_eq!(t.row_text(0), "acd");
        let t = term("abcd\x1b[1;2H\x1b[2@");
        assert_eq!(t.row_text(0), "a  bcd");
    }

    #[test]
    fn colours_and_reports() {
        let mut t = term("\x1b[1;31mR\x1b[0m\x1b[38;5;200mP\x1b[48;2;1;2;3mQ");
        assert_eq!(t.cell(0, 0).attr.fg, Color::Index(1));
        assert!(t.cell(0, 0).attr.bold);
        assert_eq!(t.cell(1, 0).attr.fg, Color::Index(200));
        assert!(!t.cell(1, 0).attr.bold);
        assert_eq!(t.cell(2, 0).attr.bg, Color::Rgb(1, 2, 3));
        t.feed(b"\x1b[2;3H\x1b[6n");
        assert_eq!(t.take_replies(), b"\x1b[2;3R");
    }

    #[test]
    fn scroll_region_and_alt_screen() {
        let mut t = term("1\r\n2\r\n3\r\n4");
        t.feed(b"\x1b[2;3r\x1b[3;1H\nX");
        assert_eq!(t.row_text(0), "1");
        assert_eq!(t.row_text(1), "3");
        assert_eq!(t.row_text(2), "X");
        assert_eq!(t.row_text(3), "4");
        t.feed(b"\x1b[r\x1b[?1049h\x1b[2JALT");
        assert!(t.alt_screen());
        assert_eq!(t.row_text(0), "ALT");
        t.feed(b"\x1b[?1049l");
        assert_eq!(t.row_text(0), "1");
    }

    #[test]
    fn utf8_title_and_resize() {
        let mut t = term("é→\x1b]0;my title\x07");
        assert_eq!(t.cell(0, 0).ch, 'é');
        assert_eq!(t.cell(1, 0).ch, '→');
        assert_eq!(t.title.as_deref(), Some("my title"));
        t.feed(b"\r\n1\r\n2\r\n3");
        t.resize(5, 2);
        assert_eq!(t.row_text(0), "2");
        assert_eq!(t.row_text(1), "3");
        assert_eq!((t.cx, t.cy), (1, 1));
        assert_eq!(palette(196), 0xff0000);
        let t = term("a\r\nb\r\nc\x1b[1;1H\x1b[M");
        assert_eq!((t.row_text(0).as_str(), t.row_text(1).as_str()), ("b", "c"));
        assert!(t.scrollback.is_empty(), "deleted lines are not kept");
        assert_eq!(palette(232), 0x080808);
    }
}
