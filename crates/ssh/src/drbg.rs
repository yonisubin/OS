//! A ChaCha20 generator seeded once from the OS (padding, cookies,
//! ephemeral keys), with fast key erasure after every request.

use crypto::chacha20;

pub struct Drbg {
    key: [u8; 32],
}

impl Drbg {
    pub fn new(seed: [u8; 32]) -> Drbg {
        Drbg { key: seed }
    }
    pub fn array<const N: usize>(&mut self) -> [u8; N] {
        let mut a = [0u8; N];
        crypto::rand::Rng::fill(self, &mut a);
        a
    }
}

impl crypto::rand::Rng for Drbg {
    fn fill(&mut self, buf: &mut [u8]) {
        let first = chacha20::block(&self.key, 0, &[0; 12]);
        self.key.copy_from_slice(&first[..32]);
        for (ctr, c) in (1..).zip(buf.chunks_mut(64)) {
            let b = chacha20::block(&self.key, ctr, &[0; 12]);
            c.copy_from_slice(&b[..c.len()]);
        }
        let next = chacha20::block(&self.key, 0, &[1; 12]);
        self.key.copy_from_slice(&next[..32]);
    }
}
