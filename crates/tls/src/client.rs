//! The TLS 1.3 client handshake (RFC 8446) as a sans-I/O state machine:
//! `feed` it bytes from the server, send what `take_output` returns.

use crate::keys::{Schedule, Suite, OFFERED};
use crate::record::{self, Keys, ALERT, APPLICATION_DATA, CHANGE_CIPHER_SPEC, HANDSHAKE};
use crate::verify::{verify_chain, CertError, TrustStore};
use crate::x509::{verify_signature, Certificate, SigAlg};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use crypto::rand::Rng;
use crypto::rsa::HashAlg;

/// SHA-256("HelloRetryRequest"): the random of a HelloRetryRequest.
const HRR_RANDOM: [u8; 32] = [
    0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11, 0xbe, 0x1d, 0x8c, 0x02, 0x1e, 0x65, 0xb8, 0x91,
    0xc2, 0xa2, 0x11, 0x16, 0x7a, 0xbb, 0x8c, 0x5e, 0x07, 0x9e, 0x09, 0xe2, 0xc8, 0xa8, 0x33, 0x9c,
];
const X25519: u16 = 0x001d;
/// signature_algorithms offered (CertificateVerify and certificates).
const SIG_SCHEMES: [u16; 9] = [
    0x0403, 0x0503, 0x0804, 0x0805, 0x0806, 0x0807, 0x0401, 0x0501, 0x0601,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The transport failed.
    Io(String),
    /// A malformed message from the server.
    Decode(&'static str),
    /// The server broke the protocol or failed a check.
    Handshake(&'static str),
    /// Something the server wants that Rux32 does not support.
    Unsupported(&'static str),
    /// A record that does not authenticate.
    BadRecord,
    /// A fatal alert from the server (its description code).
    Alert(u8),
    /// The certificate was not accepted.
    Cert(CertError),
    /// The connection is closed.
    Closed,
}

fn alert_name(code: u8) -> &'static str {
    match code {
        10 => "unexpected message",
        20 => "bad record mac",
        40 => "handshake failure",
        42 => "bad certificate",
        47 => "illegal parameter",
        48 => "unknown CA",
        50 => "decode error",
        51 => "decrypt error",
        70 => "protocol version",
        71 => "insufficient security",
        80 => "internal error",
        86 => "inappropriate fallback",
        109 => "missing extension",
        110 => "unsupported extension",
        112 => "unrecognized name",
        116 => "certificate required",
        120 => "no application protocol",
        _ => "alert",
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Decode(w) => write!(f, "TLS decode error: {w}"),
            Error::Handshake(w) => write!(f, "TLS handshake failed: {w}"),
            Error::Unsupported(w) => write!(f, "TLS: {w}"),
            Error::BadRecord => write!(f, "TLS record failed to authenticate"),
            Error::Alert(c) => write!(f, "TLS alert from the server: {} ({c})", alert_name(*c)),
            Error::Cert(e) => write!(f, "SSL certificate problem: {e}"),
            Error::Closed => write!(f, "TLS connection closed"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    ServerHello,
    EncryptedExtensions,
    Certificate,
    CertificateVerify,
    Finished,
    Connected,
    Failed,
}

/// Bounds-checked reading of handshake structures.
struct Cur<'a> {
    d: &'a [u8],
}

impl<'a> Cur<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        if self.d.len() < n {
            return Err(Error::Decode("truncated message"));
        }
        let (a, b) = self.d.split_at(n);
        self.d = b;
        Ok(a)
    }
    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, Error> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn u24(&mut self) -> Result<usize, Error> {
        let b = self.take(3)?;
        Ok(((b[0] as usize) << 16) | ((b[1] as usize) << 8) | b[2] as usize)
    }
    fn vec8(&mut self) -> Result<&'a [u8], Error> {
        let n = self.u8()? as usize;
        self.take(n)
    }
    fn vec16(&mut self) -> Result<&'a [u8], Error> {
        let n = self.u16()? as usize;
        self.take(n)
    }
    fn vec24(&mut self) -> Result<&'a [u8], Error> {
        let n = self.u24()?;
        self.take(n)
    }
}

fn push16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_be_bytes());
}

fn ext(v: &mut Vec<u8>, typ: u16, body: &[u8]) {
    push16(v, typ);
    push16(v, body.len() as u16);
    v.extend_from_slice(body);
}

fn handshake_msg(typ: u8, body: &[u8]) -> Vec<u8> {
    let n = body.len();
    let mut m = Vec::with_capacity(4 + n);
    m.extend_from_slice(&[typ, (n >> 16) as u8, (n >> 8) as u8, n as u8]);
    m.extend_from_slice(body);
    m
}

