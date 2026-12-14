//! In-memory file system.

use super::vfs::{dt_of_mode, DirEntry, Inode, SetAttr};
use crate::error::{Errno, KResult};
use crate::sync::SpinLock;
use abi::mode::*;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

static NEXT_FS_ID: AtomicUsize = AtomicUsize::new(1);

pub struct TmpFs {
    id: usize,
    next_ino: AtomicU32,
}

enum Node {
    File(Vec<u8>),
    Dir(BTreeMap<String, Arc<TmpInode>>),
    Symlink(String),
    Special,
}

struct Meta {
    mode: u32,
    uid: u32,
    gid: u32,
    nlink: u32,
    rdev: u32,
    mtime: i64,
}

pub struct TmpInode {
    fs: Arc<TmpFs>,
    ino: u32,
    meta: SpinLock<Meta>,
    node: SpinLock<Node>,
}

impl TmpFs {
    /// Creates a new, empty tmpfs and returns its root directory.
    pub fn new_root() -> Arc<TmpInode> {
        let fs = Arc::new(TmpFs {
            id: NEXT_FS_ID.fetch_add(1, Ordering::Relaxed) | 0x1000,
            next_ino: AtomicU32::new(2),
        });
        Arc::new(TmpInode {
            fs,
            ino: 1,
            meta: SpinLock::new(Meta {
                mode: S_IFDIR | 0o755,
                uid: 0,
                gid: 0,
                nlink: 2,
                rdev: 0,
                mtime: now(),
            }),
            node: SpinLock::new(Node::Dir(BTreeMap::new())),
        })
    }
}

fn now() -> i64 {
    (crate::time::realtime_ns() / 1_000_000_000) as i64
}

impl TmpInode {
    fn new_child(&self, mode: u32, rdev: u32, uid: u32, gid: u32, node: Node) -> Arc<TmpInode> {
        Arc::new(TmpInode {
            fs: self.fs.clone(),
            ino: self.fs.next_ino.fetch_add(1, Ordering::Relaxed),
            meta: SpinLock::new(Meta {
                mode,
                uid,
                gid,
                nlink: if mode & S_IFMT == S_IFDIR { 2 } else { 1 },
                rdev,
                mtime: now(),
            }),
            node: SpinLock::new(node),
        })
    }

    fn with_dir<R>(
        &self,
        f: impl FnOnce(&mut BTreeMap<String, Arc<TmpInode>>) -> KResult<R>,
    ) -> KResult<R> {
        match &mut *self.node.lock() {
            Node::Dir(d) => f(d),
            _ => Err(Errno::ENOTDIR),
        }
    }

    fn touch(&self) {
        self.meta.lock().mtime = now();
    }

    /// Convenience for building trees at boot: creates `name` with `data`.
    pub fn add_file(&self, name: &str, mode: u32, data: &[u8]) -> KResult<Arc<TmpInode>> {
        let child = self.new_child(
            S_IFREG | (mode & 0o7777),
            0,
            0,
            0,
            Node::File(data.to_vec()),
        );
        self.with_dir(|d| {
            d.insert(String::from(name), child.clone());
            Ok(())
        })?;
        Ok(child)
    }

    /// Returns the existing subdirectory `name` or creates it.
    pub fn mkdir_p(self: &Arc<Self>, name: &str) -> KResult<Arc<TmpInode>> {
        if let Some(c) = self.with_dir(|d| Ok(d.get(name).cloned()))? {
            return Ok(c);
        }
        let c = self.new_child(S_IFDIR | 0o755, 0, 0, 0, Node::Dir(BTreeMap::new()));
        self.with_dir(|d| {
            d.insert(String::from(name), c.clone());
            Ok(())
        })?;
        self.meta.lock().nlink += 1;
        Ok(c)
    }
}

