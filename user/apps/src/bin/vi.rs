//! vi: a compact modal editor.
//!
//! Normal mode: h j k l (arrows), w b e, 0 ^ $, gg G, NG, H M L, Ctrl-F/B/D/U,
//! x X, dd D dw de d$ d0 dG dgg, cw cc C c$, yy yw y$ Y, p P, r, J, ~,
//! i a I A o O, u Ctrl-R, ., /pat ?pat n N, *, %, counts, ZZ ZQ.
//! Ex commands: :w [file] :q :q! :wq :x :e file :N :$ :s/a/b/[g]
//! :%s/a/b/[g] :N,Ms/a/b/ :set nu / nonu :r file.
#![no_std]
#![no_main]

use apps::textbuf::{self, col_of, index_at_col, render_line, Buffer};
use textkit::regex::Regex;
use ulib::prelude::*;
use ulib::term::{self, ansi, Key};

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Normal,
    Insert,
}

struct Vi {
    buf: Buffer,
    x: usize,
    y: usize,
    want: usize,
    top: usize,
    left: usize,
    rows: usize,
    cols: usize,
    mode: Mode,
    msg: String,
    reg: Vec<Vec<char>>,
    reg_lines: bool,
    undo: Vec<(Vec<Vec<char>>, usize, usize)>,
    redo: Vec<(Vec<Vec<char>>, usize, usize)>,
    search: String,
    search_back: bool,
    number: bool,
    last_change: Vec<Key>,
    recording: Option<Vec<Key>>,
    replay: Vec<Key>,
    quit: bool,
    /// The current command had an explicit count.
    count_given: bool,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if is_word(c) {
        1
    } else {
        2
    }
}

impl Vi {
    fn line(&self) -> &Vec<char> {
        &self.buf.lines[self.y]
    }

    fn text_rows(&self) -> usize {
        self.rows.saturating_sub(1).max(1)
    }

    fn gutter(&self) -> usize {
        if self.number {
            8
        } else {
            0
        }
    }

    fn clamp(&mut self) {
        self.y = self.y.min(self.buf.lines.len() - 1);
        let len = self.line().len();
        let max = if self.mode == Mode::Insert {
            len
        } else {
            len.saturating_sub(1)
        };
        self.x = self.x.min(max);
    }

    fn set_want(&mut self) {
        self.want = col_of(self.line(), self.x);
    }

    fn snapshot(&mut self) {
        self.undo.push((self.buf.lines.clone(), self.y, self.x));
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.buf.modified = true;
    }

    fn draw(&mut self) {
        let h = self.text_rows();
        if self.y < self.top {
            self.top = self.y;
        }
        if self.y >= self.top + h {
            self.top = self.y + 1 - h;
        }
        let width = self.cols - self.gutter();
        let c = col_of(self.line(), self.x);
        if c < self.left {
            self.left = c;
        }
        if c >= self.left + width {
            self.left = c + 1 - width;
        }
        let mut s = String::from(ansi::HIDE_CURSOR);
        for r in 0..h {
            s.push_str(&ansi::goto(r, 0));
            s.push_str(ansi::CLEAR_LINE);
            match self.buf.lines.get(self.top + r) {
                Some(l) => {
                    if self.number {
                        s.push_str(&format!("{:>7} ", self.top + r + 1));
                    }
                    s.push_str(&render_line(l, self.left, width, None));
                }
                None => s.push('~'),
            }
        }
        s.push_str(&ansi::goto(self.rows - 1, 0));
        s.push_str(ansi::CLEAR_LINE);
        let status = if !self.msg.is_empty() {
            self.msg.clone()
        } else if self.mode == Mode::Insert {
            String::from("-- INSERT --")
        } else {
            String::new()
        };
        let pos = format!("{},{}", self.y + 1, self.x + 1);
        let pad = self
            .cols
            .saturating_sub(status.chars().count() + pos.len() + 1);
        s.push_str(&format!("{status}{:pad$}{pos}", ""));
        let cx = col_of(self.line(), self.x) - self.left + self.gutter();
        s.push_str(&ansi::goto(self.y - self.top, cx));
        s.push_str(ansi::SHOW_CURSOR);
        let _ = io::write_all(1, s.as_bytes());
    }

    fn key(&mut self) -> Key {
        let k = if self.replay.is_empty() {
            term::read_key(0)
        } else {
            self.replay.remove(0)
        };
        if let Some(r) = self.recording.as_mut() {
            r.push(k);
        }
        k
    }

