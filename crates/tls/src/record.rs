//! The TLS 1.3 record layer: framing and per-direction AEAD protection.

use crate::keys::Suite;
use alloc::vec::Vec;
use crypto::aead::Aead;

pub const CHANGE_CIPHER_SPEC: u8 = 20;
pub const ALERT: u8 = 21;
pub const HANDSHAKE: u8 = 22;
pub const APPLICATION_DATA: u8 = 23;

/// Largest plaintext fragment.
pub const MAX_FRAGMENT: usize = 16384;

/// One direction's traffic keys.
pub struct Keys {
    suite: Suite,
    secret: Vec<u8>,
    aead: Aead,
    iv: [u8; 12],
    seq: u64,
}

impl Keys {
    pub fn new(suite: Suite, secret: Vec<u8>) -> Keys {
        let key = suite.expand_label(&secret, "key", &[], suite.key_len());
        let iv: [u8; 12] = suite
            .expand_label(&secret, "iv", &[], 12)
            .try_into()
            .unwrap();
        Keys {
            suite,
            aead: suite.aead(&key),
            secret,
            iv,
            seq: 0,
        }
    }

    /// The next generation of keys (KeyUpdate).
    pub fn update(&self) -> Keys {
        let s = self.suite;
        Keys::new(
            s,
            s.expand_label(&self.secret, "traffic upd", &[], s.hash_len()),
        )
    }

    fn nonce(&mut self) -> [u8; 12] {
        let mut n = self.iv;
        for (a, b) in n[4..].iter_mut().zip(self.seq.to_be_bytes()) {
            *a ^= b;
        }
        self.seq += 1;
        n
    }

    /// An encrypted record carrying `data` of content type `ctype`.
    pub fn seal(&mut self, ctype: u8, data: &[u8]) -> Vec<u8> {
        let mut inner = Vec::with_capacity(data.len() + 1);
        inner.extend_from_slice(data);
        inner.push(ctype);
        let len = inner.len() + crypto::aead::TAG_LEN;
        let hdr = [APPLICATION_DATA, 3, 3, (len >> 8) as u8, len as u8];
        let nonce = self.nonce();
        let body = self.aead.seal(&nonce, &hdr, &inner);
        [&hdr[..], &body].concat()
    }

    /// Decrypts a record body: (content type, plaintext), or None when the
    /// record does not authenticate or has no content type.
    pub fn open(&mut self, hdr: &[u8; 5], body: &[u8]) -> Option<(u8, Vec<u8>)> {
        let nonce = self.nonce();
        let mut inner = self.aead.open(&nonce, hdr, body)?;
        while inner.last() == Some(&0) {
            inner.pop();
        }
        let ctype = inner.pop()?;
        Some((ctype, inner))
    }
}

/// A plaintext record (before keys exist). Records carry version 0x0303,
/// except the first ClientHello, which uses 0x0301 for old middleboxes.
pub fn plain(ctype: u8, data: &[u8]) -> Vec<u8> {
    let minor = if ctype == HANDSHAKE && data.first() == Some(&1) {
        1
    } else {
        3
    };
    let mut r = Vec::with_capacity(5 + data.len());
    r.extend_from_slice(&[ctype, 3, minor, (data.len() >> 8) as u8, data.len() as u8]);
    r.extend_from_slice(data);
    r
}

/// Splits one complete record off the front of `buf`: (header, body).
pub fn take(buf: &mut Vec<u8>) -> Option<([u8; 5], Vec<u8>)> {
    if buf.len() < 5 {
        return None;
    }
    let len = u16::from_be_bytes([buf[3], buf[4]]) as usize;
    if buf.len() < 5 + len {
        return None;
    }
    let hdr: [u8; 5] = buf[..5].try_into().unwrap();
    let body = buf[5..5 + len].to_vec();
    buf.drain(..5 + len);
    Some((hdr, body))
}