impl Inode for TmpInode {
    fn stat(&self) -> abi::Stat {
        let m = self.meta.lock();
        let size = match &*self.node.lock() {
            Node::File(d) => d.len() as u64,
            Node::Symlink(s) => s.len() as u64,
            Node::Dir(d) => (d.len() as u64 + 2) * 32,
            Node::Special => 0,
        };
        abi::Stat {
            dev: self.fs.id as u32,
            ino: self.ino,
            mode: m.mode,
            nlink: m.nlink,
            uid: m.uid,
            gid: m.gid,
            rdev: m.rdev,
            size,
            blksize: 4096,
            blocks: size.div_ceil(512) as u32,
            atime: m.mtime,
            mtime: m.mtime,
            ctime: m.mtime,
        }
    }

    fn read_at(&self, off: u64, buf: &mut [u8], _flags: u32) -> KResult<usize> {
        match &*self.node.lock() {
            Node::File(d) => {
                let off = off as usize;
                if off >= d.len() {
                    return Ok(0);
                }
                let n = buf.len().min(d.len() - off);
                buf[..n].copy_from_slice(&d[off..off + n]);
                Ok(n)
            }
            Node::Dir(_) => Err(Errno::EISDIR),
            _ => Err(Errno::EINVAL),
        }
    }

    fn write_at(&self, off: u64, buf: &[u8], _flags: u32) -> KResult<usize> {
        let r = match &mut *self.node.lock() {
            Node::File(d) => {
                let off = off as usize;
                let end = off.checked_add(buf.len()).ok_or(Errno::EFBIG)?;
                if end > 64 << 20 {
                    return Err(Errno::EFBIG);
                }
                if end > d.len() {
                    d.resize(end, 0);
                }
                d[off..end].copy_from_slice(buf);
                Ok(buf.len())
            }
            Node::Dir(_) => Err(Errno::EISDIR),
            _ => Err(Errno::EINVAL),
        };
        self.touch();
        r
    }

    fn truncate(&self, len: u64) -> KResult<()> {
        match &mut *self.node.lock() {
            Node::File(d) => {
                d.resize(len as usize, 0);
            }
            Node::Dir(_) => return Err(Errno::EISDIR),
            _ => return Err(Errno::EINVAL),
        }
        self.touch();
        Ok(())
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        self.with_dir(|d| {
            d.get(name)
                .cloned()
                .map(|c| c as Arc<dyn Inode>)
                .ok_or(Errno::ENOENT)
        })
    }

    fn create(
        &self,
        name: &str,
        mode: u32,
        rdev: u32,
        uid: u32,
        gid: u32,
    ) -> KResult<Arc<dyn Inode>> {
        let node = match mode & S_IFMT {
            S_IFDIR => Node::Dir(BTreeMap::new()),
            S_IFREG => Node::File(Vec::new()),
            S_IFCHR | S_IFBLK | S_IFIFO | S_IFSOCK => Node::Special,
            _ => return Err(Errno::EINVAL),
        };
        let child = self.new_child(mode, rdev, uid, gid, node);
        self.with_dir(|d| {
            if d.contains_key(name) {
                return Err(Errno::EEXIST);
            }
            d.insert(String::from(name), child.clone());
            Ok(())
        })?;
        if mode & S_IFMT == S_IFDIR {
            self.meta.lock().nlink += 1;
        }
        self.touch();
        Ok(child)
    }

    fn symlink(&self, name: &str, target: &str, uid: u32, gid: u32) -> KResult<()> {
        let child = self.new_child(
            S_IFLNK | 0o777,
            0,
            uid,
            gid,
            Node::Symlink(String::from(target)),
        );
        self.with_dir(|d| {
            if d.contains_key(name) {
                return Err(Errno::EEXIST);
            }
            d.insert(String::from(name), child);
            Ok(())
        })
    }

    fn link(&self, name: &str, target: &Arc<dyn Inode>) -> KResult<()> {
        let t = target
            .clone()
            .as_any_arc()
            .downcast::<TmpInode>()
            .map_err(|_| Errno::EXDEV)?;
        if !Arc::ptr_eq(&t.fs, &self.fs) {
            return Err(Errno::EXDEV);
        }
        if t.is_dir() {
            return Err(Errno::EPERM);
        }
        self.with_dir(|d| {
            if d.contains_key(name) {
                return Err(Errno::EEXIST);
            }
            d.insert(String::from(name), t.clone());
            Ok(())
        })?;
        t.meta.lock().nlink += 1;
        Ok(())
    }

