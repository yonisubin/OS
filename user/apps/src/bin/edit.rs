//! edit (also `nano`): a simple full-screen text editor with on-screen
//! shortcuts. ^O save, ^X exit, ^W search, ^\ replace, ^K cut line,
//! ^U paste, ^C cursor position, ^_ or ^T go to line, ^A/^E line
//! start/end, ^Y/^V page up/down, ^G help. Arrows, Home/End, PgUp/PgDn,
//! Delete and Backspace work as usual.
#![no_std]
#![no_main]

use apps::textbuf::{self, col_of, index_at_col, render_line, Buffer};
use ulib::prelude::*;
use ulib::term::{self, ansi, Key};

struct Ed {
    buf: Buffer,
    x: usize,
    y: usize,
    want_col: usize,
    top: usize,
    left: usize,
    rows: usize,
    cols: usize,
    msg: String,
    cut: Vec<Vec<char>>,
    last_cut_line: Option<usize>,
    search: String,
}

const SHORTCUTS: [(&str, &str); 12] = [
    ("^G", "Help"),
    ("^O", "Save"),
    ("^W", "Search"),
    ("^K", "Cut"),
    ("^T", "Go To"),
    ("^C", "Where"),
    ("^X", "Exit"),
    ("^R", "Read"),
    ("^\\", "Replace"),
    ("^U", "Paste"),
    ("^A", "Home"),
    ("^E", "End"),
];

impl Ed {
    fn text_rows(&self) -> usize {
        self.rows.saturating_sub(4).max(1)
    }

    fn fix_scroll(&mut self) {
        let h = self.text_rows();
        if self.y < self.top {
            self.top = self.y;
        }
        if self.y >= self.top + h {
            self.top = self.y + 1 - h;
        }
        let c = col_of(&self.buf.lines[self.y], self.x);
        if c < self.left {
            self.left = c.saturating_sub(self.cols / 4);
        }
        if c >= self.left + self.cols {
            self.left = c + 1 - self.cols + self.cols / 4;
        }
    }

    fn draw(&mut self) {
        self.fix_scroll();
        let mut s = String::from(ansi::HIDE_CURSOR);
        s.push_str(&ansi::goto(0, 0));
        let name = if self.buf.path.is_empty() {
            "New Buffer"
        } else {
            &self.buf.path
        };
        let title = format!(
            "  Rux32 edit    {name}{}",
            if self.buf.modified {
                "  (modified)"
            } else {
                ""
            }
        );
        s.push_str(&format!(
            "{}{title:<w$}{}",
            ansi::REVERSE,
            ansi::RESET,
            w = self.cols
        ));
        let h = self.text_rows();
        for r in 0..h {
            s.push_str(&ansi::goto(r + 1, 0));
            s.push_str(ansi::CLEAR_LINE);
            if let Some(l) = self.buf.lines.get(self.top + r) {
                s.push_str(&render_line(l, self.left, self.cols, None));
            }
        }
        s.push_str(&ansi::goto(self.rows - 3, 0));
        s.push_str(ansi::CLEAR_LINE);
        if !self.msg.is_empty() {
            let m = format!("[ {} ]", self.msg);
            let pad = self.cols.saturating_sub(m.chars().count()) / 2;
            s.push_str(&format!("{:pad$}{}{m}{}", "", ansi::REVERSE, ansi::RESET));
        }
        // Two rows of shortcuts.
        let per = 6;
        let cell = (self.cols / per).max(8);
        for row in 0..2 {
            s.push_str(&ansi::goto(self.rows - 2 + row, 0));
            s.push_str(ansi::CLEAR_LINE);
            for (k, d) in SHORTCUTS.iter().skip(row * per).take(per) {
                let item = format!("{}{k}{} {d}", ansi::REVERSE, ansi::RESET);
                let vis = k.len() + 1 + d.len();
                s.push_str(&item);
                for _ in vis..cell {
                    s.push(' ');
                }
            }
        }
        let cy = self.y - self.top + 1;
        let cx = col_of(&self.buf.lines[self.y], self.x) - self.left;
        s.push_str(&ansi::goto(cy, cx));
        s.push_str(ansi::SHOW_CURSOR);
        let _ = io::write_all(1, s.as_bytes());
    }

