//! Connection-layer channels (RFC 4254), shared by client and server:
//! flow-control windows, queued output, EOF and close.

use crate::msg;
use crate::transport::Transport;
use crate::wire::{Reader, Writer};
use crate::{Error, Result};
use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Our receive window and largest packet.
pub const WINDOW: u32 = 2 * 1024 * 1024;
pub const MAX_PACKET: u32 = 32 * 1024;

/// A session-channel request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Pty {
        term: String,
        cols: u32,
        rows: u32,
        modes: Vec<u8>,
    },
    Shell,
    Exec(String),
    Env(String, String),
    WindowChange {
        cols: u32,
        rows: u32,
    },
    Signal(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Client: the server is ready for authentication.
    AuthReady,
    /// Client: a banner to show the user.
    Banner(String),
    /// Client: authentication succeeded.
    AuthOk,
    /// Client: the last attempt failed; methods that may continue.
    AuthFailed(Vec<String>),
    /// Server: the user logged in.
    LoggedIn(String),
    /// Client: our channel was opened.
    ChannelOpened(u32),
    ChannelOpenFailed(u32, String),
    /// Server: the client opened a session channel.
    SessionOpened(u32),
    /// Server: a request on a session channel.
    Request(u32, Request),
    /// Client: the reply to a request sent with want_reply.
    RequestReply(u32, bool),
    Data(u32, Vec<u8>),
    /// Extended data (stderr).
    ExtData(u32, Vec<u8>),
    Eof(u32),
    /// The channel is closed in both directions and forgotten.
    Closed(u32),
    ExitStatus(u32, u32),
    ExitSignal(u32, String),
}

struct Chan {
    id: u32,
    remote: u32,
    open: bool,
    consumed: u32,
    remote_window: u32,
    remote_max: u32,
    out: VecDeque<(bool, Vec<u8>)>,
    eof_pending: bool,
    eof_sent: bool,
    close_pending: bool,
    close_sent: bool,
    close_recv: bool,
}

#[derive(Default)]
pub struct Channels {
    chans: Vec<Chan>,
    next: u32,
}

/// Callback for channel requests: (channels, transport, id, name,
/// want_reply, rest of message).
pub type OnRequest<'a> = dyn FnMut(&mut Channels, &mut Transport, u32, &str, bool, &[u8]) + 'a;

impl Channels {
    fn get(&mut self, id: u32) -> Option<&mut Chan> {
        self.chans.iter_mut().find(|c| c.id == id)
    }

    pub fn exists(&self, id: u32) -> bool {
        self.chans.iter().any(|c| c.id == id)
    }

    /// Bytes queued for `id` and not yet sent (window exhausted).
    pub fn pending(&self, id: u32) -> usize {
        self.chans
            .iter()
            .find(|c| c.id == id)
            .map_or(0, |c| c.out.iter().map(|o| o.1.len()).sum())
    }

    /// Client: sends CHANNEL_OPEN "session".
    pub fn open_session(&mut self, t: &mut Transport) -> u32 {
        let id = self.next;
        self.next += 1;
        self.chans.push(Chan::new(id, 0, false));
        let mut w = Writer::msg(msg::CHANNEL_OPEN);
        w.str("session").u32(id).u32(WINDOW).u32(MAX_PACKET);
        t.send(w.take());
        id
    }

    /// Server: accepts a CHANNEL_OPEN; returns our id.
    pub fn accept(&mut self, t: &mut Transport, remote: u32, window: u32, max: u32) -> u32 {
        let id = self.next;
        self.next += 1;
        let mut c = Chan::new(id, remote, true);
        c.remote_window = window;
        c.remote_max = max.clamp(1, MAX_PACKET);
        self.chans.push(c);
        let mut w = Writer::msg(msg::CHANNEL_OPEN_CONFIRMATION);
        w.u32(remote).u32(id).u32(WINDOW).u32(MAX_PACKET);
        t.send(w.take());
        id
    }

    pub fn data(&mut self, t: &mut Transport, id: u32, ext: bool, d: &[u8]) {
        if let Some(c) = self.get(id) {
            if !c.eof_pending && !d.is_empty() {
                c.out.push_back((ext, d.to_vec()));
            }
        }
        self.flush(t, id);
    }

    pub fn eof(&mut self, t: &mut Transport, id: u32) {
        if let Some(c) = self.get(id) {
            c.eof_pending = true;
        }
        self.flush(t, id);
    }