    /// Reads a command line after `:` `/` or `?`.
    fn read_cmd(&mut self, first: char) -> Option<String> {
        let mut s = String::new();
        loop {
            let _ = io::write_all(
                1,
                format!(
                    "{}{}{first}{s}",
                    ansi::goto(self.rows - 1, 0),
                    ansi::CLEAR_LINE
                )
                .as_bytes(),
            );
            match self.key() {
                Key::Enter => return Some(s),
                Key::Esc | Key::Ctrl('c') => return None,
                Key::Backspace => {
                    s.pop()?;
                }
                Key::Char(c) => s.push(c),
                Key::Tab => s.push('\t'),
                Key::Eof => return None,
                _ => {}
            }
        }
    }

    // ---- motions ----

    fn word_fwd(&self, y: usize, x: usize, end: bool) -> (usize, usize) {
        let (mut y, mut x) = (y, x);
        let lines = &self.buf.lines;
        let at = |y: usize, x: usize| lines[y].get(x).copied().unwrap_or('\n');
        if end {
            // move at least one, skip spaces, then to the end of the word
            loop {
                if x + 1 < lines[y].len() {
                    x += 1;
                } else if y + 1 < lines.len() {
                    y += 1;
                    x = 0;
                } else {
                    return (y, x);
                }
                if !at(y, x).is_whitespace() && at(y, x) != '\n' {
                    break;
                }
            }
            let c = class(at(y, x));
            while x + 1 < lines[y].len() && class(at(y, x + 1)) == c {
                x += 1;
            }
            return (y, x);
        }
        let c = class(at(y, x));
        while x < lines[y].len() && class(at(y, x)) == c && c != 0 {
            x += 1;
        }
        loop {
            while x < lines[y].len() && at(y, x).is_whitespace() {
                x += 1;
            }
            if x < lines[y].len() || y + 1 >= lines.len() {
                return (y, x);
            }
            y += 1;
            x = 0;
            if lines[y].is_empty() {
                return (y, 0);
            }
        }
    }

    fn word_back(&self, y: usize, x: usize) -> (usize, usize) {
        let (mut y, mut x) = (y, x);
        let lines = &self.buf.lines;
        loop {
            if x == 0 {
                if y == 0 {
                    return (0, 0);
                }
                y -= 1;
                x = lines[y].len();
                if x == 0 {
                    return (y, 0);
                }
            }
            x -= 1;
            if !lines[y][x].is_whitespace() {
                break;
            }
        }
        let c = class(lines[y][x]);
        while x > 0 && class(lines[y][x - 1]) == c {
            x -= 1;
        }
        (y, x)
    }

    fn match_pair(&self) -> Option<(usize, usize)> {
        let pairs = [('(', ')'), ('[', ']'), ('{', '}')];
        let line = self.line();
        let start = (self.x..line.len())
            .find(|&i| pairs.iter().any(|(a, b)| line[i] == *a || line[i] == *b))?;
        let c = line[start];
        let (open, close, fwd) = pairs.iter().find_map(|&(a, b)| {
            if c == a {
                Some((a, b, true))
            } else if c == b {
                Some((a, b, false))
            } else {
                None
            }
        })?;
        let (mut y, mut x) = (self.y, start);
        let mut depth = 0i32;
        loop {
            let ch = self.buf.lines[y].get(x).copied();
            if ch == Some(open) {
                depth += if fwd { 1 } else { -1 };
            } else if ch == Some(close) {
                depth += if fwd { -1 } else { 1 };
            }
            if depth == 0 {
                return Some((y, x));
            }
            if fwd {
                x += 1;
                while x >= self.buf.lines[y].len() {
                    y += 1;
                    x = 0;
                    if y >= self.buf.lines.len() {
                        return None;
                    }
                    if !self.buf.lines[y].is_empty() {
                        break;
                    }
                }
            } else {
                while x == 0 {
                    if y == 0 {
                        return None;
                    }
                    y -= 1;
                    x = self.buf.lines[y].len();
                }
                x -= 1;
            }
        }
    }

