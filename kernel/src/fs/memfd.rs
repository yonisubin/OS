//! Anonymous memory files (`memfd_create`): a growable `SharedPages`
//! object that can be read, written, truncated and mapped shared.

use super::vfs::{inode_any, Inode};
use crate::error::{Errno, KResult};
use crate::mm::shared::SharedPages;
use crate::mm::PAGE_SIZE;
use crate::sync::SpinLock;
use abi::mode::S_IFREG;
use alloc::sync::Arc;

/// Largest memfd (window buffers are far smaller).
const MAX_SIZE: u64 = 64 << 20;

pub struct MemFd {
    pages: Arc<SharedPages>,
    size: SpinLock<u64>,
    ino: u32,
}

static NEXT_INO: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(1);

impl MemFd {
    pub fn new() -> Arc<MemFd> {
        Arc::new(MemFd {
            pages: SharedPages::new(),
            size: SpinLock::new(0),
            ino: NEXT_INO.fetch_add(1, core::sync::atomic::Ordering::Relaxed),
        })
    }

    fn set_size(&self, len: u64) -> KResult<()> {
        if len > MAX_SIZE {
            return Err(Errno::EFBIG);
        }
        self.pages.resize((len as usize).div_ceil(PAGE_SIZE))?;
        let mut size = self.size.lock();
        if len > *size {
            // Bytes past the old end must read as zero.
            let zero = alloc::vec![0u8; (len - *size).min(PAGE_SIZE as u64) as usize];
            let old = *size as usize;
            let end = old.next_multiple_of(PAGE_SIZE).min(len as usize);
            if end > old {
                self.pages.write(old, &zero[..end - old]);
            }
        }
        *size = len;
        Ok(())
    }
}

impl Inode for MemFd {
    fn stat(&self) -> abi::Stat {
        abi::Stat {
            mode: S_IFREG | 0o777,
            ino: self.ino,
            nlink: 1,
            size: *self.size.lock(),
            blksize: PAGE_SIZE as u32,
            ..Default::default()
        }
    }

    fn read_at(&self, off: u64, buf: &mut [u8], _: u32) -> KResult<usize> {
        let size = *self.size.lock();
        if off >= size {
            return Ok(0);
        }
        let n = buf.len().min((size - off) as usize);
        Ok(self.pages.read(off as usize, &mut buf[..n]))
    }

    fn write_at(&self, off: u64, buf: &[u8], _: u32) -> KResult<usize> {
        let end = off + buf.len() as u64;
        if end > *self.size.lock() {
            self.set_size(end)?;
        }
        Ok(self.pages.write(off as usize, buf))
    }

    fn truncate(&self, len: u64) -> KResult<()> {
        self.set_size(len)
    }

    fn mmap_pages(&self) -> KResult<Arc<SharedPages>> {
        Ok(self.pages.clone())
    }

    inode_any!();
}
