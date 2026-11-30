//! Interactive line editor (Emacs-style keys, history, completion).
//!
//! Used by the shell and other interactive programs. The terminal is put in
//! raw mode while a line is edited. Appending at the end of the line only
//! echoes the typed character, so the output looks like ordinary terminal
//! echo; other edits redraw the line (which may span several rows).

use alloc::string::String;
use alloc::vec::Vec;
use ulib::fs;
use ulib::sys;
use ulib::term::{self, Key, RawMode};

/// Supplies completions: given the line and the cursor position, returns
/// the start of the word being completed and the candidate replacements.
pub type Completer<'a> = &'a mut dyn FnMut(&str, usize) -> (usize, Vec<String>);

pub struct Editor {
    pub history: Vec<String>,
    pub max_history: usize,
    kill: String,
}

/// Result of reading a line.
pub enum Read {
    Line(String),
    /// ^C: the line was abandoned.
    Interrupted,
    /// ^D on an empty line.
    Eof,
}

/// Display width of a prompt: ANSI sequences and `\x01`/`\x02` markers
/// take no space.
pub fn visible_width(s: &str) -> usize {
    let mut w = 0;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
            }
            '\x01' | '\x02' => {}
            '\n' => w = 0,
            c if (c as u32) < 0x20 => {}
            _ => w += 1,
        }
    }
    w
}

fn out(s: &str) {
    let _ = ulib::io::write_all(1, s.as_bytes());
}

struct State<'p> {
    prompt: &'p str,
    plen: usize,
    cols: usize,
    buf: Vec<char>,
    pos: usize,
    /// Cursor position at the last redraw, and the most rows ever used.
    oldpos: usize,
    maxrows: usize,
}

impl State<'_> {
    fn text(&self) -> String {
        self.buf.iter().collect()
    }

    /// Redraws the prompt and line (multi-row aware).
    fn refresh(&mut self) {
        let (plen, len, cols) = (self.plen, self.buf.len(), self.cols);
        let mut rows = (plen + len).div_ceil(cols).max(1);
        let rpos = (plen + self.oldpos + cols) / cols;
        let old_rows = self.maxrows;
        let mut s = String::new();
        if old_rows > rpos {
            s.push_str(&alloc::format!("\x1b[{}B", old_rows - rpos));
        }
        for _ in 1..old_rows {
            s.push_str("\r\x1b[K\x1b[1A");
        }
        s.push_str("\r\x1b[K");
        s.push_str(self.prompt);
        s.push_str(&self.text());
        if self.pos > 0 && self.pos == len && (plen + self.pos).is_multiple_of(cols) {
            s.push_str("\n\r");
            rows += 1;
        }
        self.maxrows = self.maxrows.max(rows);
        let rpos2 = (plen + self.pos + cols) / cols;
        if rows > rpos2 {
            s.push_str(&alloc::format!("\x1b[{}A", rows - rpos2));
        }
        s.push('\r');
        let col = (plen + self.pos) % cols;
        if col > 0 {
            s.push_str(&alloc::format!("\x1b[{col}C"));
        }
        self.oldpos = self.pos;
        out(&s);
    }

    fn insert(&mut self, c: char) {
        self.buf.insert(self.pos, c);
        self.pos += 1;
        let total = self.plen + self.buf.len();
        if self.pos == self.buf.len() && !total.is_multiple_of(self.cols) {
            // Fast path: plain echo.
            let mut b = [0u8; 4];
            out(c.encode_utf8(&mut b));
            self.oldpos = self.pos;
            self.maxrows = self.maxrows.max(total.div_ceil(self.cols));
        } else {
            self.refresh();
        }
    }

    fn set(&mut self, text: &str) {
        self.buf = text.chars().collect();
        self.pos = self.buf.len();
        self.refresh();
    }

    /// Moves the cursor below the edited text (before printing anything).
    fn finish(&mut self) {
        if self.pos != self.buf.len() {
            self.pos = self.buf.len();
            self.refresh();
        }
        let total = self.plen + self.buf.len();
        if self.buf.is_empty() || !total.is_multiple_of(self.cols) {
            out("\n");
        }
    }

    /// Forgets the on-screen layout (after the screen was cleared or text
    /// was printed below the line).
    fn reset_layout(&mut self) {
        self.oldpos = 0;
        self.maxrows = 1;
    }

    fn word_start(&self) -> usize {
        let mut i = self.pos;
        while i > 0 && self.buf[i - 1] == ' ' {
            i -= 1;
        }
        while i > 0 && self.buf[i - 1] != ' ' {
            i -= 1;
        }
        i
    }

    fn word_end(&self) -> usize {
        let mut i = self.pos;
        while i < self.buf.len() && self.buf[i] == ' ' {
            i += 1;
        }
        while i < self.buf.len() && self.buf[i] != ' ' {
            i += 1;
        }
        i
    }
}