    /// Applies a motion; returns the target and whether it is linewise.
    fn motion(&mut self, k: Key, count: usize) -> Option<((usize, usize), bool, bool)> {
        // (target, linewise, inclusive)
        let (y, x) = (self.y, self.x);
        let n = self.buf.lines.len();
        Some(match k {
            Key::Char('h') | Key::Left | Key::Backspace => {
                ((y, x.saturating_sub(count)), false, false)
            }
            Key::Char('l') | Key::Right | Key::Char(' ') => {
                ((y, (x + count).min(self.line().len())), false, false)
            }
            Key::Char('j') | Key::Down | Key::Ctrl('n') => {
                (((y + count).min(n - 1), x), true, true)
            }
            Key::Char('k') | Key::Up | Key::Ctrl('p') => ((y.saturating_sub(count), x), true, true),
            Key::Char('0') | Key::Home => ((y, 0), false, false),
            Key::Char('^') => (
                (
                    y,
                    self.line()
                        .iter()
                        .position(|c| !c.is_whitespace())
                        .unwrap_or(0),
                ),
                false,
                false,
            ),
            Key::Char('$') | Key::End => ((y, self.line().len().saturating_sub(1)), false, true),
            Key::Char('w') | Key::Char('W') => {
                let mut p = (y, x);
                for _ in 0..count {
                    p = self.word_fwd(p.0, p.1, false);
                }
                (p, false, false)
            }
            Key::Char('e') | Key::Char('E') => {
                let mut p = (y, x);
                for _ in 0..count {
                    p = self.word_fwd(p.0, p.1, true);
                }
                (p, false, true)
            }
            Key::Char('b') | Key::Char('B') => {
                let mut p = (y, x);
                for _ in 0..count {
                    p = self.word_back(p.0, p.1);
                }
                (p, false, false)
            }
            Key::Char('G') => (
                (
                    (if count > 0 && self.count_given {
                        count
                    } else {
                        n
                    })
                    .clamp(1, n)
                        - 1,
                    0,
                ),
                true,
                true,
            ),
            Key::Char('%') => (self.match_pair()?, false, true),
            Key::Char('H') => ((self.top, 0), true, true),
            Key::Char('L') => (
                ((self.top + self.text_rows() - 1).min(n - 1), 0),
                true,
                true,
            ),
            Key::Char('M') => (
                ((self.top + self.text_rows() / 2).min(n - 1), 0),
                true,
                true,
            ),
            Key::Char('g') => match self.key() {
                Key::Char('g') => (
                    (
                        (if self.count_given { count } else { 1 }).clamp(1, n) - 1,
                        0,
                    ),
                    true,
                    true,
                ),
                _ => return None,
            },
            Key::Char('n') | Key::Char('N') => {
                let back = (k == Key::Char('N')) != self.search_back;
                let p = self.find(back)?;
                (p, false, false)
            }
            _ => return None,
        })
    }

    fn find(&mut self, back: bool) -> Option<(usize, usize)> {
        if self.search.is_empty() {
            self.msg = String::from("No previous search");
            return None;
        }
        let Ok(re) = Regex::new(&self.search, false, false) else {
            self.msg = format!("Bad pattern: {}", self.search);
            return None;
        };
        let n = self.buf.lines.len();
        let try_line = |l: &[char], from: usize, to: usize, rev: bool| -> Option<usize> {
            let mut hits = Vec::new();
            let mut p = 0;
            while p <= l.len() {
                match re.find_at(l, p) {
                    Some((a, b)) => {
                        if a >= from && a <= to {
                            hits.push(a);
                        }
                        p = if b > a { b } else { a + 1 };
                    }
                    None => break,
                }
            }
            if rev {
                hits.last().copied()
            } else {
                hits.first().copied()
            }
        };
        if !back {
            if let Some(i) = try_line(&self.buf.lines[self.y], self.x + 1, usize::MAX, false) {
                return Some((self.y, i));
            }
            for k in 1..=n {
                let ly = (self.y + k) % n;
                if let Some(i) = try_line(&self.buf.lines[ly], 0, usize::MAX, false) {
                    if ly <= self.y {
                        self.msg = String::from("search hit BOTTOM, continuing at TOP");
                    }
                    return Some((ly, i));
                }
            }
        } else {
            if self.x > 0 {
                if let Some(i) = try_line(&self.buf.lines[self.y], 0, self.x - 1, true) {
                    return Some((self.y, i));
                }
            }
            for k in 1..=n {
                let ly = (self.y + n - k) % n;
                if let Some(i) = try_line(&self.buf.lines[ly], 0, usize::MAX, true) {
                    return Some((ly, i));
                }
            }
        }
        self.msg = format!("Pattern not found: {}", self.search);
        None
    }

    // ---- editing ----