    /// Reads a line in the message bar. `None` when cancelled.
    fn ask(&mut self, prompt: &str, init: &str) -> Option<String> {
        let mut s: Vec<char> = init.chars().collect();
        loop {
            let line = format!(
                "{}{}{prompt}{}{}",
                ansi::goto(self.rows - 3, 0),
                ansi::CLEAR_LINE,
                s.iter().collect::<String>(),
                ""
            );
            let _ = io::write_all(1, line.as_bytes());
            match term::read_key(0) {
                Key::Enter => return Some(s.into_iter().collect()),
                Key::Ctrl('c') | Key::Esc | Key::Ctrl('g') => {
                    self.msg = String::from("Cancelled");
                    return None;
                }
                Key::Backspace => {
                    s.pop();
                }
                Key::Char(c) => s.push(c),
                Key::Eof => return None,
                _ => {}
            }
        }
    }

    fn save(&mut self, ask_name: bool) -> bool {
        let name = if ask_name || self.buf.path.is_empty() {
            let cur = self.buf.path.clone();
            match self.ask("File Name to Write: ", &cur) {
                Some(n) if !n.is_empty() => n,
                _ => return false,
            }
        } else {
            self.buf.path.clone()
        };
        match self.buf.save(Some(&name)) {
            Ok((l, _)) => {
                self.buf.path = name;
                self.msg = format!("Wrote {l} line{}", if l == 1 { "" } else { "s" });
                true
            }
            Err(e) => {
                self.msg = format!("Error writing {e}");
                false
            }
        }
    }

    fn up(&mut self, n: usize) {
        self.y = self.y.saturating_sub(n);
        self.x = index_at_col(&self.buf.lines[self.y], self.want_col);
    }

    fn down(&mut self, n: usize) {
        self.y = (self.y + n).min(self.buf.lines.len() - 1);
        self.x = index_at_col(&self.buf.lines[self.y], self.want_col);
    }

    fn set_col(&mut self) {
        self.want_col = col_of(&self.buf.lines[self.y], self.x);
    }

    fn insert(&mut self, c: char) {
        self.buf.lines[self.y].insert(self.x, c);
        self.x += 1;
        self.buf.modified = true;
        self.set_col();
    }

    fn newline(&mut self) {
        let rest: Vec<char> = self.buf.lines[self.y].drain(self.x..).collect();
        // Keep the indentation of the current line.
        let indent: Vec<char> = self.buf.lines[self.y]
            .iter()
            .take_while(|c| **c == ' ' || **c == '\t')
            .copied()
            .collect();
        let mut new = indent.clone();
        new.extend(rest);
        self.buf.lines.insert(self.y + 1, new);
        self.y += 1;
        self.x = indent.len();
        self.buf.modified = true;
        self.set_col();
    }

    fn backspace(&mut self) {
        if self.x > 0 {
            self.x -= 1;
            self.buf.lines[self.y].remove(self.x);
        } else if self.y > 0 {
            let line = self.buf.lines.remove(self.y);
            self.y -= 1;
            self.x = self.buf.lines[self.y].len();
            self.buf.lines[self.y].extend(line);
        } else {
            return;
        }
        self.buf.modified = true;
        self.set_col();
    }

    fn delete(&mut self) {
        if self.x < self.buf.lines[self.y].len() {
            self.buf.lines[self.y].remove(self.x);
        } else if self.y + 1 < self.buf.lines.len() {
            let next = self.buf.lines.remove(self.y + 1);
            self.buf.lines[self.y].extend(next);
        } else {
            return;
        }
        self.buf.modified = true;
    }

    fn cut_line(&mut self) {
        if self.last_cut_line != Some(self.y) {
            self.cut.clear();
        }
        let l = self.buf.lines.remove(self.y);
        self.cut.push(l);
        if self.buf.lines.is_empty() {
            self.buf.lines.push(Vec::new());
        }
        self.y = self.y.min(self.buf.lines.len() - 1);
        self.x = 0;
        self.buf.modified = true;
        self.last_cut_line = Some(self.y);
    }

