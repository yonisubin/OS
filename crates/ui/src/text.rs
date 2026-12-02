//! The text editing core shared by single- and multi-line fields and the
//! editors: cursor, selection, word movement, clipboard-friendly edits and
//! undo/redo.

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// A position: line index and byte offset in that line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub const fn new(line: usize, col: usize) -> Pos {
        Pos { line, col }
    }
}

/// What a key press did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Not handled.
    None,
    /// Cursor or selection moved.
    Moved,
    /// The text changed.
    Changed,
    /// Enter in a single-line buffer.
    Submit,
}

#[derive(Clone)]
struct Snapshot {
    lines: Vec<String>,
    cur: Pos,
}

#[derive(Clone)]
pub struct TextBuf {
    lines: Vec<String>,
    pub cur: Pos,
    /// Selection anchor (the other end is `cur`).
    pub anchor: Option<Pos>,
    pub multiline: bool,
    pub read_only: bool,
    /// Insert spaces for Tab (multi-line only).
    pub tab_width: usize,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Consecutive typing joins one undo step.
    typing: bool,
    /// Column to keep when moving up and down (in characters).
    goal: Option<usize>,
}

/// Key codes used here (Linux).
mod k {
    pub const BACKSPACE: u16 = 14;
    pub const TAB: u16 = 15;
    pub const ENTER: u16 = 28;
    pub const HOME: u16 = 102;
    pub const UP: u16 = 103;
    pub const PAGEUP: u16 = 104;
    pub const LEFT: u16 = 105;
    pub const RIGHT: u16 = 106;
    pub const END: u16 = 107;
    pub const DOWN: u16 = 108;
    pub const PAGEDOWN: u16 = 109;
    pub const DELETE: u16 = 111;
    pub const A: u16 = 30;
    pub const Z: u16 = 44;
    pub const Y: u16 = 21;
}

pub const SHIFT: u8 = 1;
pub const CTRL: u8 = 2;

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn char_count(s: &str, byte: usize) -> usize {
    s[..byte.min(s.len())].chars().count()
}

fn byte_at(s: &str, chars: usize) -> usize {
    s.char_indices().nth(chars).map_or(s.len(), |(i, _)| i)
}

impl TextBuf {
    pub fn new(multiline: bool) -> TextBuf {
        TextBuf {
            lines: vec![String::new()],
            cur: Pos::default(),
            anchor: None,
            multiline,
            read_only: false,
            tab_width: 4,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            goal: None,
        }
    }

