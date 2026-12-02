//! term: the graphical terminal. Runs a shell on a pseudo-terminal and
//! shows it with VT100/ANSI emulation (`vt` crate), with scrollback
//! (wheel or Shift+PageUp/PageDown).
//!
//! Select text with the mouse (double-click selects a word): it becomes
//! the primary selection, which a middle click pastes. Ctrl+Shift+C and
//! Ctrl+Shift+V copy to and paste from the clipboard. Text or files
//! dropped on the window are typed in (files as quoted paths).
//!
//!   term [program [args...]]
//! Without a program it runs a login shell (`login -f $GUI_USER` when
//! the window server was started for a user, otherwise `sh`).
#![no_std]
#![no_main]

extern crate alloc;

use abi::input::key;
use abi::termios::WinSize;
use gfx::font::MONO;
use gfx::{Color as Rgb, Rect};
use gui::theme::*;
use gui::{flags, Display, Msg, Window};
use ulib::fs::File;
use ulib::prelude::*;
use vt::{Color, Terminal};
use wsproto::{button, mime, modifiers, pointer, selection};

/// A position in the terminal's text: line (scrollback first, then the
/// screen) and column.
type Pos = (usize, usize);

const SELECTION_BG: Rgb = gfx::rgb(0x26, 0x4f, 0x78);

const CW: i32 = 8;
const CH: i32 = 16;
const PAD: i32 = 4;

fn color(c: Color, default: Rgb) -> Rgb {
    match c {
        Color::Default => default,
        Color::Index(i) => vt::palette(i),
        Color::Rgb(r, g, b) => gfx::rgb(r, g, b),
    }
}

/// Opens a pty; returns (master, slave path).
fn openpty() -> SysResult<(File, String)> {
    use abi::fcntl::*;
    let m = File::open_with("/dev/ptmx", O_RDWR | O_NONBLOCK | O_NOCTTY, 0)?;
    let mut n: u32 = 0;
    sys::ioctl(m.fd(), abi::ioctl::TIOCGPTN, &mut n as *mut u32 as usize)?;
    let mut unlock: i32 = 0;
    let _ = sys::ioctl(
        m.fd(),
        abi::ioctl::TIOCSPTLCK,
        &mut unlock as *mut i32 as usize,
    );
    Ok((m, format!("/dev/pts/{n}")))
}

fn set_size(master: &File, cols: usize, rows: usize) {
    let w = WinSize {
        rows: rows as u16,
        cols: cols as u16,
        xpixel: 0,
        ypixel: 0,
    };
    let _ = sys::ioctl(
        master.fd(),
        abi::ioctl::TIOCSWINSZ,
        &w as *const WinSize as usize,
    );
}

/// Starts the program on the slave side; returns its pid.
fn spawn_child(slave: &str, argv: &[String]) -> SysResult<u32> {
    let pid = sys::fork()?;
    if pid != 0 {
        return Ok(pid);
    }
    let _ = sys::setsid();
    // Opening the slave as a session leader makes it our controlling tty.
    let fd = match File::open_with(slave, abi::fcntl::O_RDWR, 0) {
        Ok(f) => f.into_raw(),
        Err(_) => sys::exit(126),
    };
    for i in 0..3 {
        let _ = sys::dup2(fd, i);
    }
    if fd > 2 {
        let _ = sys::close(fd);
    }
    env::set_var("TERM", "xterm");
    if !argv.is_empty() {
        let args: Vec<&str> = argv.iter().map(|s| s.as_str()).collect();
        let e = process::execvp(&argv[0], &args);
        eprintln!("term: {}: {e}", argv[0]);
        sys::exit(127);
    }
    let _ = fs::chdir(env::var("HOME").unwrap_or("/"));
    if sys::getuid() == 0 && fs::exists("/bin/login") {
        let _ = match env::var("GUI_USER") {
            Some(user) => process::exec("/bin/login", &["login", "-f", user]),
            None => process::exec("/bin/login", &["login"]),
        };
    }
    let _ = process::exec("/bin/sh", &["-sh"]);
    sys::exit(127)
}

struct Term {
    win: Window,
    vt: Terminal,
    master: File,
    /// Lines scrolled back (0 = live screen).
    view_back: usize,
    focused: bool,
    title: String,
    /// Selection anchor and end (absolute positions).
    sel: Option<(Pos, Pos)>,
    selecting: bool,
    clicks: gui::widgets::ClickTracker,
    /// Serials of clipboard requests to paste when they arrive.
    pastes: Vec<u32>,
}

