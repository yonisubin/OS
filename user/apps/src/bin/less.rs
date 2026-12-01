//! less / more: page through text. Keys: Space/f/PgDn next page, b/PgUp
//! previous page, j/Enter/Down and k/Up one line, d/u half page, g/<
//! top, G/> end, /PAT and ?PAT search, n/N repeat search, :n/:p next or
//! previous file, h help, q quit. -N line numbers, -S chop long lines,
//! -R pass colours, -F quit if one screen, -E (more) quit at the end.
#![no_std]
#![no_main]

use apps::Out;
use textkit::regex::Regex;
use ulib::prelude::*;
use ulib::term::{self, ansi, Key};

struct Doc {
    name: String,
    lines: Vec<String>,
}

/// Removes ANSI escapes and backspace overstrikes (for -R off and search).
fn plain(s: &str) -> String {
    let mut out: Vec<char> = Vec::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\x1b' => {
                if it.peek() == Some(&'[') {
                    it.next();
                    for d in it.by_ref() {
                        if ('@'..='~').contains(&d) {
                            break;
                        }
                    }
                }
            }
            '\x08' => {
                out.pop();
            }
            _ => out.push(c),
        }
    }
    out.into_iter().collect()
}

/// Display rows of one line: (start char, end char) pairs.
fn wrap(line: &str, cols: usize, chop: bool) -> Vec<(usize, usize)> {
    let n = plain(line).chars().count();
    if chop || n <= cols {
        return vec![(0, n)];
    }
    let mut v = Vec::new();
    let mut s = 0;
    while s < n {
        v.push((s, (s + cols).min(n)));
        s += cols;
    }
    v
}

struct View {
    rows: usize,
    cols: usize,
    numbers: bool,
    chop: bool,
    raw: bool,
}

fn draw(doc: &Doc, top: usize, v: &View, re: Option<&Regex>, status: &str, tty: i32) {
    let width = if v.numbers {
        v.cols.saturating_sub(8)
    } else {
        v.cols
    };
    let mut s = String::from(ansi::CLEAR);
    let mut shown = 0;
    let mut li = top;
    while shown + 1 < v.rows && li < doc.lines.len() {
        let line = &doc.lines[li];
        let text: Vec<char> = if v.raw {
            line.chars().collect()
        } else {
            plain(line).chars().collect()
        };
        let pieces = wrap(line, width.max(1), v.chop);
        for (pi, (a, b)) in pieces.iter().enumerate() {
            if shown + 1 >= v.rows {
                break;
            }
            if v.numbers {
                if pi == 0 {
                    s.push_str(&format!("{:>7} ", li + 1));
                } else {
                    s.push_str("        ");
                }
            }
            let seg: Vec<char> = if v.raw && !re.is_some() {
                // With raw colours, print the line as-is (no wrapping math
                // for escapes beyond the first piece).
                if pi == 0 {
                    text.clone()
                } else {
                    Vec::new()
                }
            } else {
                plain(line).chars().collect::<Vec<_>>()[*a..*b].to_vec()
            };
            match re {
                Some(r) => {
                    let mut pos = 0;
                    let mut out = String::new();
                    while pos <= seg.len() {
                        match r.find_at(&seg, pos) {
                            Some((x, y)) if y > x => {
                                out.extend(&seg[pos..x]);
                                out.push_str(ansi::REVERSE);
                                out.extend(&seg[x..y]);
                                out.push_str(ansi::RESET);
                                pos = y;
                            }
                            _ => break,
                        }
                    }
                    out.extend(&seg[pos.min(seg.len())..]);
                    s.push_str(&out);
                }
                None => s.extend(seg.iter()),
            }
            if v.raw {
                s.push_str(ansi::RESET);
            }
            s.push_str("\r\n");
            shown += 1;
        }
        li += 1;
    }
    while shown + 1 < v.rows {
        s.push_str("~\r\n");
        shown += 1;
    }
    s.push_str(ansi::REVERSE);
    s.push_str(status);
    s.push_str(ansi::RESET);
    let _ = io::write_all(tty, s.as_bytes());
}

