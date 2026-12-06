//! SSH-2 (RFC 4251-4254) for Rux32: the transport (curve25519-sha256 key
//! exchange, ssh-ed25519 host keys, chacha20-poly1305@openssh.com and
//! AES-GCM), user authentication (publickey and password) and session
//! channels. Like `tls`, it does no I/O: callers feed received bytes in
//! and send what `take_output` returns.
#![no_std]
#![allow(clippy::needless_range_loop)]

extern crate alloc;

pub mod cipher;
pub mod client;
pub mod conn;
pub mod drbg;
pub mod keys;
pub mod server;
pub mod transport;
pub mod wire;

#[cfg(test)]
mod tests;

pub use client::Client;
pub use conn::{Event, Request};
pub use keys::{Ed25519Key, PublicKey};
pub use server::{Auth, Server};

use alloc::string::String;

/// The software version sent in the identification string.
pub const VERSION: &str = "SSH-2.0-Rux32_1.0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A transport failure reported by the caller.
    Io(String),
    /// A malformed message.
    Decode,
    /// The peer broke the protocol (or offered nothing we support).
    Protocol(String),
    /// The peer disconnected (reason code, description).
    Disconnect(u32, String),
    /// The host key signature did not verify.
    HostKey,
    /// Authentication failed too many times.
    Auth,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            Error::Io(s) => write!(f, "{s}"),
            Error::Decode => write!(f, "malformed SSH message"),
            Error::Protocol(s) => write!(f, "protocol error: {s}"),
            Error::Disconnect(_, s) if s.is_empty() => write!(f, "disconnected by the peer"),
            Error::Disconnect(_, s) => write!(f, "disconnected: {s}"),
            Error::HostKey => write!(f, "host key signature does not verify"),
            Error::Auth => write!(f, "too many authentication failures"),
        }
    }
}

pub type Result<T> = core::result::Result<T, Error>;

/// Message numbers (RFC 4250 section 4.1).
pub mod msg {
    pub const DISCONNECT: u8 = 1;
    pub const IGNORE: u8 = 2;
    pub const UNIMPLEMENTED: u8 = 3;
    pub const DEBUG: u8 = 4;
    pub const SERVICE_REQUEST: u8 = 5;
    pub const SERVICE_ACCEPT: u8 = 6;
    pub const EXT_INFO: u8 = 7;
    pub const KEXINIT: u8 = 20;
    pub const NEWKEYS: u8 = 21;
    pub const KEX_ECDH_INIT: u8 = 30;
    pub const KEX_ECDH_REPLY: u8 = 31;
    pub const USERAUTH_REQUEST: u8 = 50;
    pub const USERAUTH_FAILURE: u8 = 51;
    pub const USERAUTH_SUCCESS: u8 = 52;
    pub const USERAUTH_BANNER: u8 = 53;
    pub const USERAUTH_PK_OK: u8 = 60;
    pub const GLOBAL_REQUEST: u8 = 80;
    pub const REQUEST_SUCCESS: u8 = 81;
    pub const REQUEST_FAILURE: u8 = 82;
    pub const CHANNEL_OPEN: u8 = 90;
    pub const CHANNEL_OPEN_CONFIRMATION: u8 = 91;
    pub const CHANNEL_OPEN_FAILURE: u8 = 92;
    pub const CHANNEL_WINDOW_ADJUST: u8 = 93;
    pub const CHANNEL_DATA: u8 = 94;
    pub const CHANNEL_EXTENDED_DATA: u8 = 95;
    pub const CHANNEL_EOF: u8 = 96;
    pub const CHANNEL_CLOSE: u8 = 97;
    pub const CHANNEL_REQUEST: u8 = 98;
    pub const CHANNEL_SUCCESS: u8 = 99;
    pub const CHANNEL_FAILURE: u8 = 100;
}
