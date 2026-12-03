//! A source of random bytes (the kernel's `getrandom` in user space).

pub trait Rng {
    fn fill(&mut self, buf: &mut [u8]);
}
