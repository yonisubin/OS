//! RSA signature verification (RFC 8017): PKCS#1 v1.5 and PSS, with
//! SHA-256, SHA-384 or SHA-512.

use crate::bignum::{cmp, from_be, modpow};
use crate::sha2::{Hash, Sha256, Sha384, Sha512};
use alloc::vec::Vec;
use core::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HashAlg {
    Sha256,
    Sha384,
    Sha512,
}

impl HashAlg {
    pub fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            HashAlg::Sha256 => Sha256::digest(data),
            HashAlg::Sha384 => Sha384::digest(data),
            HashAlg::Sha512 => Sha512::digest(data),
        }
    }

    pub fn len(self) -> usize {
        match self {
            HashAlg::Sha256 => 32,
            HashAlg::Sha384 => 48,
            HashAlg::Sha512 => 64,
        }
    }

    pub fn is_empty(self) -> bool {
        false
    }

    fn digest_info(self) -> &'static [u8] {
        match self {
            HashAlg::Sha256 => &[
                0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
                0x01, 0x05, 0x00, 0x04, 0x20,
            ],
            HashAlg::Sha384 => &[
                0x30, 0x41, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
                0x02, 0x05, 0x00, 0x04, 0x30,
            ],
            HashAlg::Sha512 => &[
                0x30, 0x51, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
                0x03, 0x05, 0x00, 0x04, 0x40,
            ],
        }
    }
}

/// An RSA public key: modulus and exponent, big-endian.
#[derive(Clone, Debug)]
pub struct PublicKey {
    pub n: Vec<u8>,
    pub e: Vec<u8>,
}

impl PublicKey {
    fn strip(b: &[u8]) -> &[u8] {
        let i = b.iter().position(|&x| x != 0).unwrap_or(b.len());
        &b[i..]
    }

    pub fn new(n: &[u8], e: &[u8]) -> PublicKey {
        PublicKey {
            n: Self::strip(n).to_vec(),
            e: Self::strip(e).to_vec(),
        }
    }

    /// Modulus length in bytes.
    pub fn size(&self) -> usize {
        self.n.len()
    }

    fn bits(&self) -> usize {
        8 * self.n.len() - self.n[0].leading_zeros() as usize
    }

    /// s^e mod n as `size()` bytes, or None if s is not below n.
    fn open(&self, sig: &[u8]) -> Option<Vec<u8>> {
        if self.n.is_empty() || self.n[self.n.len() - 1] & 1 == 0 || sig.len() != self.size() {
            return None;
        }
        if cmp(&from_be(sig, 0), &from_be(&self.n, 0)) != Ordering::Less {
            return None;
        }
        Some(modpow(sig, &self.e, &self.n))
    }

    /// RSASSA-PKCS1-v1_5 verification of `msg`.
    pub fn verify_pkcs1v15(&self, alg: HashAlg, msg: &[u8], sig: &[u8]) -> bool {
        let Some(em) = self.open(sig) else {
            return false;
        };
        let t: Vec<u8> = [alg.digest_info(), &alg.digest(msg)].concat();
        let k = self.size();
        if k < t.len() + 11 {
            return false;
        }
        let mut want = Vec::with_capacity(k);
        want.extend_from_slice(&[0, 1]);
        want.resize(k - t.len() - 1, 0xff);
        want.push(0);
        want.extend_from_slice(&t);
        crate::ct::eq(&em, &want)
    }

    /// RSASSA-PSS verification of `msg`, with MGF1 using the same hash
    /// and a salt as long as the hash (what TLS 1.3 requires).
    pub fn verify_pss(&self, alg: HashAlg, msg: &[u8], sig: &[u8]) -> bool {
        let Some(full) = self.open(sig) else {
            return false;
        };
        let h_len = alg.len();
        let em_bits = self.bits() - 1;
        let em_len = em_bits.div_ceil(8);
        // The encoded message is the low em_len bytes.
        if full.len() > em_len && full[..full.len() - em_len].iter().any(|&b| b != 0) {
            return false;
        }
        let em = &full[full.len() - em_len..];
        let s_len = h_len;
        if em_len < h_len + s_len + 2 || em[em_len - 1] != 0xbc {
            return false;
        }
        let (masked_db, rest) = em.split_at(em_len - h_len - 1);
        let h = &rest[..h_len];
        let top_bits = 8 * em_len - em_bits;
        if top_bits > 0 && masked_db[0] >> (8 - top_bits) != 0 {
            return false;
        }
        let mask = mgf1(alg, h, masked_db.len());
        let mut db: Vec<u8> = masked_db.iter().zip(&mask).map(|(a, b)| a ^ b).collect();
        if top_bits > 0 {
            db[0] &= 0xff >> top_bits;
        }
        let ps_len = em_len - h_len - s_len - 2;
        if db[..ps_len].iter().any(|&b| b != 0) || db[ps_len] != 1 {
            return false;
        }
        let salt = &db[ps_len + 1..];
        let mut m = Vec::with_capacity(8 + h_len + s_len);
        m.extend_from_slice(&[0; 8]);
        m.extend_from_slice(&alg.digest(msg));
        m.extend_from_slice(salt);
        crate::ct::eq(&alg.digest(&m), h)
    }
}

/// MGF1 mask generation (RFC 8017 B.2.1).
pub fn mgf1(alg: HashAlg, seed: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 64);
    let mut c = 0u32;
    while out.len() < len {
        let mut input = seed.to_vec();
        input.extend_from_slice(&c.to_be_bytes());
        out.extend_from_slice(&alg.digest(&input));
        c += 1;
    }
    out.truncate(len);
    out
}
