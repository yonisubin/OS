//! Terminal control: raw mode, window size and key decoding.

use crate::sys::{self, SysResult};
use abi::ioctl::*;
use abi::termios::*;

pub fn get_attr(fd: i32) -> SysResult<Termios> {
    let mut t = Termios::default();
    sys::ioctl(fd, TCGETS, &mut t as *mut Termios as usize)?;
    Ok(t)
}

pub fn set_attr(fd: i32, t: &Termios) -> SysResult<()> {
    sys::ioctl(fd, TCSETS, t as *const Termios as usize).map(|_| ())
}

pub fn is_tty(fd: i32) -> bool {
    get_attr(fd).is_ok()
}

/// Terminal size as (rows, cols), defaulting to 24x80.
pub fn size(fd: i32) -> (usize, usize) {
    let mut w = WinSize::default();
    match sys::ioctl(fd, TIOCGWINSZ, &mut w as *mut WinSize as usize) {
        Ok(_) if w.rows > 0 && w.cols > 0 => (w.rows as usize, w.cols as usize),
        _ => (24, 80),
    }
}

/// Puts the terminal in raw mode until dropped. With `keep_signals`,
/// ^C/^Z still generate signals.
pub struct RawMode {
    fd: i32,
    saved: Termios,
}

impl RawMode {
    pub fn enable(fd: i32, keep_signals: bool) -> SysResult<RawMode> {
        let saved = get_attr(fd)?;
        let mut t = saved;
        t.lflag &= !(ICANON | ECHO | ECHOE | ECHOK | ECHOCTL | IEXTEN);
        if !keep_signals {
            t.lflag &= !ISIG;
        }
        t.iflag &= !(ICRNL | IXON);
        t.cc[VMIN] = 1;
        t.cc[VTIME] = 0;
        set_attr(fd, &t)?;
        Ok(RawMode { fd, saved })
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = set_attr(self.fd, &self.saved);
    }
}

/// A decoded key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// Control + letter (`Ctrl('a')` for ^A). Enter, Tab, Backspace and
    /// Escape are reported as their own variants.
    Ctrl(char),
    Enter,
    Tab,
    BackTab,
    Backspace,
    Delete,
    Esc,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    /// Alt + character.
    Alt(char),
    Eof,
}

fn read_byte(fd: i32) -> Option<u8> {
    let mut b = [0u8];
    match sys::read(fd, &mut b) {
        Ok(1) => Some(b[0]),
        _ => None,
    }
}

/// Reads a byte if one arrives within `ms` milliseconds.
fn read_byte_timeout(fd: i32, ms: i32) -> Option<u8> {
    let mut p = [abi::poll::PollFd {
        fd,
        events: abi::poll::POLLIN,
        revents: 0,
    }];
    match sys::poll(&mut p, ms) {
        Ok(n) if n > 0 => read_byte(fd),
        _ => None,
    }
}

/// Waits up to `ms` milliseconds (negative: forever) for input on `fd`.
pub fn wait_input(fd: i32, ms: i32) -> bool {
    let mut p = [abi::poll::PollFd {
        fd,
        events: abi::poll::POLLIN,
        revents: 0,
    }];
    matches!(sys::poll(&mut p, ms), Ok(n) if n > 0)
}

/// Reads one key from a terminal in raw mode.
pub fn read_key(fd: i32) -> Key {
    let Some(b) = read_byte(fd) else {
        return Key::Eof;
    };
    match b {
        b'\r' | b'\n' => Key::Enter,
        b'\t' => Key::Tab,
        0x7f | 0x08 => Key::Backspace,
        0x1b => read_escape(fd),
        1..=26 => Key::Ctrl((b'a' + b - 1) as char),
        0 => Key::Ctrl('@'),
        0x1c..=0x1f => Key::Ctrl((b'\\' + b - 0x1c) as char),
        _ if b < 0x80 => Key::Char(b as char),
        _ => {
            // UTF-8 sequence.
            let n = if b >= 0xf0 {
                3
            } else if b >= 0xe0 {
                2
            } else {
                1
            };
            let mut buf = [b, 0, 0, 0];
            for slot in buf.iter_mut().skip(1).take(n) {
                *slot = read_byte(fd).unwrap_or(0);
            }
            match core::str::from_utf8(&buf[..=n]) {
                Ok(s) => Key::Char(s.chars().next().unwrap_or('?')),
                Err(_) => Key::Char('?'),
            }
        }
    }
}

fn read_escape(fd: i32) -> Key {
    let Some(b) = read_byte_timeout(fd, 50) else {
        return Key::Esc;
    };
    match b {
        b'[' | b'O' => {
            let mut params = alloc::vec::Vec::new();
            loop {
                let Some(c) = read_byte_timeout(fd, 50) else {
                    return Key::Esc;
                };
                if c.is_ascii_digit() || c == b';' {
                    params.push(c);
                    continue;
                }
                let num = core::str::from_utf8(&params)
                    .ok()
                    .and_then(|s| s.split(';').next())
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                return match c {
                    b'A' => Key::Up,
                    b'B' => Key::Down,
                    b'C' => Key::Right,
                    b'D' => Key::Left,
                    b'H' => Key::Home,
                    b'F' => Key::End,
                    b'Z' => Key::BackTab,
                    b'~' => match num {
                        1 | 7 => Key::Home,
                        2 => Key::Insert,
                        3 => Key::Delete,
                        4 | 8 => Key::End,
                        5 => Key::PageUp,
                        6 => Key::PageDown,
                        _ => Key::Esc,
                    },
                    _ => Key::Esc,
                };
            }
        }
        0x7f => Key::Alt('\x7f'),
        _ => Key::Alt(b as char),
    }
}

/// Common ANSI sequences.
pub mod ansi {
    pub const CLEAR: &str = "\x1b[H\x1b[2J";
    pub const CLEAR_LINE: &str = "\x1b[K";
    pub const HIDE_CURSOR: &str = "\x1b[?25l";
    pub const SHOW_CURSOR: &str = "\x1b[?25h";
    pub const REVERSE: &str = "\x1b[7m";
    pub const BOLD: &str = "\x1b[1m";
    pub const RESET: &str = "\x1b[0m";
    pub const ALT_SCREEN: &str = "\x1b[?1049h";
    pub const MAIN_SCREEN: &str = "\x1b[?1049l";

    /// Moves the cursor to 0-based (row, col).
    pub fn goto(row: usize, col: usize) -> alloc::string::String {
        alloc::format!("\x1b[{};{}H", row + 1, col + 1)
    }
}
