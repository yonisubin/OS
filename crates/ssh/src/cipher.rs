//! Packet protection: chacha20-poly1305@openssh.com (OpenSSH
//! PROTOCOL.chacha20poly1305) and aes128/256-gcm@openssh.com (RFC 5647).

use alloc::vec::Vec;
use crypto::gcm::AesGcm;
use crypto::{chacha20, ct, poly1305};

pub const CHACHA: &str = "chacha20-poly1305@openssh.com";
pub const AES256_GCM: &str = "aes256-gcm@openssh.com";
pub const AES128_GCM: &str = "aes128-gcm@openssh.com";

/// Cipher names we offer, best first.
pub const OFFERED: [&str; 3] = [CHACHA, AES256_GCM, AES128_GCM];

/// (key length, IV length) for a cipher name.
pub fn sizes(name: &str) -> (usize, usize) {
    match name {
        CHACHA => (64, 0),
        AES256_GCM => (32, 12),
        _ => (16, 12),
    }
}

pub enum Cipher {
    /// Before the first key exchange.
    None,
    ChaCha {
        main: [u8; 32],
        header: [u8; 32],
    },
    Gcm {
        gcm: alloc::boxed::Box<AesGcm>,
        iv: [u8; 12],
    },
}

/// The 12-byte RFC 8439 nonce equivalent of OpenSSH's 64-bit IV.
fn nonce(seq: u32) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[8..].copy_from_slice(&seq.to_be_bytes());
    n
}

impl Cipher {
    pub fn new(name: &str, key: &[u8], iv: &[u8]) -> Cipher {
        match name {
            CHACHA => {
                let mut main = [0u8; 32];
                let mut header = [0u8; 32];
                main.copy_from_slice(&key[..32]);
                header.copy_from_slice(&key[32..64]);
                Cipher::ChaCha { main, header }
            }
            _ => {
                let mut v = [0u8; 12];
                v.copy_from_slice(&iv[..12]);
                Cipher::Gcm {
                    gcm: alloc::boxed::Box::new(AesGcm::new(key)),
                    iv: v,
                }
            }
        }
    }

    /// Padding block size.
    pub fn block(&self) -> usize {
        match self {
            Cipher::Gcm { .. } => 16,
            _ => 8,
        }
    }

    /// Whether the length field counts toward the padding block. It
    /// does only without a cipher: GCM authenticates it in the clear and
    /// chacha20-poly1305 encrypts it separately, so both leave it out.
    pub fn length_in_block(&self) -> bool {
        matches!(self, Cipher::None)
    }

    pub fn tag_len(&self) -> usize {
        match self {
            Cipher::None => 0,
            _ => 16,
        }
    }

    /// Protects a whole packet (length, padding length, payload, padding).
    pub fn seal(&mut self, seq: u32, packet: &[u8]) -> Vec<u8> {
        match self {
            Cipher::None => packet.to_vec(),
            Cipher::ChaCha { main, header } => {
                let n = nonce(seq);
                let mut out = packet.to_vec();
                chacha20::xor(header, 0, &n, &mut out[..4]);
                chacha20::xor(main, 1, &n, &mut out[4..]);
                let pk = chacha20::block(main, 0, &n);
                let mut k = [0u8; 32];
                k.copy_from_slice(&pk[..32]);
                let tag = poly1305::mac(&k, &out);
                out.extend_from_slice(&tag);
                out
            }
            Cipher::Gcm { gcm, iv } => {
                let mut out = packet[..4].to_vec();
                out.extend_from_slice(&gcm.seal(iv, &packet[..4], &packet[4..]));
                bump(iv);
                out
            }
        }
    }

    /// The packet length from the first four received bytes.
    pub fn length(&self, seq: u32, first: &[u8]) -> u32 {
        let mut b = [first[0], first[1], first[2], first[3]];
        if let Cipher::ChaCha { header, .. } = self {
            chacha20::xor(header, 0, &nonce(seq), &mut b);
        }
        u32::from_be_bytes(b)
    }

    /// Checks and decrypts a whole received packet (including its tag);
    /// returns the padding length byte, payload and padding.
    pub fn open(&mut self, seq: u32, data: &[u8]) -> Option<Vec<u8>> {
        match self {
            Cipher::None => Some(data[4..].to_vec()),
            Cipher::ChaCha { main, .. } => {
                let n = nonce(seq);
                let (body, tag) = data.split_at(data.len() - 16);
                let pk = chacha20::block(main, 0, &n);
                let mut k = [0u8; 32];
                k.copy_from_slice(&pk[..32]);
                if !ct::eq(&poly1305::mac(&k, body), tag) {
                    return None;
                }
                let mut out = body[4..].to_vec();
                chacha20::xor(main, 1, &n, &mut out);
                Some(out)
            }
            Cipher::Gcm { gcm, iv } => {
                let r = gcm.open(iv, &data[..4], &data[4..]);
                bump(iv);
                r
            }
        }
    }
}

/// Increments the 64-bit invocation counter in the last 8 IV bytes.
fn bump(iv: &mut [u8; 12]) {
    let mut c = u64::from_be_bytes([iv[4], iv[5], iv[6], iv[7], iv[8], iv[9], iv[10], iv[11]]);
    c = c.wrapping_add(1);
    iv[4..].copy_from_slice(&c.to_be_bytes());
}