    /// Deletes (and yanks) between the cursor and `to`.
    fn delete_range(
        &mut self,
        to: (usize, usize),
        linewise: bool,
        inclusive: bool,
        yank_only: bool,
    ) {
        let a = (self.y, self.x).min(to);
        let b = (self.y, self.x).max(to);
        if linewise {
            let lines: Vec<Vec<char>> = self.buf.lines[a.0..=b.0].to_vec();
            self.reg = lines;
            self.reg_lines = true;
            if yank_only {
                self.msg = format!("{} lines yanked", b.0 - a.0 + 1);
                return;
            }
            self.snapshot();
            self.buf.lines.drain(a.0..=b.0);
            if self.buf.lines.is_empty() {
                self.buf.lines.push(Vec::new());
            }
            self.y = a.0.min(self.buf.lines.len() - 1);
            self.x = 0;
            return;
        }
        let end = if inclusive { b.1 + 1 } else { b.1 };
        let mut text: Vec<Vec<char>> = Vec::new();
        if a.0 == b.0 {
            let e = end.min(self.buf.lines[a.0].len());
            text.push(self.buf.lines[a.0][a.1.min(e)..e].to_vec());
        } else {
            text.push(self.buf.lines[a.0][a.1..].to_vec());
            for l in &self.buf.lines[a.0 + 1..b.0] {
                text.push(l.clone());
            }
            let e = end.min(self.buf.lines[b.0].len());
            text.push(self.buf.lines[b.0][..e].to_vec());
        }
        self.reg = text;
        self.reg_lines = false;
        if yank_only {
            return;
        }
        self.snapshot();
        let e = end.min(self.buf.lines[b.0].len());
        let tail: Vec<char> = self.buf.lines[b.0][e..].to_vec();
        self.buf.lines[a.0].truncate(a.1);
        self.buf.lines[a.0].extend(tail);
        if b.0 > a.0 {
            self.buf.lines.drain(a.0 + 1..=b.0);
        }
        self.y = a.0;
        self.x = a.1;
    }

    fn put(&mut self, before: bool) {
        if self.reg.is_empty() {
            return;
        }
        self.snapshot();
        if self.reg_lines {
            let at = if before { self.y } else { self.y + 1 };
            for (k, l) in self.reg.clone().into_iter().enumerate() {
                self.buf.lines.insert(at + k, l);
            }
            self.y = at;
            self.x = 0;
            return;
        }
        let at = if before || self.line().is_empty() {
            self.x
        } else {
            self.x + 1
        };
        let at = at.min(self.line().len());
        let tail: Vec<char> = self.buf.lines[self.y].split_off(at);
        let reg = self.reg.clone();
        self.buf.lines[self.y].extend(reg[0].iter());
        if reg.len() == 1 {
            self.x = at + reg[0].len().saturating_sub(1);
            self.buf.lines[self.y].extend(tail);
        } else {
            for (k, l) in reg[1..].iter().enumerate() {
                self.buf.lines.insert(self.y + 1 + k, l.clone());
            }
            let last = self.y + reg.len() - 1;
            self.buf.lines[last].extend(tail);
            self.x = at;
        }
    }

    fn insert_mode(&mut self) {
        self.mode = Mode::Insert;
        loop {
            self.clamp();
            self.draw();
            let k = self.key();
            match k {
                Key::Esc | Key::Ctrl('c') | Key::Ctrl('[') => break,
                Key::Char(c) => {
                    let x = self.x;
                    self.buf.lines[self.y].insert(x, c);
                    self.x += 1;
                    self.buf.modified = true;
                }
                Key::Tab => {
                    let x = self.x;
                    self.buf.lines[self.y].insert(x, '\t');
                    self.x += 1;
                    self.buf.modified = true;
                }
                Key::Enter => {
                    let rest: Vec<char> = self.buf.lines[self.y].split_off(self.x);
                    let indent: Vec<char> = self
                        .line()
                        .iter()
                        .take_while(|c| **c == ' ' || **c == '\t')
                        .copied()
                        .collect();
                    let mut nl = indent.clone();
                    nl.extend(rest);
                    self.buf.lines.insert(self.y + 1, nl);
                    self.y += 1;
                    self.x = indent.len();
                    self.buf.modified = true;
                }
                Key::Backspace | Key::Ctrl('h') => {
                    if self.x > 0 {
                        self.x -= 1;
                        let x = self.x;
                        self.buf.lines[self.y].remove(x);
                    } else if self.y > 0 {
                        let l = self.buf.lines.remove(self.y);
                        self.y -= 1;
                        self.x = self.line().len();
                        self.buf.lines[self.y].extend(l);
                    }
                    self.buf.modified = true;
                }
                Key::Delete => {
                    if self.x < self.line().len() {
                        let x = self.x;
                        self.buf.lines[self.y].remove(x);
                    }
                }
                Key::Ctrl('w') => {
                    let (_, b) = self.word_back(self.y, self.x);
                    let x = self.x;
                    self.buf.lines[self.y].drain(b..x);
                    self.x = b;
                }
                Key::Left => self.x = self.x.saturating_sub(1),
                Key::Right => self.x += 1,
                Key::Up => self.y = self.y.saturating_sub(1),
                Key::Down => self.y += 1,
                Key::Home => self.x = 0,
                Key::End => self.x = self.line().len(),
                Key::Eof => break,
                _ => {}
            }
        }
        self.mode = Mode::Normal;
        self.x = self.x.saturating_sub(1);
        self.clamp();
        self.set_want();
    }

