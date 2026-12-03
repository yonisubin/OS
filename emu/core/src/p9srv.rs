//! A 9P2000.L file server for the emulated virtio-9p device: it answers
//! the guest's requests from a host folder through the [`HostFs`] trait
//! (the desktop front end implements it with `std::fs`; [`MemFs`] keeps
//! files in memory).

use crate::virtio::{Device, Queue};
use p9::{Attr, DirEntry, Qid, SetAttr, StatFs, R, T};
use std::collections::{BTreeMap, HashMap};

/// virtio device id of a 9P transport.
pub const DEVICE_ID: u32 = 9;
/// VIRTIO_9P_MOUNT_TAG.
const F_MOUNT_TAG: u32 = 1;
const MSIZE: u32 = 64 * 1024;

// Linux errno values (what 9P2000.L carries).
pub const EPERM: u32 = 1;
pub const ENOENT: u32 = 2;
pub const EIO: u32 = 5;
pub const EBADF: u32 = 9;
pub const EACCES: u32 = 13;
pub const EEXIST: u32 = 17;
pub const ENOTDIR: u32 = 20;
pub const EISDIR: u32 = 21;
pub const EINVAL: u32 = 22;
pub const ENOSPC: u32 = 28;
pub const ENOTEMPTY: u32 = 39;
pub const EOPNOTSUPP: u32 = 95;

pub const S_IFMT: u32 = 0o170000;
pub const S_IFDIR: u32 = 0o040000;
pub const S_IFREG: u32 = 0o100000;
pub const S_IFLNK: u32 = 0o120000;

/// A path below the shared folder, as components (never `..`).
pub type Path = [String];

/// The host side of the share. Errors are Linux errno values.
pub trait HostFs {
    fn getattr(&mut self, p: &Path) -> Result<Attr, u32>;
    fn read(&mut self, p: &Path, off: u64, len: u32) -> Result<Vec<u8>, u32>;
    fn write(&mut self, p: &Path, off: u64, data: &[u8]) -> Result<u32, u32>;
    /// Entries of a directory (without `.` and `..`).
    fn readdir(&mut self, p: &Path) -> Result<Vec<(String, Attr)>, u32>;
    /// Creates an empty regular file (fails if it exists).
    fn create(&mut self, dir: &Path, name: &str, mode: u32) -> Result<(), u32>;
    fn mkdir(&mut self, dir: &Path, name: &str, mode: u32) -> Result<(), u32>;
    fn remove(&mut self, dir: &Path, name: &str, is_dir: bool) -> Result<(), u32>;
    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), u32>;
    fn symlink(&mut self, dir: &Path, name: &str, target: &str) -> Result<(), u32>;
    fn readlink(&mut self, p: &Path) -> Result<String, u32>;
    fn setattr(&mut self, p: &Path, a: &SetAttr) -> Result<(), u32>;
    fn statfs(&mut self) -> StatFs;
}

fn qid_of(a: &Attr) -> Qid {
    a.qid
}

fn dtype(mode: u32) -> u8 {
    match mode & S_IFMT {
        S_IFDIR => 4,
        S_IFLNK => 10,
        _ => 8,
    }
}

fn valid_name(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && !n.contains('/') && !n.contains('\0')
}

/// The 9P server: fids map to paths below the share.
pub struct Server {
    fs: Box<dyn HostFs>,
    fids: HashMap<u32, Vec<String>>,
}

impl Server {
    pub fn new(fs: Box<dyn HostFs>) -> Server {
        Server {
            fs,
            fids: HashMap::new(),
        }
    }

    fn path(&self, fid: u32) -> Result<Vec<String>, u32> {
        self.fids.get(&fid).cloned().ok_or(EBADF)
    }

    fn child(&self, dfid: u32, name: &str) -> Result<Vec<String>, u32> {
        if !valid_name(name) {
            return Err(EINVAL);
        }
        let mut p = self.path(dfid)?;
        p.push(name.to_string());
        Ok(p)
    }

    /// Handles one request message; returns the reply message.
    pub fn handle(&mut self, req: &[u8]) -> Vec<u8> {
        let Some((tag, t)) = T::decode(req) else {
            let tag = req
                .get(5..7)
                .map_or(p9::NOTAG, |b| u16::from_le_bytes([b[0], b[1]]));
            return R::Lerror { ecode: EOPNOTSUPP }.encode(tag);
        };
        let r = self.dispatch(t).unwrap_or_else(|ecode| R::Lerror { ecode });
        r.encode(tag)
    }

