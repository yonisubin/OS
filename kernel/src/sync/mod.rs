//! Synchronization primitives.

mod mutex;
mod spin;
mod wait;

#[allow(unused_imports)]
pub use mutex::{Mutex, MutexGuard};
#[allow(unused_imports)]
pub use spin::{SpinLock, SpinLockGuard};
pub use wait::WaitQueue;
