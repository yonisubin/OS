//! The transport layer (RFC 4253): identification strings, the binary
//! packet protocol, algorithm negotiation and curve25519-sha256 key
//! exchange (RFC 8731), with OpenSSH's strict key exchange.

use crate::cipher::{self, Cipher};
use crate::drbg::Drbg;
use crate::keys::{Ed25519Key, PublicKey, ED25519, SIG_ALGS};
use crate::msg;
use crate::wire::{Reader, Writer};
use crate::{Error, Result, VERSION};
use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use crypto::sha2::{self, Sha256};
use crypto::x25519;

const KEX_ALGS: [&str; 2] = ["curve25519-sha256", "curve25519-sha256@libssh.org"];
const STRICT_C: &str = "kex-strict-c-v00@openssh.com";
const STRICT_S: &str = "kex-strict-s-v00@openssh.com";
/// Largest packet accepted (RFC 4253 asks for at least 35000).
const MAX_PACKET: usize = 256 * 1024;

pub enum Role {
    Client,
    Server(Ed25519Key),
}

struct Kex {
    ours: Vec<u8>,
    theirs: Option<Vec<u8>>,
    /// Negotiated (c2s cipher, s2c cipher).
    ciphers: Option<(&'static str, &'static str)>,
    /// Client ephemeral secret.
    secret: [u8; 32],
    sent_newkeys: bool,
    next_opener: Option<Cipher>,
    /// The peer guessed its first kex packet wrong: drop it.
    skip_guess: bool,
}

pub struct Transport {
    role: Role,
    pub rng: Drbg,
    v_ours: Vec<u8>,
    v_theirs: Option<Vec<u8>>,
    inbuf: Vec<u8>,
    out: Vec<u8>,
    send_seq: u32,
    recv_seq: u32,
    sealer: Cipher,
    opener: Cipher,
    session_id: Option<Vec<u8>>,
    kex: Option<Kex>,
    strict: bool,
    ready: bool,
    peer_ext_info: bool,
    held: VecDeque<Vec<u8>>,
    inbox: VecDeque<Vec<u8>>,
    host_key: Option<Vec<u8>>,
    /// Number of completed key exchanges.
    pub kex_count: u32,
}

impl Transport {
    /// Starts a connection: our identification line and first KEXINIT
    /// are queued at once.
    pub fn new(role: Role, seed: [u8; 32]) -> Transport {
        let mut t = Transport {
            role,
            rng: Drbg::new(seed),
            v_ours: VERSION.as_bytes().to_vec(),
            v_theirs: None,
            inbuf: Vec::new(),
            out: Vec::new(),
            send_seq: 0,
            recv_seq: 0,
            sealer: Cipher::None,
            opener: Cipher::None,
            session_id: None,
            kex: None,
            strict: false,
            ready: false,
            peer_ext_info: false,
            held: VecDeque::new(),
            inbox: VecDeque::new(),
            host_key: None,
            kex_count: 0,
        };
        t.out.extend_from_slice(VERSION.as_bytes());
        t.out.extend_from_slice(b"\r\n");
        t.start_kex();
        t
    }

    fn is_client(&self) -> bool {
        matches!(self.role, Role::Client)
    }

    /// Whether the first key exchange has finished.
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn session_id(&self) -> &[u8] {
        self.session_id.as_deref().unwrap_or(&[])
    }

    /// The server's host key blob (client side, after key exchange).
    pub fn host_key(&self) -> Option<&[u8]> {
        self.host_key.as_deref()
    }

    /// The peer's identification string.
    pub fn peer_version(&self) -> Option<String> {
        self.v_theirs
            .as_ref()
            .map(|v| String::from_utf8_lossy(v).into_owned())
    }

