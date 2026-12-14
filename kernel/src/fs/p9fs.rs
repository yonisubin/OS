//! A 9P2000.L client file system: a host folder shared through
//! virtio-9p (`mount -t 9p TAG DIR`). Every operation is a request to the
//! host; nothing is cached except an open fid per inode for reads and
//! writes.

use super::vfs::{inode_any, DirEntry, Inode, SetAttr};
use crate::drivers::virtio::p9::{self as dev, Virtio9p};
use crate::error::{Errno, KResult};
use crate::sync::SpinLock;
use abi::mode::*;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use p9::{Qid, R, T};

/// Distinct file system ids for each mount.
static NEXT_FS_ID: AtomicUsize = AtomicUsize::new(0x9000);

struct Client {
    dev: Arc<Virtio9p>,
    msize: u32,
    next_fid: AtomicU32,
    fs_id: usize,
}

impl Client {
    fn call(&self, t: T) -> KResult<R> {
        let reply = self.dev.rpc(&t.encode(1))?;
        match R::decode(&reply) {
            Some((_, R::Lerror { ecode })) => Err(Errno(ecode as i32)),
            Some((_, r)) => Ok(r),
            None => Err(Errno::EIO),
        }
    }

    fn fid(&self) -> u32 {
        self.next_fid.fetch_add(1, Ordering::Relaxed)
    }

    fn clunk(&self, fid: u32) {
        let _ = self.call(T::Clunk { fid });
    }

    /// Payload room in one message.
    fn chunk(&self) -> usize {
        self.msize as usize - 64
    }
}

pub struct P9Inode {
    c: Arc<Client>,
    fid: u32,
    qid: Qid,
    /// An opened copy of `fid` for reading and writing.
    io: SpinLock<Option<u32>>,
}

fn node(c: &Arc<Client>, fid: u32, qid: Qid) -> Arc<P9Inode> {
    Arc::new(P9Inode {
        c: c.clone(),
        fid,
        qid,
        io: SpinLock::new(None),
    })
}

/// Mounts the share with mount tag `tag`; returns its root.
pub fn mount(tag: &str) -> KResult<Arc<dyn Inode>> {
    let d = dev::find(tag).ok_or(Errno::ENOENT)?;
    let mut c = Client {
        dev: d,
        msize: dev::MSIZE,
        next_fid: AtomicU32::new(1),
        fs_id: NEXT_FS_ID.fetch_add(1, Ordering::Relaxed),
    };
    match c.call(T::Version {
        msize: dev::MSIZE,
        version: p9::VERSION.to_string(),
    })? {
        R::Version { msize, version } if version == p9::VERSION && msize >= 4096 => {
            c.msize = msize.min(dev::MSIZE)
        }
        _ => return Err(Errno::EPROTONOSUPPORT),
    }
    let qid = match c.call(T::Attach {
        fid: 0,
        afid: p9::NOFID,
        uname: String::from("root"),
        aname: String::new(),
        n_uname: 0,
    })? {
        R::Attach { qid } => qid,
        _ => return Err(Errno::EIO),
    };
    Ok(node(&Arc::new(c), 0, qid))
}

impl P9Inode {
    /// The opened fid (opened on first use: read-write, else read-only).
    fn io_fid(&self) -> KResult<u32> {
        if let Some(f) = *self.io.lock() {
            return Ok(f);
        }
        let mut last = Errno::EIO;
        for flags in [abi::fcntl::O_RDWR, 0] {
            let f = self.c.fid();
            self.c.call(T::Walk {
                fid: self.fid,
                newfid: f,
                names: Vec::new(),
            })?;
            match self.c.call(T::Lopen { fid: f, flags }) {
                Ok(_) => {
                    let mut g = self.io.lock();
                    if let Some(other) = *g {
                        // Opened meanwhile by someone else.
                        drop(g);
                        self.c.clunk(f);
                        return Ok(other);
                    }
                    *g = Some(f);
                    return Ok(f);
                }
                Err(e) => {
                    self.c.clunk(f);
                    last = e;
                }
            }
        }
        Err(last)
    }

    fn other(&self, i: &Arc<dyn Inode>) -> KResult<u32> {
        let o = i.as_any().downcast_ref::<P9Inode>().ok_or(Errno::EXDEV)?;
        if !Arc::ptr_eq(&o.c, &self.c) {
            return Err(Errno::EXDEV);
        }
        Ok(o.fid)
    }