fn common_prefix(items: &[String]) -> String {
    let Some(first) = items.first() else {
        return String::new();
    };
    let mut n = first.len();
    for it in &items[1..] {
        n = n.min(
            first
                .char_indices()
                .zip(it.chars())
                .take_while(|((_, a), b)| a == b)
                .last()
                .map_or(0, |((i, a), _)| i + a.len_utf8()),
        );
    }
    String::from(&first[..n])
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    pub fn new() -> Editor {
        Editor {
            history: Vec::new(),
            max_history: 1000,
            kill: String::new(),
        }
    }

    /// Loads history from a file (one entry per line).
    pub fn load_history(&mut self, path: &str) {
        if let Ok(s) = fs::read_to_string(path) {
            for l in s.lines().filter(|l| !l.is_empty()) {
                self.history.push(String::from(l));
            }
            let n = self.history.len().saturating_sub(self.max_history);
            self.history.drain(..n);
        }
    }

    /// Adds an entry (skipping blanks and immediate repeats); appends it to
    /// `file` if given.
    pub fn add_history(&mut self, line: &str, file: Option<&str>) {
        let line = line.trim_end_matches('\n');
        if line.trim().is_empty() || self.history.last().is_some_and(|l| l == line) {
            return;
        }
        if line.contains('\n') {
            return; // multi-line commands are not stored
        }
        self.history.push(String::from(line));
        if self.history.len() > self.max_history {
            self.history.remove(0);
        }
        if let Some(f) = file {
            if let Ok(fd) = fs::File::append(f) {
                let mut l = String::from(line);
                l.push('\n');
                let _ = fd.write_all(l.as_bytes());
            }
        }
    }

    /// Reads one line from the terminal on fd 0. Falls back to plain
    /// reading when stdin is not a terminal.
    pub fn read_line(&mut self, prompt: &str, complete: Option<Completer>) -> Read {
        let Ok(raw) = RawMode::enable(0, false) else {
            out(prompt);
            return plain_read();
        };
        out(prompt);
        let cols = term::size(1).1.max(10);
        let mut st = State {
            prompt,
            plen: visible_width(prompt.rsplit('\n').next().unwrap_or(prompt)),
            cols,
            buf: Vec::new(),
            pos: 0,
            oldpos: 0,
            maxrows: 1,
        };
        let mut complete = complete;
        let mut hist_idx = self.history.len();
        let mut saved_line = String::new();
        let mut last_tab = false;
        let r = loop {
            let k = term::read_key(0);
            let was_tab = last_tab;
            last_tab = false;
            match k {
                Key::Enter => {
                    st.finish();
                    break Read::Line(st.text());
                }
                Key::Eof => {
                    st.finish();
                    break Read::Eof;
                }
                Key::Ctrl('c') => {
                    st.pos = st.buf.len();
                    st.refresh();
                    out("^C");
                    st.finish();
                    break Read::Interrupted;
                }
                Key::Ctrl('d') => {
                    if st.buf.is_empty() {
                        st.finish();
                        break Read::Eof;
                    }
                    if st.pos < st.buf.len() {
                        st.buf.remove(st.pos);
                        st.refresh();
                    }
                }
                Key::Char(c) => st.insert(c),
                Key::Backspace | Key::Ctrl('h') => {
                    if st.pos > 0 {
                        st.pos -= 1;
                        st.buf.remove(st.pos);
                        st.refresh();
                    }
                }
                Key::Delete => {
                    if st.pos < st.buf.len() {
                        st.buf.remove(st.pos);
                        st.refresh();
                    }
                }
                Key::Left | Key::Ctrl('b') => {
                    if st.pos > 0 {
                        st.pos -= 1;
                        st.refresh();
                    }
                }
                Key::Right | Key::Ctrl('f') => {
                    if st.pos < st.buf.len() {
                        st.pos += 1;
                        st.refresh();
                    }
                }
                Key::Home | Key::Ctrl('a') => {
                    st.pos = 0;
                    st.refresh();
                }
                Key::End | Key::Ctrl('e') => {
                    st.pos = st.buf.len();
                    st.refresh();
                }
                Key::Alt('b') => {
                    st.pos = st.word_start();
                    st.refresh();
                }
                Key::Alt('f') => {
                    st.pos = st.word_end();
                    st.refresh();
                }
                Key::Alt('d') => {
                    let e = st.word_end();
                    self.kill = st.buf.drain(st.pos..e).collect();
                    st.refresh();
                }
                Key::Ctrl('k') => {
                    self.kill = st.buf.drain(st.pos..).collect();
                    st.refresh();
                }
                Key::Ctrl('u') => {
                    self.kill = st.buf.drain(..st.pos).collect();
                    st.pos = 0;
                    st.refresh();
                }
                Key::Ctrl('w') | Key::Alt('\x7f') => {
                    let s = st.word_start();
                    self.kill = st.buf.drain(s..st.pos).collect();
                    st.pos = s;
                    st.refresh();
                }
                Key::Ctrl('y') => {
                    for c in self.kill.chars() {
                        st.buf.insert(st.pos, c);
                        st.pos += 1;
                    }
                    st.refresh();
                }
                Key::Ctrl('t') => {
                    if st.pos > 0 && st.buf.len() > 1 {
                        let p = if st.pos == st.buf.len() {
                            st.pos - 1
                        } else {
                            st.pos
                        };
                        st.buf.swap(p - 1, p);
                        st.pos = p + 1;
                        st.refresh();
                    }
                }
                Key::Ctrl('l') => {
                    out("\x1b[H\x1b[2J");
                    st.reset_layout();
                    st.refresh();
                }
                Key::Up | Key::Ctrl('p') => {
                    if hist_idx > 0 {
                        if hist_idx == self.history.len() {
                            saved_line = st.text();
                        }
                        hist_idx -= 1;
                        let h = self.history[hist_idx].clone();
                        st.set(&h);
                    }
                }
                Key::Down | Key::Ctrl('n') => {
                    if hist_idx < self.history.len() {
                        hist_idx += 1;
                        let h = if hist_idx == self.history.len() {
                            saved_line.clone()
                        } else {
                            self.history[hist_idx].clone()
                        };
                        st.set(&h);
                    }
                }
                Key::Ctrl('r') => {
                    let (found, accept) = self.search(&mut st);
                    match found {
                        Some(f) => st.set(&f),
                        None => st.refresh(),
                    }
                    if accept {
                        st.finish();
                        break Read::Line(st.text());
                    }
                }
                Key::Tab => {
                    let Some(c) = complete.as_mut() else {
                        continue;
                    };
                    let line = st.text();
                    let bpos: usize = st.buf[..st.pos].iter().map(|c| c.len_utf8()).sum();
                    let (start, cands) = c(&line, bpos);
                    if cands.is_empty() {
                        out("\x07");
                        continue;
                    }
                    let word = &line[start..bpos];
                    let prefix = common_prefix(&cands);
                    if cands.len() == 1 || prefix.len() > word.len() {
                        let mut ins = prefix.clone();
                        if cands.len() == 1 && !ins.ends_with('/') {
                            ins.push(' ');
                        }
                        let cstart = line[..start].chars().count();
                        st.buf.drain(cstart..st.pos);
                        st.pos = cstart;
                        for ch in ins.chars() {
                            st.buf.insert(st.pos, ch);
                            st.pos += 1;
                        }
                        st.refresh();
                    } else if was_tab {
                        // Second Tab: list the candidates.
                        st.finish();
                        let w = cands.iter().map(|c| c.chars().count()).max().unwrap_or(1) + 2;
                        let per = (cols / w).max(1);
                        let mut s = String::new();
                        for (i, c) in cands.iter().enumerate() {
                            s.push_str(c);
                            if (i + 1) % per == 0 || i + 1 == cands.len() {
                                s.push('\n');
                            } else {
                                for _ in c.chars().count()..w {
                                    s.push(' ');
                                }
                            }
                        }
                        out(&s);
                        st.reset_layout();
                        st.refresh();
                    } else {
                        out("\x07");
                        last_tab = true;
                    }
                }
                _ => {}
            }
        };
        drop(raw);
        r
    }

    /// Incremental reverse history search (^R). Returns the chosen entry
    /// and whether Enter was pressed (run it immediately).
    fn search(&mut self, st: &mut State) -> (Option<String>, bool) {
        let mut query = String::new();
        let mut idx = self.history.len();
        let mut found: Option<usize> = None;
        loop {
            let shown = found.map_or("", |i| self.history[i].as_str());
            out(&alloc::format!(
                "\r\x1b[K(reverse-i-search)`{query}': {shown}"
            ));
            match term::read_key(0) {
                Key::Char(c) => {
                    query.push(c);
                    idx = self.history.len();
                }
                Key::Backspace => {
                    query.pop();
                    idx = self.history.len();
                }
                Key::Ctrl('r') => {
                    idx = found.unwrap_or(idx);
                }
                Key::Ctrl('g') | Key::Ctrl('c') | Key::Esc => {
                    out("\r\x1b[K");
                    st.reset_layout();
                    return (None, false);
                }
                k => {
                    out("\r\x1b[K");
                    st.reset_layout();
                    return (found.map(|i| self.history[i].clone()), k == Key::Enter);
                }
            }
            found = (0..idx)
                .rev()
                .find(|&i| !query.is_empty() && self.history[i].contains(query.as_str()));
        }
    }
}

/// Reads a line without editing (stdin is not a terminal).
fn plain_read() -> Read {
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    loop {
        match sys::read(0, &mut b) {
            Ok(1) => {
                if b[0] == b'\n' {
                    break;
                }
                line.push(b[0]);
            }
            Ok(_) => {
                if line.is_empty() {
                    return Read::Eof;
                }
                break;
            }
            Err(e) if e.0 == abi::errno::EINTR => return Read::Interrupted,
            Err(_) => return Read::Eof,
        }
    }
    Read::Line(String::from_utf8_lossy(&line).into_owned())
}
