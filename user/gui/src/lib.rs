//! Rux32 GUI toolkit: connecting to the window server, windows backed by
//! shared memory, a theme and a few widgets. Shared by the graphical
//! programs in `src/bin`.
//!
//! A program connects with [`Display::connect`], creates windows, then
//! loops on [`Display::wait`], handling [`Msg`] events and redrawing.

#![no_std]

extern crate alloc;

pub mod apps;
pub mod assoc;
pub mod config;
pub mod conn;
pub mod cursor;
pub mod deco;
pub mod dialogs;
pub mod filechooser;
pub mod fileops;
pub mod notify;
pub mod overlay;
pub mod panelui;
pub mod theme;
pub mod uiwin;
pub mod widgets;

use crate::conn::UnixStream;
use alloc::collections::VecDeque;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use gfx::{Canvas, Rect};
use ulib::shm::SharedMem;
use ulib::sys::{self, Errno, SysResult};
pub use wsproto::{flags, mime, selection, Msg};

/// A connection to the window server.
pub struct Display {
    sock: Rc<UnixStream>,
    dec: wsproto::Decoder,
    queue: VecDeque<Msg>,
    pub width: u32,
    pub height: u32,
    next_id: u32,
    closed: bool,
    /// Chunks of a `ClipData` / `DropData` still arriving.
    clip_buf: Vec<u8>,
    drop_buf: Vec<u8>,
}

/// Sends messages that may not fit the socket buffer, waiting as needed.
fn send_big(sock: &UnixStream, msgs: impl Iterator<Item = Msg>) -> SysResult<()> {
    sock.set_nonblocking(false)?;
    let mut r = Ok(());
    for m in msgs {
        r = send(sock, &m, None);
        if r.is_err() {
            break;
        }
    }
    let _ = sock.set_nonblocking(true);
    r
}

static SERIAL: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(1);

/// Offers `data` as the contents of selection `sel` (`selection::*`).
fn set_selection(sock: &UnixStream, sel: u8, mime: &str, data: &[u8]) -> SysResult<()> {
    let data = &data[..data.len().min(wsproto::MAX_TRANSFER)];
    send_big(
        sock,
        wsproto::chunks(data).map(|(chunk, last)| Msg::ClipOffer {
            sel,
            mime: String::from(mime),
            chunk: chunk.to_vec(),
            last,
        }),
    )
}

/// Asks for selection `sel`; the answer is a `ClipData` with this serial.
fn request_selection(sock: &UnixStream, sel: u8) -> SysResult<u32> {
    let serial = SERIAL.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    send(sock, &Msg::ClipRequest { sel, serial }, None)?;
    Ok(serial)
}

fn send(sock: &UnixStream, m: &Msg, fd: Option<i32>) -> SysResult<()> {
    let bytes = wsproto::encode(m);
    match fd {
        Some(fd) => sock.send_all(&bytes, &[fd]),
        None => sock.send_all(&bytes, &[]),
    }
}

/// What `Display::wait` found.
pub struct Ready {
    /// Extra descriptors (as passed to `wait`) that are readable.
    pub fds: Vec<i32>,
    /// Whether the timeout expired with nothing to do.
    pub timeout: bool,
}

impl Display {
    /// Connects to the window server (`$WSD_SOCKET` or the default path).
    pub fn connect() -> SysResult<Display> {
        let path = ulib::env::var("WSD_SOCKET").unwrap_or(wsproto::SOCKET_PATH);
        let sock = UnixStream::connect(path)?;
        let mut d = Display {
            sock: Rc::new(sock),
            dec: wsproto::Decoder::new(),
            queue: VecDeque::new(),
            width: 0,
            height: 0,
            next_id: 1,
            closed: false,
            clip_buf: Vec::new(),
            drop_buf: Vec::new(),
        };
        d.send(&Msg::Hello {
            version: wsproto::VERSION,
        })?;
        loop {
            d.fill(true)?;
            while let Some(m) = d.decode() {
                if let Msg::Welcome { width, height, .. } = m {
                    d.width = width;
                    d.height = height;
                    return Ok(d);
                }
                d.queue.push_back(m);
            }
            if d.closed {
                return Err(Errno(abi::errno::ECONNRESET));
            }
        }
    }

    pub fn send(&self, m: &Msg) -> SysResult<()> {
        send(&self.sock, m, None)
    }

    pub fn fd(&self) -> i32 {
        self.sock.fd()
    }

