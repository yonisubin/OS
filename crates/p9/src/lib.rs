//! 9P2000.L: the message subset Rux32 uses to share a host folder (the
//! kernel's `p9fs` client and rux-emu's server).
//!
//! Every message is `size[4] type[1] tag[2]` followed by its fields,
//! little-endian; strings are `len[2]` + bytes.

#![no_std]
extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

pub const VERSION: &str = "9P2000.L";
pub const NOTAG: u16 = 0xffff;
pub const NOFID: u32 = 0xffff_ffff;

/// `Tgetattr` request mask for the basic fields.
pub const GETATTR_BASIC: u64 = 0x7ff;
/// `Tsetattr` valid bits.
pub const SETATTR_MODE: u32 = 0x1;
pub const SETATTR_UID: u32 = 0x2;
pub const SETATTR_GID: u32 = 0x4;
pub const SETATTR_SIZE: u32 = 0x8;
pub const SETATTR_ATIME: u32 = 0x10;
pub const SETATTR_MTIME: u32 = 0x20;
pub const SETATTR_CTIME: u32 = 0x40;
pub const SETATTR_ATIME_SET: u32 = 0x80;
pub const SETATTR_MTIME_SET: u32 = 0x100;
/// `Tunlinkat` flag.
pub const AT_REMOVEDIR: u32 = 0x200;

/// Qid types.
pub const QT_DIR: u8 = 0x80;
pub const QT_SYMLINK: u8 = 0x02;
pub const QT_FILE: u8 = 0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Qid {
    pub ty: u8,
    pub version: u32,
    pub path: u64,
}

/// The fields of `Rgetattr` Rux32 uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Attr {
    pub qid: Qid,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub nlink: u64,
    pub rdev: u64,
    pub size: u64,
    pub blksize: u64,
    pub blocks: u64,
    pub atime: (u64, u64),
    pub mtime: (u64, u64),
    pub ctime: (u64, u64),
}

/// `Tsetattr` fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SetAttr {
    pub valid: u32,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub size: u64,
    pub atime: (u64, u64),
    pub mtime: (u64, u64),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirEntry {
    pub qid: Qid,
    /// Offset to pass to the next `Treaddir` to continue after this entry.
    pub offset: u64,
    /// `d_type` (DT_DIR = 4, DT_REG = 8, DT_LNK = 10, ...).
    pub ty: u8,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatFs {
    pub ty: u32,
    pub bsize: u32,
    pub blocks: u64,
    pub bfree: u64,
    pub bavail: u64,
    pub files: u64,
    pub ffree: u64,
    pub fsid: u64,
    pub namelen: u32,
}

/// Requests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum T {
    Version {
        msize: u32,
        version: String,
    },
    Attach {
        fid: u32,
        afid: u32,
        uname: String,
        aname: String,
        n_uname: u32,
    },
    Walk {
        fid: u32,
        newfid: u32,
        names: Vec<String>,
    },
    Lopen {
        fid: u32,
        flags: u32,
    },
    Lcreate {
        fid: u32,
        name: String,
        flags: u32,
        mode: u32,
        gid: u32,
    },
    Read {
        fid: u32,
        offset: u64,
        count: u32,
    },
    Write {
        fid: u32,
        offset: u64,
        data: Vec<u8>,
    },
    Clunk {
        fid: u32,
    },
    Getattr {
        fid: u32,
        mask: u64,
    },
    Setattr {
        fid: u32,
        attr: SetAttr,
    },
    Readdir {
        fid: u32,
        offset: u64,
        count: u32,
    },
    Mkdir {
        dfid: u32,
        name: String,
        mode: u32,
        gid: u32,
    },
    Unlinkat {
        dfid: u32,
        name: String,
        flags: u32,
    },
    Renameat {
        olddir: u32,
        oldname: String,
        newdir: u32,
        newname: String,
    },
    Symlink {
        dfid: u32,
        name: String,
        target: String,
        gid: u32,
    },
    Readlink {
        fid: u32,
    },
    Statfs {
        fid: u32,
    },
    Fsync {
        fid: u32,
    },
}

