//! HMAC (RFC 2104) over any [`Hash`].

use crate::sha2::Hash;
use alloc::vec;
use alloc::vec::Vec;

#[derive(Clone)]
pub struct Hmac<H: Hash> {
    inner: H,
    outer: H,
}

impl<H: Hash> Hmac<H> {
    pub fn new(key: &[u8]) -> Self {
        let mut k = if key.len() > H::BLOCK {
            H::digest(key)
        } else {
            key.to_vec()
        };
        k.resize(H::BLOCK, 0);
        let mut inner = H::new();
        let mut outer = H::new();
        let ipad: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
        let opad: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
        inner.update(&ipad);
        outer.update(&opad);
        Hmac { inner, outer }
    }

    pub fn update(&mut self, data: &[u8]) {
        self.inner.update(data);
    }

    pub fn finish(self) -> Vec<u8> {
        let mut outer = self.outer;
        outer.update(&self.inner.finish_vec());
        outer.finish_vec()
    }
}

pub fn hmac<H: Hash>(key: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut h = Hmac::<H>::new(key);
    h.update(msg);
    h.finish()
}

/// HMAC-SHA-256 as a fixed array (the common case).
pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let v = hmac::<crate::sha2::Sha256>(key, msg);
    let mut o = [0u8; 32];
    o.copy_from_slice(&v);
    o
}

/// Zero bytes of a hash's output length (HKDF's default salt).
pub fn zeros<H: Hash>() -> Vec<u8> {
    vec![0; H::OUT]
}
