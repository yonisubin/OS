//! HKDF (RFC 5869).

use crate::hmac::{hmac, Hmac};
use crate::sha2::Hash;
use alloc::vec::Vec;

/// HKDF-Extract: a pseudorandom key from input keying material.
pub fn extract<H: Hash>(salt: &[u8], ikm: &[u8]) -> Vec<u8> {
    if salt.is_empty() {
        hmac::<H>(&crate::hmac::zeros::<H>(), ikm)
    } else {
        hmac::<H>(salt, ikm)
    }
}

/// HKDF-Expand: `len` bytes (at most 255 hash lengths) from a key.
pub fn expand<H: Hash>(prk: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    assert!(len <= 255 * H::OUT, "HKDF output too long");
    let mut out = Vec::with_capacity(len);
    let mut t: Vec<u8> = Vec::new();
    let mut i = 1u8;
    while out.len() < len {
        let mut m = Hmac::<H>::new(prk);
        m.update(&t);
        m.update(info);
        m.update(&[i]);
        t = m.finish();
        let n = (len - out.len()).min(t.len());
        out.extend_from_slice(&t[..n]);
        i = i.wrapping_add(1);
    }
    out
}