/// Replies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum R {
    Lerror { ecode: u32 },
    Version { msize: u32, version: String },
    Attach { qid: Qid },
    Walk { qids: Vec<Qid> },
    Lopen { qid: Qid, iounit: u32 },
    Lcreate { qid: Qid, iounit: u32 },
    Read { data: Vec<u8> },
    Write { count: u32 },
    Clunk,
    Getattr { valid: u64, attr: Attr },
    Setattr,
    Readdir { entries: Vec<DirEntry> },
    Mkdir { qid: Qid },
    Unlinkat,
    Renameat,
    Symlink { qid: Qid },
    Readlink { target: String },
    Statfs { st: StatFs },
    Fsync,
}

mod ty {
    pub const RLERROR: u8 = 7;
    pub const TSTATFS: u8 = 8;
    pub const TLOPEN: u8 = 12;
    pub const TLCREATE: u8 = 14;
    pub const TSYMLINK: u8 = 16;
    pub const TREADLINK: u8 = 22;
    pub const TGETATTR: u8 = 24;
    pub const TSETATTR: u8 = 26;
    pub const TREADDIR: u8 = 40;
    pub const TFSYNC: u8 = 50;
    pub const TMKDIR: u8 = 72;
    pub const TRENAMEAT: u8 = 74;
    pub const TUNLINKAT: u8 = 76;
    pub const TVERSION: u8 = 100;
    pub const TATTACH: u8 = 104;
    pub const TWALK: u8 = 110;
    pub const TREAD: u8 = 116;
    pub const TWRITE: u8 = 118;
    pub const TCLUNK: u8 = 120;
}

struct W(Vec<u8>);

impl W {
    fn new(t: u8, tag: u16) -> W {
        let mut v = Vec::with_capacity(64);
        v.extend_from_slice(&[0, 0, 0, 0, t]);
        v.extend_from_slice(&tag.to_le_bytes());
        W(v)
    }
    fn u8(&mut self, x: u8) -> &mut Self {
        self.0.push(x);
        self
    }
    fn u16(&mut self, x: u16) -> &mut Self {
        self.0.extend_from_slice(&x.to_le_bytes());
        self
    }
    fn u32(&mut self, x: u32) -> &mut Self {
        self.0.extend_from_slice(&x.to_le_bytes());
        self
    }
    fn u64(&mut self, x: u64) -> &mut Self {
        self.0.extend_from_slice(&x.to_le_bytes());
        self
    }
    fn s(&mut self, s: &str) -> &mut Self {
        self.u16(s.len() as u16);
        self.0.extend_from_slice(s.as_bytes());
        self
    }
    fn qid(&mut self, q: &Qid) -> &mut Self {
        self.u8(q.ty).u32(q.version).u64(q.path)
    }
    fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.0.extend_from_slice(b);
        self
    }
    fn done(mut self) -> Vec<u8> {
        let n = self.0.len() as u32;
        self.0[..4].copy_from_slice(&n.to_le_bytes());
        self.0
    }
}

/// A cursor over a received message.
pub struct Rd<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.pos..self.pos + n)?;
        self.pos += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn s(&mut self) -> Option<String> {
        let n = self.u16()? as usize;
        Some(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    fn qid(&mut self) -> Option<Qid> {
        Some(Qid {
            ty: self.u8()?,
            version: self.u32()?,
            path: self.u64()?,
        })
    }
}

/// Length of a message from its first four bytes.
pub fn msg_len(b: &[u8]) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize)
}