    pub fn close(&mut self, t: &mut Transport, id: u32) {
        if let Some(c) = self.get(id) {
            c.close_pending = true;
        }
        self.flush(t, id);
    }

    /// Sends a channel request.
    pub fn request(&mut self, t: &mut Transport, id: u32, name: &str, reply: bool, body: &[u8]) {
        if let Some(c) = self.get(id) {
            let mut w = Writer::msg(msg::CHANNEL_REQUEST);
            w.u32(c.remote).str(name).bool(reply).raw(body);
            t.send(w.take());
        }
    }

    /// Replies to a request (CHANNEL_SUCCESS or FAILURE).
    pub fn reply(&mut self, t: &mut Transport, id: u32, ok: bool) {
        if let Some(c) = self.get(id) {
            let mut w = Writer::msg(if ok {
                msg::CHANNEL_SUCCESS
            } else {
                msg::CHANNEL_FAILURE
            });
            w.u32(c.remote);
            t.send(w.take());
        }
    }

    fn flush(&mut self, t: &mut Transport, id: u32) {
        let Some(c) = self.get(id) else { return };
        if !c.open {
            return;
        }
        while let Some((ext, d)) = c.out.front_mut() {
            let n = d
                .len()
                .min(c.remote_window as usize)
                .min(c.remote_max as usize);
            if n == 0 {
                break;
            }
            let mut w = Writer::msg(if *ext {
                msg::CHANNEL_EXTENDED_DATA
            } else {
                msg::CHANNEL_DATA
            });
            w.u32(c.remote);
            if *ext {
                w.u32(1);
            }
            w.string(&d[..n]);
            t.send(w.take());
            c.remote_window -= n as u32;
            d.drain(..n);
            if d.is_empty() {
                c.out.pop_front();
            }
        }
        if c.out.is_empty() && c.eof_pending && !c.eof_sent && !c.close_sent {
            c.eof_sent = true;
            let mut w = Writer::msg(msg::CHANNEL_EOF);
            w.u32(c.remote);
            t.send(w.take());
        }
        if c.out.is_empty() && c.close_pending && !c.close_sent {
            c.close_sent = true;
            let mut w = Writer::msg(msg::CHANNEL_CLOSE);
            w.u32(c.remote);
            t.send(w.take());
        }
    }

    fn forget_if_done(&mut self, id: u32, events: &mut VecDeque<Event>) {
        if let Some(i) = self.chans.iter().position(|c| c.id == id) {
            if self.chans[i].close_sent && self.chans[i].close_recv {
                self.chans.remove(i);
                events.push_back(Event::Closed(id));
            }
        }
    }

