//! VFS adapter for the ext2 file system.

use super::bcache::CachedDisk;
use super::vfs::{inode_any, DirEntry, Inode, SetAttr};
use crate::error::{Errno, KResult};
use crate::sync::Mutex;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use ext2::Ext2;

pub struct Ext2Fs {
    fs: Mutex<Ext2<CachedDisk>>,
    id: usize,
}

pub struct Ext2Inode {
    fs: Arc<Ext2Fs>,
    ino: u32,
}

fn err(e: ext2::Error) -> Errno {
    use ext2::Error::*;
    match e {
        Io | Corrupt => Errno::EIO,
        NotExt2 | Unsupported => Errno::EINVAL,
        NotFound => Errno::ENOENT,
        Exists => Errno::EEXIST,
        NotDir => Errno::ENOTDIR,
        IsDir => Errno::EISDIR,
        NotEmpty => Errno::ENOTEMPTY,
        NoSpace => Errno::ENOSPC,
        Invalid => Errno::EINVAL,
        NameTooLong => Errno::ENAMETOOLONG,
        TooBig => Errno::EFBIG,
    }
}

static NEXT_ID: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0x3000);

/// Mounts the ext2 file system on `disk` and returns its root directory.
pub fn mount(disk: CachedDisk) -> KResult<Arc<Ext2Inode>> {
    let fs = Ext2::mount(disk).map_err(err)?;
    let fs = Arc::new(Ext2Fs {
        fs: Mutex::new(fs),
        id: NEXT_ID.fetch_add(1, core::sync::atomic::Ordering::Relaxed),
    });
    Ok(Arc::new(Ext2Inode {
        fs,
        ino: ext2::ROOT_INO,
    }))
}

fn now() -> u32 {
    (crate::time::realtime_ns() / 1_000_000_000) as u32
}

impl Ext2Inode {
    fn with<R>(&self, f: impl FnOnce(&mut Ext2<CachedDisk>) -> ext2::Result<R>) -> KResult<R> {
        let mut g = self.fs.fs.lock();
        g.now = now();
        f(&mut g).map_err(err)
    }

    fn child(&self, ino: u32) -> Arc<dyn Inode> {
        Arc::new(Ext2Inode {
            fs: self.fs.clone(),
            ino,
        })
    }

    fn other<'a>(&self, i: &'a Arc<dyn Inode>) -> KResult<&'a Ext2Inode> {
        let o = i.as_any().downcast_ref::<Ext2Inode>().ok_or(Errno::EXDEV)?;
        if !Arc::ptr_eq(&o.fs, &self.fs) {
            return Err(Errno::EXDEV);
        }
        Ok(o)
    }
}

impl Inode for Ext2Inode {
    fn stat(&self) -> abi::Stat {
        let r = self.with(|fs| fs.read_inode(self.ino));
        let Ok(i) = r else {
            return abi::Stat::default();
        };
        let kind = i.mode & ext2::S_IFMT;
        abi::Stat {
            dev: self.fs.id as u32,
            ino: self.ino,
            mode: i.mode as u32,
            nlink: i.links as u32,
            uid: i.uid as u32,
            gid: i.gid as u32,
            rdev: if kind == ext2::S_IFCHR || kind == ext2::S_IFBLK {
                i.rdev()
            } else {
                0
            },
            size: i.size as u64,
            blksize: 4096,
            blocks: i.blocks,
            atime: i.atime as i64,
            mtime: i.mtime as i64,
            ctime: i.ctime as i64,
        }
    }

    fn read_at(&self, off: u64, buf: &mut [u8], _flags: u32) -> KResult<usize> {
        self.with(|fs| {
            if fs.read_inode(self.ino)?.is_dir() {
                return Err(ext2::Error::IsDir);
            }
            fs.read(self.ino, off, buf)
        })
    }

    fn write_at(&self, off: u64, buf: &[u8], _flags: u32) -> KResult<usize> {
        self.with(|fs| fs.write(self.ino, off, buf))
    }

    fn truncate(&self, len: u64) -> KResult<()> {
        self.with(|fs| fs.truncate(self.ino, len))
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        let ino = self.with(|fs| fs.lookup(self.ino, name))?;
        Ok(self.child(ino))
    }

    fn create(
        &self,
        name: &str,
        mode: u32,
        rdev: u32,
        uid: u32,
        gid: u32,
    ) -> KResult<Arc<dyn Inode>> {
        let ino =
            self.with(|fs| fs.create(self.ino, name, mode as u16, uid as u16, gid as u16, rdev))?;
        // The number may belong to a deleted file that was cached.
        super::pagecache::forget(self.fs.id, ino as u64);
        Ok(self.child(ino))
    }