/// Reads a line at the bottom of the screen (for searches and commands).
fn prompt(tty: i32, rows: usize, p: &str) -> Option<String> {
    let _ = io::write_all(
        tty,
        format!("{}{}{p}", ansi::goto(rows - 1, 0), ansi::CLEAR_LINE).as_bytes(),
    );
    let mut s = String::new();
    loop {
        match term::read_key(tty) {
            Key::Enter => return Some(s),
            Key::Esc | Key::Ctrl('c') => return None,
            Key::Backspace => {
                s.pop()?;
                let _ = io::write_all(tty, b"\x08 \x08");
            }
            Key::Char(c) => {
                s.push(c);
                let mut b = [0u8; 4];
                let _ = io::write_all(tty, c.encode_utf8(&mut b).as_bytes());
            }
            Key::Eof => return None,
            _ => {}
        }
    }
}

const HELP: &str = "less: keys
  SPACE f PgDn  next page       b PgUp      previous page
  j ENTER Down  next line       k Up        previous line
  d             half page down  u           half page up
  g <           first line      G >         last line
  /pattern      search forward  ?pattern    search backward
  n             next match      N           previous match
  :n :p         next/previous file
  =             file position   q           quit
";

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let more = env::program_name() == "more";
    let (mut numbers, mut chop, mut raw_colors, mut quit_one, mut quit_end) =
        (false, false, false, false, more);
    let mut files = Vec::new();
    for a in &args[1..] {
        if a.len() > 1 && a.starts_with('-') {
            for c in a[1..].chars() {
                match c {
                    'N' => numbers = true,
                    'S' => chop = true,
                    'R' | 'r' => raw_colors = true,
                    'F' => quit_one = true,
                    'E' | 'e' => quit_end = true,
                    'X' | 'i' | 'I' | 'M' | 'm' => {}
                    _ => {}
                }
            }
        } else {
            files.push(a.clone());
        }
    }
    if let Some(env_opts) = env::var("LESS") {
        raw_colors |= env_opts.contains('R');
    }
    let mut docs: Vec<Doc> = Vec::new();
    if files.is_empty() {
        let d = io::read_to_end(0).unwrap_or_default();
        docs.push(Doc {
            name: String::from("(standard input)"),
            lines: apps::lines(&d)
                .iter()
                .map(|l| String::from_utf8_lossy(l).into_owned())
                .collect(),
        });
    }
    for f in &files {
        match fs::read(f) {
            Ok(d) => docs.push(Doc {
                name: f.clone(),
                lines: apps::lines(&d)
                    .iter()
                    .map(|l| String::from_utf8_lossy(l).into_owned())
                    .collect(),
            }),
            Err(e) => eprintln!("{}: {f}: {e}", env::program_name()),
        }
    }
    if docs.is_empty() {
        return 1;
    }
    // Not a terminal: behave like cat.
    if !term::is_tty(1) {
        let mut out = Out::new();
        for d in &docs {
            for l in &d.lines {
                out.line(l);
            }
        }
        return 0;
    }
    let tty = if term::is_tty(0) {
        0
    } else {
        match fs::File::open_with("/dev/tty", abi::fcntl::O_RDWR, 0) {
            Ok(f) => f.into_raw(),
            Err(_) => 1,
        }
    };
    let (rows, cols) = term::size(1);
    let v = View {
        rows,
        cols,
        numbers,
        chop,
        raw: raw_colors,
    };
    if quit_one && docs.len() == 1 && docs[0].lines.len() < rows {
        let mut out = Out::new();
        for l in &docs[0].lines {
            out.line(l);
        }
        return 0;
    }
    let Ok(guard) = term::RawMode::enable(tty, false) else {
        return 1;
    };
    let _ = io::write_all(
        1,
        format!("{}{}", ansi::ALT_SCREEN, ansi::HIDE_CURSOR).as_bytes(),
    );
    let mut di = 0;
    let mut top = 0usize;
    let mut re: Option<Regex> = None;
    let mut back = false;
    let mut msg = String::new();
    let page = rows.saturating_sub(1).max(1);
    loop {
        let doc = &docs[di];
        let max_top = doc.lines.len().saturating_sub(page);
        top = top.min(max_top);
        let at_end = top >= max_top;
        if at_end && quit_end && more && top > 0 {
            break;
        }
        let status = if !msg.is_empty() {
            core::mem::take(&mut msg)
        } else if at_end {
            format!("{} (END)", doc.name)
        } else {
            let pct = (top + page).min(doc.lines.len()) * 100 / doc.lines.len().max(1);
            format!(
                "{} lines {}-{}/{} {pct}%",
                doc.name,
                top + 1,
                (top + page).min(doc.lines.len()),
                doc.lines.len()
            )
        };
        draw(doc, top, &v, re.as_ref(), &status, 1);
        let key = term::read_key(tty);
        match key {
            Key::Char('q') | Key::Char('Q') | Key::Ctrl('c') | Key::Eof => break,
            Key::Char(' ') | Key::Char('f') | Key::PageDown | Key::Ctrl('f') | Key::Ctrl('v') => {
                if at_end && more {
                    break;
                }
                top += page;
            }
            Key::Char('b') | Key::PageUp | Key::Ctrl('b') => top = top.saturating_sub(page),
            Key::Char('j') | Key::Enter | Key::Down | Key::Char('e') | Key::Ctrl('n') => top += 1,
            Key::Char('k') | Key::Up | Key::Char('y') | Key::Ctrl('p') => {
                top = top.saturating_sub(1)
            }
            Key::Char('d') | Key::Ctrl('d') => top += page / 2,
            Key::Char('u') | Key::Ctrl('u') => top = top.saturating_sub(page / 2),
            Key::Char('g') | Key::Char('<') | Key::Home => top = 0,
            Key::Char('G') | Key::Char('>') | Key::End => top = max_top,
            Key::Char('h') | Key::Char('H') => {
                let _ = io::write_all(
                    1,
                    format!("{}{}", ansi::CLEAR, HELP.replace('\n', "\r\n")).as_bytes(),
                );
                let _ = term::read_key(tty);
            }
            Key::Char('=') => {
                msg = format!("{} line {} of {}", doc.name, top + 1, doc.lines.len());
            }
            Key::Char(c @ ('/' | '?')) => {
                if let Some(p) = prompt(tty, rows, &String::from(c)) {
                    if !p.is_empty() {
                        match Regex::new(&p, true, false) {
                            Ok(r) => {
                                re = Some(r);
                                back = c == '?';
                            }
                            Err(e) => msg = format!("bad pattern: {e}"),
                        }
                    }
                    if let Some(r) = &re {
                        match find(doc, r, top, back) {
                            Some(l) => top = l,
                            None => msg = String::from("Pattern not found"),
                        }
                    }
                }
            }
            Key::Char(c @ ('n' | 'N')) => {
                if let Some(r) = &re {
                    let dir = if c == 'n' { back } else { !back };
                    match find(doc, r, top, dir) {
                        Some(l) => top = l,
                        None => msg = String::from("Pattern not found"),
                    }
                }
            }
            Key::Char(':') => {
                if let Some(cmd) = prompt(tty, rows, ":") {
                    match cmd.as_str() {
                        "n" if di + 1 < docs.len() => {
                            di += 1;
                            top = 0;
                        }
                        "p" if di > 0 => {
                            di -= 1;
                            top = 0;
                        }
                        "q" => break,
                        _ => msg = String::from("No such file"),
                    }
                }
            }
            _ => {}
        }
    }
    let _ = io::write_all(
        1,
        format!("{}{}", ansi::SHOW_CURSOR, ansi::MAIN_SCREEN).as_bytes(),
    );
    drop(guard);
    0
}

/// The next line (after `from`, or before it when `back`) matching `r`.
fn find(doc: &Doc, r: &Regex, from: usize, back: bool) -> Option<usize> {
    let hit = |i: usize| r.is_match(&plain(&doc.lines[i]));
    if back {
        (0..from).rev().find(|&i| hit(i))
    } else {
        (from + 1..doc.lines.len()).find(|&i| hit(i))
    }
}
