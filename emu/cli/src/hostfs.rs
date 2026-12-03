//! The shared folder of `rux-emu --share DIR`: the guest's 9P requests
//! served from a host directory with `std::fs`.
//!
//! Paths arrive as components that never contain `..` or `/`; symbolic
//! links inside the share are not followed when resolving paths, so the
//! guest cannot reach files outside DIR.

use p9::{Attr, Qid, SetAttr, StatFs};
use rux_emu_core::p9srv::*;
use std::fs;
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::UNIX_EPOCH;

/// Owner shown for shared files: the guest's `user` account.
const SHARE_OWNER: u32 = 1000;

pub struct HostDir {
    root: PathBuf,
}

impl HostDir {
    pub fn new(root: &str) -> Result<HostDir, String> {
        let root = fs::canonicalize(root).map_err(|e| format!("--share {root}: {e}"))?;
        if !root.is_dir() {
            return Err(format!("--share {}: not a directory", root.display()));
        }
        Ok(HostDir { root })
    }

    /// The host path of `p`, refusing paths that pass through a symlink.
    fn host(&self, p: &Path) -> Result<PathBuf, u32> {
        let mut h = self.root.clone();
        for (i, c) in p.iter().enumerate() {
            if c.is_empty() || c == "." || c == ".." || c.contains('/') || c.contains('\\') {
                return Err(EINVAL);
            }
            h.push(c);
            // Intermediate components must be real directories.
            if i + 1 < p.len() {
                match fs::symlink_metadata(&h) {
                    Ok(m) if m.is_dir() => {}
                    Ok(_) => return Err(ENOTDIR),
                    Err(e) => return Err(errno(&e)),
                }
            }
        }
        Ok(h)
    }

    fn child(&self, dir: &Path, name: &str) -> Result<PathBuf, u32> {
        let mut p = dir.to_vec();
        p.push(name.to_string());
        self.host(&p)
    }
}

fn errno(e: &std::io::Error) -> u32 {
    match e.kind() {
        ErrorKind::NotFound => ENOENT,
        ErrorKind::PermissionDenied => EACCES,
        ErrorKind::AlreadyExists => EEXIST,
        ErrorKind::InvalidInput => EINVAL,
        ErrorKind::NotADirectory => ENOTDIR,
        ErrorKind::IsADirectory => EISDIR,
        ErrorKind::DirectoryNotEmpty => ENOTEMPTY,
        ErrorKind::StorageFull => ENOSPC,
        _ => EIO,
    }
}

fn secs(t: std::io::Result<std::time::SystemTime>) -> (u64, u64) {
    t.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or((0, 0), |d| (d.as_secs(), d.subsec_nanos() as u64))
}

fn attr_of(m: &fs::Metadata, path_hash: u64) -> Attr {
    let ft = m.file_type();
    let (ty, qt) = if ft.is_dir() {
        (S_IFDIR, p9::QT_DIR)
    } else if ft.is_symlink() {
        (S_IFLNK, p9::QT_SYMLINK)
    } else {
        (S_IFREG, p9::QT_FILE)
    };
    #[cfg(unix)]
    let (perm, ino, nlink) = {
        use std::os::unix::fs::MetadataExt;
        (m.mode() & 0o7777, m.ino(), m.nlink())
    };
    #[cfg(not(unix))]
    let (perm, ino, nlink) = {
        let w = if m.permissions().readonly() { 0 } else { 0o200 };
        let p = if ft.is_dir() { 0o555 | w } else { 0o444 | w };
        (p, path_hash, 1)
    };
    let _ = path_hash;
    Attr {
        qid: Qid {
            ty: qt,
            version: 0,
            path: ino,
        },
        mode: ty | perm,
        // Shared files belong to the guest's normal account (`user`); the
        // host applies its own user's rights anyway.
        uid: SHARE_OWNER,
        gid: SHARE_OWNER,
        nlink,
        size: m.len(),
        blksize: 4096,
        blocks: m.len().div_ceil(512),
        atime: secs(m.accessed()),
        mtime: secs(m.modified()),
        ctime: secs(m.modified()),
        ..Default::default()
    }
}

fn hash(p: &Path) -> u64 {
    // FNV-1a of the path, for systems without inode numbers.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for c in p {
        for b in c.bytes().chain(std::iter::once(b'/')) {
            h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
    }
    h
}

impl HostFs for HostDir {
    fn getattr(&mut self, p: &Path) -> Result<Attr, u32> {
        let m = fs::symlink_metadata(self.host(p)?).map_err(|e| errno(&e))?;
        Ok(attr_of(&m, hash(p)))
    }

    fn read(&mut self, p: &Path, off: u64, len: u32) -> Result<Vec<u8>, u32> {
        let h = self.host(p)?;
        if fs::symlink_metadata(&h).map_err(|e| errno(&e))?.is_dir() {
            return Err(EISDIR);
        }
        let mut f = fs::File::open(h).map_err(|e| errno(&e))?;
        f.seek(SeekFrom::Start(off)).map_err(|e| errno(&e))?;
        let mut buf = Vec::with_capacity(len as usize);
        f.take(len as u64)
            .read_to_end(&mut buf)
            .map_err(|e| errno(&e))?;
        Ok(buf)
    }