impl T {
    pub fn encode(&self, tag: u16) -> Vec<u8> {
        use ty::*;
        let mut w;
        match self {
            T::Version { msize, version } => {
                w = W::new(TVERSION, tag);
                w.u32(*msize).s(version);
            }
            T::Attach {
                fid,
                afid,
                uname,
                aname,
                n_uname,
            } => {
                w = W::new(TATTACH, tag);
                w.u32(*fid).u32(*afid).s(uname).s(aname).u32(*n_uname);
            }
            T::Walk { fid, newfid, names } => {
                w = W::new(TWALK, tag);
                w.u32(*fid).u32(*newfid).u16(names.len() as u16);
                for n in names {
                    w.s(n);
                }
            }
            T::Lopen { fid, flags } => {
                w = W::new(TLOPEN, tag);
                w.u32(*fid).u32(*flags);
            }
            T::Lcreate {
                fid,
                name,
                flags,
                mode,
                gid,
            } => {
                w = W::new(TLCREATE, tag);
                w.u32(*fid).s(name).u32(*flags).u32(*mode).u32(*gid);
            }
            T::Read { fid, offset, count } => {
                w = W::new(TREAD, tag);
                w.u32(*fid).u64(*offset).u32(*count);
            }
            T::Write { fid, offset, data } => {
                w = W::new(TWRITE, tag);
                w.u32(*fid).u64(*offset).u32(data.len() as u32).bytes(data);
            }
            T::Clunk { fid } => {
                w = W::new(TCLUNK, tag);
                w.u32(*fid);
            }
            T::Getattr { fid, mask } => {
                w = W::new(TGETATTR, tag);
                w.u32(*fid).u64(*mask);
            }
            T::Setattr { fid, attr: a } => {
                w = W::new(TSETATTR, tag);
                w.u32(*fid)
                    .u32(a.valid)
                    .u32(a.mode)
                    .u32(a.uid)
                    .u32(a.gid)
                    .u64(a.size)
                    .u64(a.atime.0)
                    .u64(a.atime.1)
                    .u64(a.mtime.0)
                    .u64(a.mtime.1);
            }
            T::Readdir { fid, offset, count } => {
                w = W::new(TREADDIR, tag);
                w.u32(*fid).u64(*offset).u32(*count);
            }
            T::Mkdir {
                dfid,
                name,
                mode,
                gid,
            } => {
                w = W::new(TMKDIR, tag);
                w.u32(*dfid).s(name).u32(*mode).u32(*gid);
            }
            T::Unlinkat { dfid, name, flags } => {
                w = W::new(TUNLINKAT, tag);
                w.u32(*dfid).s(name).u32(*flags);
            }
            T::Renameat {
                olddir,
                oldname,
                newdir,
                newname,
            } => {
                w = W::new(TRENAMEAT, tag);
                w.u32(*olddir).s(oldname).u32(*newdir).s(newname);
            }
            T::Symlink {
                dfid,
                name,
                target,
                gid,
            } => {
                w = W::new(TSYMLINK, tag);
                w.u32(*dfid).s(name).s(target).u32(*gid);
            }
            T::Readlink { fid } => {
                w = W::new(TREADLINK, tag);
                w.u32(*fid);
            }
            T::Statfs { fid } => {
                w = W::new(TSTATFS, tag);
                w.u32(*fid);
            }
            T::Fsync { fid } => {
                w = W::new(TFSYNC, tag);
                w.u32(*fid).u32(0);
            }
        }
        w.done()
    }

    /// Decodes a request: (tag, message).
    pub fn decode(b: &[u8]) -> Option<(u16, T)> {
        use ty::*;
        let mut r = Rd { b, pos: 4 };
        let t = r.u8()?;
        let tag = r.u16()?;
        let m = match t {
            TVERSION => T::Version {
                msize: r.u32()?,
                version: r.s()?,
            },
            TATTACH => T::Attach {
                fid: r.u32()?,
                afid: r.u32()?,
                uname: r.s()?,
                aname: r.s()?,
                n_uname: r.u32().unwrap_or(NOFID),
            },
            TWALK => {
                let (fid, newfid, n) = (r.u32()?, r.u32()?, r.u16()?);
                let mut names = Vec::new();
                for _ in 0..n {
                    names.push(r.s()?);
                }
                T::Walk { fid, newfid, names }
            }
            TLOPEN => T::Lopen {
                fid: r.u32()?,
                flags: r.u32()?,
            },
            TLCREATE => T::Lcreate {
                fid: r.u32()?,
                name: r.s()?,
                flags: r.u32()?,
                mode: r.u32()?,
                gid: r.u32()?,
            },
            TREAD => T::Read {
                fid: r.u32()?,
                offset: r.u64()?,
                count: r.u32()?,
            },
            TWRITE => {
                let (fid, offset, n) = (r.u32()?, r.u64()?, r.u32()? as usize);
                T::Write {
                    fid,
                    offset,
                    data: r.take(n)?.to_vec(),
                }
            }
            TCLUNK => T::Clunk { fid: r.u32()? },
            TGETATTR => T::Getattr {
                fid: r.u32()?,
                mask: r.u64()?,
            },
            TSETATTR => T::Setattr {
                fid: r.u32()?,
                attr: SetAttr {
                    valid: r.u32()?,
                    mode: r.u32()?,
                    uid: r.u32()?,
                    gid: r.u32()?,
                    size: r.u64()?,
                    atime: (r.u64()?, r.u64()?),
                    mtime: (r.u64()?, r.u64()?),
                },
            },
            TREADDIR => T::Readdir {
                fid: r.u32()?,
                offset: r.u64()?,
                count: r.u32()?,
            },
            TMKDIR => T::Mkdir {
                dfid: r.u32()?,
                name: r.s()?,
                mode: r.u32()?,
                gid: r.u32()?,
            },
            TUNLINKAT => T::Unlinkat {
                dfid: r.u32()?,
                name: r.s()?,
                flags: r.u32()?,
            },
            TRENAMEAT => T::Renameat {
                olddir: r.u32()?,
                oldname: r.s()?,
                newdir: r.u32()?,
                newname: r.s()?,
            },
            TSYMLINK => T::Symlink {
                dfid: r.u32()?,
                name: r.s()?,
                target: r.s()?,
                gid: r.u32()?,
            },
            TREADLINK => T::Readlink { fid: r.u32()? },
            TSTATFS => T::Statfs { fid: r.u32()? },
            TFSYNC => T::Fsync { fid: r.u32()? },
            _ => return None,
        };
        Some((tag, m))
    }
}