    /// Whether the server went away.
    pub fn closed(&self) -> bool {
        self.closed
    }

    /// The next complete message (clipboard and drop data reassembled).
    fn decode(&mut self) -> Option<Msg> {
        loop {
            let m = match self.dec.next_msg()? {
                Ok(m) => m,
                Err(_) => {
                    self.closed = true;
                    return None;
                }
            };
            let (buf, chunk, last) = match &m {
                Msg::ClipData { chunk, last, .. } => (&mut self.clip_buf, chunk, *last),
                Msg::DropData { chunk, last, .. } => (&mut self.drop_buf, chunk, *last),
                _ => return Some(m),
            };
            if buf.len() + chunk.len() <= wsproto::MAX_TRANSFER {
                buf.extend_from_slice(chunk);
            }
            if !last {
                continue;
            }
            let data = core::mem::take(buf);
            return Some(match m {
                Msg::ClipData {
                    sel, serial, mime, ..
                } => Msg::ClipData {
                    sel,
                    serial,
                    mime,
                    chunk: data,
                    last: true,
                },
                Msg::DropData { id, x, y, mime, .. } => Msg::DropData {
                    id,
                    x,
                    y,
                    mime,
                    chunk: data,
                    last: true,
                },
                other => other,
            });
        }
    }

    /// Sets the clipboard (`selection::CLIPBOARD`) or primary selection.
    pub fn set_selection(&self, sel: u8, mime: &str, data: &[u8]) -> SysResult<()> {
        set_selection(&self.sock, sel, mime, data)
    }

    /// Asks for a selection's contents: a `ClipData` event with the
    /// returned serial follows.
    pub fn request_selection(&self, sel: u8) -> SysResult<u32> {
        request_selection(&self.sock, sel)
    }

    /// Reads a selection, waiting for the answer: (mime, data). Other
    /// events that arrive meanwhile stay queued.
    pub fn read_selection(&mut self, sel: u8) -> SysResult<(String, Vec<u8>)> {
        let serial = self.request_selection(sel)?;
        let mut held = VecDeque::new();
        let r = loop {
            while let Some(m) = self.next_event() {
                match m {
                    Msg::ClipData {
                        serial: s,
                        mime,
                        chunk,
                        ..
                    } if s == serial => {
                        held.extend(self.queue.drain(..));
                        self.queue = held;
                        return Ok((mime, chunk));
                    }
                    other => held.push_back(other),
                }
            }
            if self.closed {
                break Err(Errno(abi::errno::ECONNRESET));
            }
            let _ = self.fill(true);
        };
        held.extend(self.queue.drain(..));
        self.queue = held;
        r
    }

    /// Reads what the socket has (waiting first if `block`).
    fn fill(&mut self, block: bool) -> SysResult<()> {
        self.sock.set_nonblocking(!block)?;
        let mut buf = [0u8; 4096];
        loop {
            match self.sock.recv(&mut buf) {
                Ok((0, _)) => {
                    self.closed = true;
                    return Ok(());
                }
                Ok((n, _files)) => {
                    self.dec.push(&buf[..n]);
                    self.sock.set_nonblocking(true)?;
                }
                Err(e) if e.0 == abi::errno::EAGAIN => return Ok(()),
                Err(e) if e.0 == abi::errno::EINTR => return Ok(()),
                Err(e) => return Err(e),
            }
        }
    }

    /// Next event already received, if any.
    pub fn next_event(&mut self) -> Option<Msg> {
        if let Some(m) = self.queue.pop_front() {
            return Some(m);
        }
        let _ = self.fill(false);
        self.decode()
    }

    /// Waits until an event arrives, one of `fds` is readable, or
    /// `timeout_ms` passes (-1 = forever). Events are then available from
    /// `next_event`.
    pub fn wait(&mut self, fds: &[i32], timeout_ms: i32) -> Ready {
        if !self.queue.is_empty() {
            return Ready {
                fds: Vec::new(),
                timeout: false,
            };
        }
        let _ = self.fill(false);
        if let Some(m) = self.decode() {
            self.queue.push_back(m);
            return Ready {
                fds: Vec::new(),
                timeout: false,
            };
        }
        let mut set: Vec<abi::poll::PollFd> = Vec::with_capacity(fds.len() + 1);
        set.push(abi::poll::PollFd {
            fd: self.fd(),
            events: abi::poll::POLLIN,
            revents: 0,
        });
        for &fd in fds {
            set.push(abi::poll::PollFd {
                fd,
                events: abi::poll::POLLIN,
                revents: 0,
            });
        }
        let n = sys::poll(&mut set, timeout_ms).unwrap_or(0);
        if set[0].revents != 0 {
            let _ = self.fill(false);
            while let Some(m) = self.decode() {
                self.queue.push_back(m);
            }
            if self.queue.is_empty() && set[0].revents & abi::poll::POLLHUP != 0 {
                self.closed = true;
            }
        }
        Ready {
            fds: set[1..]
                .iter()
                .filter(|p| p.revents != 0)
                .map(|p| p.fd)
                .collect(),
            timeout: n == 0,
        }
    }