    fn paste(&mut self) {
        for (k, l) in self.cut.clone().into_iter().enumerate() {
            self.buf.lines.insert(self.y + k, l);
        }
        self.y += self.cut.len();
        self.y = self.y.min(self.buf.lines.len() - 1);
        self.x = 0;
        if !self.cut.is_empty() {
            self.buf.modified = true;
        }
    }

    fn find(&mut self) {
        let cur = self.search.clone();
        let Some(p) = self.ask(
            &format!(
                "Search{}: ",
                if cur.is_empty() {
                    String::new()
                } else {
                    format!(" [{cur}]")
                }
            ),
            "",
        ) else {
            return;
        };
        if !p.is_empty() {
            self.search = p;
        }
        let pat: Vec<char> = self.search.chars().collect();
        match textbuf::search(&self.buf, &pat, self.y, self.x, true) {
            Some((y, x)) => {
                if y < self.y || (y == self.y && x <= self.x) {
                    self.msg = String::from("Search Wrapped");
                }
                self.y = y;
                self.x = x;
                self.set_col();
            }
            None => self.msg = format!("\"{}\" not found", self.search),
        }
    }

    fn replace(&mut self) {
        let Some(from) = self.ask("Search (to replace): ", "") else {
            return;
        };
        if from.is_empty() {
            return;
        }
        let Some(to) = self.ask("Replace with: ", "") else {
            return;
        };
        let f: Vec<char> = from.chars().collect();
        let t: Vec<char> = to.chars().collect();
        let mut n = 0;
        for l in self.buf.lines.iter_mut() {
            let mut i = 0;
            while i + f.len() <= l.len() {
                if l[i..i + f.len()] == f[..] {
                    l.splice(i..i + f.len(), t.iter().copied());
                    i += t.len().max(1);
                    n += 1;
                } else {
                    i += 1;
                }
            }
        }
        if n > 0 {
            self.buf.modified = true;
        }
        self.x = self.x.min(self.buf.lines[self.y].len());
        self.msg = format!("Replaced {n} occurrence{}", if n == 1 { "" } else { "s" });
    }

