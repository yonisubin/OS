//! Authenticated encryption with associated data: ChaCha20-Poly1305
//! (RFC 8439) and AES-GCM behind one interface.

use crate::chacha20;
use crate::gcm::AesGcm;
use crate::poly1305::Poly1305;
use alloc::vec::Vec;

pub const TAG_LEN: usize = 16;

pub struct ChaCha20Poly1305 {
    key: [u8; 32],
}

impl ChaCha20Poly1305 {
    pub fn new(key: &[u8; 32]) -> Self {
        ChaCha20Poly1305 { key: *key }
    }

    fn tag(&self, nonce: &[u8; 12], aad: &[u8], ct: &[u8]) -> [u8; 16] {
        let block0 = chacha20::block(&self.key, 0, nonce);
        let mut otk = [0u8; 32];
        otk.copy_from_slice(&block0[..32]);
        let mut p = Poly1305::new(&otk);
        let pad = [0u8; 16];
        p.update(aad);
        p.update(&pad[..(16 - aad.len() % 16) % 16]);
        p.update(ct);
        p.update(&pad[..(16 - ct.len() % 16) % 16]);
        p.update(&(aad.len() as u64).to_le_bytes());
        p.update(&(ct.len() as u64).to_le_bytes());
        p.finish()
    }

    pub fn seal(&self, nonce: &[u8; 12], aad: &[u8], plain: &[u8]) -> Vec<u8> {
        let mut out = plain.to_vec();
        chacha20::xor(&self.key, 1, nonce, &mut out);
        let t = self.tag(nonce, aad, &out);
        out.extend_from_slice(&t);
        out
    }

    pub fn open(&self, nonce: &[u8; 12], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
        if sealed.len() < TAG_LEN {
            return None;
        }
        let (ct, tag) = sealed.split_at(sealed.len() - TAG_LEN);
        if !crate::ct::eq(&self.tag(nonce, aad, ct), tag) {
            return None;
        }
        let mut out = ct.to_vec();
        chacha20::xor(&self.key, 1, nonce, &mut out);
        Some(out)
    }
}

/// One of the AEADs TLS 1.3 uses.
pub enum Aead {
    ChaCha20Poly1305(ChaCha20Poly1305),
    AesGcm(alloc::boxed::Box<AesGcm>),
}

impl Aead {
    pub fn seal(&self, nonce: &[u8; 12], aad: &[u8], plain: &[u8]) -> Vec<u8> {
        match self {
            Aead::ChaCha20Poly1305(a) => a.seal(nonce, aad, plain),
            Aead::AesGcm(a) => a.seal(nonce, aad, plain),
        }
    }

    pub fn open(&self, nonce: &[u8; 12], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
        match self {
            Aead::ChaCha20Poly1305(a) => a.open(nonce, aad, sealed),
            Aead::AesGcm(a) => a.open(nonce, aad, sealed),
        }
    }
}
