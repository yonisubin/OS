//! Files and directories.

use crate::sys::{self, Errno, SysResult};
use abi::fcntl::*;
use alloc::string::String;
use alloc::vec::Vec;

/// NUL-terminated copy of `s` for passing to the kernel.
pub fn cstr(s: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(s.len() + 1);
    v.extend_from_slice(s.as_bytes());
    v.push(0);
    v
}

/// An open file descriptor, closed on drop.
pub struct File {
    fd: i32,
}

impl File {
    pub fn open_with(path: &str, flags: u32, mode: u32) -> SysResult<File> {
        let fd = sys::openat(AT_FDCWD, &cstr(path), flags | O_CLOEXEC, mode)?;
        Ok(File { fd })
    }

    pub fn open(path: &str) -> SysResult<File> {
        Self::open_with(path, O_RDONLY, 0)
    }

    pub fn create(path: &str) -> SysResult<File> {
        Self::open_with(path, O_WRONLY | O_CREAT | O_TRUNC, 0o644)
    }

    pub fn append(path: &str) -> SysResult<File> {
        Self::open_with(path, O_WRONLY | O_CREAT | O_APPEND, 0o644)
    }

    pub fn fd(&self) -> i32 {
        self.fd
    }

    /// Takes ownership of an open descriptor.
    pub fn from_raw(fd: i32) -> File {
        File { fd }
    }

    /// Gives up ownership of the descriptor.
    pub fn into_raw(self) -> i32 {
        let fd = self.fd;
        core::mem::forget(self);
        fd
    }

    pub fn read(&self, buf: &mut [u8]) -> SysResult<usize> {
        sys::read(self.fd, buf)
    }

    pub fn write_all(&self, buf: &[u8]) -> SysResult<()> {
        crate::io::write_all(self.fd, buf)
    }

    pub fn read_to_end(&self) -> SysResult<Vec<u8>> {
        crate::io::read_to_end(self.fd)
    }

    pub fn stat(&self) -> SysResult<abi::Stat> {
        sys::fstat(self.fd)
    }

    pub fn seek(&self, off: i64, whence: u32) -> SysResult<u64> {
        sys::lseek(self.fd, off, whence)
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = sys::close(self.fd);
    }
}

pub fn read(path: &str) -> SysResult<Vec<u8>> {
    File::open(path)?.read_to_end()
}

pub fn read_to_string(path: &str) -> SysResult<String> {
    Ok(String::from_utf8_lossy(&read(path)?).into_owned())
}

pub fn write(path: &str, data: &[u8]) -> SysResult<()> {
    File::create(path)?.write_all(data)
}

pub fn stat(path: &str) -> SysResult<abi::Stat> {
    sys::fstatat(AT_FDCWD, &cstr(path), 0)
}

pub fn lstat(path: &str) -> SysResult<abi::Stat> {
    sys::fstatat(AT_FDCWD, &cstr(path), AT_SYMLINK_NOFOLLOW)
}

pub fn exists(path: &str) -> bool {
    stat(path).is_ok()
}

pub fn is_dir(path: &str) -> bool {
    stat(path).is_ok_and(|s| s.mode & abi::mode::S_IFMT == abi::mode::S_IFDIR)
}

pub fn mkdir(path: &str, mode: u32) -> SysResult<()> {
    sys::mkdirat(AT_FDCWD, &cstr(path), mode)
}

pub fn remove_file(path: &str) -> SysResult<()> {
    sys::unlinkat(AT_FDCWD, &cstr(path), 0)
}

pub fn remove_dir(path: &str) -> SysResult<()> {
    sys::unlinkat(AT_FDCWD, &cstr(path), AT_REMOVEDIR)
}

pub fn rename(from: &str, to: &str) -> SysResult<()> {
    sys::renameat(AT_FDCWD, &cstr(from), AT_FDCWD, &cstr(to))
}

pub fn hard_link(target: &str, link: &str) -> SysResult<()> {
    sys::linkat(AT_FDCWD, &cstr(target), AT_FDCWD, &cstr(link))
}

