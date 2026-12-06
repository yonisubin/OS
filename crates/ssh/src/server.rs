//! The server side: user authentication and session channels.

use crate::conn::{parse_request, Channels, Event};
use crate::keys::{Ed25519Key, PublicKey};
use crate::msg;
use crate::transport::{Role, Transport};
use crate::wire::{Reader, Writer};
use crate::{Error, Result};
use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Failed attempts allowed before disconnecting.
pub const MAX_AUTH_FAILURES: u32 = 6;

/// Decides who may log in.
pub trait Auth {
    fn password(&mut self, user: &str, password: &str) -> bool;
    fn key_allowed(&mut self, user: &str, key: &PublicKey) -> bool;
}

pub struct Server {
    pub t: Transport,
    chans: Channels,
    events: VecDeque<Event>,
    user: Option<String>,
    failures: u32,
    /// Methods offered after a failure.
    pub methods: Vec<&'static str>,
}

impl Server {
    pub fn new(host_key: Ed25519Key, seed: [u8; 32]) -> Server {
        Server {
            t: Transport::new(Role::Server(host_key), seed),
            chans: Channels::default(),
            events: VecDeque::new(),
            user: None,
            failures: 0,
            methods: alloc::vec!["publickey", "password"],
        }
    }

    pub fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }

    pub fn take_output(&mut self) -> Vec<u8> {
        self.t.take_output()
    }

    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    pub fn feed(&mut self, data: &[u8], auth: &mut dyn Auth) -> Result<()> {
        self.t.feed(data)?;
        while let Some(p) = self.t.recv() {
            self.handle(&p, auth)?;
        }
        Ok(())
    }

    fn fail(&mut self) -> Result<()> {
        self.failures += 1;
        if self.failures >= MAX_AUTH_FAILURES {
            self.t.disconnect(14, "too many authentication failures");
            return Err(Error::Auth);
        }
        let mut w = Writer::msg(msg::USERAUTH_FAILURE);
        w.name_list(&self.methods).bool(false);
        self.t.send(w.take());
        Ok(())
    }

    fn handle(&mut self, p: &[u8], auth: &mut dyn Auth) -> Result<()> {
        let mut r = Reader::new(&p[1..]);
        match p[0] {
            msg::SERVICE_REQUEST => {
                let name = r.str()?;
                if name != "ssh-userauth" {
                    self.t.disconnect(7, "service not available");
                    return Err(Error::Protocol("unknown service".into()));
                }
                let mut w = Writer::msg(msg::SERVICE_ACCEPT);
                w.str(name);
                self.t.send(w.take());
            }
            msg::USERAUTH_REQUEST => {
                if self.user.is_some() {
                    return Ok(()); // already authenticated: ignore
                }
                let user = r.str()?.to_string();
                let service = r.str()?;
                let method = r.str()?;
                if service != "ssh-connection" {
                    return self.fail();
                }
                match method {
                    "password" if self.methods.contains(&"password") => {
                        r.bool()?;
                        let pw = r.str()?;
                        if auth.password(&user, pw) {
                            self.success(user);
                        } else {
                            self.fail()?;
                        }
                    }
                    "publickey" if self.methods.contains(&"publickey") => {
                        let signed = r.bool()?;
                        let alg = r.str()?;
                        let blob = r.string()?;
                        let key = match PublicKey::from_blob(blob) {
                            Some(k) if k.accepts(alg) => k,
                            _ => return self.fail(),
                        };
                        if !auth.key_allowed(&user, &key) {
                            return self.fail();
                        }
                        if !signed {
                            let mut w = Writer::msg(msg::USERAUTH_PK_OK);
                            w.str(alg).string(blob);
                            self.t.send(w.take());
                            return Ok(());
                        }
                        let sig = r.string()?;
                        let mut data = Writer::new();
                        data.string(self.t.session_id())
                            .u8(msg::USERAUTH_REQUEST)
                            .str(&user)
                            .str("ssh-connection")
                            .str("publickey")
                            .bool(true)
                            .str(alg)
                            .string(blob);
                        if key.verify(&data.0, sig) {
                            self.success(user);
                        } else {
                            self.fail()?;
                        }
                    }
                    // "none" and unknown methods list what we accept
                    // (not counted as a failure for "none").
                    "none" => {
                        let mut w = Writer::msg(msg::USERAUTH_FAILURE);
                        w.name_list(&self.methods).bool(false);
                        self.t.send(w.take());
                    }
                    _ => self.fail()?,
                }
            }
            _ => {
                if self.user.is_none() {
                    return Err(Error::Protocol("message before authentication".into()));
                }
                if p[0] == msg::CHANNEL_OPEN {
                    let kind = r.str()?;
                    let remote = r.u32()?;
                    let window = r.u32()?;
                    let max = r.u32()?;
                    if kind == "session" {
                        let id = self.chans.accept(&mut self.t, remote, window, max);
                        self.events.push_back(Event::SessionOpened(id));
                    } else {
                        let mut w = Writer::msg(msg::CHANNEL_OPEN_FAILURE);
                        w.u32(remote)
                            .u32(1)
                            .str("only session channels are supported")
                            .str("");
                        self.t.send(w.take());
                    }
                    return Ok(());
                }
                let events = &mut self.events;
                let mut on_request = |ch: &mut Channels,
                                      t: &mut Transport,
                                      id: u32,
                                      name: &str,
                                      want: bool,
                                      body: &[u8]| {
                    match parse_request(name, body) {
                        Some(req) => {
                            if want {
                                ch.reply(t, id, true);
                            }
                            events.push_back(Event::Request(id, req));
                        }
                        None => {
                            if want {
                                ch.reply(t, id, false);
                            }
                        }
                    }
                };
                let mut evs = VecDeque::new();
                let known = self
                    .chans
                    .handle(&mut self.t, p, &mut evs, &mut on_request)?;
                self.events.extend(evs);
                if !known {
                    let mut w = Writer::msg(msg::UNIMPLEMENTED);
                    w.u32(0);
                    self.t.send(w.take());
                }
            }
        }
        Ok(())
    }

    fn success(&mut self, user: String) {
        self.t.send(alloc::vec![msg::USERAUTH_SUCCESS]);
        self.events.push_back(Event::LoggedIn(user.clone()));
        self.user = Some(user);
    }

    pub fn data(&mut self, ch: u32, d: &[u8]) {
        self.chans.data(&mut self.t, ch, false, d);
    }

    pub fn ext_data(&mut self, ch: u32, d: &[u8]) {
        self.chans.data(&mut self.t, ch, true, d);
    }

    pub fn pending(&self, ch: u32) -> usize {
        self.chans.pending(ch)
    }

    pub fn exit_status(&mut self, ch: u32, code: u32) {
        let mut w = Writer::new();
        w.u32(code);
        self.chans
            .request(&mut self.t, ch, "exit-status", false, &w.0);
    }

    pub fn exit_signal(&mut self, ch: u32, sig: &str) {
        let mut w = Writer::new();
        w.str(sig).bool(false).str("").str("");
        self.chans
            .request(&mut self.t, ch, "exit-signal", false, &w.0);
    }

    pub fn eof(&mut self, ch: u32) {
        self.chans.eof(&mut self.t, ch);
    }

    pub fn close(&mut self, ch: u32) {
        self.chans.close(&mut self.t, ch);
    }
}