    fn dispatch(&mut self, t: T) -> Result<R, u32> {
        Ok(match t {
            T::Version { msize, .. } => {
                self.fids.clear();
                R::Version {
                    msize: msize.min(MSIZE),
                    version: p9::VERSION.to_string(),
                }
            }
            T::Attach { fid, .. } => {
                let a = self.fs.getattr(&[])?;
                self.fids.insert(fid, Vec::new());
                R::Attach { qid: qid_of(&a) }
            }
            T::Walk { fid, newfid, names } => {
                let mut p = self.path(fid)?;
                let mut qids = Vec::new();
                for (i, n) in names.iter().enumerate() {
                    if n == ".." {
                        p.pop();
                    } else if valid_name(n) {
                        p.push(n.clone());
                    } else {
                        return Err(EINVAL);
                    }
                    match self.fs.getattr(&p) {
                        Ok(a) => qids.push(qid_of(&a)),
                        Err(e) if i == 0 => return Err(e),
                        Err(_) => break,
                    }
                }
                if qids.len() == names.len() {
                    self.fids.insert(newfid, p);
                }
                R::Walk { qids }
            }
            T::Lopen { fid, .. } => {
                let a = self.fs.getattr(&self.path(fid)?)?;
                R::Lopen {
                    qid: qid_of(&a),
                    iounit: 0,
                }
            }
            T::Lcreate {
                fid, name, mode, ..
            } => {
                let dir = self.path(fid)?;
                let p = self.child(fid, &name)?;
                self.fs.create(&dir, &name, mode & 0o7777)?;
                let a = self.fs.getattr(&p)?;
                // The fid now stands for the new (open) file.
                self.fids.insert(fid, p);
                R::Lcreate {
                    qid: qid_of(&a),
                    iounit: 0,
                }
            }
            T::Read { fid, offset, count } => R::Read {
                data: self
                    .fs
                    .read(&self.path(fid)?, offset, count.min(MSIZE - 64))?,
            },
            T::Write { fid, offset, data } => R::Write {
                count: self.fs.write(&self.path(fid)?, offset, &data)?,
            },
            T::Clunk { fid } => {
                self.fids.remove(&fid);
                R::Clunk
            }
            T::Getattr { fid, .. } => R::Getattr {
                valid: p9::GETATTR_BASIC,
                attr: self.fs.getattr(&self.path(fid)?)?,
            },
            T::Setattr { fid, attr } => {
                self.fs.setattr(&self.path(fid)?, &attr)?;
                R::Setattr
            }
            T::Readdir { fid, offset, count } => {
                let p = self.path(fid)?;
                let mut list = self.fs.readdir(&p)?;
                list.sort_by(|a, b| a.0.cmp(&b.0));
                let entries: Vec<DirEntry> = list
                    .into_iter()
                    .enumerate()
                    .skip(offset as usize)
                    .map(|(i, (name, a))| DirEntry {
                        qid: qid_of(&a),
                        offset: i as u64 + 1,
                        ty: dtype(a.mode),
                        name,
                    })
                    .collect();
                let n = p9::fit_entries(&entries, count);
                R::Readdir {
                    entries: entries[..n].to_vec(),
                }
            }
            T::Mkdir {
                dfid, name, mode, ..
            } => {
                let p = self.child(dfid, &name)?;
                self.fs.mkdir(&self.path(dfid)?, &name, mode & 0o7777)?;
                R::Mkdir {
                    qid: qid_of(&self.fs.getattr(&p)?),
                }
            }
            T::Unlinkat { dfid, name, flags } => {
                self.child(dfid, &name)?;
                self.fs
                    .remove(&self.path(dfid)?, &name, flags & p9::AT_REMOVEDIR != 0)?;
                R::Unlinkat
            }
            T::Renameat {
                olddir,
                oldname,
                newdir,
                newname,
            } => {
                let from = self.child(olddir, &oldname)?;
                let to = self.child(newdir, &newname)?;
                self.fs.rename(&from, &to)?;
                // Fids below the old name follow it.
                for p in self.fids.values_mut() {
                    if p.starts_with(&from) {
                        let rest = p.split_off(from.len());
                        *p = to.clone();
                        p.extend(rest);
                    }
                }
                R::Renameat
            }
            T::Symlink {
                dfid, name, target, ..
            } => {
                let p = self.child(dfid, &name)?;
                self.fs.symlink(&self.path(dfid)?, &name, &target)?;
                R::Symlink {
                    qid: qid_of(&self.fs.getattr(&p)?),
                }
            }
            T::Readlink { fid } => R::Readlink {
                target: self.fs.readlink(&self.path(fid)?)?,
            },
            T::Statfs { .. } => R::Statfs {
                st: self.fs.statfs(),
            },
            T::Fsync { fid } => {
                self.path(fid)?;
                R::Fsync
            }
        })
    }
}