/// A TLS 1.3 client connection.
pub struct Client {
    host: String,
    insecure: bool,
    now: i64,
    state: State,
    secret: [u8; 32],
    public: [u8; 32],
    random: [u8; 32],
    session_id: [u8; 32],
    transcript: Vec<u8>,
    suite: Option<Suite>,
    schedule: Option<Schedule>,
    client_hs: Vec<u8>,
    server_hs: Vec<u8>,
    read: Option<Keys>,
    write: Option<Keys>,
    retried: bool,
    inbuf: Vec<u8>,
    hsbuf: Vec<u8>,
    out: Vec<u8>,
    app: Vec<u8>,
    peer_closed: bool,
    chain: Vec<Certificate>,
    verified: Option<Result<(), CertError>>,
    alpn: Option<String>,
}

impl Client {
    /// Starts a handshake with `host` (used for SNI and the name check).
    /// With `insecure`, certificate problems are recorded, not fatal.
    pub fn new(host: &str, insecure: bool, now: i64, rng: &mut dyn Rng) -> Client {
        let mut secret = [0u8; 32];
        let mut random = [0u8; 32];
        let mut session_id = [0u8; 32];
        rng.fill(&mut secret);
        rng.fill(&mut random);
        rng.fill(&mut session_id);
        let mut c = Client {
            host: String::from(host),
            insecure,
            now,
            state: State::ServerHello,
            public: crypto::x25519::public_key(&secret),
            secret,
            random,
            session_id,
            transcript: Vec::new(),
            suite: None,
            schedule: None,
            client_hs: Vec::new(),
            server_hs: Vec::new(),
            read: None,
            write: None,
            retried: false,
            inbuf: Vec::new(),
            hsbuf: Vec::new(),
            out: Vec::new(),
            app: Vec::new(),
            peer_closed: false,
            chain: Vec::new(),
            verified: None,
            alpn: None,
        };
        let hello = c.client_hello(None);
        c.transcript.extend_from_slice(&hello);
        c.out.extend(record::plain(HANDSHAKE, &hello));
        c
    }

    fn client_hello(&self, cookie: Option<&[u8]>) -> Vec<u8> {
        let mut b = Vec::with_capacity(256);
        push16(&mut b, 0x0303);
        b.extend_from_slice(&self.random);
        b.push(32);
        b.extend_from_slice(&self.session_id);
        push16(&mut b, 2 * OFFERED.len() as u16);
        for s in OFFERED {
            push16(&mut b, s.id());
        }
        b.extend_from_slice(&[1, 0]); // null compression
        let mut e = Vec::with_capacity(160);
        let is_ip = self.host.bytes().all(|c| c.is_ascii_digit() || c == b'.');
        if !is_ip && !self.host.is_empty() {
            let name = self.host.as_bytes();
            let mut sni = Vec::new();
            push16(&mut sni, name.len() as u16 + 3);
            sni.push(0);
            push16(&mut sni, name.len() as u16);
            sni.extend_from_slice(name);
            ext(&mut e, 0, &sni);
        }
        ext(&mut e, 10, &[0, 2, 0, 0x1d]); // supported_groups: x25519
        let mut sig = Vec::new();
        push16(&mut sig, 2 * SIG_SCHEMES.len() as u16);
        for s in SIG_SCHEMES {
            push16(&mut sig, s);
        }
        ext(&mut e, 13, &sig);
        ext(&mut e, 16, b"\x00\x09\x08http/1.1"); // ALPN
        ext(&mut e, 43, &[2, 3, 4]); // supported_versions: TLS 1.3
        if let Some(c) = cookie {
            ext(&mut e, 44, c);
        }
        let mut ks = Vec::new();
        push16(&mut ks, 36);
        push16(&mut ks, X25519);
        push16(&mut ks, 32);
        ks.extend_from_slice(&self.public);
        ext(&mut e, 51, &ks);
        push16(&mut b, e.len() as u16);
        b.extend_from_slice(&e);
        handshake_msg(1, &b)
    }