impl Term {
    fn grid_size(w: u32, h: u32) -> (usize, usize) {
        (
            ((w as i32 - 2 * PAD) / CW).max(2) as usize,
            ((h as i32 - 2 * PAD) / CH).max(2) as usize,
        )
    }

    /// Cell for screen row `y` taking the scrollback view into account.
    fn row_cells(&self, y: usize) -> Vec<vt::Cell> {
        let sb = self.vt.scrollback.len();
        let back = self.view_back.min(sb);
        if y < back {
            let line = &self.vt.scrollback[sb - back + y];
            let mut v: Vec<vt::Cell> = line.clone();
            v.resize(self.vt.cols, vt::Cell::default());
            v
        } else {
            (0..self.vt.cols)
                .map(|x| self.vt.cell(x, y - back))
                .collect()
        }
    }

    /// Absolute line of screen row `y` in the current view.
    fn abs_line(&self, y: usize) -> usize {
        let sb = self.vt.scrollback.len();
        sb - self.view_back.min(sb) + y
    }

    /// Cells of an absolute line.
    fn line_cells(&self, line: usize) -> Vec<vt::Cell> {
        let sb = self.vt.scrollback.len();
        if line < sb {
            self.vt.scrollback[line].clone()
        } else {
            (0..self.vt.cols)
                .map(|x| self.vt.cell(x, line - sb))
                .collect()
        }
    }

    /// Selection as an ordered (start, end) with `end` exclusive.
    fn sel_range(&self) -> Option<(Pos, Pos)> {
        let (a, b) = self.sel?;
        let (s, e) = if a <= b { (a, b) } else { (b, a) };
        (s != e).then_some((s, e))
    }

    fn selected(&self, line: usize, col: usize) -> bool {
        self.sel_range()
            .is_some_and(|(s, e)| (line, col) >= s && (line, col) < e)
    }

    /// The selected text (trailing blanks of lines removed).
    fn selection_text(&self) -> String {
        let Some((s, e)) = self.sel_range() else {
            return String::new();
        };
        let mut out = String::new();
        for line in s.0..=e.0 {
            let cells = self.line_cells(line);
            let from = if line == s.0 { s.1 } else { 0 };
            let to = if line == e.0 {
                e.1.min(cells.len())
            } else {
                cells.len()
            };
            let text: String = cells
                .get(from..to)
                .unwrap_or(&[])
                .iter()
                .map(|c| c.ch)
                .collect();
            out.push_str(text.trim_end());
            if line != e.0 {
                out.push('\n');
            }
        }
        out
    }

    /// Position under window pixel (x, y).
    fn pos_at(&self, x: i32, y: i32) -> Pos {
        let col = ((x - PAD + CW / 2) / CW).clamp(0, self.vt.cols as i32) as usize;
        let row = ((y - PAD) / CH).clamp(0, self.vt.rows as i32 - 1) as usize;
        (self.abs_line(row), col)
    }

    /// Selects the word at `p`.
    fn select_word(&mut self, p: Pos) {
        let cells = self.line_cells(p.0);
        let word = |i: usize| cells.get(i).is_some_and(|c| !c.ch.is_whitespace());
        let col = p.1.min(cells.len().saturating_sub(1));
        if !word(col) {
            return;
        }
        let mut a = col;
        while a > 0 && word(a - 1) {
            a -= 1;
        }
        let mut b = col;
        while word(b) {
            b += 1;
        }
        self.sel = Some(((p.0, a), (p.0, b)));
    }

    /// Types text into the program (newlines as Enter).
    fn paste(&self, text: &str) {
        self.send(text.replace("\r\n", "\r").replace('\n', "\r").as_bytes());
    }

    fn mouse(&mut self, kind: u8, x: i32, y: i32, btn: u16, buttons: u16) -> bool {
        match kind {
            pointer::DOWN if btn == button::LEFT => {
                let p = self.pos_at(x, y);
                if self.clicks.press(x, y) {
                    self.select_word(p);
                    self.selecting = false;
                    self.publish();
                } else {
                    self.sel = Some((p, p));
                    self.selecting = true;
                }
                true
            }
            pointer::MOVE if self.selecting && buttons & button::LEFT != 0 => {
                let p = self.pos_at(x, y);
                if let Some((a, _)) = self.sel {
                    self.sel = Some((a, p));
                }
                true
            }
            pointer::UP if btn == button::LEFT && self.selecting => {
                self.selecting = false;
                self.publish();
                true
            }
            pointer::DOWN if btn == button::MIDDLE => {
                if let Ok(s) = self.win.request_selection(selection::PRIMARY) {
                    self.pastes.push(s);
                }
                false
            }
            _ => false,
        }
    }