    fn ex(&mut self, cmd: &str) {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return;
        }
        // :N
        if let Ok(n) = cmd.parse::<usize>() {
            self.y = n.clamp(1, self.buf.lines.len()) - 1;
            self.x = 0;
            return;
        }
        if cmd == "$" {
            self.y = self.buf.lines.len() - 1;
            return;
        }
        // Ranges for :s.
        let (range, rest) = if let Some(r) = cmd.strip_prefix('%') {
            (Some((0, self.buf.lines.len() - 1)), r)
        } else if let Some(i) = cmd.find('s').filter(|&i| {
            i > 0
                && cmd[..i]
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == ',' || c == '.' || c == '$')
        }) {
            let parse = |t: &str| -> usize {
                match t {
                    "." => self.y,
                    "$" => self.buf.lines.len() - 1,
                    _ => t.parse::<usize>().unwrap_or(1).max(1) - 1,
                }
            };
            let r = &cmd[..i];
            let (a, b) = match r.split_once(',') {
                Some((a, b)) => (parse(a), parse(b)),
                None => (parse(r), parse(r)),
            };
            (Some((a, b.min(self.buf.lines.len() - 1))), &cmd[i..])
        } else {
            (None, cmd)
        };
        if let Some(body) = rest
            .strip_prefix('s')
            .filter(|b| !b.is_empty() && !b.starts_with(|c: char| c.is_alphanumeric()))
        {
            let d = body.chars().next().unwrap();
            let parts: Vec<&str> = body[d.len_utf8()..].splitn(3, d).collect();
            if parts.len() < 2 {
                self.msg = String::from("Bad substitute");
                return;
            }
            let pat = if parts[0].is_empty() {
                self.search.clone()
            } else {
                String::from(parts[0])
            };
            let global = parts.get(2).is_some_and(|f| f.contains('g'));
            let icase = parts.get(2).is_some_and(|f| f.contains('i'));
            let Ok(re) = Regex::new(&pat, false, icase) else {
                self.msg = format!("Bad pattern: {pat}");
                return;
            };
            let (a, b) = range.unwrap_or((self.y, self.y));
            self.snapshot();
            let mut count = 0;
            for l in a..=b {
                let s: String = self.buf.lines[l].iter().collect();
                let (new, changed) = re.replace(&s, parts[1], global, 1);
                if changed {
                    count += 1;
                    let mut nl: Vec<Vec<char>> =
                        new.split('\n').map(|p| p.chars().collect()).collect();
                    self.buf.lines[l] = nl.remove(0);
                    for (k, extra) in nl.into_iter().enumerate() {
                        self.buf.lines.insert(l + 1 + k, extra);
                    }
                }
            }
            if count == 0 {
                self.undo.pop();
                self.msg = format!("Pattern not found: {pat}");
            } else {
                self.msg = format!("{count} substitution{}", if count == 1 { "" } else { "s" });
            }
            return;
        }
        let (word, arg) = match cmd.split_once(' ') {
            Some((w, a)) => (w, a.trim()),
            None => (cmd, ""),
        };
        match word {
            "w" | "w!" | "wq" | "x" | "wq!" | "x!" => {
                if word.starts_with('x') && !self.buf.modified {
                    self.quit = true;
                    return;
                }
                let target = if arg.is_empty() { None } else { Some(arg) };
                match self.buf.save(target) {
                    Ok((l, b)) => {
                        let name = target.unwrap_or(&self.buf.path);
                        self.msg = format!("\"{name}\" {l}L, {b}B written");
                        if word != "w" && word != "w!" {
                            self.quit = true;
                        }
                    }
                    Err(e) => self.msg = e,
                }
            }
            "q" => {
                if self.buf.modified {
                    self.msg = String::from("No write since last change (add ! to override)");
                } else {
                    self.quit = true;
                }
            }
            "q!" | "qa!" => self.quit = true,
            "e" | "e!" => {
                if self.buf.modified && word == "e" {
                    self.msg = String::from("No write since last change (add ! to override)");
                    return;
                }
                let p = if arg.is_empty() {
                    self.buf.path.clone()
                } else {
                    String::from(arg)
                };
                match Buffer::load(&p) {
                    Ok(b) => {
                        self.buf = b;
                        self.y = 0;
                        self.x = 0;
                        self.undo.clear();
                        self.msg = format!("\"{p}\" {}L", self.buf.lines.len());
                    }
                    Err(e) => self.msg = e,
                }
            }
            "r" => match fs::read_to_string(arg) {
                Ok(t) => {
                    self.snapshot();
                    for (k, l) in t.lines().enumerate() {
                        self.buf.lines.insert(self.y + 1 + k, l.chars().collect());
                    }
                }
                Err(e) => self.msg = format!("{arg}: {e}"),
            },
            "set" | "se" => match arg {
                "nu" | "number" => self.number = true,
                "nonu" | "nonumber" => self.number = false,
                _ => self.msg = format!("Unknown option: {arg}"),
            },
            "help" | "h" => {
                self.msg =
                    String::from("i insert  :w save  :q quit  :wq save+quit  :q! discard  u undo");
            }
            _ => self.msg = format!("Not an editor command: {cmd}"),
        }
    }

    /// Handles one normal-mode command (with an optional count).
    fn normal(&mut self) {
        let mut count = 0usize;
        let mut k = self.key();
        while let Key::Char(d @ '0'..='9') = k {
            if d == '0' && count == 0 {
                break;
            }
            count = count * 10 + (d as usize - '0' as usize);
            k = self.key();
        }
        self.count_given = count > 0;
        let n = count.max(1);
        self.msg.clear();
        let start_recording = matches!(
            k,
            Key::Char(
                'x' | 'X'
                    | 'd'
                    | 'D'
                    | 'c'
                    | 'C'
                    | 's'
                    | 'S'
                    | 'p'
                    | 'P'
                    | 'r'
                    | 'J'
                    | '~'
                    | 'i'
                    | 'a'
                    | 'I'
                    | 'A'
                    | 'o'
                    | 'O'
            )
        );
        if start_recording && self.replay.is_empty() {
            self.recording = Some(vec![k]);
            if count > 0 {
                // Keep counts in the recorded command.
                let mut c: Vec<Key> = format!("{count}").chars().map(Key::Char).collect();
                c.push(k);
                self.recording = Some(c);
            }
        }
        match k {
            Key::Char('i') => {
                self.snapshot();
                self.insert_mode();
            }
            Key::Char('a') => {
                self.snapshot();
                if !self.line().is_empty() {
                    self.x += 1;
                }
                self.mode = Mode::Insert;
                self.insert_mode();
            }
            Key::Char('I') => {
                self.snapshot();
                self.x = self
                    .line()
                    .iter()
                    .position(|c| !c.is_whitespace())
                    .unwrap_or(0);
                self.insert_mode();
            }
            Key::Char('A') => {
                self.snapshot();
                self.mode = Mode::Insert;
                self.x = self.line().len();
                self.insert_mode();
            }
            Key::Char(c @ ('o' | 'O')) => {
                self.snapshot();
                let indent: Vec<char> = self
                    .line()
                    .iter()
                    .take_while(|c| **c == ' ' || **c == '\t')
                    .copied()
                    .collect();
                let at = if c == 'o' { self.y + 1 } else { self.y };
                self.buf.lines.insert(at, indent.clone());
                self.y = at;
                self.mode = Mode::Insert;
                self.x = indent.len();
                self.insert_mode();
            }
            Key::Char('x') | Key::Delete => {
                if !self.line().is_empty() {
                    let to = (self.y, (self.x + n).min(self.line().len()));
                    self.delete_range(to, false, false, false);
                    self.clamp();
                }
            }
            Key::Char('X') => {
                if self.x > 0 {
                    let to = (self.y, self.x.saturating_sub(n));
                    self.delete_range(to, false, false, false);
                }
            }
            Key::Char('s') => {
                if !self.line().is_empty() {
                    let to = (self.y, (self.x + n).min(self.line().len()));
                    self.delete_range(to, false, false, false);
                }
                self.insert_mode();
            }
            Key::Char('S') => {
                self.snapshot();
                self.buf.lines[self.y].clear();
                self.x = 0;
                self.insert_mode();
            }
            Key::Char('D') | Key::Char('C') => {
                let len = self.line().len();
                if self.x < len {
                    let to = (self.y, len);
                    self.delete_range(to, false, false, false);
                }
                if k == Key::Char('C') {
                    self.mode = Mode::Insert;
                    self.insert_mode();
                } else {
                    self.clamp();
                }
            }
            Key::Char(op @ ('d' | 'c' | 'y')) => {
                let m = self.key();
                if m == Key::Char(op) {
                    // dd cc yy: whole lines
                    let to = ((self.y + n - 1).min(self.buf.lines.len() - 1), 0);
                    if op == 'c' {
                        self.snapshot();
                        let indent: Vec<char> = self
                            .line()
                            .iter()
                            .take_while(|c| c.is_whitespace())
                            .copied()
                            .collect();
                        self.buf.lines.drain(self.y..=to.0);
                        self.buf.lines.insert(self.y, indent.clone());
                        self.x = indent.len();
                        self.insert_mode();
                    } else {
                        self.delete_range(to, true, true, op == 'y');
                        if op == 'y' {
                            self.msg = String::new();
                        }
                        self.clamp();
                    }
                } else {
                    let m = if op == 'c' && m == Key::Char('w') {
                        Key::Char('e')
                    } else {
                        m
                    };
                    if let Some((to, linewise, incl)) = self.motion(m, n) {
                        let (sy, sx) = (self.y, self.x);
                        self.delete_range(to, linewise, incl, op == 'y');
                        if op == 'y' {
                            self.y = sy.min(to.0);
                            self.x = if (sy, sx) < to { sx } else { to.1 };
                        }
                        if op == 'c' {
                            self.mode = Mode::Insert;
                            self.insert_mode();
                        } else {
                            self.clamp();
                        }
                    }
                }
            }
            Key::Char('Y') => {
                let to = ((self.y + n - 1).min(self.buf.lines.len() - 1), 0);
                self.delete_range(to, true, true, true);
            }
            Key::Char('p') => {
                for _ in 0..n {
                    self.put(false);
                }
            }
            Key::Char('P') => {
                for _ in 0..n {
                    self.put(true);
                }
            }
            Key::Char('r') => {
                if let Key::Char(c) = self.key() {
                    if self.x + n <= self.line().len() {
                        self.snapshot();
                        for i in 0..n {
                            let x = self.x + i;
                            self.buf.lines[self.y][x] = c;
                        }
                    }
                }
            }
            Key::Char('~') => {
                if !self.line().is_empty() {
                    self.snapshot();
                    for _ in 0..n {
                        if self.x >= self.line().len() {
                            break;
                        }
                        let c = self.buf.lines[self.y][self.x];
                        let t = if c.is_uppercase() {
                            c.to_lowercase().next().unwrap()
                        } else {
                            c.to_uppercase().next().unwrap()
                        };
                        let x = self.x;
                        self.buf.lines[self.y][x] = t;
                        self.x += 1;
                    }
                    self.clamp();
                }
            }
            Key::Char('J') => {
                if self.y + 1 < self.buf.lines.len() {
                    self.snapshot();
                    for _ in 0..n.max(1) {
                        if self.y + 1 >= self.buf.lines.len() {
                            break;
                        }
                        let next: Vec<char> = self.buf.lines.remove(self.y + 1);
                        let next: Vec<char> =
                            next.into_iter().skip_while(|c| c.is_whitespace()).collect();
                        let l = &mut self.buf.lines[self.y];
                        while l.last() == Some(&' ') {
                            l.pop();
                        }
                        self.x = l.len();
                        if !next.is_empty() {
                            l.push(' ');
                        }
                        l.extend(next);
                    }
                }
            }
            Key::Char('u') => match self.undo.pop() {
                Some((lines, y, x)) => {
                    self.redo.push((
                        core::mem::replace(&mut self.buf.lines, lines),
                        self.y,
                        self.x,
                    ));
                    self.y = y;
                    self.x = x;
                    self.clamp();
                }
                None => self.msg = String::from("Already at oldest change"),
            },
            Key::Ctrl('r') => match self.redo.pop() {
                Some((lines, y, x)) => {
                    self.undo.push((
                        core::mem::replace(&mut self.buf.lines, lines),
                        self.y,
                        self.x,
                    ));
                    self.y = y;
                    self.x = x;
                    self.clamp();
                }
                None => self.msg = String::from("Already at newest change"),
            },
            Key::Char('.') => {
                self.replay = self.last_change.clone();
                for _ in 1..n {
                    self.replay.extend(self.last_change.clone());
                }
            }
            Key::Char(c @ ('/' | '?')) => {
                if let Some(p) = self.read_cmd(c) {
                    if !p.is_empty() {
                        self.search = p;
                    }
                    self.search_back = c == '?';
                    if let Some((y, x)) = self.find(self.search_back) {
                        self.y = y;
                        self.x = x;
                        self.set_want();
                    }
                }
            }
            Key::Char('*') | Key::Char('#') => {
                let l = self.line().clone();
                let (mut a, mut b) = (self.x, self.x);
                while a > 0 && is_word(l[a - 1]) {
                    a -= 1;
                }
                while b < l.len() && is_word(l[b]) {
                    b += 1;
                }
                if b > a {
                    let w: String = l[a..b].iter().collect();
                    self.search = format!("\\<{w}\\>");
                    self.search_back = k == Key::Char('#');
                    if let Some((y, x)) = self.find(self.search_back) {
                        self.y = y;
                        self.x = x;
                    }
                }
            }
            Key::Char(':') => {
                if let Some(c) = self.read_cmd(':') {
                    self.ex(&c);
                    self.clamp();
                }
            }
            Key::Char('Z') => match self.key() {
                Key::Char('Z') => self.ex("x"),
                Key::Char('Q') => self.quit = true,
                _ => {}
            },
            Key::Ctrl('f') | Key::PageDown => {
                let h = self.text_rows();
                self.y = (self.y + h * n).min(self.buf.lines.len() - 1);
                self.top = self.y;
            }
            Key::Ctrl('b') | Key::PageUp => {
                let h = self.text_rows();
                self.y = self.y.saturating_sub(h * n);
                self.top = self.top.saturating_sub(h * n);
            }
            Key::Ctrl('d') => {
                self.y = (self.y + self.text_rows() / 2).min(self.buf.lines.len() - 1)
            }
            Key::Ctrl('u') => self.y = self.y.saturating_sub(self.text_rows() / 2),
            Key::Ctrl('g') => {
                let n = self.buf.lines.len();
                self.msg = format!(
                    "\"{}\"{} {n} lines --{}%--",
                    self.buf.path,
                    if self.buf.modified { " [Modified]" } else { "" },
                    (self.y + 1) * 100 / n
                );
            }
            Key::Ctrl('l') => {
                let _ = io::write_all(1, ansi::CLEAR.as_bytes());
            }
            Key::Esc => {}
            m => {
                if let Some(((y, x), linewise, _)) = self.motion(m, n) {
                    self.y = y;
                    if linewise
                        && matches!(
                            m,
                            Key::Char('j' | 'k')
                                | Key::Up
                                | Key::Down
                                | Key::Ctrl('n')
                                | Key::Ctrl('p')
                        )
                    {
                        self.x = index_at_col(&self.buf.lines[y], self.want);
                    } else {
                        self.x = x;
                        if matches!(m, Key::Char('G' | 'H' | 'L' | 'M' | 'g')) {
                            self.x = self
                                .line()
                                .iter()
                                .position(|c| !c.is_whitespace())
                                .unwrap_or(0);
                        }
                        self.set_want();
                    }
                    if matches!(m, Key::Char('$') | Key::End) {
                        self.want = usize::MAX;
                    }
                    self.clamp();
                }
            }
        }
        if let Some(r) = self.recording.take() {
            if self.replay.is_empty() {
                self.last_change = r;
            }
        }
    }
}

