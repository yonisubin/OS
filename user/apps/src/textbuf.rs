//! Text buffer and screen drawing shared by the editors (`edit`, `vi`).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use ulib::fs;
use ulib::term::ansi;

pub const TAB: usize = 8;

/// A file being edited: lines of characters.
#[derive(Clone)]
pub struct Buffer {
    pub lines: Vec<Vec<char>>,
    pub path: String,
    pub modified: bool,
    /// The file ended without a newline.
    pub no_eol: bool,
}

impl Buffer {
    pub fn empty(path: &str) -> Buffer {
        Buffer {
            lines: alloc::vec![Vec::new()],
            path: String::from(path),
            modified: false,
            no_eol: false,
        }
    }

    /// Loads `path`; a missing file gives an empty buffer.
    pub fn load(path: &str) -> Result<Buffer, String> {
        match fs::read(path) {
            Ok(d) => {
                let text = String::from_utf8_lossy(&d);
                let mut lines: Vec<Vec<char>> =
                    text.split('\n').map(|l| l.chars().collect()).collect();
                let no_eol = !d.is_empty() && !d.ends_with(b"\n");
                if d.ends_with(b"\n") {
                    lines.pop();
                }
                if lines.is_empty() {
                    lines.push(Vec::new());
                }
                Ok(Buffer {
                    lines,
                    path: String::from(path),
                    modified: false,
                    no_eol,
                })
            }
            Err(e) if e.0 == abi::errno::ENOENT => Ok(Buffer::empty(path)),
            Err(e) => Err(format!("{path}: {e}")),
        }
    }

    pub fn text(&self) -> String {
        let mut s = String::new();
        for (i, l) in self.lines.iter().enumerate() {
            s.extend(l.iter());
            if i + 1 < self.lines.len() || !self.no_eol {
                s.push('\n');
            }
        }
        if self.lines.len() == 1 && self.lines[0].is_empty() {
            return String::new();
        }
        s
    }

    /// Writes the buffer to `path` (or its own path). Returns the number
    /// of lines and bytes written.
    pub fn save(&mut self, path: Option<&str>) -> Result<(usize, usize), String> {
        let p = String::from(path.unwrap_or(&self.path));
        if p.is_empty() {
            return Err(String::from("no file name"));
        }
        let t = self.text();
        fs::write(&p, t.as_bytes()).map_err(|e| format!("{p}: {e}"))?;
        if path.is_some() && self.path.is_empty() {
            self.path = p;
        }
        self.modified = false;
        Ok((self.lines.len(), t.len()))
    }
}

/// Display column of character index `x` in `line` (tabs expanded).
pub fn col_of(line: &[char], x: usize) -> usize {
    let mut c = 0;
    for &ch in line.iter().take(x) {
        c += if ch == '\t' { TAB - c % TAB } else { 1 };
    }
    c
}

/// Character index at display column `col` (or the line end).
pub fn index_at_col(line: &[char], col: usize) -> usize {
    let mut c = 0;
    for (i, &ch) in line.iter().enumerate() {
        let w = if ch == '\t' { TAB - c % TAB } else { 1 };
        if c + w > col {
            return i;
        }
        c += w;
    }
    line.len()
}

/// Renders a line for display: tabs expanded, control characters shown
/// as `^X`, horizontally scrolled by `left` columns, cut at `width`.
pub fn render_line(
    line: &[char],
    left: usize,
    width: usize,
    highlight: Option<(usize, usize)>,
) -> String {
    let mut out = String::new();
    let mut col = 0;
    let mut shown = 0;
    for (i, &ch) in line.iter().enumerate() {
        let (text, w): (String, usize) = if ch == '\t' {
            let w = TAB - col % TAB;
            (" ".repeat(w), w)
        } else if (ch as u32) < 32 || ch as u32 == 127 {
            (format!("^{}", ((ch as u8) ^ 0x40) as char), 2)
        } else {
            (String::from(ch), 1)
        };
        let hl = highlight.is_some_and(|(a, b)| i >= a && i < b);
        for (k, c) in text.chars().enumerate() {
            let pos = col + k;
            if pos < left {
                continue;
            }
            if shown >= width {
                return out;
            }
            if hl {
                out.push_str(ansi::REVERSE);
                out.push(c);
                out.push_str(ansi::RESET);
            } else {
                out.push(c);
            }
            shown += 1;
        }
        col += w;
    }
    out
}

/// Searches forward (or backward) for `pat` starting after (or before)
/// position (y, x). Wraps around. Returns (line, index).
pub fn search(
    buf: &Buffer,
    pat: &[char],
    y: usize,
    x: usize,
    forward: bool,
) -> Option<(usize, usize)> {
    if pat.is_empty() {
        return None;
    }
    let n = buf.lines.len();
    let find_in = |l: &[char], from: usize, to: usize, rev: bool| -> Option<usize> {
        if l.len() < pat.len() {
            return None;
        }
        let last = l.len() - pat.len();
        let range: Vec<usize> = (from..=to.min(last)).collect();
        let mut it: Vec<usize> = range;
        if rev {
            it.reverse();
        }
        it.into_iter().find(|&i| l[i..i + pat.len()] == *pat)
    };
    if forward {
        if let Some(i) = find_in(&buf.lines[y], x + 1, usize::MAX, false) {
            return Some((y, i));
        }
        for k in 1..=n {
            let ly = (y + k) % n;
            if let Some(i) = find_in(&buf.lines[ly], 0, usize::MAX, false) {
                return Some((ly, i));
            }
        }
    } else {
        if x > 0 {
            if let Some(i) = find_in(&buf.lines[y], 0, x - 1, true) {
                return Some((y, i));
            }
        }
        for k in 1..=n {
            let ly = (y + n - k) % n;
            if let Some(i) = find_in(&buf.lines[ly], 0, usize::MAX, true) {
                return Some((ly, i));
            }
        }
    }
    None
}