    fn write(&mut self, p: &Path, off: u64, data: &[u8]) -> Result<u32, u32> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .open(self.host(p)?)
            .map_err(|e| errno(&e))?;
        f.seek(SeekFrom::Start(off)).map_err(|e| errno(&e))?;
        f.write_all(data).map_err(|e| errno(&e))?;
        Ok(data.len() as u32)
    }

    fn readdir(&mut self, p: &Path) -> Result<Vec<(String, Attr)>, u32> {
        let mut out = Vec::new();
        for e in fs::read_dir(self.host(p)?).map_err(|e| errno(&e))? {
            let e = e.map_err(|e| errno(&e))?;
            let Ok(name) = e.file_name().into_string() else {
                continue; // not representable in the guest
            };
            if let Ok(m) = fs::symlink_metadata(e.path()) {
                let mut cp = p.to_vec();
                cp.push(name.clone());
                out.push((name, attr_of(&m, hash(&cp))));
            }
        }
        Ok(out)
    }

    fn create(&mut self, dir: &Path, name: &str, mode: u32) -> Result<(), u32> {
        let h = self.child(dir, name)?;
        let f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&h)
            .map_err(|e| errno(&e))?;
        set_mode(&h, mode);
        drop(f);
        Ok(())
    }

    fn mkdir(&mut self, dir: &Path, name: &str, mode: u32) -> Result<(), u32> {
        let h = self.child(dir, name)?;
        fs::create_dir(&h).map_err(|e| errno(&e))?;
        set_mode(&h, mode);
        Ok(())
    }

    fn remove(&mut self, dir: &Path, name: &str, is_dir: bool) -> Result<(), u32> {
        let h = self.child(dir, name)?;
        let m = fs::symlink_metadata(&h).map_err(|e| errno(&e))?;
        match (m.is_dir(), is_dir) {
            (true, true) => fs::remove_dir(&h).map_err(|e| errno(&e)),
            (true, false) => Err(EISDIR),
            (false, true) => Err(ENOTDIR),
            (false, false) => fs::remove_file(&h).map_err(|e| errno(&e)),
        }
    }

    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), u32> {
        fs::rename(self.host(from)?, self.host(to)?).map_err(|e| errno(&e))
    }

    fn symlink(&mut self, dir: &Path, name: &str, target: &str) -> Result<(), u32> {
        let h = self.child(dir, name)?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, &h).map_err(|e| errno(&e))
        }
        #[cfg(not(unix))]
        {
            let _ = (h, target);
            Err(EOPNOTSUPP)
        }
    }

    fn readlink(&mut self, p: &Path) -> Result<String, u32> {
        let t = fs::read_link(self.host(p)?).map_err(|e| errno(&e))?;
        Ok(t.to_string_lossy().into_owned())
    }

    fn setattr(&mut self, p: &Path, a: &SetAttr) -> Result<(), u32> {
        let h = self.host(p)?;
        if a.valid & p9::SETATTR_SIZE != 0 {
            let f = fs::OpenOptions::new()
                .write(true)
                .open(&h)
                .map_err(|e| errno(&e))?;
            f.set_len(a.size).map_err(|e| errno(&e))?;
        }
        if a.valid & p9::SETATTR_MODE != 0 {
            set_mode(&h, a.mode);
        }
        // Owners and times are left as the host has them.
        Ok(())
    }

    fn statfs(&mut self) -> StatFs {
        StatFs {
            ty: 0x0102_1997, // V9FS_MAGIC
            bsize: 4096,
            blocks: 1 << 20,
            bfree: 1 << 19,
            bavail: 1 << 19,
            files: 1 << 20,
            ffree: 1 << 19,
            fsid: 0,
            namelen: 255,
        }
    }
}

fn set_mode(p: &std::path::Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(p, fs::Permissions::from_mode(mode & 0o7777));
    }
    #[cfg(not(unix))]
    {
        let _ = (p, mode);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confined_and_working() {
        let dir = std::env::temp_dir().join(format!("rux-share-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), "hello").unwrap();
        let mut h = HostDir::new(dir.to_str().unwrap()).unwrap();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(h.read(&s(&["a.txt"]), 1, 3).unwrap(), b"ell");
        assert_eq!(h.host(&s(&[".."])), Err(EINVAL));
        h.create(&s(&["sub"]), "n", 0o644).unwrap();
        h.write(&s(&["sub", "n"]), 0, b"xy").unwrap();
        assert_eq!(fs::read(dir.join("sub/n")).unwrap(), b"xy");
        assert_eq!(h.create(&s(&["sub"]), "n", 0o644), Err(EEXIST));
        assert_eq!(h.remove(&s(&[]), "sub", true), Err(ENOTEMPTY));
        h.rename(&s(&["sub", "n"]), &s(&["m"])).unwrap();
        assert!(dir.join("m").exists());
        #[cfg(unix)]
        {
            // A link to the outside cannot be walked through.
            std::os::unix::fs::symlink("/etc", dir.join("out")).unwrap();
            assert_eq!(h.getattr(&s(&["out", "passwd"])).err(), Some(ENOTDIR));
            assert_eq!(h.getattr(&s(&["out"])).unwrap().mode & S_IFMT, S_IFLNK);
        }
        let mut names: Vec<String> = h
            .readdir(&s(&[]))
            .unwrap()
            .into_iter()
            .map(|e| e.0)
            .collect();
        names.sort();
        assert!(names.contains(&"a.txt".to_string()) && names.contains(&"m".to_string()));
        let _ = fs::remove_dir_all(&dir);
    }
}