    /// Handles a channel message; returns Ok(false) if `p` is not one.
    /// Requests are handed back through `on_request` (id, name,
    /// want_reply, rest of message).
    pub fn handle(
        &mut self,
        t: &mut Transport,
        p: &[u8],
        events: &mut VecDeque<Event>,
        on_request: &mut OnRequest,
    ) -> Result<bool> {
        let mut r = Reader::new(&p[1..]);
        match p[0] {
            msg::CHANNEL_OPEN_CONFIRMATION => {
                let id = r.u32()?;
                let remote = r.u32()?;
                let window = r.u32()?;
                let max = r.u32()?;
                let c = self.get(id).ok_or(Error::Decode)?;
                c.remote = remote;
                c.remote_window = window;
                c.remote_max = max.clamp(1, MAX_PACKET);
                c.open = true;
                events.push_back(Event::ChannelOpened(id));
                self.flush(t, id);
            }
            msg::CHANNEL_OPEN_FAILURE => {
                let id = r.u32()?;
                let _code = r.u32()?;
                let text = r.str().unwrap_or("").to_string();
                self.chans.retain(|c| c.id != id);
                events.push_back(Event::ChannelOpenFailed(id, text));
            }
            msg::CHANNEL_WINDOW_ADJUST => {
                let id = r.u32()?;
                let n = r.u32()?;
                if let Some(c) = self.get(id) {
                    c.remote_window = c.remote_window.saturating_add(n);
                }
                self.flush(t, id);
            }
            msg::CHANNEL_DATA | msg::CHANNEL_EXTENDED_DATA => {
                let id = r.u32()?;
                let ext = p[0] == msg::CHANNEL_EXTENDED_DATA;
                if ext {
                    r.u32()?;
                }
                let d = r.string()?;
                if let Some(c) = self.get(id) {
                    c.consumed += d.len() as u32;
                    if c.consumed >= WINDOW / 2 {
                        let mut w = Writer::msg(msg::CHANNEL_WINDOW_ADJUST);
                        w.u32(c.remote).u32(c.consumed);
                        c.consumed = 0;
                        t.send(w.take());
                    }
                    events.push_back(if ext {
                        Event::ExtData(id, d.to_vec())
                    } else {
                        Event::Data(id, d.to_vec())
                    });
                }
            }
            msg::CHANNEL_EOF => {
                let id = r.u32()?;
                events.push_back(Event::Eof(id));
            }
            msg::CHANNEL_CLOSE => {
                let id = r.u32()?;
                if let Some(c) = self.get(id) {
                    c.close_recv = true;
                    c.out.clear();
                    c.close_pending = true;
                }
                self.flush(t, id);
                self.forget_if_done(id, events);
            }
            msg::CHANNEL_REQUEST => {
                let id = r.u32()?;
                let name = r.str()?;
                let want = r.bool()?;
                let rest = r.rest();
                if self.exists(id) {
                    on_request(self, t, id, name, want, rest);
                }
            }
            msg::CHANNEL_SUCCESS | msg::CHANNEL_FAILURE => {
                let id = r.u32()?;
                events.push_back(Event::RequestReply(id, p[0] == msg::CHANNEL_SUCCESS));
            }
            msg::GLOBAL_REQUEST => {
                let _name = r.str()?;
                if r.bool()? {
                    t.send(alloc::vec![msg::REQUEST_FAILURE]);
                }
            }
            msg::REQUEST_SUCCESS | msg::REQUEST_FAILURE => {}
            _ => return Ok(false),
        }
        // A close we were waiting to send may now be possible.
        let ids: Vec<u32> = self.chans.iter().map(|c| c.id).collect();
        for id in ids {
            self.forget_if_done(id, events);
        }
        Ok(true)
    }
}

impl Chan {
    fn new(id: u32, remote: u32, open: bool) -> Chan {
        Chan {
            id,
            remote,
            open,
            consumed: 0,
            remote_window: 0,
            remote_max: MAX_PACKET,
            out: VecDeque::new(),
            eof_pending: false,
            eof_sent: false,
            close_pending: false,
            close_sent: false,
            close_recv: false,
        }
    }
}

/// Encodes a request body for `Channels::request`.
pub fn request_body(req: &Request) -> (&'static str, Vec<u8>) {
    let mut w = Writer::new();
    let name = match req {
        Request::Pty {
            term,
            cols,
            rows,
            modes,
        } => {
            w.str(term)
                .u32(*cols)
                .u32(*rows)
                .u32(0)
                .u32(0)
                .string(modes);
            "pty-req"
        }
        Request::Shell => "shell",
        Request::Exec(c) => {
            w.str(c);
            "exec"
        }
        Request::Env(k, v) => {
            w.str(k).str(v);
            "env"
        }
        Request::WindowChange { cols, rows } => {
            w.u32(*cols).u32(*rows).u32(0).u32(0);
            "window-change"
        }
        Request::Signal(s) => {
            w.str(s);
            "signal"
        }
    };
    (name, w.take())
}

/// Decodes a session request; None for ones we do not support.
pub fn parse_request(name: &str, body: &[u8]) -> Option<Request> {
    let mut r = Reader::new(body);
    Some(match name {
        "pty-req" => Request::Pty {
            term: r.str().ok()?.to_string(),
            cols: r.u32().ok()?,
            rows: r.u32().ok()?,
            modes: {
                r.u32().ok()?;
                r.u32().ok()?;
                r.string().ok()?.to_vec()
            },
        },
        "shell" => Request::Shell,
        "exec" => Request::Exec(String::from_utf8_lossy(r.string().ok()?).into_owned()),
        "env" => Request::Env(r.str().ok()?.to_string(), r.str().ok()?.to_string()),
        "window-change" => Request::WindowChange {
            cols: r.u32().ok()?,
            rows: r.u32().ok()?,
        },
        "signal" => Request::Signal(r.str().ok()?.to_string()),
        _ => return None,
    })
}
