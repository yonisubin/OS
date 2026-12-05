//! Cryptography for Rux32 (TLS and SSH), written in-house.
//!
//! Every primitive is checked against published test vectors and against
//! vectors produced by an independent implementation (see `tests.rs`).
//! AES uses lookup tables and the big-number code is not constant-time:
//! both are used for public data (record encryption keys excepted for AES,
//! where ChaCha20-Poly1305 is preferred) and signature *verification* only.

#![no_std]
// Limb arithmetic reads more clearly with explicit indices.
#![allow(clippy::needless_range_loop)]
extern crate alloc;

pub mod aead;
pub mod aes;
pub mod bignum;
pub mod chacha20;
pub mod ct;
pub mod ecdsa;
pub mod ed25519;
mod field25519;
pub mod gcm;
pub mod hkdf;
pub mod hmac;

/// The P-256 verifier under its old name.
pub mod p256 {
    pub use crate::ecdsa::verify;
}
pub mod poly1305;
pub mod rand;
pub mod rsa;
pub mod sha2;
pub mod x25519;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod vectors;