    /// Makes the selection the primary selection.
    fn publish(&self) {
        let t = self.selection_text();
        if !t.is_empty() {
            let _ = self
                .win
                .set_selection(selection::PRIMARY, mime::TEXT, t.as_bytes());
        }
    }

    fn draw(&mut self, full: bool) {
        let (w, h) = (self.win.width as i32, self.win.height as i32);
        let rows = self.vt.rows;
        let viewing_back = self.view_back > 0;
        let dirty: Vec<bool> = (0..rows)
            .map(|y| full || viewing_back || self.vt.is_dirty(y))
            .collect();
        let lines: Vec<Option<Vec<vt::Cell>>> = (0..rows)
            .map(|y| dirty[y].then(|| self.row_cells(y)))
            .collect();
        let sel: Vec<Vec<bool>> = (0..rows)
            .map(|y| {
                let line = self.abs_line(y);
                (0..self.vt.cols).map(|x| self.selected(line, x)).collect()
            })
            .collect();
        let (cx, cy) = (self.vt.cx, self.vt.cy);
        let show_cursor = self.vt.cursor_visible && !viewing_back;
        let focused = self.focused;
        let mut damage: Option<Rect> = None;
        {
            let mut c = self.win.canvas();
            if full {
                c.fill_rect(Rect::new(0, 0, w, h), TERM_BG);
            }
            for (y, line) in lines.iter().enumerate() {
                let Some(line) = line else { continue };
                let ry = PAD + y as i32 * CH;
                let row = Rect::new(0, ry, w, CH);
                c.fill_rect(row, TERM_BG);
                for (x, cell) in line.iter().enumerate() {
                    let mut fg = color(cell.attr.fg, TERM_FG);
                    let mut bg = color(cell.attr.bg, TERM_BG);
                    if cell.attr.bold {
                        if let Color::Index(i @ 0..=7) = cell.attr.fg {
                            fg = vt::palette(i + 8);
                        }
                    }
                    let is_cursor = show_cursor && x == cx && y == cy;
                    if cell.attr.inverse != (is_cursor && focused) {
                        core::mem::swap(&mut fg, &mut bg);
                    }
                    if sel[y].get(x) == Some(&true) {
                        bg = SELECTION_BG;
                    }
                    if is_cursor && focused && cell.attr.inverse {
                        bg = gfx::rgb(0x58, 0xa6, 0xff);
                    } else if is_cursor && focused {
                        bg = gfx::rgb(0x58, 0xa6, 0xff);
                        fg = TERM_BG;
                    }
                    let px = PAD + x as i32 * CW;
                    if bg != TERM_BG {
                        c.fill_rect(Rect::new(px, ry, CW, CH), bg);
                    }
                    if cell.ch != ' ' {
                        c.draw_char(MONO, px, ry, cell.ch, fg);
                    }
                    if cell.attr.underline {
                        c.fill_rect(Rect::new(px, ry + CH - 2, CW, 1), fg);
                    }
                    if is_cursor && !focused {
                        c.stroke_rect(Rect::new(px, ry, CW, CH), gfx::rgb(0x58, 0xa6, 0xff));
                    }
                }
                damage = Some(damage.map_or(row, |d| d.union(&row)));
            }
            if viewing_back {
                let label = format!(" scrollback: {} lines up ", self.view_back);
                let lw = MONO.width(&label) as i32;
                let r = Rect::new(w - lw - 8, 4, lw, CH);
                c.fill_rect(r, gfx::rgb(0x2d, 0x4f, 0x8f));
                c.text(MONO, r.x, r.y, &label, TERM_FG);
            }
        }
        self.vt.clear_dirty();
        if full {
            self.win.present_all();
        } else if let Some(d) = damage {
            self.win.present(&[d]);
        }
    }