    pub fn with_text(text: &str, multiline: bool) -> TextBuf {
        let mut t = TextBuf::new(multiline);
        t.set_text(text);
        t
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn line(&self, i: usize) -> &str {
        &self.lines[i]
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Replaces everything (clears undo history and selection; the cursor
    /// goes to the end).
    pub fn set_text(&mut self, text: &str) {
        let text = if self.multiline {
            text.replace("\r\n", "\n")
        } else {
            text.replace(['\r', '\n'], " ")
        };
        self.lines = text.split('\n').map(String::from).collect();
        let last = self.lines.len() - 1;
        self.cur = Pos::new(last, self.lines[last].len());
        self.anchor = None;
        self.undo.clear();
        self.redo.clear();
        self.typing = false;
    }

    pub fn is_empty(&self) -> bool {
        self.lines.len() == 1 && self.lines[0].is_empty()
    }

    /// Ordered selection, if non-empty.
    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        if a == self.cur {
            return None;
        }
        Some(if a < self.cur {
            (a, self.cur)
        } else {
            (self.cur, a)
        })
    }

    pub fn selected_text(&self) -> String {
        match self.selection() {
            Some((a, b)) => self.slice(a, b),
            None => String::new(),
        }
    }

    pub fn slice(&self, a: Pos, b: Pos) -> String {
        if a.line == b.line {
            return self.lines[a.line][a.col..b.col].to_string();
        }
        let mut s = String::from(&self.lines[a.line][a.col..]);
        for l in a.line + 1..b.line {
            s.push('\n');
            s.push_str(&self.lines[l]);
        }
        s.push('\n');
        s.push_str(&self.lines[b.line][..b.col]);
        s
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(Pos::new(0, 0));
        let last = self.lines.len() - 1;
        self.cur = Pos::new(last, self.lines[last].len());
    }

    /// Selects the word (or run of other characters) around `p`.
    pub fn select_word(&mut self, p: Pos) {
        let p = self.clamp(p);
        let l = &self.lines[p.line];
        let at = l[p.col..]
            .chars()
            .next()
            .or_else(|| l[..p.col].chars().next_back());
        let Some(c0) = at else {
            self.cur = p;
            self.anchor = None;
            return;
        };
        let w = is_word(c0);
        let mut s = p.col;
        for (i, c) in l[..p.col].char_indices().rev() {
            if is_word(c) != w || c.is_whitespace() != c0.is_whitespace() {
                break;
            }
            s = i;
        }
        let mut e = p.col;
        for (i, c) in l[p.col..].char_indices() {
            if is_word(c) != w || c.is_whitespace() != c0.is_whitespace() {
                break;
            }
            e = p.col + i + c.len_utf8();
        }
        self.anchor = Some(Pos::new(p.line, s));
        self.cur = Pos::new(p.line, e);
    }

    pub fn select_line(&mut self, line: usize) {
        let line = line.min(self.lines.len() - 1);
        self.anchor = Some(Pos::new(line, 0));
        self.cur = if line + 1 < self.lines.len() {
            Pos::new(line + 1, 0)
        } else {
            Pos::new(line, self.lines[line].len())
        };
    }

    /// Valid position nearest to `p`.
    pub fn clamp(&self, p: Pos) -> Pos {
        let line = p.line.min(self.lines.len() - 1);
        let l = &self.lines[line];
        let mut col = p.col.min(l.len());
        while !l.is_char_boundary(col) {
            col -= 1;
        }
        Pos::new(line, col)
    }

    /// Position from a line and a character column (for mouse clicks).
    pub fn pos_at(&self, line: usize, char_col: usize) -> Pos {
        let line = line.min(self.lines.len() - 1);
        Pos::new(line, byte_at(&self.lines[line], char_col))
    }

    pub fn char_col(&self, p: Pos) -> usize {
        char_count(&self.lines[p.line], p.col)
    }

    /// Moves the cursor; with `select`, extends the selection.
    pub fn move_to(&mut self, p: Pos, select: bool) {
        let p = self.clamp(p);
        if select {
            if self.anchor.is_none() {
                self.anchor = Some(self.cur);
            }
        } else {
            self.anchor = None;
        }
        self.cur = p;
        self.typing = false;
    }

    fn save(&mut self, typing: bool) {
        if typing && self.typing {
            return;
        }
        self.undo.push(Snapshot {
            lines: self.lines.clone(),
            cur: self.cur,
        });
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.typing = typing;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else {
            return false;
        };
        self.redo.push(Snapshot {
            lines: core::mem::replace(&mut self.lines, s.lines),
            cur: self.cur,
        });
        self.cur = self.clamp(s.cur);
        self.anchor = None;
        self.typing = false;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else {
            return false;
        };
        self.undo.push(Snapshot {
            lines: core::mem::replace(&mut self.lines, s.lines),
            cur: self.cur,
        });
        self.cur = self.clamp(s.cur);
        self.anchor = None;
        self.typing = false;
        true
    }

    fn remove_range(&mut self, a: Pos, b: Pos) {
        if a.line == b.line {
            self.lines[a.line].replace_range(a.col..b.col, "");
        } else {
            let tail = self.lines[b.line][b.col..].to_string();
            self.lines[a.line].truncate(a.col);
            self.lines[a.line].push_str(&tail);
            self.lines.drain(a.line + 1..=b.line);
        }
        self.cur = a;
        self.anchor = None;
    }

    /// Deletes the selection; returns whether there was one.
    pub fn delete_selection(&mut self) -> bool {
        if self.read_only {
            return false;
        }
        match self.selection() {
            Some((a, b)) => {
                self.save(false);
                self.remove_range(a, b);
                true
            }
            None => false,
        }
    }

    /// Inserts text at the cursor, replacing the selection.
    pub fn insert(&mut self, s: &str) {
        if self.read_only {
            return;
        }
        let typing = s.chars().count() == 1 && s != "\n" && self.selection().is_none();
        self.save(typing);
        if let Some((a, b)) = self.selection() {
            self.remove_range(a, b);
        }
        let s = if self.multiline {
            s.replace("\r\n", "\n")
        } else {
            s.replace(['\r', '\n'], " ")
        };
        let mut parts = s.split('\n');
        let first = parts.next().unwrap_or("");
        let rest: Vec<&str> = parts.collect();
        let Pos { line, col } = self.cur;
        if rest.is_empty() {
            self.lines[line].insert_str(col, first);
            self.cur.col += first.len();
        } else {
            let tail = self.lines[line].split_off(col);
            self.lines[line].push_str(first);
            for (i, p) in rest.iter().enumerate() {
                self.lines.insert(line + 1 + i, String::from(*p));
            }
            let last = line + rest.len();
            self.cur = Pos::new(last, self.lines[last].len());
            self.lines[last].push_str(&tail);
        }
        self.anchor = None;
        self.goal = None;
    }

    fn left(&self, p: Pos) -> Pos {
        if p.col > 0 {
            let l = &self.lines[p.line];
            Pos::new(
                p.line,
                l[..p.col].char_indices().next_back().map_or(0, |(i, _)| i),
            )
        } else if p.line > 0 {
            Pos::new(p.line - 1, self.lines[p.line - 1].len())
        } else {
            p
        }
    }

    fn right(&self, p: Pos) -> Pos {
        let l = &self.lines[p.line];
        if p.col < l.len() {
            Pos::new(
                p.line,
                p.col + l[p.col..].chars().next().unwrap().len_utf8(),
            )
        } else if p.line + 1 < self.lines.len() {
            Pos::new(p.line + 1, 0)
        } else {
            p
        }
    }

    fn word_left(&self, mut p: Pos) -> Pos {
        // Skip spaces, then a word.
        loop {
            let q = self.left(p);
            if q == p {
                return p;
            }
            let c = self.char_at(q);
            if c.is_some_and(|c| !c.is_whitespace()) || q.line != p.line {
                p = q;
                break;
            }
            p = q;
        }
        let w = self.char_at(p).is_some_and(is_word);
        loop {
            let q = self.left(p);
            if q == p || q.line != p.line {
                return p;
            }
            match self.char_at(q) {
                Some(c) if is_word(c) == w && !c.is_whitespace() => p = q,
                _ => return p,
            }
        }
    }

    fn word_right(&self, mut p: Pos) -> Pos {
        let w = self.char_at(p).is_some_and(is_word);
        if self.char_at(p).is_none() {
            return self.right(p);
        }
        while let Some(c) = self.char_at(p) {
            if is_word(c) != w || c.is_whitespace() {
                break;
            }
            p = self.right(p);
        }
        while let Some(c) = self.char_at(p) {
            if !c.is_whitespace() {
                break;
            }
            p = self.right(p);
        }
        p
    }

    fn char_at(&self, p: Pos) -> Option<char> {
        self.lines[p.line][p.col..].chars().next()
    }

    fn vertical(&mut self, delta: isize) -> Pos {
        let goal = *self.goal.get_or_insert(self.char_col(self.cur));
        let line =
            (self.cur.line as isize + delta).clamp(0, self.lines.len() as isize - 1) as usize;
        if line == self.cur.line {
            return if delta < 0 {
                Pos::new(line, 0)
            } else {
                Pos::new(line, self.lines[line].len())
            };
        }
        self.pos_at(line, goal)
    }

    /// Handles an editing key. `page` is the number of lines for Page Up/Down.
    pub fn key(&mut self, code: u16, ch: Option<char>, mods: u8, page: usize) -> Edit {
        let shift = mods & SHIFT != 0;
        let ctrl = mods & CTRL != 0;
        let keep_goal = matches!(code, k::UP | k::DOWN | k::PAGEUP | k::PAGEDOWN);
        let r = self.key_inner(code, ch, shift, ctrl, page);
        if !keep_goal {
            self.goal = None;
        }
        r
    }

    fn key_inner(
        &mut self,
        code: u16,
        ch: Option<char>,
        shift: bool,
        ctrl: bool,
        page: usize,
    ) -> Edit {
        match code {
            k::LEFT => {
                if !shift && self.selection().is_some() {
                    let (a, _) = self.selection().unwrap();
                    self.move_to(a, false);
                } else {
                    let p = if ctrl {
                        self.word_left(self.cur)
                    } else {
                        self.left(self.cur)
                    };
                    self.move_to(p, shift);
                }
                Edit::Moved
            }
            k::RIGHT => {
                if !shift && self.selection().is_some() {
                    let (_, b) = self.selection().unwrap();
                    self.move_to(b, false);
                } else {
                    let p = if ctrl {
                        self.word_right(self.cur)
                    } else {
                        self.right(self.cur)
                    };
                    self.move_to(p, shift);
                }
                Edit::Moved
            }
            k::UP | k::DOWN | k::PAGEUP | k::PAGEDOWN if self.multiline => {
                let n = if matches!(code, k::PAGEUP | k::PAGEDOWN) {
                    page.max(1) as isize
                } else {
                    1
                };
                let d = if matches!(code, k::UP | k::PAGEUP) {
                    -n
                } else {
                    n
                };
                let goal = self.goal;
                let p = self.vertical(d);
                self.move_to(p, shift);
                self.goal = goal.or(self.goal);
                Edit::Moved
            }
            k::HOME => {
                let p = if ctrl {
                    Pos::new(0, 0)
                } else {
                    // Smart home: first non-blank, then column 0.
                    let l = &self.lines[self.cur.line];
                    let ind = l.len() - l.trim_start().len();
                    Pos::new(self.cur.line, if self.cur.col == ind { 0 } else { ind })
                };
                self.move_to(p, shift);
                Edit::Moved
            }
            k::END => {
                let p = if ctrl {
                    let last = self.lines.len() - 1;
                    Pos::new(last, self.lines[last].len())
                } else {
                    Pos::new(self.cur.line, self.lines[self.cur.line].len())
                };
                self.move_to(p, shift);
                Edit::Moved
            }
            _ if self.read_only => {
                if ctrl && code == k::A {
                    self.select_all();
                    return Edit::Moved;
                }
                Edit::None
            }
            k::BACKSPACE => {
                if self.delete_selection() {
                    return Edit::Changed;
                }
                let to = if ctrl {
                    self.word_left(self.cur)
                } else {
                    self.left(self.cur)
                };
                if to == self.cur {
                    return Edit::None;
                }
                self.save(false);
                let cur = self.cur;
                self.remove_range(to, cur);
                Edit::Changed
            }
            k::DELETE => {
                if self.delete_selection() {
                    return Edit::Changed;
                }
                let to = if ctrl {
                    self.word_right(self.cur)
                } else {
                    self.right(self.cur)
                };
                if to == self.cur {
                    return Edit::None;
                }
                self.save(false);
                let cur = self.cur;
                self.remove_range(cur, to);
                Edit::Changed
            }
            k::ENTER => {
                if !self.multiline {
                    return Edit::Submit;
                }
                // Keep the indentation of the current line.
                let l = &self.lines[self.cur.line];
                let ind: String = l.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
                let ind = &ind[..ind.len().min(self.cur.col)];
                let mut s = String::from("\n");
                s.push_str(ind);
                self.insert(&s);
                Edit::Changed
            }
            k::TAB if self.multiline && !ctrl => {
                let n = self.tab_width - self.char_col(self.cur) % self.tab_width;
                let spaces: String = core::iter::repeat_n(' ', n).collect();
                self.insert(&spaces);
                Edit::Changed
            }
            k::A if ctrl => {
                self.select_all();
                Edit::Moved
            }
            k::Z if ctrl && shift => {
                if self.redo() {
                    Edit::Changed
                } else {
                    Edit::None
                }
            }
            k::Z if ctrl => {
                if self.undo() {
                    Edit::Changed
                } else {
                    Edit::None
                }
            }
            k::Y if ctrl => {
                if self.redo() {
                    Edit::Changed
                } else {
                    Edit::None
                }
            }
            _ => match ch {
                Some(c) if !ctrl && c >= ' ' && c != '\x7f' => {
                    let mut b = [0u8; 4];
                    self.insert(c.encode_utf8(&mut b));
                    Edit::Changed
                }
                _ => Edit::None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(t: &mut TextBuf, code: u16, mods: u8) -> Edit {
        t.key(code, None, mods, 10)
    }

    fn typ(t: &mut TextBuf, s: &str) {
        for c in s.chars() {
            t.key(0, Some(c), 0, 10);
        }
    }

    #[test]
    fn typing_moving_and_deleting() {
        let mut t = TextBuf::new(false);
        typ(&mut t, "hello world");
        assert_eq!(t.text(), "hello world");
        press(&mut t, k::LEFT, CTRL);
        assert_eq!(t.cur.col, 6);
        press(&mut t, k::BACKSPACE, CTRL);
        assert_eq!(t.text(), "world");
        press(&mut t, k::END, 0);
        press(&mut t, k::LEFT, SHIFT);
        press(&mut t, k::LEFT, SHIFT);
        assert_eq!(t.selected_text(), "ld");
        typ(&mut t, "!");
        assert_eq!(t.text(), "wor!");
        assert_eq!(press(&mut t, k::ENTER, 0), Edit::Submit);
        t.insert("a\nb");
        assert_eq!(t.text(), "wor!a b", "single line flattens newlines");
    }

    #[test]
    fn multiline_editing_and_indent() {
        let mut t = TextBuf::with_text("fn x() {", true);
        press(&mut t, k::ENTER, 0);
        typ(&mut t, "    a");
        press(&mut t, k::ENTER, 0);
        typ(&mut t, "b");
        assert_eq!(t.text(), "fn x() {\n    a\n    b");
        press(&mut t, k::UP, 0);
        assert_eq!(t.cur, Pos::new(1, 5));
        press(&mut t, k::HOME, 0);
        assert_eq!(t.cur.col, 4, "smart home goes to the first non-blank");
        press(&mut t, k::HOME, 0);
        assert_eq!(t.cur.col, 0);
        press(&mut t, k::HOME, CTRL | SHIFT);
        assert_eq!(t.selected_text(), "fn x() {\n");
        press(&mut t, k::DELETE, 0);
        assert_eq!(t.text(), "    a\n    b");
    }

    #[test]
    fn undo_redo_groups_typing() {
        let mut t = TextBuf::new(true);
        typ(&mut t, "abc");
        press(&mut t, k::ENTER, 0);
        typ(&mut t, "de");
        assert_eq!(t.text(), "abc\nde");
        press(&mut t, k::Z, CTRL);
        assert_eq!(t.text(), "abc\n");
        press(&mut t, k::Z, CTRL);
        press(&mut t, k::Z, CTRL);
        assert_eq!(t.text(), "");
        press(&mut t, k::Y, CTRL);
        assert_eq!(t.text(), "abc");
        press(&mut t, k::Z, CTRL | SHIFT);
        assert_eq!(t.text(), "abc\n");
    }

    #[test]
    fn words_lines_and_unicode() {
        let mut t = TextBuf::with_text("let héllo = 42;\nx", true);
        t.select_word(Pos::new(0, 5));
        assert_eq!(t.selected_text(), "héllo");
        t.select_line(0);
        assert_eq!(t.selected_text(), "let héllo = 42;\n");
        t.move_to(Pos::new(0, 0), false);
        press(&mut t, k::RIGHT, CTRL);
        assert_eq!(t.cur.col, 4);
        press(&mut t, k::RIGHT, 0);
        press(&mut t, k::RIGHT, 0);
        assert_eq!(t.cur.col, 7, "é is two bytes");
        assert_eq!(t.char_col(t.cur), 6);
        let p = t.pos_at(0, 6);
        assert_eq!(p.col, 7);
        let mut r = TextBuf::with_text("ro", true);
        r.read_only = true;
        typ(&mut r, "x");
        assert_eq!(r.text(), "ro");
    }
}