    /// Creates a window of `w` x `h` content pixels. `x`/`y` < 0 let the
    /// server place it.
    pub fn create_window(
        &mut self,
        title: &str,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        flags: u32,
    ) -> SysResult<Window> {
        self.create_child(title, x, y, w, h, flags, 0)
    }

    /// Like `create_window`, for a dialog belonging to window `parent`
    /// (centred on it and kept above it; with `flags::MODAL` the parent
    /// gets no input meanwhile).
    #[allow(clippy::too_many_arguments)]
    pub fn create_child(
        &mut self,
        title: &str,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        flags: u32,
        parent: u32,
    ) -> SysResult<Window> {
        let id = self.next_id;
        self.next_id += 1;
        let shm = SharedMem::create((w.max(1) * h.max(1) * 4) as usize)?;
        send(
            &self.sock,
            &Msg::CreateWindow {
                id,
                x,
                y,
                w,
                h,
                flags,
                title: String::from(title),
                parent,
            },
            Some(shm.file.fd()),
        )?;
        Ok(Window {
            id,
            width: w,
            height: h,
            shm,
            sock: self.sock.clone(),
        })
    }
}

/// A window: content pixels in shared memory.
pub struct Window {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    shm: SharedMem,
    sock: Rc<UnixStream>,
}

impl Window {
    pub fn canvas(&mut self) -> Canvas<'_> {
        let (w, h) = (self.width, self.height);
        Canvas::new(&mut self.shm.pixels()[..(w * h) as usize], w, h, w)
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width as i32, self.height as i32)
    }

    /// Tells the server that `rects` changed.
    pub fn present(&self, rects: &[Rect]) {
        let rects = rects
            .iter()
            .filter(|r| !r.is_empty())
            .map(|r| wsproto::WRect {
                x: r.x,
                y: r.y,
                w: r.w as u32,
                h: r.h as u32,
            })
            .collect();
        let _ = send(&self.sock, &Msg::Damage { id: self.id, rects }, None);
    }

    pub fn present_all(&self) {
        self.present(&[self.bounds()]);
    }

    /// See `Display::set_selection`.
    pub fn set_selection(&self, sel: u8, mime: &str, data: &[u8]) -> SysResult<()> {
        set_selection(&self.sock, sel, mime, data)
    }

    /// See `Display::request_selection`.
    pub fn request_selection(&self, sel: u8) -> SysResult<u32> {
        request_selection(&self.sock, sel)
    }

    /// While a mouse button is held on this window: drags `data` to
    /// another window (`DropData` there, `DragEnded` here).
    pub fn start_drag(&self, mime: &str, data: &[u8]) -> SysResult<()> {
        let data = &data[..data.len().min(wsproto::MAX_TRANSFER)];
        let id = self.id;
        send_big(
            &self.sock,
            wsproto::chunks(data).map(|(chunk, last)| Msg::StartDrag {
                id,
                mime: String::from(mime),
                chunk: chunk.to_vec(),
                last,
            }),
        )
    }

    /// New size (after a `Configure`): reallocates the pixels. The caller
    /// redraws and presents.
    pub fn resize(&mut self, w: u32, h: u32) -> SysResult<()> {
        let (w, h) = (w.clamp(1, 4096), h.clamp(1, 4096));
        let shm = SharedMem::create((w * h * 4) as usize)?;
        send(
            &self.sock,
            &Msg::SetBuffer { id: self.id, w, h },
            Some(shm.file.fd()),
        )?;
        self.shm = shm;
        self.width = w;
        self.height = h;
        Ok(())
    }

    pub fn set_title(&self, title: &str) {
        let _ = send(
            &self.sock,
            &Msg::SetTitle {
                id: self.id,
                title: String::from(title),
            },
            None,
        );
    }

    /// Pointer shape over this window (`wsproto::cursor::*`).
    pub fn set_cursor(&self, shape: u8) {
        let _ = send(&self.sock, &Msg::SetCursor { id: self.id, shape }, None);
    }

    /// Size limits for user resizing (0 = none).
    pub fn set_size_limits(&self, min_w: u32, min_h: u32, max_w: u32, max_h: u32) {
        let m = Msg::SetSizeLimits {
            id: self.id,
            min_w,
            min_h,
            max_w,
            max_h,
        };
        let _ = send(&self.sock, &m, None);
    }

    /// Icon shown in the panel and the window switcher.
    pub fn set_icon(&self, size: u32, pixels: &[u32]) {
        let m = Msg::SetIcon {
            id: self.id,
            size,
            pixels: pixels.to_vec(),
        };
        let _ = send(&self.sock, &m, None);
    }

    pub fn move_to(&self, x: i32, y: i32) {
        let _ = send(&self.sock, &Msg::MoveWindow { id: self.id, x, y }, None);
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = send(&self.sock, &Msg::DestroyWindow { id: self.id }, None);
    }
}