    fn unlink(&self, name: &str) -> KResult<()> {
        self.with_dir(|d| {
            let c = d.get(name).ok_or(Errno::ENOENT)?;
            if c.is_dir() {
                return Err(Errno::EISDIR);
            }
            let c = d.remove(name).unwrap();
            let mut m = c.meta.lock();
            m.nlink = m.nlink.saturating_sub(1);
            Ok(())
        })?;
        self.touch();
        Ok(())
    }

    fn rmdir(&self, name: &str) -> KResult<()> {
        self.with_dir(|d| {
            let c = d.get(name).ok_or(Errno::ENOENT)?;
            if !c.is_dir() {
                return Err(Errno::ENOTDIR);
            }
            let empty = matches!(&*c.node.lock(), Node::Dir(m) if m.is_empty());
            if !empty {
                return Err(Errno::ENOTEMPTY);
            }
            d.remove(name);
            Ok(())
        })?;
        let mut m = self.meta.lock();
        m.nlink = m.nlink.saturating_sub(1);
        drop(m);
        self.touch();
        Ok(())
    }

    fn rename(&self, old: &str, new_dir: &Arc<dyn Inode>, new: &str) -> KResult<()> {
        let nd = new_dir
            .as_any()
            .downcast_ref::<TmpInode>()
            .ok_or(Errno::EXDEV)?;
        if !Arc::ptr_eq(&nd.fs, &self.fs) {
            return Err(Errno::EXDEV);
        }
        let same = core::ptr::eq(nd, self);
        let child = self.with_dir(|d| d.get(old).cloned().ok_or(Errno::ENOENT))?;
        // Check the destination before modifying anything.
        let existing = nd.with_dir(|d| Ok(d.get(new).cloned()))?;
        if let Some(e) = &existing {
            if Arc::ptr_eq(e, &child) {
                return Ok(());
            }
            match (child.is_dir(), e.is_dir()) {
                (true, false) => return Err(Errno::ENOTDIR),
                (false, true) => return Err(Errno::EISDIR),
                (true, true) if !matches!(&*e.node.lock(), Node::Dir(m) if m.is_empty()) => {
                    return Err(Errno::ENOTEMPTY);
                }
                _ => {}
            }
        }
        self.with_dir(|d| {
            d.remove(old);
            Ok(())
        })?;
        nd.with_dir(|d| {
            d.insert(String::from(new), child.clone());
            Ok(())
        })?;
        if child.is_dir() && !same {
            let mut m = self.meta.lock();
            m.nlink = m.nlink.saturating_sub(1);
            drop(m);
            nd.meta.lock().nlink += 1;
        }
        self.touch();
        nd.touch();
        Ok(())
    }

    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        self.with_dir(|d| {
            Ok(d.iter()
                .map(|(n, c)| DirEntry {
                    name: n.clone(),
                    ino: c.ino,
                    kind: dt_of_mode(c.meta.lock().mode),
                })
                .collect())
        })
    }

    fn readlink(&self) -> KResult<String> {
        match &*self.node.lock() {
            Node::Symlink(s) => Ok(s.clone()),
            _ => Err(Errno::EINVAL),
        }
    }

    fn set_attr(&self, a: SetAttr) -> KResult<()> {
        let mut m = self.meta.lock();
        if let Some(mode) = a.mode {
            m.mode = (m.mode & S_IFMT) | (mode & 0o7777);
        }
        if let Some(u) = a.uid {
            m.uid = u;
        }
        if let Some(g) = a.gid {
            m.gid = g;
        }
        if let Some(t) = a.mtime {
            m.mtime = t;
        }
        Ok(())
    }

    fn fs_id(&self) -> usize {
        self.fs.id
    }

    fn cache_key(&self) -> Option<u64> {
        matches!(&*self.node.lock(), Node::File(_)).then_some(self.ino as u64)
    }

    super::vfs::inode_any!();
}