/// The virtio-9p device: one request queue, a mount tag in configuration
/// space.
pub struct P9Device {
    tag: String,
    pub server: Server,
}

impl P9Device {
    pub fn new(tag: &str, fs: Box<dyn HostFs>) -> P9Device {
        P9Device {
            tag: tag.to_string(),
            server: Server::new(fs),
        }
    }
}

impl Device for P9Device {
    fn device_id(&self) -> u32 {
        DEVICE_ID
    }
    fn num_queues(&self) -> usize {
        1
    }
    fn features(&self, sel: u32) -> u32 {
        if sel == 0 {
            F_MOUNT_TAG
        } else {
            0
        }
    }
    fn config_read(&self, off: u32, size: u32) -> u32 {
        let mut cfg = (self.tag.len() as u16).to_le_bytes().to_vec();
        cfg.extend_from_slice(self.tag.as_bytes());
        crate::virtio::config_bytes(&cfg, off, size)
    }
    fn notify(&mut self, _q: usize, queues: &mut [Queue], ram: &mut [u8]) -> bool {
        let mut any = false;
        while let Some(chain) = queues[0].pop(ram) {
            let req = chain.read_all(ram);
            let reply = match p9::msg_len(&req) {
                Some(n) if n <= req.len() => self.server.handle(&req[..n]),
                _ => R::Lerror { ecode: EINVAL }.encode(p9::NOTAG),
            };
            let written = chain.write_all(ram, &reply);
            queues[0].push_used(ram, chain.head, written);
            any = true;
        }
        any
    }
}

// ---------------------------------------------------------------------------
// An in-memory file system (tests; a share without a host folder)

#[derive(Clone)]
enum Node {
    File(Vec<u8>),
    Dir,
    Link(String),
}

pub struct MemFs {
    nodes: BTreeMap<Vec<String>, (Node, u32, u64)>,
    next_ino: u64,
}

impl Default for MemFs {
    fn default() -> Self {
        Self::new()
    }
}

impl MemFs {
    pub fn new() -> MemFs {
        let mut nodes = BTreeMap::new();
        nodes.insert(Vec::new(), (Node::Dir, 0o755, 1));
        MemFs { nodes, next_ino: 2 }
    }

    fn add(&mut self, dir: &Path, name: &str, n: Node, mode: u32) -> Result<(), u32> {
        let (d, _, _) = self.nodes.get(dir).ok_or(ENOENT)?;
        if !matches!(d, Node::Dir) {
            return Err(ENOTDIR);
        }
        let mut p = dir.to_vec();
        p.push(name.to_string());
        if self.nodes.contains_key(&p) {
            return Err(EEXIST);
        }
        self.nodes.insert(p, (n, mode, self.next_ino));
        self.next_ino += 1;
        Ok(())
    }
}