/// Encodes the entries of an `Rreaddir`, as many as fit in `count` bytes.
fn dirent_len(e: &DirEntry) -> usize {
    13 + 8 + 1 + 2 + e.name.len()
}

impl R {
    pub fn encode(&self, tag: u16) -> Vec<u8> {
        use ty::*;
        // Reply type = request type + 1.
        let mut w;
        match self {
            R::Lerror { ecode } => {
                w = W::new(RLERROR, tag);
                w.u32(*ecode);
            }
            R::Version { msize, version } => {
                w = W::new(TVERSION + 1, tag);
                w.u32(*msize).s(version);
            }
            R::Attach { qid } => {
                w = W::new(TATTACH + 1, tag);
                w.qid(qid);
            }
            R::Walk { qids } => {
                w = W::new(TWALK + 1, tag);
                w.u16(qids.len() as u16);
                for q in qids {
                    w.qid(q);
                }
            }
            R::Lopen { qid, iounit } => {
                w = W::new(TLOPEN + 1, tag);
                w.qid(qid).u32(*iounit);
            }
            R::Lcreate { qid, iounit } => {
                w = W::new(TLCREATE + 1, tag);
                w.qid(qid).u32(*iounit);
            }
            R::Read { data } => {
                w = W::new(TREAD + 1, tag);
                w.u32(data.len() as u32).bytes(data);
            }
            R::Write { count } => {
                w = W::new(TWRITE + 1, tag);
                w.u32(*count);
            }
            R::Clunk => w = W::new(TCLUNK + 1, tag),
            R::Getattr { valid, attr: a } => {
                w = W::new(TGETATTR + 1, tag);
                w.u64(*valid)
                    .qid(&a.qid)
                    .u32(a.mode)
                    .u32(a.uid)
                    .u32(a.gid)
                    .u64(a.nlink)
                    .u64(a.rdev)
                    .u64(a.size)
                    .u64(a.blksize)
                    .u64(a.blocks)
                    .u64(a.atime.0)
                    .u64(a.atime.1)
                    .u64(a.mtime.0)
                    .u64(a.mtime.1)
                    .u64(a.ctime.0)
                    .u64(a.ctime.1)
                    .u64(0)
                    .u64(0)
                    .u64(0)
                    .u64(0);
            }
            R::Setattr => w = W::new(TSETATTR + 1, tag),
            R::Readdir { entries } => {
                w = W::new(TREADDIR + 1, tag);
                let total: usize = entries.iter().map(dirent_len).sum();
                w.u32(total as u32);
                for e in entries {
                    w.qid(&e.qid).u64(e.offset).u8(e.ty).s(&e.name);
                }
            }
            R::Mkdir { qid } => {
                w = W::new(TMKDIR + 1, tag);
                w.qid(qid);
            }
            R::Unlinkat => w = W::new(TUNLINKAT + 1, tag),
            R::Renameat => w = W::new(TRENAMEAT + 1, tag),
            R::Symlink { qid } => {
                w = W::new(TSYMLINK + 1, tag);
                w.qid(qid);
            }
            R::Readlink { target } => {
                w = W::new(TREADLINK + 1, tag);
                w.s(target);
            }
            R::Statfs { st } => {
                w = W::new(TSTATFS + 1, tag);
                w.u32(st.ty)
                    .u32(st.bsize)
                    .u64(st.blocks)
                    .u64(st.bfree)
                    .u64(st.bavail)
                    .u64(st.files)
                    .u64(st.ffree)
                    .u64(st.fsid)
                    .u32(st.namelen);
            }
            R::Fsync => w = W::new(TFSYNC + 1, tag),
        }
        w.done()
    }