pub fn symlink(target: &str, link: &str) -> SysResult<()> {
    sys::symlinkat(&cstr(target), AT_FDCWD, &cstr(link))
}

pub fn read_link(path: &str) -> SysResult<String> {
    let mut buf = [0u8; 1024];
    let n = sys::readlinkat(AT_FDCWD, &cstr(path), &mut buf)?;
    Ok(String::from_utf8_lossy(&buf[..n]).into_owned())
}

pub fn chmod(path: &str, mode: u32) -> SysResult<()> {
    sys::fchmodat(AT_FDCWD, &cstr(path), mode)
}

pub fn chown(path: &str, uid: u32, gid: u32) -> SysResult<()> {
    sys::fchownat(AT_FDCWD, &cstr(path), uid, gid)
}

pub fn access(path: &str, mode: u32) -> SysResult<()> {
    sys::faccessat(AT_FDCWD, &cstr(path), mode)
}

pub fn chdir(path: &str) -> SysResult<()> {
    sys::chdir(&cstr(path))
}

pub fn getcwd() -> SysResult<String> {
    let mut buf = [0u8; 1024];
    let n = sys::getcwd(&mut buf)?;
    let end = buf[..n].iter().position(|&b| b == 0).unwrap_or(n);
    Ok(String::from_utf8_lossy(&buf[..end]).into_owned())
}

#[derive(Debug, Clone)]
pub struct DirEntry {
    pub name: String,
    pub ino: u64,
    pub kind: u8,
}

/// Lists a directory (including `.` and `..`).
pub fn read_dir(path: &str) -> SysResult<Vec<DirEntry>> {
    let f = File::open_with(path, O_RDONLY | O_DIRECTORY, 0)?;
    let mut out = Vec::new();
    let mut buf = alloc::vec![0u8; 4096];
    loop {
        let n = sys::getdents64(f.fd(), &mut buf)?;
        if n == 0 {
            break;
        }
        let mut off = 0;
        while off < n {
            let rec = &buf[off..n];
            if rec.len() < abi::DIRENT64_NAME_OFFSET {
                return Err(Errno(abi::errno::EIO));
            }
            let ino = u64::from_le_bytes(rec[0..8].try_into().unwrap());
            let reclen = u16::from_le_bytes(rec[16..18].try_into().unwrap()) as usize;
            let kind = rec[18];
            let name_bytes = &rec[abi::DIRENT64_NAME_OFFSET..reclen.min(rec.len())];
            let end = name_bytes
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(name_bytes.len());
            out.push(DirEntry {
                name: String::from_utf8_lossy(&name_bytes[..end]).into_owned(),
                ino,
                kind,
            });
            if reclen == 0 {
                break;
            }
            off += reclen;
        }
    }
    Ok(out)
}

/// Joins two path components.
pub fn join(dir: &str, name: &str) -> String {
    if name.starts_with('/') {
        return String::from(name);
    }
    let mut s = String::from(dir);
    if !s.ends_with('/') {
        s.push('/');
    }
    s.push_str(name);
    s
}

/// Final path component.
pub fn basename(path: &str) -> &str {
    let p = path.trim_end_matches('/');
    if p.is_empty() {
        return if path.starts_with('/') { "/" } else { "" };
    }
    p.rsplit('/').next().unwrap_or(p)
}

/// Everything but the final component.
pub fn dirname(path: &str) -> &str {
    let p = path.trim_end_matches('/');
    match p.rfind('/') {
        Some(0) => "/",
        Some(i) => &p[..i],
        None => ".",
    }
}

pub fn file_type_char(mode: u32) -> char {
    use abi::mode::*;
    match mode & S_IFMT {
        S_IFDIR => 'd',
        S_IFLNK => 'l',
        S_IFCHR => 'c',
        S_IFBLK => 'b',
        S_IFIFO => 'p',
        S_IFSOCK => 's',
        _ => '-',
    }
}

/// `rwxr-xr-x`-style permission string (with type character).
pub fn mode_string(mode: u32) -> String {
    let mut s = String::new();
    s.push(file_type_char(mode));
    let bits = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    for (b, c) in bits {
        s.push(if mode & b != 0 { c } else { '-' });
    }
    s
}