    fn send(&self, b: &[u8]) {
        let mut done = 0;
        while done < b.len() {
            match sys::write(self.master.fd(), &b[done..]) {
                Ok(n) => done += n,
                Err(_) => break,
            }
        }
    }

    fn key(&mut self, code: u16, mods: u8, ch: u32) {
        let ctrl = mods & modifiers::CTRL != 0;
        let shift = mods & modifiers::SHIFT != 0;
        let alt = mods & modifiers::ALT != 0;
        // Clipboard: Ctrl+Shift+C / Ctrl+Shift+V.
        if ctrl && shift && (code == 46 || code == 47) {
            if code == 46 {
                let t = self.selection_text();
                if !t.is_empty() {
                    let _ = self
                        .win
                        .set_selection(selection::CLIPBOARD, mime::TEXT, t.as_bytes());
                }
            } else if let Ok(s) = self.win.request_selection(selection::CLIPBOARD) {
                self.pastes.push(s);
            }
            return;
        }
        // Scrollback navigation.
        if shift && (code == key::PAGEUP || code == key::PAGEDOWN) {
            let page = self.vt.rows / 2;
            self.view_back = if code == key::PAGEUP {
                (self.view_back + page).min(self.vt.scrollback.len())
            } else {
                self.view_back.saturating_sub(page)
            };
            self.draw(true);
            return;
        }
        let app = self.vt.app_cursor;
        let arrow = |c: u8| -> Vec<u8> {
            if app {
                vec![0x1b, b'O', c]
            } else {
                vec![0x1b, b'[', c]
            }
        };
        let seq: Vec<u8> = match code {
            key::UP => arrow(b'A'),
            key::DOWN => arrow(b'B'),
            key::RIGHT => arrow(b'C'),
            key::LEFT => arrow(b'D'),
            key::HOME => b"\x1b[H".to_vec(),
            key::END => b"\x1b[F".to_vec(),
            key::INSERT => b"\x1b[2~".to_vec(),
            key::DELETE => b"\x1b[3~".to_vec(),
            key::PAGEUP => b"\x1b[5~".to_vec(),
            key::PAGEDOWN => b"\x1b[6~".to_vec(),
            key::BACKSPACE => vec![0x7f],
            key::ENTER => vec![b'\r'],
            key::ESC => vec![0x1b],
            key::TAB => vec![b'\t'],
            _ => match char::from_u32(ch) {
                Some(c) if ctrl && c.is_ascii_alphabetic() => {
                    vec![(c.to_ascii_lowercase() as u8) & 0x1f]
                }
                Some(c) if ctrl && "[\\]^_".contains(c) => vec![(c as u8) & 0x1f],
                Some(' ') if ctrl => vec![0],
                Some(c) if c != '\0' => {
                    let mut b = [0u8; 4];
                    c.encode_utf8(&mut b).as_bytes().to_vec()
                }
                _ => return,
            },
        };
        if self.view_back > 0 {
            self.view_back = 0;
            self.draw(true);
        }
        if alt {
            self.send(&[0x1b]);
        }
        self.send(&seq);
    }