    /// Decodes a reply: (tag, message).
    pub fn decode(b: &[u8]) -> Option<(u16, R)> {
        use ty::*;
        let mut r = Rd { b, pos: 4 };
        let t = r.u8()?;
        let tag = r.u16()?;
        let m = match t {
            RLERROR => R::Lerror { ecode: r.u32()? },
            x if x == TVERSION + 1 => R::Version {
                msize: r.u32()?,
                version: r.s()?,
            },
            x if x == TATTACH + 1 => R::Attach { qid: r.qid()? },
            x if x == TWALK + 1 => {
                let n = r.u16()?;
                let mut qids = Vec::new();
                for _ in 0..n {
                    qids.push(r.qid()?);
                }
                R::Walk { qids }
            }
            x if x == TLOPEN + 1 => R::Lopen {
                qid: r.qid()?,
                iounit: r.u32()?,
            },
            x if x == TLCREATE + 1 => R::Lcreate {
                qid: r.qid()?,
                iounit: r.u32()?,
            },
            x if x == TREAD + 1 => {
                let n = r.u32()? as usize;
                R::Read {
                    data: r.take(n)?.to_vec(),
                }
            }
            x if x == TWRITE + 1 => R::Write { count: r.u32()? },
            x if x == TCLUNK + 1 => R::Clunk,
            x if x == TGETATTR + 1 => {
                let valid = r.u64()?;
                let attr = Attr {
                    qid: r.qid()?,
                    mode: r.u32()?,
                    uid: r.u32()?,
                    gid: r.u32()?,
                    nlink: r.u64()?,
                    rdev: r.u64()?,
                    size: r.u64()?,
                    blksize: r.u64()?,
                    blocks: r.u64()?,
                    atime: (r.u64()?, r.u64()?),
                    mtime: (r.u64()?, r.u64()?),
                    ctime: (r.u64()?, r.u64()?),
                };
                R::Getattr { valid, attr }
            }
            x if x == TSETATTR + 1 => R::Setattr,
            x if x == TREADDIR + 1 => {
                let n = r.u32()? as usize;
                let data = r.take(n)?;
                let mut d = Rd { b: data, pos: 0 };
                let mut entries = Vec::new();
                while d.pos < data.len() {
                    entries.push(DirEntry {
                        qid: d.qid()?,
                        offset: d.u64()?,
                        ty: d.u8()?,
                        name: d.s()?,
                    });
                }
                R::Readdir { entries }
            }
            x if x == TMKDIR + 1 => R::Mkdir { qid: r.qid()? },
            x if x == TUNLINKAT + 1 => R::Unlinkat,
            x if x == TRENAMEAT + 1 => R::Renameat,
            x if x == TSYMLINK + 1 => R::Symlink { qid: r.qid()? },
            x if x == TREADLINK + 1 => R::Readlink { target: r.s()? },
            x if x == TSTATFS + 1 => R::Statfs {
                st: StatFs {
                    ty: r.u32()?,
                    bsize: r.u32()?,
                    blocks: r.u64()?,
                    bfree: r.u64()?,
                    bavail: r.u64()?,
                    files: r.u64()?,
                    ffree: r.u64()?,
                    fsid: r.u64()?,
                    namelen: r.u32()?,
                },
            },
            x if x == TFSYNC + 1 => R::Fsync,
            _ => return None,
        };
        Some((tag, m))
    }
}