impl HostFs for MemFs {
    fn getattr(&mut self, p: &Path) -> Result<Attr, u32> {
        let (n, mode, ino) = self.nodes.get(p).ok_or(ENOENT)?;
        let (ty, qt, size) = match n {
            Node::File(d) => (S_IFREG, p9::QT_FILE, d.len() as u64),
            Node::Dir => (S_IFDIR, p9::QT_DIR, 4096),
            Node::Link(t) => (S_IFLNK, p9::QT_SYMLINK, t.len() as u64),
        };
        Ok(Attr {
            qid: Qid {
                ty: qt,
                version: 0,
                path: *ino,
            },
            mode: ty | mode,
            nlink: 1,
            size,
            blksize: 4096,
            blocks: size.div_ceil(512),
            ..Default::default()
        })
    }
    fn read(&mut self, p: &Path, off: u64, len: u32) -> Result<Vec<u8>, u32> {
        match &self.nodes.get(p).ok_or(ENOENT)?.0 {
            Node::File(d) => {
                let s = (off as usize).min(d.len());
                let e = (s + len as usize).min(d.len());
                Ok(d[s..e].to_vec())
            }
            Node::Dir => Err(EISDIR),
            Node::Link(_) => Err(EINVAL),
        }
    }
    fn write(&mut self, p: &Path, off: u64, data: &[u8]) -> Result<u32, u32> {
        match &mut self.nodes.get_mut(p).ok_or(ENOENT)?.0 {
            Node::File(d) => {
                let end = off as usize + data.len();
                if d.len() < end {
                    d.resize(end, 0);
                }
                d[off as usize..end].copy_from_slice(data);
                Ok(data.len() as u32)
            }
            _ => Err(EISDIR),
        }
    }
    fn readdir(&mut self, p: &Path) -> Result<Vec<(String, Attr)>, u32> {
        if !matches!(self.nodes.get(p).ok_or(ENOENT)?.0, Node::Dir) {
            return Err(ENOTDIR);
        }
        let kids: Vec<Vec<String>> = self
            .nodes
            .keys()
            .filter(|k| k.len() == p.len() + 1 && k.starts_with(p))
            .cloned()
            .collect();
        kids.into_iter()
            .map(|k| Ok((k.last().unwrap().clone(), self.getattr(&k)?)))
            .collect()
    }
    fn create(&mut self, dir: &Path, name: &str, mode: u32) -> Result<(), u32> {
        self.add(dir, name, Node::File(Vec::new()), mode)
    }
    fn mkdir(&mut self, dir: &Path, name: &str, mode: u32) -> Result<(), u32> {
        self.add(dir, name, Node::Dir, mode)
    }
    fn remove(&mut self, dir: &Path, name: &str, is_dir: bool) -> Result<(), u32> {
        let mut p = dir.to_vec();
        p.push(name.to_string());
        let n = &self.nodes.get(&p).ok_or(ENOENT)?.0;
        match (n, is_dir) {
            (Node::Dir, false) => return Err(EISDIR),
            (Node::Dir, true) => {
                if self
                    .nodes
                    .keys()
                    .any(|k| k.len() > p.len() && k.starts_with(&p))
                {
                    return Err(ENOTEMPTY);
                }
            }
            (_, true) => return Err(ENOTDIR),
            _ => {}
        }
        self.nodes.remove(&p);
        Ok(())
    }
    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), u32> {
        if !self.nodes.contains_key(from) {
            return Err(ENOENT);
        }
        let moved: Vec<Vec<String>> = self
            .nodes
            .keys()
            .filter(|k| k.starts_with(from))
            .cloned()
            .collect();
        for k in moved {
            let v = self.nodes.remove(&k).unwrap();
            let mut nk = to.to_vec();
            nk.extend_from_slice(&k[from.len()..]);
            self.nodes.insert(nk, v);
        }
        Ok(())
    }
    fn symlink(&mut self, dir: &Path, name: &str, target: &str) -> Result<(), u32> {
        self.add(dir, name, Node::Link(target.to_string()), 0o777)
    }
    fn readlink(&mut self, p: &Path) -> Result<String, u32> {
        match &self.nodes.get(p).ok_or(ENOENT)?.0 {
            Node::Link(t) => Ok(t.clone()),
            _ => Err(EINVAL),
        }
    }
    fn setattr(&mut self, p: &Path, a: &SetAttr) -> Result<(), u32> {
        let e = self.nodes.get_mut(p).ok_or(ENOENT)?;
        if a.valid & p9::SETATTR_MODE != 0 {
            e.1 = a.mode & 0o7777;
        }
        if a.valid & p9::SETATTR_SIZE != 0 {
            match &mut e.0 {
                Node::File(d) => d.resize(a.size as usize, 0),
                _ => return Err(EISDIR),
            }
        }
        Ok(())
    }
    fn statfs(&mut self) -> StatFs {
        StatFs {
            ty: 0x0102_1997,
            bsize: 4096,
            blocks: 1 << 16,
            bfree: 1 << 15,
            bavail: 1 << 15,
            files: 1 << 16,
            ffree: 1 << 15,
            fsid: 0,
            namelen: 255,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(s: &mut Server, t: T) -> R {
        R::decode(&s.handle(&t.encode(1))).unwrap().1
    }

    #[test]
    fn a_session() {
        let mut s = Server::new(Box::new(MemFs::new()));
        assert!(matches!(
            call(
                &mut s,
                T::Version {
                    msize: 1 << 20,
                    version: p9::VERSION.into()
                }
            ),
            R::Version { msize: MSIZE, .. }
        ));
        assert!(matches!(
            call(&mut s, T::Attach { fid: 0, afid: p9::NOFID, uname: "root".into(), aname: "".into(), n_uname: 0 }),
            R::Attach { qid } if qid.ty == p9::QT_DIR
        ));
        // mkdir d; create d/f; write; read back.
        assert!(matches!(
            call(
                &mut s,
                T::Mkdir {
                    dfid: 0,
                    name: "d".into(),
                    mode: 0o755,
                    gid: 0
                }
            ),
            R::Mkdir { .. }
        ));
        assert!(
            matches!(call(&mut s, T::Walk { fid: 0, newfid: 1, names: vec!["d".into()] }), R::Walk { qids } if qids.len() == 1)
        );
        assert!(matches!(
            call(
                &mut s,
                T::Lcreate {
                    fid: 1,
                    name: "f".into(),
                    flags: 0,
                    mode: 0o644,
                    gid: 0
                }
            ),
            R::Lcreate { .. }
        ));
        assert_eq!(
            call(
                &mut s,
                T::Write {
                    fid: 1,
                    offset: 0,
                    data: b"hello".to_vec()
                }
            ),
            R::Write { count: 5 }
        );
        assert_eq!(
            call(
                &mut s,
                T::Read {
                    fid: 1,
                    offset: 1,
                    count: 3
                }
            ),
            R::Read {
                data: b"ell".to_vec()
            }
        );
        // Walk errors and partial walks.
        assert_eq!(
            call(
                &mut s,
                T::Walk {
                    fid: 0,
                    newfid: 2,
                    names: vec!["nope".into()]
                }
            ),
            R::Lerror { ecode: ENOENT }
        );
        assert!(
            matches!(call(&mut s, T::Walk { fid: 0, newfid: 2, names: vec!["d".into(), "x".into()] }), R::Walk { qids } if qids.len() == 1)
        );
        assert_eq!(
            call(&mut s, T::Getattr { fid: 2, mask: 0 }),
            R::Lerror { ecode: EBADF }
        );
        // Names cannot escape the share.
        assert_eq!(
            call(
                &mut s,
                T::Mkdir {
                    dfid: 0,
                    name: "../x".into(),
                    mode: 0,
                    gid: 0
                }
            ),
            R::Lerror { ecode: EINVAL }
        );
        // Readdir, rename (fids follow), unlink, rmdir.
        match call(
            &mut s,
            T::Readdir {
                fid: 0,
                offset: 0,
                count: 4096,
            },
        ) {
            R::Readdir { entries } => assert_eq!(
                entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
                ["d"]
            ),
            r => panic!("{r:?}"),
        }
        assert_eq!(
            call(
                &mut s,
                T::Renameat {
                    olddir: 0,
                    oldname: "d".into(),
                    newdir: 0,
                    newname: "e".into()
                }
            ),
            R::Renameat
        );
        assert!(
            matches!(call(&mut s, T::Getattr { fid: 1, mask: 0 }), R::Getattr { attr, .. } if attr.size == 5)
        );
        assert_eq!(
            call(
                &mut s,
                T::Unlinkat {
                    dfid: 0,
                    name: "e".into(),
                    flags: p9::AT_REMOVEDIR
                }
            ),
            R::Lerror { ecode: ENOTEMPTY }
        );
        assert!(matches!(
            call(
                &mut s,
                T::Walk {
                    fid: 0,
                    newfid: 3,
                    names: vec!["e".into()]
                }
            ),
            R::Walk { .. }
        ));
        assert_eq!(
            call(
                &mut s,
                T::Unlinkat {
                    dfid: 3,
                    name: "f".into(),
                    flags: 0
                }
            ),
            R::Unlinkat
        );
        assert_eq!(
            call(
                &mut s,
                T::Unlinkat {
                    dfid: 0,
                    name: "e".into(),
                    flags: p9::AT_REMOVEDIR
                }
            ),
            R::Unlinkat
        );
        assert_eq!(call(&mut s, T::Clunk { fid: 3 }), R::Clunk);
    }
}