    fn symlink(&self, name: &str, target: &str, uid: u32, gid: u32) -> KResult<()> {
        self.with(|fs| fs.symlink(self.ino, name, target, uid as u16, gid as u16))
            .map(|_| ())
    }

    fn link(&self, name: &str, target: &Arc<dyn Inode>) -> KResult<()> {
        let t = self.other(target)?.ino;
        self.with(|fs| fs.link(self.ino, name, t))
    }

    fn unlink(&self, name: &str) -> KResult<()> {
        self.with(|fs| fs.unlink(self.ino, name))
    }

    fn rmdir(&self, name: &str) -> KResult<()> {
        self.with(|fs| fs.rmdir(self.ino, name))
    }

    fn rename(&self, old: &str, new_dir: &Arc<dyn Inode>, new: &str) -> KResult<()> {
        let nd = self.other(new_dir)?.ino;
        self.with(|fs| fs.rename(self.ino, old, nd, new))
    }

    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        let entries = self.with(|fs| fs.readdir(self.ino))?;
        Ok(entries
            .into_iter()
            .map(|e| DirEntry {
                name: e.name,
                ino: e.ino,
                kind: match e.kind {
                    1 => abi::dt::REG,
                    2 => abi::dt::DIR,
                    3 => abi::dt::CHR,
                    4 => abi::dt::BLK,
                    5 => abi::dt::FIFO,
                    7 => abi::dt::LNK,
                    _ => abi::dt::UNKNOWN,
                },
            })
            .collect())
    }

    fn readlink(&self) -> KResult<String> {
        self.with(|fs| fs.readlink(self.ino))
    }

    fn set_attr(&self, a: SetAttr) -> KResult<()> {
        self.with(|fs| {
            fs.set_attr(
                self.ino,
                a.mode.map(|m| m as u16),
                a.uid.map(|u| u as u16),
                a.gid.map(|g| g as u16),
                a.mtime.map(|t| t as u32),
            )
        })
    }

    fn fs_id(&self) -> usize {
        self.fs.id
    }

    fn cache_key(&self) -> Option<u64> {
        let regular = self
            .with(|fs| fs.read_inode(self.ino))
            .is_ok_and(|i| i.mode & ext2::S_IFMT == ext2::S_IFREG);
        regular.then_some(self.ino as u64)
    }

    fn cache_reads(&self) -> bool {
        true
    }

    fn statfs(&self) -> abi::StatFs {
        let s = self.with(|fs| Ok(fs.statfs()));
        match s {
            Ok(s) => abi::StatFs {
                block_size: s.block_size,
                blocks: s.blocks,
                free_blocks: s.free_blocks,
                files: s.inodes,
                free_files: s.free_inodes,
            },
            Err(_) => abi::StatFs::default(),
        }
    }

    inode_any!();
}

/// A block device node backed by a virtio disk.
pub struct BlockDevNode {
    pub disk: Arc<crate::drivers::virtio::blk::VirtioBlk>,
    pub rdev: u32,
}

impl Inode for BlockDevNode {
    fn stat(&self) -> abi::Stat {
        abi::Stat {
            mode: abi::mode::S_IFBLK | 0o660,
            rdev: self.rdev,
            nlink: 1,
            size: self.disk.capacity * 512,
            blksize: 512,
            ..Default::default()
        }
    }

    fn read_at(&self, off: u64, buf: &mut [u8], _: u32) -> KResult<usize> {
        let size = self.disk.capacity * 512;
        if off >= size {
            return Ok(0);
        }
        let len = (buf.len() as u64).min(size - off) as usize;
        let start = off & !511;
        let end = (off + len as u64).next_multiple_of(512);
        let mut tmp = crate::error::try_zeroed((end - start) as usize)?;
        self.disk.read_sectors(start / 512, &mut tmp)?;
        let o = (off - start) as usize;
        buf[..len].copy_from_slice(&tmp[o..o + len]);
        Ok(len)
    }

    fn write_at(&self, off: u64, buf: &[u8], _: u32) -> KResult<usize> {
        if !off.is_multiple_of(512) || !buf.len().is_multiple_of(512) {
            return Err(Errno::EINVAL);
        }
        self.disk.write_sectors(off / 512, buf)?;
        Ok(buf.len())
    }

    inode_any!();
}
