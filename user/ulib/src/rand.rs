//! Random bytes from the kernel (`getrandom`, a ChaCha20 generator).

use crate::sys;
pub use crypto::rand::Rng;

/// The kernel's generator as a `crypto::rand::Rng`.
#[derive(Clone, Copy, Default)]
pub struct OsRng;

impl Rng for OsRng {
    fn fill(&mut self, buf: &mut [u8]) {
        let mut done = 0;
        while done < buf.len() {
            match sys::getrandom(&mut buf[done..]) {
                Ok(n) if n > 0 => done += n,
                _ => crate::process::exit(127),
            }
        }
    }
}

/// Fills `buf` with random bytes.
pub fn fill(buf: &mut [u8]) {
    OsRng.fill(buf)
}

/// A random u64.
pub fn u64() -> u64 {
    let mut b = [0u8; 8];
    fill(&mut b);
    u64::from_le_bytes(b)
}
