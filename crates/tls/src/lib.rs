//! A TLS 1.3 client (RFC 8446), written in-house for Rux32.
//!
//! - `der`, `pem` and `x509` parse certificates; `verify` builds and
//!   checks chains against a `TrustStore` and matches host names.
//! - `client` is a sans-I/O handshake and record-layer state machine;
//!   `stream::TlsStream` drives it over any byte transport.
//!
//! Only TLS 1.3 with an X25519 key exchange is offered. Cipher suites:
//! ChaCha20-Poly1305 (preferred), AES-128-GCM and AES-256-GCM.

#![no_std]
#![allow(clippy::needless_range_loop)]
extern crate alloc;

pub mod client;
pub mod der;
mod keys;
pub mod pem;
mod record;
pub mod stream;
pub mod verify;
pub mod x509;

pub use client::{Client, Error};
pub use stream::{Io, TlsStream};
pub use verify::{CertError, TrustStore};

#[cfg(test)]
mod tests;