    /// Reads and interprets everything the program wrote; false on EOF.
    fn pump(&mut self) -> bool {
        let mut buf = [0u8; 4096];
        let mut got = false;
        loop {
            match sys::read(self.master.fd(), &mut buf) {
                Ok(0) => return got,
                Ok(n) => {
                    self.vt.feed(&buf[..n]);
                    got = true;
                    if n < buf.len() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let r = self.vt.take_replies();
        if !r.is_empty() {
            self.send(&r);
        }
        if let Some(t) = self.vt.title.take() {
            if t != self.title {
                self.win.set_title(&t);
                self.title = t;
            }
        }
        true
    }
}

/// Quotes a path for the shell when it needs it.
fn shell_quote(p: &str) -> String {
    if p.chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-+,:@%".contains(c))
    {
        String::from(p)
    } else {
        format!("'{}'", p.replace('\'', "'\\''"))
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let _ = ulib::signal::signal(abi::signal::SIGPIPE, ulib::signal::Handler::Ignore);
    let mut d = match Display::connect() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("term: cannot connect to the window server: {e}");
            return 1;
        }
    };
    let (cols, rows) = (80usize, 24usize);
    let (w, h) = (cols as i32 * CW + 2 * PAD, rows as i32 * CH + 2 * PAD);
    let w = w.min(d.width as i32 - 40) as u32;
    let h = h.min(d.height as i32 - 120) as u32;
    let win = match d.create_window(
        "Terminal",
        -1,
        -1,
        w,
        h,
        flags::DECORATED | flags::RESIZABLE,
    ) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("term: {e}");
            return 1;
        }
    };
    gui::apps::set_window_icon(&win, gui::apps::Icon::Terminal);
    let (master, slave) = match openpty() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("term: cannot open a pseudo-terminal: {e}");
            return 1;
        }
    };
    let (cols, rows) = Term::grid_size(w, h);
    set_size(&master, cols, rows);
    let argv: Vec<String> = env::args().iter().skip(1).cloned().collect();
    let child = match spawn_child(&slave, &argv) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("term: fork: {e}");
            return 1;
        }
    };
    let mut t = Term {
        win,
        vt: Terminal::new(cols, rows),
        master,
        view_back: 0,
        focused: true,
        title: String::from("Terminal"),
        sel: None,
        selecting: false,
        clicks: Default::default(),
        pastes: Vec::new(),
    };
    t.win.set_cursor(wsproto::cursor::IBEAM);
    t.draw(true);
    let mfd = t.master.fd();
    loop {
        let r = d.wait(&[mfd], 500);
        if d.closed() {
            let _ = sys::kill(-(child as i32), abi::signal::SIGHUP);
            return 0;
        }
        let mut changed = false;
        if r.fds.contains(&mfd) && t.pump() {
            changed = true;
            // New output moves text under a selection: drop it.
            if t.sel.is_some() && !t.selecting {
                t.sel = None;
                t.draw(true);
            }
        }
        while let Some(m) = d.next_event() {
            match m {
                Msg::CloseRequest { .. } => {
                    let _ = sys::kill(-(child as i32), abi::signal::SIGHUP);
                    let _ = sys::kill(child as i32, abi::signal::SIGHUP);
                    return 0;
                }
                Msg::Configure { w, h, .. } => {
                    if t.win.resize(w, h).is_ok() {
                        let (cols, rows) = Term::grid_size(w, h);
                        t.vt.resize(cols, rows);
                        set_size(&t.master, cols, rows);
                        t.draw(true);
                    }
                }
                Msg::Focus { focused, .. } => {
                    t.focused = focused;
                    let y = t.vt.cy;
                    if y < t.vt.rows {
                        t.vt.mark_all_dirty();
                    }
                    changed = true;
                }
                Msg::Key {
                    code,
                    state,
                    modifiers,
                    ch,
                    ..
                } if state != 0 => t.key(code, modifiers, ch),
                Msg::Pointer {
                    kind,
                    x,
                    y,
                    button,
                    buttons,
                    ..
                } if kind != pointer::WHEEL => {
                    if t.mouse(kind, x, y, button, buttons) {
                        t.draw(true);
                    }
                }
                Msg::ClipData {
                    serial,
                    mime,
                    chunk,
                    ..
                } => {
                    if let Some(i) = t.pastes.iter().position(|s| *s == serial) {
                        t.pastes.remove(i);
                        if let Some(text) = gui::uiwin::clip_text(&mime, &chunk) {
                            t.paste(&text);
                        }
                    }
                }
                Msg::DropData { mime, chunk, .. } => {
                    let text = if mime == wsproto::mime::URI_LIST {
                        let paths = wsproto::parse_uri_list(&String::from_utf8_lossy(&chunk));
                        let quoted: Vec<String> = paths.iter().map(|p| shell_quote(p)).collect();
                        Some(quoted.join(" "))
                    } else {
                        gui::uiwin::clip_text(&mime, &chunk)
                    };
                    if let Some(text) = text {
                        t.paste(&text);
                    }
                }
                Msg::Pointer {
                    kind: pointer::WHEEL,
                    wheel,
                    ..
                } => {
                    let sb = t.vt.scrollback.len();
                    t.view_back = if wheel > 0 {
                        (t.view_back + 3 * wheel as usize).min(sb)
                    } else {
                        t.view_back
                            .saturating_sub(3 * wheel.unsigned_abs() as usize)
                    };
                    t.draw(true);
                }
                _ => {}
            }
        }
        if changed {
            t.draw(false);
        }
        // Exit when the program does.
        if let Ok((pid, _)) = sys::wait4(child as i32, abi::wait::WNOHANG) {
            if pid == child {
                let _ = t.pump();
                return 0;
            }
        }
    }
}