/// Starts a program in the background (detached from our process group).
pub fn spawn(path: &str, args: &[&str]) -> SysResult<u32> {
    let pid = sys::fork()?;
    if pid == 0 {
        let _ = sys::setsid();
        let mut argv: Vec<&str> = Vec::new();
        argv.push(path);
        argv.extend_from_slice(args);
        let _ = ulib::process::exec(path, &argv);
        sys::exit(127);
    }
    Ok(pid)
}

/// Reaps finished children without blocking.
pub fn reap_children() {
    while let Ok((pid, _)) = sys::wait4(-1, abi::wait::WNOHANG) {
        if pid == 0 {
            break;
        }
    }
}

/// Runs a program to completion with its standard output and error
/// captured; returns (exit code, output). Code 127 if it cannot start.
pub fn run_capture(name: &str, args: &[&str]) -> (i32, String) {
    let Some(path) = ulib::process::find_in_path(name) else {
        return (127, format!("{name}: not found"));
    };
    let Ok([r, w]) = sys::pipe() else {
        return (127, String::from("cannot make a pipe"));
    };
    let pid = match sys::fork() {
        Ok(0) => {
            let _ = sys::close(r);
            let _ = sys::dup2(w, 1);
            let _ = sys::dup2(w, 2);
            let _ = sys::close(w);
            let mut argv: Vec<&str> = vec![&path];
            argv.extend_from_slice(args);
            let _ = ulib::process::exec(&path, &argv);
            sys::exit(127);
        }
        Ok(pid) => pid,
        Err(e) => {
            let _ = sys::close(r);
            let _ = sys::close(w);
            return (127, format!("{e}"));
        }
    };
    let _ = sys::close(w);
    let mut out = Vec::new();
    let mut buf = [0u8; 1024];
    while let Ok(n) = sys::read(r, &mut buf) {
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    let _ = sys::close(r);
    let code = ulib::process::wait(pid).map_or(127, ulib::process::status_code);
    (code, String::from_utf8_lossy(&out).into_owned())
}

/// Facts about the system for About boxes: (label, value).
pub fn system_info() -> Vec<(&'static str, String)> {
    let mut v = Vec::new();
    if let Ok(u) = sys::uname() {
        let s = |b: &[u8]| {
            String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
                .into_owned()
        };
        v.push(("System", format!("{} {}", s(&u.sysname), s(&u.release))));
        v.push(("Machine", s(&u.machine)));
        v.push(("Host name", s(&u.nodename)));
    }
    if let Ok(i) = sys::sysinfo() {
        let mb = |x: u32| (x as u64 * i.mem_unit as u64) >> 20;
        v.push((
            "Memory",
            format!("{} MiB free of {} MiB", mb(i.freeram), mb(i.totalram)),
        ));
        v.push((
            "Uptime",
            format!(
                "{}:{:02}:{:02}",
                i.uptime / 3600,
                i.uptime / 60 % 60,
                i.uptime % 60
            ),
        ));
        v.push(("Processes", format!("{}", i.procs)));
    }
    if let Ok(fb) = ulib::fb::Framebuffer::open() {
        v.push(("Display", format!("{}x{}, 32-bit", fb.width(), fb.height())));
    }
    v
}

/// Milliseconds since boot.
pub fn now_ms() -> u64 {
    ulib::time::uptime_ms()
}
