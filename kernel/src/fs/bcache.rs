//! Write-through block cache in front of a disk.
//!
//! Caches 4 KiB lines with LRU replacement. Writes update the cache and go
//! straight to the disk, so data is durable as soon as a write returns.

use crate::drivers::virtio::blk::{VirtioBlk, SECTOR};
use crate::error::{Errno, KResult};
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec::Vec;

const LINE: usize = 4096;
const CAPACITY: usize = 512; // lines (2 MiB)

pub struct CachedDisk {
    dev: Arc<VirtioBlk>,
    lines: BTreeMap<u64, (Vec<u8>, u64)>,
    clock: u64,
    pub hits: u64,
    pub misses: u64,
}

impl CachedDisk {
    pub fn new(dev: Arc<VirtioBlk>) -> Self {
        CachedDisk {
            dev,
            lines: BTreeMap::new(),
            clock: 0,
            hits: 0,
            misses: 0,
        }
    }

    pub fn size_bytes(&self) -> u64 {
        self.dev.capacity * SECTOR as u64
    }

    fn line(&mut self, n: u64) -> KResult<&mut Vec<u8>> {
        self.clock += 1;
        let clock = self.clock;
        if self.lines.contains_key(&n) {
            self.hits += 1;
            let e = self.lines.get_mut(&n).unwrap();
            e.1 = clock;
            return Ok(&mut e.0);
        }
        self.misses += 1;
        if self.lines.len() >= CAPACITY {
            let victim = self
                .lines
                .iter()
                .min_by_key(|(_, (_, t))| *t)
                .map(|(k, _)| *k);
            if let Some(v) = victim {
                self.lines.remove(&v);
            }
        }
        let mut buf = crate::error::try_zeroed(LINE)?;
        let first = n * (LINE / SECTOR) as u64;
        let avail = (self.dev.capacity.saturating_sub(first) as usize * SECTOR).min(LINE);
        if avail == 0 {
            return Err(Errno::EIO);
        }
        self.dev.read_sectors(first, &mut buf[..avail])?;
        self.lines.insert(n, (buf, clock));
        Ok(&mut self.lines.get_mut(&n).unwrap().0)
    }

    pub fn read(&mut self, offset: u64, buf: &mut [u8]) -> KResult<()> {
        let mut done = 0;
        while done < buf.len() {
            let pos = offset + done as u64;
            let (n, o) = (pos / LINE as u64, (pos % LINE as u64) as usize);
            let len = (LINE - o).min(buf.len() - done);
            let line = self.line(n)?;
            buf[done..done + len].copy_from_slice(&line[o..o + len]);
            done += len;
        }
        Ok(())
    }

    pub fn write(&mut self, offset: u64, data: &[u8]) -> KResult<()> {
        if !offset.is_multiple_of(SECTOR as u64) || !data.len().is_multiple_of(SECTOR) {
            return Err(Errno::EINVAL);
        }
        let mut done = 0;
        while done < data.len() {
            let pos = offset + done as u64;
            let (n, o) = (pos / LINE as u64, (pos % LINE as u64) as usize);
            let len = (LINE - o).min(data.len() - done);
            if let Some(e) = self.lines.get_mut(&n) {
                e.0[o..o + len].copy_from_slice(&data[done..done + len]);
            }
            done += len;
        }
        self.dev.write_sectors(offset / SECTOR as u64, data)
    }
}

impl ext2::BlockDevice for CachedDisk {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> ext2::Result<()> {
        self.read(offset, buf).map_err(|_| ext2::Error::Io)
    }

    fn write_at(&mut self, offset: u64, buf: &[u8]) -> ext2::Result<()> {
        self.write(offset, buf).map_err(|_| ext2::Error::Io)
    }
}