    /// Bytes to send to the server.
    pub fn take_output(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.out)
    }

    pub fn is_connected(&self) -> bool {
        self.state == State::Connected
    }

    /// The server sent close_notify.
    pub fn peer_closed(&self) -> bool {
        self.peer_closed
    }

    pub fn suite(&self) -> Option<Suite> {
        self.suite
    }

    pub fn suite_name(&self) -> &'static str {
        self.suite.map_or("none", |s| s.name())
    }

    pub fn alpn(&self) -> Option<&str> {
        self.alpn.as_deref()
    }

    /// The server's certificates, leaf first.
    pub fn chain(&self) -> &[Certificate] {
        &self.chain
    }

    /// The result of checking the chain (None if no store was given).
    pub fn verified(&self) -> Option<&Result<(), CertError>> {
        self.verified.as_ref()
    }

    /// Application data received so far (drained by the caller).
    pub fn take_app(&mut self, max: usize) -> Vec<u8> {
        let n = max.min(self.app.len());
        self.app.drain(..n).collect()
    }

    pub fn app_pending(&self) -> usize {
        self.app.len()
    }

    /// Queues application data.
    pub fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        if self.state != State::Connected {
            return Err(Error::Closed);
        }
        let w = self.write.as_mut().ok_or(Error::Closed)?;
        for chunk in data.chunks(record::MAX_FRAGMENT) {
            let r = w.seal(APPLICATION_DATA, chunk);
            self.out.extend(r);
        }
        Ok(())
    }

    /// Queues close_notify.
    pub fn close(&mut self) {
        if let Some(w) = self.write.as_mut() {
            let r = w.seal(ALERT, &[1, 0]);
            self.out.extend(r);
        }
        self.state = State::Failed;
    }

    fn send_alert(&mut self, code: u8) {
        let r = match self.write.as_mut() {
            Some(w) => w.seal(ALERT, &[2, code]),
            None => record::plain(ALERT, &[2, code]),
        };
        self.out.extend(r);
    }

    /// Processes bytes from the server. `store` is consulted when the
    /// certificate arrives; without one, certificates are not checked.
    pub fn feed(&mut self, data: &[u8], store: Option<&TrustStore>) -> Result<(), Error> {
        if self.state == State::Failed {
            return Err(Error::Closed);
        }
        self.inbuf.extend_from_slice(data);
        let r = self.process(store);
        if let Err(e) = &r {
            let code = match e {
                Error::Cert(CertError::UnknownIssuer) => Some(48),
                Error::Cert(CertError::Expired) => Some(45),
                Error::Cert(_) => Some(42),
                Error::Decode(_) => Some(50),
                Error::BadRecord => Some(20),
                Error::Handshake(_) => Some(40),
                Error::Unsupported(_) => Some(40),
                _ => None,
            };
            if let Some(c) = code {
                self.send_alert(c);
            }
            self.state = State::Failed;
        }
        r
    }

    fn process(&mut self, store: Option<&TrustStore>) -> Result<(), Error> {
        while let Some((hdr, body)) = record::take(&mut self.inbuf) {
            if body.len() > record::MAX_FRAGMENT + 256 {
                return Err(Error::Decode("record too long"));
            }
            match (hdr[0], self.read.is_some()) {
                (CHANGE_CIPHER_SPEC, _) if self.state != State::Connected => {}
                (ALERT, false) => self.alert(&body)?,
                (HANDSHAKE, false) => {
                    self.hsbuf.extend_from_slice(&body);
                    self.handshake(store)?;
                }
                (APPLICATION_DATA, true) => {
                    let keys = self.read.as_mut().unwrap();
                    let (ctype, pt) = keys.open(&hdr, &body).ok_or(Error::BadRecord)?;
                    match ctype {
                        HANDSHAKE => {
                            self.hsbuf.extend_from_slice(&pt);
                            self.handshake(store)?;
                        }
                        APPLICATION_DATA if self.state == State::Connected => {
                            self.app.extend_from_slice(&pt)
                        }
                        ALERT => self.alert(&pt)?,
                        _ => return Err(Error::Handshake("unexpected record type")),
                    }
                }
                _ => return Err(Error::Handshake("unexpected record")),
            }
            if self.peer_closed {
                break;
            }
        }
        Ok(())
    }

    fn alert(&mut self, body: &[u8]) -> Result<(), Error> {
        match body {
            [_, 0] => {
                self.peer_closed = true;
                Ok(())
            }
            [_, code] => Err(Error::Alert(*code)),
            _ => Err(Error::Decode("bad alert")),
        }
    }

    fn handshake(&mut self, store: Option<&TrustStore>) -> Result<(), Error> {
        while self.hsbuf.len() >= 4 {
            let len = ((self.hsbuf[1] as usize) << 16)
                | ((self.hsbuf[2] as usize) << 8)
                | self.hsbuf[3] as usize;
            if self.hsbuf.len() < 4 + len {
                break;
            }
            let msg: Vec<u8> = self.hsbuf.drain(..4 + len).collect();
            self.message(msg[0], &msg[4..], &msg, store)?;
        }
        Ok(())
    }

    fn hash(&self) -> Vec<u8> {
        self.suite.unwrap().hash(&self.transcript)
    }

    fn message(
        &mut self,
        typ: u8,
        body: &[u8],
        full: &[u8],
        store: Option<&TrustStore>,
    ) -> Result<(), Error> {
        match (self.state, typ) {
            (State::ServerHello, 2) => self.server_hello(body, full),
            (State::EncryptedExtensions, 8) => {
                self.encrypted_extensions(body)?;
                self.transcript.extend_from_slice(full);
                self.state = State::Certificate;
                Ok(())
            }
            (State::Certificate, 13) => Err(Error::Unsupported(
                "the server asks for a client certificate",
            )),
            (State::Certificate, 11) => {
                self.certificate(body, store)?;
                self.transcript.extend_from_slice(full);
                self.state = State::CertificateVerify;
                Ok(())
            }
            (State::CertificateVerify, 15) => {
                self.certificate_verify(body)?;
                self.transcript.extend_from_slice(full);
                self.state = State::Finished;
                Ok(())
            }
            (State::Finished, 20) => self.finished(body, full),
            (State::Connected, 4) => Ok(()), // NewSessionTicket: no resumption
            (State::Connected, 24) => {
                let request = body.first() == Some(&1);
                self.read = self.read.as_ref().map(|k| k.update());
                if request {
                    if let Some(w) = self.write.as_mut() {
                        let r = w.seal(HANDSHAKE, &handshake_msg(24, &[0]));
                        self.out.extend(r);
                    }
                    self.write = self.write.as_ref().map(|k| k.update());
                }
                Ok(())
            }
            _ => Err(Error::Handshake("unexpected handshake message")),
        }
    }

    fn server_hello(&mut self, body: &[u8], full: &[u8]) -> Result<(), Error> {
        let mut c = Cur { d: body };
        c.u16()?; // legacy_version
        let random = c.take(32)?;
        let sid = c.vec8()?;
        let suite = Suite::from_id(c.u16()?).ok_or(Error::Handshake(
            "server chose a cipher suite we did not offer",
        ))?;
        if c.u8()? != 0 {
            return Err(Error::Handshake("server chose compression"));
        }
        let hrr = random == HRR_RANDOM;
        if sid != self.session_id {
            return Err(Error::Handshake("server changed the session id"));
        }
        if let Some(s) = self.suite {
            if s != suite {
                return Err(Error::Handshake("server changed the cipher suite"));
            }
        }
        let mut exts = Cur { d: c.vec16()? };
        let mut version = 0u16;
        let mut group = 0u16;
        let mut key: &[u8] = &[];
        let mut cookie: Option<&[u8]> = None;
        while !exts.d.is_empty() {
            let typ = exts.u16()?;
            let mut e = Cur { d: exts.vec16()? };
            match typ {
                43 => version = e.u16()?,
                51 => {
                    group = e.u16()?;
                    if !hrr {
                        key = e.vec16()?;
                    }
                }
                44 => cookie = Some(e.d),
                _ => {}
            }
        }
        if version != 0x0304 {
            return Err(Error::Unsupported("the server does not speak TLS 1.3"));
        }
        self.suite = Some(suite);
        if hrr {
            if self.retried {
                return Err(Error::Handshake("second HelloRetryRequest"));
            }
            if group != 0 && group != X25519 {
                return Err(Error::Unsupported(
                    "the server wants a key exchange other than X25519",
                ));
            }
            self.retried = true;
            // The transcript restarts with a hash of the first ClientHello.
            let h = suite.hash(&self.transcript);
            let mut t = alloc::vec![254, 0, 0, h.len() as u8];
            t.extend_from_slice(&h);
            t.extend_from_slice(full);
            self.transcript = t;
            let cookie = cookie.map(|c| c.to_vec());
            let hello = self.client_hello(cookie.as_deref());
            self.transcript.extend_from_slice(&hello);
            self.out.extend(record::plain(HANDSHAKE, &hello));
            return Ok(());
        }
        if group != X25519 || key.len() != 32 {
            return Err(Error::Handshake("server key share is not X25519"));
        }
        self.transcript.extend_from_slice(full);
        let shared = crypto::x25519::shared(&self.secret, key.try_into().unwrap())
            .ok_or(Error::Handshake("bad X25519 key share"))?;
        let sched = Schedule::new(suite, &shared);
        let h = self.hash();
        self.client_hs = suite.derive(&sched.handshake, "c hs traffic", &h);
        self.server_hs = suite.derive(&sched.handshake, "s hs traffic", &h);
        self.read = Some(Keys::new(suite, self.server_hs.clone()));
        self.write = Some(Keys::new(suite, self.client_hs.clone()));
        self.schedule = Some(sched);
        self.state = State::EncryptedExtensions;
        Ok(())
    }

    fn encrypted_extensions(&mut self, body: &[u8]) -> Result<(), Error> {
        let mut exts = Cur {
            d: Cur { d: body }.vec16()?,
        };
        while !exts.d.is_empty() {
            let typ = exts.u16()?;
            let mut e = Cur { d: exts.vec16()? };
            if typ == 16 {
                let mut list = Cur { d: e.vec16()? };
                let p = list.vec8()?;
                self.alpn = Some(String::from_utf8_lossy(p).into_owned());
            }
        }
        Ok(())
    }

    fn certificate(&mut self, body: &[u8], store: Option<&TrustStore>) -> Result<(), Error> {
        let mut c = Cur { d: body };
        c.vec8()?; // certificate_request_context
        let mut list = Cur { d: c.vec24()? };
        let mut first = true;
        while !list.d.is_empty() {
            let der = list.vec24()?;
            list.vec16()?; // extensions
            match Certificate::parse(der) {
                Ok(cert) => self.chain.push(cert),
                Err(_) if first => return Err(Error::Cert(CertError::BadEncoding)),
                Err(_) => {} // an unusual intermediate; the chain may not need it
            }
            first = false;
        }
        if self.chain.is_empty() {
            return Err(Error::Cert(CertError::NoCertificate));
        }
        if let Some(store) = store {
            let r = verify_chain(&self.chain, store, &self.host, self.now);
            self.verified = Some(r.clone());
            if let Err(e) = r {
                if !self.insecure {
                    return Err(Error::Cert(e));
                }
            }
        } else if !self.insecure {
            return Err(Error::Cert(CertError::UnknownIssuer));
        }
        Ok(())
    }

    fn certificate_verify(&mut self, body: &[u8]) -> Result<(), Error> {
        let mut c = Cur { d: body };
        let scheme = c.u16()?;
        let sig = c.vec16()?;
        let mut msg = alloc::vec![0x20u8; 64];
        msg.extend_from_slice(b"TLS 1.3, server CertificateVerify\0");
        msg.extend_from_slice(&self.hash());
        let alg = match scheme {
            0x0403 => SigAlg::Ecdsa(HashAlg::Sha256),
            0x0503 => SigAlg::Ecdsa(HashAlg::Sha384),
            0x0804 => SigAlg::RsaPss(HashAlg::Sha256),
            0x0805 => SigAlg::RsaPss(HashAlg::Sha384),
            0x0806 => SigAlg::RsaPss(HashAlg::Sha512),
            0x0807 => SigAlg::Ed25519,
            _ => {
                return Err(Error::Handshake(
                    "server used a signature scheme we did not offer",
                ))
            }
        };
        if !verify_signature(&self.chain[0].key, alg, &msg, sig) {
            return Err(Error::Handshake(
                "the server's handshake signature (CertificateVerify) does not verify",
            ));
        }
        Ok(())
    }

    fn finished(&mut self, body: &[u8], full: &[u8]) -> Result<(), Error> {
        let suite = self.suite.unwrap();
        let sched = self.schedule.as_ref().unwrap();
        let want = sched.finished(&self.server_hs, &self.hash());
        if !crypto::ct::eq(&want, body) {
            return Err(Error::Handshake("server Finished does not verify"));
        }
        self.transcript.extend_from_slice(full);
        let h = self.hash();
        let client_ap = suite.derive(&sched.master, "c ap traffic", &h);
        let server_ap = suite.derive(&sched.master, "s ap traffic", &h);
        let mine = handshake_msg(20, &sched.finished(&self.client_hs, &h));
        self.transcript.extend_from_slice(&mine);
        // Middlebox compatibility: a ChangeCipherSpec before our Finished.
        self.out.extend(record::plain(CHANGE_CIPHER_SPEC, &[1]));
        let r = self.write.as_mut().unwrap().seal(HANDSHAKE, &mine);
        self.out.extend(r);
        self.write = Some(Keys::new(suite, client_ap));
        self.read = Some(Keys::new(suite, server_ap));
        self.state = State::Connected;
        Ok(())
    }
}