    fn setattr(&self, a: p9::SetAttr) -> KResult<()> {
        self.c.call(T::Setattr {
            fid: self.fid,
            attr: a,
        })?;
        Ok(())
    }
}

impl Drop for P9Inode {
    fn drop(&mut self) {
        if let Some(f) = self.io.lock().take() {
            self.c.clunk(f);
        }
        // fid 0 is the mount's root; keep it attached.
        if self.fid != 0 {
            self.c.clunk(self.fid);
        }
    }
}

impl Inode for P9Inode {
    fn stat(&self) -> abi::Stat {
        let a = match self.c.call(T::Getattr {
            fid: self.fid,
            mask: p9::GETATTR_BASIC,
        }) {
            Ok(R::Getattr { attr, .. }) => attr,
            _ => p9::Attr {
                qid: self.qid,
                mode: if self.qid.ty & p9::QT_DIR != 0 {
                    S_IFDIR | 0o755
                } else {
                    S_IFREG | 0o644
                },
                ..Default::default()
            },
        };
        abi::Stat {
            dev: self.c.fs_id as u32,
            ino: (a.qid.path as u32) ^ (a.qid.path >> 32) as u32,
            mode: a.mode,
            nlink: a.nlink as u32,
            uid: a.uid,
            gid: a.gid,
            rdev: a.rdev as u32,
            size: a.size,
            blksize: 4096,
            blocks: a.blocks as u32,
            atime: a.atime.0 as i64,
            mtime: a.mtime.0 as i64,
            ctime: a.ctime.0 as i64,
        }
    }

    fn seekable(&self) -> bool {
        self.qid.ty & p9::QT_SYMLINK == 0
    }

    fn is_dir(&self) -> bool {
        self.qid.ty & p9::QT_DIR != 0
    }

    fn read_at(&self, off: u64, buf: &mut [u8], _flags: u32) -> KResult<usize> {
        if self.is_dir() {
            return Err(Errno::EISDIR);
        }
        let fid = self.io_fid()?;
        let mut done = 0;
        while done < buf.len() {
            let want = (buf.len() - done).min(self.c.chunk()) as u32;
            let data = match self.c.call(T::Read {
                fid,
                offset: off + done as u64,
                count: want,
            })? {
                R::Read { data } => data,
                _ => return Err(Errno::EIO),
            };
            let n = data.len().min(buf.len() - done);
            buf[done..done + n].copy_from_slice(&data[..n]);
            done += n;
            if n < want as usize {
                break;
            }
        }
        Ok(done)
    }

    fn write_at(&self, off: u64, buf: &[u8], flags: u32) -> KResult<usize> {
        let fid = self.io_fid()?;
        let off = if flags & abi::fcntl::O_APPEND != 0 {
            self.stat().size
        } else {
            off
        };
        let mut done = 0;
        while done < buf.len() {
            let n = (buf.len() - done).min(self.c.chunk());
            match self.c.call(T::Write {
                fid,
                offset: off + done as u64,
                data: buf[done..done + n].to_vec(),
            })? {
                R::Write { count } if count > 0 => done += count as usize,
                _ => break,
            }
        }
        Ok(done)
    }

    fn truncate(&self, len: u64) -> KResult<()> {
        self.setattr(p9::SetAttr {
            valid: p9::SETATTR_SIZE,
            size: len,
            ..Default::default()
        })
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        if !self.is_dir() {
            return Err(Errno::ENOTDIR);
        }
        let f = self.c.fid();
        match self.c.call(T::Walk {
            fid: self.fid,
            newfid: f,
            names: vec![name.to_string()],
        })? {
            R::Walk { qids } if qids.len() == 1 => Ok(node(&self.c, f, qids[0])),
            _ => Err(Errno::ENOENT),
        }
    }

    fn create(
        &self,
        name: &str,
        mode: u32,
        _rdev: u32,
        _uid: u32,
        gid: u32,
    ) -> KResult<Arc<dyn Inode>> {
        match mode & S_IFMT {
            S_IFDIR => {
                self.c.call(T::Mkdir {
                    dfid: self.fid,
                    name: name.to_string(),
                    mode: mode & 0o7777,
                    gid,
                })?;
            }
            S_IFREG | 0 => {
                // Lcreate turns a copy of the directory fid into the new,
                // open file; that copy is dropped and the file looked up.
                let f = self.c.fid();
                self.c.call(T::Walk {
                    fid: self.fid,
                    newfid: f,
                    names: Vec::new(),
                })?;
                let r = self.c.call(T::Lcreate {
                    fid: f,
                    name: name.to_string(),
                    flags: abi::fcntl::O_CREAT | abi::fcntl::O_EXCL | abi::fcntl::O_RDWR,
                    mode: mode & 0o7777,
                    gid,
                });
                self.c.clunk(f);
                r?;
            }
            _ => return Err(Errno::EPERM),
        }
        self.lookup(name)
    }