// count_given is part of Vi but declared via this helper to keep the
// struct literal in main short.
impl Vi {
    #[allow(clippy::new_ret_no_self)]
    fn new(buf: Buffer, rows: usize, cols: usize) -> Vi {
        Vi {
            buf,
            x: 0,
            y: 0,
            want: 0,
            top: 0,
            left: 0,
            rows,
            cols,
            mode: Mode::Normal,
            msg: String::new(),
            reg: Vec::new(),
            reg_lines: false,
            undo: Vec::new(),
            redo: Vec::new(),
            search: String::new(),
            search_back: false,
            number: false,
            last_change: Vec::new(),
            recording: None,
            replay: Vec::new(),
            quit: false,
            count_given: false,
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut path = String::new();
    let mut goto: Option<usize> = None;
    let readonly = env::program_name() == "view";
    for a in &args[1..] {
        if let Some(n) = a.strip_prefix('+') {
            goto = Some(n.parse().unwrap_or(usize::MAX));
        } else {
            path = a.clone();
        }
    }
    let buf = match Buffer::load(&path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("vi: {e}");
            return 1;
        }
    };
    if !term::is_tty(0) {
        eprintln!("vi: standard input is not a terminal");
        return 1;
    }
    let Ok(guard) = term::RawMode::enable(0, false) else {
        return 1;
    };
    let (rows, cols) = term::size(1);
    let mut vi = Vi::new(buf, rows.max(3), cols.max(20));
    if let Some(g) = goto {
        vi.y = g.max(1).min(vi.buf.lines.len()) - 1;
    }
    vi.msg = if path.is_empty() {
        String::from("[No Name]")
    } else if fs::exists(&path) {
        format!(
            "\"{path}\" {}L{}",
            vi.buf.lines.len(),
            if readonly { " [readonly]" } else { "" }
        )
    } else {
        format!("\"{path}\" [New File]")
    };
    let _ = io::write_all(1, format!("{}{}", ansi::ALT_SCREEN, ansi::CLEAR).as_bytes());
    while !vi.quit {
        vi.clamp();
        vi.draw();
        vi.normal();
        let _ = textbuf::TAB;
    }
    let _ = io::write_all(
        1,
        format!("{}{}{}", ansi::CLEAR, ansi::SHOW_CURSOR, ansi::MAIN_SCREEN).as_bytes(),
    );
    drop(guard);
    0
}