    fn help(&mut self) {
        let text = "Rux32 edit: keys

  ^O  Save the file           ^X  Exit (asks to save changes)
  ^W  Search                  ^\\  Search and replace
  ^K  Cut the current line    ^U  Paste cut lines
  ^T  Go to line number       ^C  Show the cursor position
  ^A  Start of line           ^E  End of line
  ^Y  Page up                 ^V  Page down
  ^R  Insert another file     ^G  This help

Arrow keys, Home, End, PgUp, PgDn, Backspace and Delete also work.
On phones, use the Ctrl key in the bar, then the letter.

Press any key to return.";
        let mut s = String::from(ansi::CLEAR);
        s.push_str(&text.replace('\n', "\r\n"));
        let _ = io::write_all(1, s.as_bytes());
        let _ = term::read_key(0);
        let _ = io::write_all(1, ansi::CLEAR.as_bytes());
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut path = String::new();
    let mut line: usize = 1;
    for a in &args[1..] {
        if let Some(n) = a.strip_prefix('+') {
            line = n.parse().unwrap_or(1);
        } else {
            path = a.clone();
        }
    }
    let buf = match Buffer::load(&path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("edit: {e}");
            return 1;
        }
    };
    if !term::is_tty(0) {
        eprintln!("edit: standard input is not a terminal");
        return 1;
    }
    let Ok(guard) = term::RawMode::enable(0, false) else {
        return 1;
    };
    let (rows, cols) = term::size(1);
    let new_file = !path.is_empty() && !fs::exists(&path);
    let mut ed = Ed {
        y: (line.max(1) - 1).min(buf.lines.len() - 1),
        buf,
        x: 0,
        want_col: 0,
        top: 0,
        left: 0,
        rows: rows.max(6),
        cols: cols.max(20),
        msg: if new_file {
            String::from("New File")
        } else {
            String::new()
        },
        cut: Vec::new(),
        last_cut_line: None,
        search: String::new(),
    };
    if !new_file && !path.is_empty() {
        let n = ed.buf.lines.len();
        ed.msg = format!("Read {n} line{}", if n == 1 { "" } else { "s" });
    }
    let _ = io::write_all(1, format!("{}{}", ansi::ALT_SCREEN, ansi::CLEAR).as_bytes());
    loop {
        ed.draw();
        let k = term::read_key(0);
        if !matches!(k, Key::Ctrl('k')) {
            ed.last_cut_line = None;
        }
        if !matches!(k, Key::Ctrl('c')) {
            ed.msg.clear();
        }
        match k {
            Key::Ctrl('x') => {
                if ed.buf.modified {
                    let _ = io::write_all(
                        1,
                        format!(
                            "{}{}Save modified buffer? (Y)es (N)o ^C cancel ",
                            ansi::goto(ed.rows - 3, 0),
                            ansi::CLEAR_LINE
                        )
                        .as_bytes(),
                    );
                    match term::read_key(0) {
                        Key::Char('y') | Key::Char('Y') => {
                            if ed.save(true) {
                                break;
                            }
                        }
                        Key::Char('n') | Key::Char('N') => break,
                        _ => ed.msg = String::from("Cancelled"),
                    }
                } else {
                    break;
                }
            }
            Key::Ctrl('o') | Key::Ctrl('s') => {
                ed.save(true);
            }
            Key::Ctrl('w') => ed.find(),
            Key::Ctrl('\\') => ed.replace(),
            Key::Ctrl('k') => ed.cut_line(),
            Key::Ctrl('u') => ed.paste(),
            Key::Ctrl('g') => ed.help(),
            Key::Ctrl('c') => {
                let n = ed.buf.lines.len();
                ed.msg = format!(
                    "line {}/{n} ({}%), col {}",
                    ed.y + 1,
                    (ed.y + 1) * 100 / n,
                    ed.x + 1
                );
            }
            Key::Ctrl('t') | Key::Ctrl('_') => {
                if let Some(v) = ed.ask("Enter line number: ", "") {
                    if let Ok(n) = v.trim().parse::<usize>() {
                        ed.y = n.clamp(1, ed.buf.lines.len()) - 1;
                        ed.x = 0;
                        ed.set_col();
                    }
                }
            }
            Key::Ctrl('r') => {
                if let Some(f) = ed.ask("File to insert: ", "") {
                    match Buffer::load(&f) {
                        Ok(b) if fs::exists(&f) => {
                            let n = b.lines.len();
                            for (k, l) in b.lines.into_iter().enumerate() {
                                ed.buf.lines.insert(ed.y + 1 + k, l);
                            }
                            ed.buf.modified = true;
                            ed.msg = format!("Inserted {n} lines");
                        }
                        _ => ed.msg = format!("Cannot read {f}"),
                    }
                }
            }
            Key::Ctrl('a') | Key::Home => {
                ed.x = 0;
                ed.set_col();
            }
            Key::Ctrl('e') | Key::End => {
                ed.x = ed.buf.lines[ed.y].len();
                ed.set_col();
            }
            Key::Up | Key::Ctrl('p') => ed.up(1),
            Key::Down | Key::Ctrl('n') => ed.down(1),
            Key::Left | Key::Ctrl('b') => {
                if ed.x > 0 {
                    ed.x -= 1;
                } else if ed.y > 0 {
                    ed.y -= 1;
                    ed.x = ed.buf.lines[ed.y].len();
                }
                ed.set_col();
            }
            Key::Right | Key::Ctrl('f') => {
                if ed.x < ed.buf.lines[ed.y].len() {
                    ed.x += 1;
                } else if ed.y + 1 < ed.buf.lines.len() {
                    ed.y += 1;
                    ed.x = 0;
                }
                ed.set_col();
            }
            Key::PageUp | Key::Ctrl('y') => {
                let h = ed.text_rows();
                ed.up(h);
            }
            Key::PageDown | Key::Ctrl('v') => {
                let h = ed.text_rows();
                ed.down(h);
            }
            Key::Enter => ed.newline(),
            Key::Backspace | Key::Ctrl('h') => ed.backspace(),
            Key::Delete | Key::Ctrl('d') => ed.delete(),
            Key::Tab => ed.insert('\t'),
            Key::Char(c) => ed.insert(c),
            Key::Eof => break,
            _ => {}
        }
    }
    let _ = io::write_all(
        1,
        format!("{}{}{}", ansi::CLEAR, ansi::SHOW_CURSOR, ansi::MAIN_SCREEN).as_bytes(),
    );
    drop(guard);
    0
}
