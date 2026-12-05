//! Cipher suites and the TLS 1.3 key schedule (RFC 8446 section 7).

use alloc::boxed::Box;
use alloc::vec::Vec;
use crypto::aead::{Aead, ChaCha20Poly1305};
use crypto::gcm::AesGcm;
use crypto::sha2::{Hash, Sha256, Sha384};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Suite {
    ChaCha20Poly1305Sha256,
    Aes128GcmSha256,
    Aes256GcmSha384,
}

/// The suites offered, in order of preference.
pub const OFFERED: [Suite; 3] = [
    Suite::ChaCha20Poly1305Sha256,
    Suite::Aes128GcmSha256,
    Suite::Aes256GcmSha384,
];

impl Suite {
    pub fn id(self) -> u16 {
        match self {
            Suite::Aes128GcmSha256 => 0x1301,
            Suite::Aes256GcmSha384 => 0x1302,
            Suite::ChaCha20Poly1305Sha256 => 0x1303,
        }
    }

    pub fn from_id(id: u16) -> Option<Suite> {
        OFFERED.iter().copied().find(|s| s.id() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            Suite::Aes128GcmSha256 => "TLS_AES_128_GCM_SHA256",
            Suite::Aes256GcmSha384 => "TLS_AES_256_GCM_SHA384",
            Suite::ChaCha20Poly1305Sha256 => "TLS_CHACHA20_POLY1305_SHA256",
        }
    }

    fn sha384(self) -> bool {
        self == Suite::Aes256GcmSha384
    }

    pub fn hash_len(self) -> usize {
        if self.sha384() {
            48
        } else {
            32
        }
    }

    pub fn key_len(self) -> usize {
        if self == Suite::Aes128GcmSha256 {
            16
        } else {
            32
        }
    }

    pub fn hash(self, data: &[u8]) -> Vec<u8> {
        if self.sha384() {
            Sha384::digest(data)
        } else {
            Sha256::digest(data)
        }
    }

    pub fn hmac(self, key: &[u8], data: &[u8]) -> Vec<u8> {
        if self.sha384() {
            crypto::hmac::hmac::<Sha384>(key, data)
        } else {
            crypto::hmac::hmac::<Sha256>(key, data)
        }
    }

    pub fn extract(self, salt: &[u8], ikm: &[u8]) -> Vec<u8> {
        if self.sha384() {
            crypto::hkdf::extract::<Sha384>(salt, ikm)
        } else {
            crypto::hkdf::extract::<Sha256>(salt, ikm)
        }
    }

    fn expand(self, prk: &[u8], info: &[u8], len: usize) -> Vec<u8> {
        if self.sha384() {
            crypto::hkdf::expand::<Sha384>(prk, info, len)
        } else {
            crypto::hkdf::expand::<Sha256>(prk, info, len)
        }
    }

    /// HKDF-Expand-Label.
    pub fn expand_label(self, secret: &[u8], label: &str, ctx: &[u8], len: usize) -> Vec<u8> {
        let full = [b"tls13 ", label.as_bytes()].concat();
        let mut info = Vec::with_capacity(4 + full.len() + ctx.len());
        info.extend_from_slice(&(len as u16).to_be_bytes());
        info.push(full.len() as u8);
        info.extend_from_slice(&full);
        info.push(ctx.len() as u8);
        info.extend_from_slice(ctx);
        self.expand(secret, &info, len)
    }

    /// Derive-Secret(secret, label, transcript hash).
    pub fn derive(self, secret: &[u8], label: &str, hash: &[u8]) -> Vec<u8> {
        self.expand_label(secret, label, hash, self.hash_len())
    }

    pub fn aead(self, key: &[u8]) -> Aead {
        match self {
            Suite::ChaCha20Poly1305Sha256 => {
                Aead::ChaCha20Poly1305(ChaCha20Poly1305::new(key.try_into().unwrap()))
            }
            _ => Aead::AesGcm(Box::new(AesGcm::new(key))),
        }
    }
}

/// The secrets of one handshake, from the shared ECDHE secret.
pub struct Schedule {
    pub suite: Suite,
    pub handshake: Vec<u8>,
    pub master: Vec<u8>,
}

impl Schedule {
    pub fn new(suite: Suite, ecdhe: &[u8]) -> Schedule {
        let zeros = alloc::vec![0u8; suite.hash_len()];
        let early = suite.extract(&[], &zeros);
        let empty = suite.hash(&[]);
        let derived = suite.derive(&early, "derived", &empty);
        let handshake = suite.extract(&derived, ecdhe);
        let derived = suite.derive(&handshake, "derived", &empty);
        let master = suite.extract(&derived, &zeros);
        Schedule {
            suite,
            handshake,
            master,
        }
    }

    /// verify_data for a Finished message.
    pub fn finished(&self, base_secret: &[u8], transcript_hash: &[u8]) -> Vec<u8> {
        let s = self.suite;
        let key = s.expand_label(base_secret, "finished", &[], s.hash_len());
        s.hmac(&key, transcript_hash)
    }
}
