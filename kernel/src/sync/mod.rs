//! Synchronization primitives.

mod spin;

pub use spin::SpinLock;
#[allow(unused_imports)]
pub use spin::SpinLockGuard;