    fn symlink(&self, name: &str, target: &str, _uid: u32, gid: u32) -> KResult<()> {
        self.c.call(T::Symlink {
            dfid: self.fid,
            name: name.to_string(),
            target: target.to_string(),
            gid,
        })?;
        Ok(())
    }

    fn unlink(&self, name: &str) -> KResult<()> {
        self.c.call(T::Unlinkat {
            dfid: self.fid,
            name: name.to_string(),
            flags: 0,
        })?;
        Ok(())
    }

    fn rmdir(&self, name: &str) -> KResult<()> {
        self.c.call(T::Unlinkat {
            dfid: self.fid,
            name: name.to_string(),
            flags: p9::AT_REMOVEDIR,
        })?;
        Ok(())
    }

    fn rename(&self, old: &str, new_dir: &Arc<dyn Inode>, new: &str) -> KResult<()> {
        let nd = self.other(new_dir)?;
        self.c.call(T::Renameat {
            olddir: self.fid,
            oldname: old.to_string(),
            newdir: nd,
            newname: new.to_string(),
        })?;
        Ok(())
    }

    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        let fid = self.io_fid()?;
        let mut out = Vec::new();
        let mut offset = 0;
        loop {
            let entries = match self.c.call(T::Readdir {
                fid,
                offset,
                count: self.c.chunk() as u32,
            })? {
                R::Readdir { entries } => entries,
                _ => return Err(Errno::EIO),
            };
            let Some(last) = entries.last() else {
                break;
            };
            offset = last.offset;
            for e in entries {
                if e.name == "." || e.name == ".." {
                    continue;
                }
                out.push(DirEntry {
                    ino: (e.qid.path as u32) ^ (e.qid.path >> 32) as u32,
                    kind: e.ty,
                    name: e.name,
                });
            }
        }
        Ok(out)
    }

    fn readlink(&self) -> KResult<String> {
        match self.c.call(T::Readlink { fid: self.fid })? {
            R::Readlink { target } => Ok(target),
            _ => Err(Errno::EIO),
        }
    }

    fn set_attr(&self, a: SetAttr) -> KResult<()> {
        let mut s = p9::SetAttr::default();
        if let Some(m) = a.mode {
            s.valid |= p9::SETATTR_MODE;
            s.mode = m & 0o7777;
        }
        if let Some(u) = a.uid {
            s.valid |= p9::SETATTR_UID;
            s.uid = u;
        }
        if let Some(g) = a.gid {
            s.valid |= p9::SETATTR_GID;
            s.gid = g;
        }
        if let Some(t) = a.mtime {
            s.valid |= p9::SETATTR_MTIME | p9::SETATTR_MTIME_SET;
            s.mtime = (t.max(0) as u64, 0);
        }
        self.setattr(s)
    }

    fn fs_id(&self) -> usize {
        self.c.fs_id
    }

    fn cache_key(&self) -> Option<u64> {
        (self.qid.ty & p9::QT_DIR == 0 && self.qid.ty & p9::QT_SYMLINK == 0)
            .then_some(self.qid.path)
    }

    fn sync(&self) -> KResult<()> {
        if let Some(f) = *self.io.lock() {
            self.c.call(T::Fsync { fid: f })?;
        }
        Ok(())
    }

    fn statfs(&self) -> abi::StatFs {
        match self.c.call(T::Statfs { fid: self.fid }) {
            Ok(R::Statfs { st }) => abi::StatFs {
                block_size: st.bsize,
                blocks: st.blocks.min(u32::MAX as u64) as u32,
                free_blocks: st.bavail.min(u32::MAX as u64) as u32,
                files: st.files.min(u32::MAX as u64) as u32,
                free_files: st.ffree.min(u32::MAX as u64) as u32,
            },
            _ => abi::StatFs::default(),
        }
    }

    inode_any!();
}