/// Picks the directory entries that fit in a `Treaddir` of `count` bytes.
pub fn fit_entries(entries: &[DirEntry], count: u32) -> usize {
    let mut used = 0usize;
    for (i, e) in entries.iter().enumerate() {
        used += dirent_len(e);
        if used > count as usize {
            return i;
        }
    }
    entries.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;

    #[test]
    fn requests_round_trip() {
        let all = vec![
            T::Version {
                msize: 65536,
                version: VERSION.to_string(),
            },
            T::Attach {
                fid: 0,
                afid: NOFID,
                uname: "root".into(),
                aname: "".into(),
                n_uname: 0,
            },
            T::Walk {
                fid: 0,
                newfid: 1,
                names: vec!["a".into(), "b c".into()],
            },
            T::Lopen { fid: 1, flags: 2 },
            T::Lcreate {
                fid: 1,
                name: "new".into(),
                flags: 0o101,
                mode: 0o644,
                gid: 0,
            },
            T::Read {
                fid: 1,
                offset: 1 << 40,
                count: 4096,
            },
            T::Write {
                fid: 1,
                offset: 7,
                data: vec![1, 2, 3],
            },
            T::Clunk { fid: 1 },
            T::Getattr {
                fid: 1,
                mask: GETATTR_BASIC,
            },
            T::Setattr {
                fid: 1,
                attr: SetAttr {
                    valid: SETATTR_SIZE,
                    size: 5,
                    ..Default::default()
                },
            },
            T::Readdir {
                fid: 1,
                offset: 3,
                count: 8192,
            },
            T::Mkdir {
                dfid: 0,
                name: "d".into(),
                mode: 0o755,
                gid: 0,
            },
            T::Unlinkat {
                dfid: 0,
                name: "d".into(),
                flags: AT_REMOVEDIR,
            },
            T::Renameat {
                olddir: 0,
                oldname: "x".into(),
                newdir: 2,
                newname: "y".into(),
            },
            T::Symlink {
                dfid: 0,
                name: "l".into(),
                target: "/t".into(),
                gid: 0,
            },
            T::Readlink { fid: 3 },
            T::Statfs { fid: 0 },
            T::Fsync { fid: 1 },
        ];
        for (i, m) in all.iter().enumerate() {
            let b = m.encode(i as u16);
            assert_eq!(msg_len(&b), Some(b.len()));
            assert_eq!(T::decode(&b), Some((i as u16, m.clone())), "{m:?}");
        }
    }

    #[test]
    fn replies_round_trip() {
        let q = Qid {
            ty: QT_DIR,
            version: 1,
            path: 42,
        };
        let all = vec![
            R::Lerror { ecode: 2 },
            R::Version {
                msize: 8192,
                version: VERSION.to_string(),
            },
            R::Attach { qid: q },
            R::Walk { qids: vec![q, q] },
            R::Lopen { qid: q, iounit: 0 },
            R::Read { data: vec![9; 100] },
            R::Write { count: 3 },
            R::Clunk,
            R::Getattr {
                valid: GETATTR_BASIC,
                attr: Attr {
                    qid: q,
                    mode: 0o40755,
                    size: 9,
                    ..Default::default()
                },
            },
            R::Readdir {
                entries: vec![
                    DirEntry {
                        qid: q,
                        offset: 1,
                        ty: 4,
                        name: "dir".into(),
                    },
                    DirEntry {
                        qid: q,
                        offset: 2,
                        ty: 8,
                        name: "file.txt".into(),
                    },
                ],
            },
            R::Readlink { target: "x".into() },
            R::Statfs {
                st: StatFs {
                    bsize: 4096,
                    blocks: 10,
                    namelen: 255,
                    ..Default::default()
                },
            },
        ];
        for (i, m) in all.iter().enumerate() {
            let b = m.encode(i as u16);
            assert_eq!(R::decode(&b), Some((i as u16, m.clone())), "{m:?}");
        }
        let e = vec![
            DirEntry {
                name: "abc".into(),
                ..Default::default()
            };
            3
        ];
        assert_eq!(fit_entries(&e, 60), 2);
    }
}
