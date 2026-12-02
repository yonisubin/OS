//! Shared memory buffers: memfds (`memfd_create`) mapped with `MAP_SHARED`,
//! for passing pixels and other bulk data between processes.

use crate::fs::File;
use crate::sys::{self, Errno, SysResult};
use abi::nr;

fn sc(n: usize, a: [usize; 6]) -> SysResult<usize> {
    // SAFETY: callers pass pointers derived from live references.
    let r = unsafe { sys::syscall6(n, a) };
    if r < 0 {
        Err(Errno(-r as i32))
    } else {
        Ok(r as usize)
    }
}

/// A shared memory buffer: a memfd mapped read/write.
pub struct SharedMem {
    pub file: File,
    ptr: *mut u8,
    pub len: usize,
}

impl SharedMem {
    /// Creates a zeroed buffer of `len` bytes.
    pub fn create(len: usize) -> SysResult<SharedMem> {
        let name = b"shm\0";
        let fd = sc(
            nr::MEMFD_CREATE,
            [
                name.as_ptr() as usize,
                abi::memfd::MFD_CLOEXEC as usize,
                0,
                0,
                0,
                0,
            ],
        )?;
        let file = File::from_raw(fd as i32);
        sys::ftruncate(file.fd(), len as u64)?;
        Self::map(file, len)
    }

    /// Maps `len` bytes of an existing memfd (e.g. one received from a peer).
    pub fn map(file: File, len: usize) -> SysResult<SharedMem> {
        use abi::mman::*;
        let ptr = sys::mmap(
            0,
            len.max(1),
            PROT_READ | PROT_WRITE,
            MAP_SHARED,
            file.fd(),
            0,
        )?;
        Ok(SharedMem {
            file,
            ptr: ptr as *mut u8,
            len,
        })
    }

    pub fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: the mapping covers `len` bytes and lives as long as self.
        unsafe { core::slice::from_raw_parts_mut(self.ptr, self.len) }
    }

    /// The buffer as 32-bit pixels.
    pub fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: page-aligned mapping of `len` bytes.
        unsafe { core::slice::from_raw_parts_mut(self.ptr as *mut u32, self.len / 4) }
    }

    pub fn pixels_ref(&self) -> &[u32] {
        // SAFETY: as above.
        unsafe { core::slice::from_raw_parts(self.ptr as *const u32, self.len / 4) }
    }
}

impl Drop for SharedMem {
    fn drop(&mut self) {
        let _ = sys::munmap(self.ptr as usize, self.len.max(1));
    }
}