    pub fn take_output(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.out)
    }

    /// The next connection-layer message received.
    pub fn recv(&mut self) -> Option<Vec<u8>> {
        self.inbox.pop_front()
    }

    /// Sends a message, holding it while a key exchange is running.
    pub fn send(&mut self, payload: Vec<u8>) {
        if self.kex.is_some() || !self.ready {
            self.held.push_back(payload);
        } else {
            self.write_packet(&payload);
        }
    }

    /// Starts a key exchange (re-keying when already connected).
    pub fn rekey(&mut self) {
        if self.kex.is_none() {
            self.start_kex();
        }
    }

    /// Sends a DISCONNECT (reason 11 is "by application").
    pub fn disconnect(&mut self, reason: u32, text: &str) {
        let mut w = Writer::msg(msg::DISCONNECT);
        w.u32(reason).str(text).str("");
        self.write_packet(&w.0);
    }

    fn start_kex(&mut self) {
        let mut kex: Vec<&str> = KEX_ALGS.to_vec();
        if self.kex_count == 0 {
            if self.is_client() {
                kex.extend(["ext-info-c", STRICT_C]);
            } else {
                kex.extend(["ext-info-s", STRICT_S]);
            }
        }
        let mut w = Writer::msg(msg::KEXINIT);
        w.raw(&self.rng.array::<16>())
            .name_list(&kex)
            .name_list(&[ED25519])
            .name_list(&cipher::OFFERED)
            .name_list(&cipher::OFFERED)
            .name_list(&["hmac-sha2-256"])
            .name_list(&["hmac-sha2-256"])
            .name_list(&["none"])
            .name_list(&["none"])
            .name_list(&[])
            .name_list(&[])
            .bool(false)
            .u32(0);
        let ours = w.take();
        self.write_packet(&ours);
        self.kex = Some(Kex {
            ours,
            theirs: None,
            ciphers: None,
            secret: [0; 32],
            sent_newkeys: false,
            next_opener: None,
            skip_guess: false,
        });
    }

    /// Takes received bytes and processes every complete packet.
    pub fn feed(&mut self, data: &[u8]) -> Result<()> {
        self.inbuf.extend_from_slice(data);
        if self.v_theirs.is_none() {
            loop {
                let Some(nl) = self.inbuf.iter().position(|&b| b == b'\n') else {
                    if self.inbuf.len() > 8192 {
                        return Err(Error::Protocol("no SSH identification".into()));
                    }
                    return Ok(());
                };
                let mut line: Vec<u8> = self.inbuf.drain(..=nl).collect();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if line.starts_with(b"SSH-") {
                    if !line.starts_with(b"SSH-2.0-") && !line.starts_with(b"SSH-1.99-") {
                        return Err(Error::Protocol("unsupported protocol version".into()));
                    }
                    self.v_theirs = Some(line);
                    break;
                }
                // Other lines may precede the server's identification.
            }
        }
        loop {
            if self.inbuf.len() < 4 {
                return Ok(());
            }
            let len = self.opener.length(self.recv_seq, &self.inbuf[..4]) as usize;
            if !(5..=MAX_PACKET).contains(&len) {
                return Err(Error::Protocol("bad packet length".into()));
            }
            let total = 4 + len + self.opener.tag_len();
            if self.inbuf.len() < total {
                return Ok(());
            }
            let packet: Vec<u8> = self.inbuf.drain(..total).collect();
            let body = self
                .opener
                .open(self.recv_seq, &packet)
                .ok_or_else(|| Error::Protocol("packet authentication failed".into()))?;
            self.recv_seq = self.recv_seq.wrapping_add(1);
            let pad = body[0] as usize;
            if pad < 4 || pad + 1 > body.len() {
                return Err(Error::Protocol("bad padding".into()));
            }
            let payload = body[1..body.len() - pad].to_vec();
            if payload.is_empty() {
                return Err(Error::Protocol("empty packet".into()));
            }
            self.handle(payload)?;
        }
    }

    fn handle(&mut self, p: Vec<u8>) -> Result<()> {
        let t = p[0];
        let kex_msg = matches!(t, msg::KEXINIT | msg::NEWKEYS | 30..=49);
        if self.strict && !self.ready && !kex_msg && t != msg::DISCONNECT {
            return Err(Error::Protocol(
                "unexpected message during strict key exchange".into(),
            ));
        }
        match t {
            msg::DISCONNECT => {
                let mut r = Reader::new(&p[1..]);
                let code = r.u32().unwrap_or(0);
                let text = r.str().unwrap_or("").to_string();
                Err(Error::Disconnect(code, text))
            }
            msg::IGNORE | msg::DEBUG | msg::UNIMPLEMENTED => Ok(()),
            msg::EXT_INFO => Ok(()),
            msg::KEXINIT => self.on_kexinit(p),
            msg::NEWKEYS => self.on_newkeys(),
            msg::KEX_ECDH_INIT | msg::KEX_ECDH_REPLY => {
                if let Some(k) = self.kex.as_mut() {
                    if k.skip_guess {
                        k.skip_guess = false;
                        return Ok(());
                    }
                }
                if t == msg::KEX_ECDH_INIT && !self.is_client() {
                    self.on_ecdh_init(&p)
                } else if t == msg::KEX_ECDH_REPLY && self.is_client() {
                    self.on_ecdh_reply(&p)
                } else {
                    Err(Error::Protocol("unexpected key exchange message".into()))
                }
            }
            30..=49 => Err(Error::Protocol("unsupported key exchange message".into())),
            _ => {
                if !self.ready {
                    return Err(Error::Protocol("message before key exchange".into()));
                }
                self.inbox.push_back(p);
                Ok(())
            }
        }
    }

    fn on_kexinit(&mut self, theirs: Vec<u8>) -> Result<()> {
        if self.kex.as_ref().is_some_and(|k| k.theirs.is_some()) {
            return Err(Error::Protocol("unexpected KEXINIT".into()));
        }
        if self.kex.is_none() {
            self.start_kex();
        }
        let mut r = Reader::new(&theirs[1..]);
        r.bytes(16)?;
        let mut lists = Vec::new();
        for _ in 0..10 {
            lists.push(r.name_list()?);
        }
        let follows = r.bool()?;
        let client = self.is_client();
        let pick = |i: usize, ours: &[&'static str]| -> Option<&'static str> {
            let peer = &lists[i];
            if client {
                ours.iter().copied().find(|o| peer.contains(o))
            } else {
                peer.iter()
                    .find_map(|p| ours.iter().copied().find(|o| o == p))
            }
        };
        let none = Error::Protocol;
        let kex = pick(0, &KEX_ALGS).ok_or_else(|| none("no common key exchange".into()))?;
        pick(1, &[ED25519]).ok_or_else(|| none("no common host key type".into()))?;
        let c2s = pick(2, &cipher::OFFERED).ok_or_else(|| none("no common cipher".into()))?;
        let s2c = pick(3, &cipher::OFFERED).ok_or_else(|| none("no common cipher".into()))?;
        pick(6, &["none"]).ok_or_else(|| none("no common compression".into()))?;
        pick(7, &["none"]).ok_or_else(|| none("no common compression".into()))?;
        if self.kex_count == 0 {
            let marker = if client { STRICT_S } else { STRICT_C };
            self.strict = lists[0].contains(&marker);
            if self.strict && self.recv_seq != 1 {
                return Err(Error::Protocol("KEXINIT was not the first packet".into()));
            }
            self.peer_ext_info = !client && lists[0].contains(&"ext-info-c");
        }
        let guess_right = lists[0].first() == Some(&kex) && lists[1].first() == Some(&ED25519);
        let k = self.kex.as_mut().unwrap();
        k.theirs = Some(theirs);
        k.ciphers = Some((c2s, s2c));
        k.skip_guess = follows && !guess_right;
        if client {
            k.secret = self.rng.array();
            let q = x25519::public_key(&k.secret);
            let mut w = Writer::msg(msg::KEX_ECDH_INIT);
            w.string(&q);
            self.write_packet(&w.0);
        }
        Ok(())
    }

    /// The exchange hash H.
    fn exchange_hash(&self, k_s: &[u8], q_c: &[u8], q_s: &[u8], k: &[u8]) -> Vec<u8> {
        let kx = self.kex.as_ref().unwrap();
        let theirs = kx.theirs.as_deref().unwrap();
        let v_theirs = self.v_theirs.as_deref().unwrap_or(&[]);
        let (v_c, v_s, i_c, i_s) = if self.is_client() {
            (&self.v_ours[..], v_theirs, &kx.ours[..], theirs)
        } else {
            (v_theirs, &self.v_ours[..], theirs, &kx.ours[..])
        };
        let mut w = Writer::new();
        w.string(v_c)
            .string(v_s)
            .string(i_c)
            .string(i_s)
            .string(k_s)
            .string(q_c)
            .string(q_s)
            .mpint(k);
        sha2::sha256(&w.0).to_vec()
    }

    fn on_ecdh_init(&mut self, p: &[u8]) -> Result<()> {
        if self.kex.as_ref().is_none_or(|k| k.ciphers.is_none()) {
            return Err(Error::Protocol("ECDH_INIT before KEXINIT".into()));
        }
        let mut r = Reader::new(&p[1..]);
        let q_c: [u8; 32] = r.string()?.try_into().map_err(|_| Error::Decode)?;
        let secret: [u8; 32] = self.rng.array();
        let q_s = x25519::public_key(&secret);
        let k =
            x25519::shared(&secret, &q_c).ok_or_else(|| Error::Protocol("bad key share".into()))?;
        let Role::Server(host) = &self.role else {
            unreachable!()
        };
        let host = host.clone();
        let k_s = host.public_blob();
        let h = self.exchange_hash(&k_s, &q_c, &q_s, &k);
        let mut w = Writer::msg(msg::KEX_ECDH_REPLY);
        w.string(&k_s).string(&q_s).string(&host.sign(&h));
        self.write_packet(&w.0);
        self.finish_kex(&k, &h);
        Ok(())
    }

    fn on_ecdh_reply(&mut self, p: &[u8]) -> Result<()> {
        if self.kex.as_ref().is_none_or(|k| k.ciphers.is_none()) {
            return Err(Error::Protocol("ECDH_REPLY before KEXINIT".into()));
        }
        let mut r = Reader::new(&p[1..]);
        let k_s = r.string()?.to_vec();
        let q_s: [u8; 32] = r.string()?.try_into().map_err(|_| Error::Decode)?;
        let sig = r.string()?;
        let secret = self.kex.as_ref().unwrap().secret;
        let q_c = x25519::public_key(&secret);
        let k =
            x25519::shared(&secret, &q_s).ok_or_else(|| Error::Protocol("bad key share".into()))?;
        let h = self.exchange_hash(&k_s, &q_c, &q_s, &k);
        let key = PublicKey::from_blob(&k_s).ok_or(Error::HostKey)?;
        if !matches!(key, PublicKey::Ed25519(_)) || !key.verify(&h, sig) {
            return Err(Error::HostKey);
        }
        // A re-key must keep the same host key.
        if let Some(old) = &self.host_key {
            if *old != k_s {
                return Err(Error::HostKey);
            }
        }
        self.host_key = Some(k_s);
        self.finish_kex(&k, &h);
        Ok(())
    }

    /// Derives keys, sends NEWKEYS and switches our sending keys.
    fn finish_kex(&mut self, k: &[u8], h: &[u8]) {
        if self.session_id.is_none() {
            self.session_id = Some(h.to_vec());
        }
        let mut kw = Writer::new();
        kw.mpint(k);
        let kenc = kw.take();
        let sid = self.session_id.clone().unwrap();
        let derive = |letter: u8, need: usize| -> Vec<u8> {
            let mut hs = Sha256::new();
            hs.update(&kenc);
            hs.update(h);
            hs.update(&[letter]);
            hs.update(&sid);
            let mut out = hs.finish().to_vec();
            while out.len() < need {
                let mut hs = Sha256::new();
                hs.update(&kenc);
                hs.update(h);
                hs.update(&out);
                out.extend_from_slice(&hs.finish());
            }
            out.truncate(need);
            out
        };
        let (c2s, s2c) = self.kex.as_ref().unwrap().ciphers.unwrap();
        let (kl1, il1) = cipher::sizes(c2s);
        let (kl2, il2) = cipher::sizes(s2c);
        let c2s_c = Cipher::new(c2s, &derive(b'C', kl1), &derive(b'A', il1));
        let s2c_c = Cipher::new(s2c, &derive(b'D', kl2), &derive(b'B', il2));
        let (seal, open) = if self.is_client() {
            (c2s_c, s2c_c)
        } else {
            (s2c_c, c2s_c)
        };
        self.write_packet(&[msg::NEWKEYS]);
        self.sealer = seal;
        if self.strict {
            self.send_seq = 0;
        }
        if !self.is_client() && self.peer_ext_info && self.kex_count == 0 {
            let mut w = Writer::msg(msg::EXT_INFO);
            w.u32(1).str("server-sig-algs").str(SIG_ALGS);
            self.write_packet(&w.0);
        }
        let kx = self.kex.as_mut().unwrap();
        kx.sent_newkeys = true;
        kx.next_opener = Some(open);
    }

    fn on_newkeys(&mut self) -> Result<()> {
        let Some(kx) = self.kex.as_mut() else {
            return Err(Error::Protocol("unexpected NEWKEYS".into()));
        };
        let Some(open) = kx.next_opener.take() else {
            return Err(Error::Protocol("NEWKEYS before key exchange".into()));
        };
        self.opener = open;
        if self.strict {
            self.recv_seq = 0;
        }
        self.kex = None;
        self.ready = true;
        self.kex_count += 1;
        while let Some(m) = self.held.pop_front() {
            self.write_packet(&m);
        }
        Ok(())
    }

    fn write_packet(&mut self, payload: &[u8]) {
        let block = self.sealer.block();
        let base = 1 + payload.len() + if self.sealer.length_in_block() { 4 } else { 0 };
        let mut pad = block - base % block;
        if pad < 4 {
            pad += block;
        }
        let len = 1 + payload.len() + pad;
        let mut p = Vec::with_capacity(4 + len + 16);
        p.extend_from_slice(&(len as u32).to_be_bytes());
        p.push(pad as u8);
        p.extend_from_slice(payload);
        let mut padding = [0u8; 32];
        crypto::rand::Rng::fill(&mut self.rng, &mut padding[..pad]);
        p.extend_from_slice(&padding[..pad]);
        let sealed = self.sealer.seal(self.send_seq, &p);
        self.out.extend_from_slice(&sealed);
        self.send_seq = self.send_seq.wrapping_add(1);
    }
}
