//! Shared memory system calls: `memfd_create`.

use super::*;
use crate::fs::memfd::MemFd;
use crate::fs::File;
use abi::fcntl::O_RDWR;

pub fn memfd_create(_name: usize, flags: u32) -> KResult<usize> {
    let f = File::new(MemFd::new(), O_RDWR, "memfd:");
    let cloexec = flags & abi::memfd::MFD_CLOEXEC != 0;
    Ok(sched::current().files.lock().insert(f, cloexec)? as usize)
}
