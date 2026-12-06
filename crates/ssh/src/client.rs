//! The client side: user authentication and session channels.

use crate::conn::{request_body, Channels, Event, Request};
use crate::keys::{Ed25519Key, PublicKey, ED25519};
use crate::msg;
use crate::transport::{Role, Transport};
use crate::wire::{Reader, Writer};
use crate::{Error, Result};
use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub struct Client {
    pub t: Transport,
    user: String,
    chans: Channels,
    events: VecDeque<Event>,
    authed: bool,
}

impl Client {
    pub fn new(user: &str, seed: [u8; 32]) -> Client {
        let mut t = Transport::new(Role::Client, seed);
        // Held until the key exchange finishes.
        let mut w = Writer::msg(msg::SERVICE_REQUEST);
        w.str("ssh-userauth");
        t.send(w.take());
        Client {
            t,
            user: user.to_string(),
            chans: Channels::default(),
            events: VecDeque::new(),
            authed: false,
        }
    }

    /// The server's host key (once the key exchange is done).
    pub fn host_key(&self) -> Option<PublicKey> {
        self.t.host_key().and_then(PublicKey::from_blob)
    }

    pub fn is_authenticated(&self) -> bool {
        self.authed
    }

    pub fn take_output(&mut self) -> Vec<u8> {
        self.t.take_output()
    }

    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    pub fn feed(&mut self, data: &[u8]) -> Result<()> {
        self.t.feed(data)?;
        while let Some(p) = self.t.recv() {
            self.handle(&p)?;
        }
        Ok(())
    }

    fn handle(&mut self, p: &[u8]) -> Result<()> {
        let mut r = Reader::new(&p[1..]);
        match p[0] {
            msg::SERVICE_ACCEPT => self.events.push_back(Event::AuthReady),
            msg::USERAUTH_BANNER => {
                let text = r.str().unwrap_or("").to_string();
                self.events.push_back(Event::Banner(text));
            }
            msg::USERAUTH_SUCCESS => {
                self.authed = true;
                self.events.push_back(Event::AuthOk);
            }
            msg::USERAUTH_FAILURE => {
                let methods = r.name_list()?.iter().map(|m| m.to_string()).collect();
                self.events.push_back(Event::AuthFailed(methods));
            }
            msg::USERAUTH_PK_OK => {}
            _ => {
                let mut on_request = |ch: &mut Channels,
                                      t: &mut Transport,
                                      id: u32,
                                      name: &str,
                                      want: bool,
                                      body: &[u8]| {
                    let mut r = Reader::new(body);
                    match name {
                        "exit-status" => {
                            if let Ok(code) = r.u32() {
                                self.events.push_back(Event::ExitStatus(id, code));
                            }
                        }
                        "exit-signal" => {
                            if let Ok(sig) = r.str() {
                                self.events
                                    .push_back(Event::ExitSignal(id, sig.to_string()));
                            }
                        }
                        _ => {
                            if want {
                                ch.reply(t, id, false);
                            }
                        }
                    }
                };
                let events = &mut VecDeque::new();
                let known = self.chans.handle(&mut self.t, p, events, &mut on_request)?;
                self.events.extend(events.drain(..));
                if !known {
                    return Err(Error::Protocol("unexpected message".into()));
                }
            }
        }
        Ok(())
    }

    fn auth_request(&self, method: &str) -> Writer {
        let mut w = Writer::msg(msg::USERAUTH_REQUEST);
        w.str(&self.user).str("ssh-connection").str(method);
        w
    }

    /// Asks which methods the server accepts (expect AuthFailed).
    pub fn auth_none(&mut self) {
        let w = self.auth_request("none");
        self.t.send(w.0);
    }

    pub fn auth_password(&mut self, password: &str) {
        let mut w = self.auth_request("password");
        w.bool(false).str(password);
        self.t.send(w.0);
    }

    /// Sends a signed publickey request.
    pub fn auth_publickey(&mut self, key: &Ed25519Key) {
        let blob = key.public_blob();
        let mut signed = Writer::new();
        signed
            .string(self.t.session_id())
            .u8(msg::USERAUTH_REQUEST)
            .str(&self.user)
            .str("ssh-connection")
            .str("publickey")
            .bool(true)
            .str(ED25519)
            .string(&blob);
        let sig = key.sign(&signed.0);
        let mut w = self.auth_request("publickey");
        w.bool(true).str(ED25519).string(&blob).string(&sig);
        self.t.send(w.0);
    }

    pub fn open_session(&mut self) -> u32 {
        self.chans.open_session(&mut self.t)
    }

    pub fn request(&mut self, ch: u32, req: &Request, want_reply: bool) {
        let (name, body) = request_body(req);
        self.chans.request(&mut self.t, ch, name, want_reply, &body);
    }

    pub fn data(&mut self, ch: u32, d: &[u8]) {
        self.chans.data(&mut self.t, ch, false, d);
    }

    /// Bytes waiting for window space.
    pub fn pending(&self, ch: u32) -> usize {
        self.chans.pending(ch)
    }

    pub fn eof(&mut self, ch: u32) {
        self.chans.eof(&mut self.t, ch);
    }

    pub fn close(&mut self, ch: u32) {
        self.chans.close(&mut self.t, ch);
    }

    pub fn disconnect(&mut self) {
        self.t.disconnect(11, "disconnected by user");
    }
}
