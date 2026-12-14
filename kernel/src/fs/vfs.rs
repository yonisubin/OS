//! Virtual file system: the inode interface, mounts and path resolution.

use crate::error::{Errno, KResult};
use crate::proc::sched;
use crate::sync::SpinLock;
use abi::mode::*;
use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;

#[derive(Debug, Clone)]
pub struct DirEntry {
    pub name: String,
    pub ino: u32,
    pub kind: u8,
}

/// Attribute changes for `set_attr`.
#[derive(Default, Clone, Copy)]
pub struct SetAttr {
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub mtime: Option<i64>,
}

/// A file system object (regular file, directory, symlink, device, pipe).
/// Directory operations are given names of single path components.
pub trait Inode: Send + Sync + Any {
    fn stat(&self) -> abi::Stat;

    /// Reads at `off` (ignored by non-seekable objects). `flags` are the
    /// open file's status flags (e.g. `O_NONBLOCK`).
    fn read_at(&self, _off: u64, _buf: &mut [u8], _flags: u32) -> KResult<usize> {
        Err(if self.is_dir() {
            Errno::EISDIR
        } else {
            Errno::EINVAL
        })
    }

    fn write_at(&self, _off: u64, _buf: &[u8], _flags: u32) -> KResult<usize> {
        Err(if self.is_dir() {
            Errno::EISDIR
        } else {
            Errno::EINVAL
        })
    }

    fn ioctl(&self, _req: u32, _arg: usize) -> KResult<usize> {
        Err(Errno::ENOTTY)
    }

    /// Readiness for `poll` (`abi::poll::POLL*` bits). Objects whose state
    /// changes asynchronously must call `fs::poll::notify` when it does.
    fn poll(&self) -> u16 {
        abi::poll::POLLIN | abi::poll::POLLOUT
    }

    /// Whether reads/writes use and advance the file offset.
    fn seekable(&self) -> bool {
        let fmt = self.stat().mode & S_IFMT;
        fmt == S_IFREG || fmt == S_IFDIR || fmt == S_IFBLK
    }

    fn truncate(&self, _len: u64) -> KResult<()> {
        Err(Errno::EINVAL)
    }

    /// Pages for `mmap(MAP_SHARED)` of this object (framebuffers, memfds).
    fn mmap_pages(&self) -> KResult<Arc<crate::mm::shared::SharedPages>> {
        Err(Errno::ENODEV)
    }

    fn lookup(&self, _name: &str) -> KResult<Arc<dyn Inode>> {
        Err(Errno::ENOTDIR)
    }

    /// Creates a regular file, directory, device node or FIFO (`mode`
    /// includes the file type).
    fn create(
        &self,
        _name: &str,
        _mode: u32,
        _rdev: u32,
        _uid: u32,
        _gid: u32,
    ) -> KResult<Arc<dyn Inode>> {
        Err(Errno::ENOTDIR)
    }

    fn symlink(&self, _name: &str, _target: &str, _uid: u32, _gid: u32) -> KResult<()> {
        Err(Errno::ENOTDIR)
    }

    fn link(&self, _name: &str, _target: &Arc<dyn Inode>) -> KResult<()> {
        Err(Errno::ENOTDIR)
    }

    /// Removes a non-directory entry.
    fn unlink(&self, _name: &str) -> KResult<()> {
        Err(Errno::ENOTDIR)
    }

    /// Removes an empty directory.
    fn rmdir(&self, _name: &str) -> KResult<()> {
        Err(Errno::ENOTDIR)
    }

    /// Moves entry `old` to `new_dir/new` (same file system).
    fn rename(&self, _old: &str, _new_dir: &Arc<dyn Inode>, _new: &str) -> KResult<()> {
        Err(Errno::EXDEV)
    }

    /// Directory entries, excluding `.` and `..`.
    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        Err(Errno::ENOTDIR)
    }

    fn readlink(&self) -> KResult<String> {
        Err(Errno::EINVAL)
    }

    fn set_attr(&self, _attr: SetAttr) -> KResult<()> {
        Err(Errno::EPERM)
    }

    /// The inode number under which the page cache may keep this file's
    /// pages (`None`: not a cacheable regular file).
    fn cache_key(&self) -> Option<u64> {
        None
    }

    /// Whether `read` always goes through the page cache (otherwise only
    /// once the file has been mapped).
    fn cache_reads(&self) -> bool {
        false
    }

    /// Identifies the file system instance (for EXDEV checks).
    fn fs_id(&self) -> usize {
        0
    }

    fn sync(&self) -> KResult<()> {
        Ok(())
    }

    /// Statistics of the file system this inode lives on.
    fn statfs(&self) -> abi::StatFs {
        abi::StatFs::default()
    }

    fn as_any(&self) -> &dyn Any;

    fn as_any_arc(self: Arc<Self>) -> Arc<dyn Any + Send + Sync>;

    fn is_dir(&self) -> bool {
        self.stat().mode & S_IFMT == S_IFDIR
    }
}

/// Implements the `Any` plumbing of `Inode` for a concrete type.
macro_rules! inode_any {
    () => {
        fn as_any(&self) -> &dyn core::any::Any {
            self
        }
        fn as_any_arc(
            self: alloc::sync::Arc<Self>,
        ) -> alloc::sync::Arc<dyn core::any::Any + Send + Sync> {
            self
        }
    };
}
pub(crate) use inode_any;

pub fn dt_of_mode(mode: u32) -> u8 {
    use abi::dt;
    match mode & S_IFMT {
        S_IFDIR => dt::DIR,
        S_IFREG => dt::REG,
        S_IFLNK => dt::LNK,
        S_IFCHR => dt::CHR,
        S_IFBLK => dt::BLK,
        S_IFIFO => dt::FIFO,
        _ => dt::UNKNOWN,
    }
}

// ---- mounts ----

pub struct Mount {
    pub path: String,
    pub root: Arc<dyn Inode>,
    pub fstype: String,
    pub source: String,
}

static ROOT: SpinLock<Option<Arc<dyn Inode>>> = SpinLock::new(None);
static MOUNTS: SpinLock<Vec<Mount>> = SpinLock::new(Vec::new());

pub fn set_root(root: Arc<dyn Inode>, fstype: &str, source: &str) {
    *ROOT.lock() = Some(root.clone());
    let mut m = MOUNTS.lock();
    m.retain(|x| x.path != "/");
    m.insert(
        0,
        Mount {
            path: String::from("/"),
            root,
            fstype: String::from(fstype),
            source: String::from(source),
        },
    );
}

pub fn root() -> Arc<dyn Inode> {
    ROOT.lock().clone().expect("no root file system")
}

pub fn mount(path: &str, root: Arc<dyn Inode>, fstype: &str, source: &str) -> KResult<()> {
    let (dir, canon) = resolve(path, true)?;
    if !dir.is_dir() {
        return Err(Errno::ENOTDIR);
    }
    let mut m = MOUNTS.lock();
    if m.iter().any(|x| x.path == canon) {
        return Err(Errno::EBUSY);
    }
    m.push(Mount {
        path: canon,
        root,
        fstype: String::from(fstype),
        source: String::from(source),
    });
    Ok(())
}

pub fn umount(path: &str) -> KResult<()> {
    let (_, canon) = resolve(path, true)?;
    if canon == "/" {
        return Err(Errno::EBUSY);
    }
    let mut m = MOUNTS.lock();
    let i = m
        .iter()
        .position(|x| x.path == canon)
        .ok_or(Errno::EINVAL)?;
    let busy = m
        .iter()
        .any(|x| x.path.starts_with(&canon) && x.path.len() > canon.len());
    if busy {
        return Err(Errno::EBUSY);
    }
    let mnt = m.remove(i);
    drop(m);
    let id = mnt.root.fs_id();
    let _ = super::pagecache::writeback_fs(id);
    super::pagecache::forget_fs(id);
    let _ = mnt.root.sync();
    Ok(())
}

/// (source, mount point, type) of every mount.
pub fn mounts() -> Vec<(String, String, String)> {
    MOUNTS
        .lock()
        .iter()
        .map(|m| (m.source.clone(), m.path.clone(), m.fstype.clone()))
        .collect()
}

pub fn sync_all() {
    let _ = super::pagecache::writeback_all();
    let roots: Vec<Arc<dyn Inode>> = MOUNTS.lock().iter().map(|m| m.root.clone()).collect();
    for r in roots {
        let _ = r.sync();
    }
}

fn mounted_at(canon: &str) -> Option<Arc<dyn Inode>> {
    MOUNTS
        .lock()
        .iter()
        .rev()
        .find(|m| m.path == canon)
        .map(|m| m.root.clone())
}

// ---- permissions ----

pub const MAY_READ: u32 = 4;
pub const MAY_WRITE: u32 = 2;
pub const MAY_EXEC: u32 = 1;

/// Checks `mask` (MAY_*) against the current task's effective ids.
pub fn check_access(st: &abi::Stat, mask: u32) -> KResult<()> {
    let (uid, in_group) = match sched::try_current() {
        Some(t) => {
            let i = t.inner.lock();
            (i.euid, i.egid == st.gid || i.groups.contains(&st.gid))
        }
        None => (0, true),
    };
    if uid == 0 {
        // root may do anything except execute files with no x bit at all
        if mask & MAY_EXEC != 0 && st.mode & S_IFMT != S_IFDIR && st.mode & 0o111 == 0 {
            return Err(Errno::EACCES);
        }
        return Ok(());
    }
    let bits = if st.uid == uid {
        (st.mode >> 6) & 7
    } else if in_group {
        (st.mode >> 3) & 7
    } else {
        st.mode & 7
    };
    if bits & mask == mask {
        Ok(())
    } else {
        Err(Errno::EACCES)
    }
}

// ---- paths ----

/// Canonical absolute form of `path` relative to the current directory
/// (lexical: `.` and `..` folded, no symlink resolution).
pub fn absolute(path: &str) -> String {
    let base = if path.starts_with('/') {
        String::from("/")
    } else {
        cwd()
    };
    let mut parts: Vec<&str> = base.split('/').filter(|c| !c.is_empty()).collect();
    for c in path.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    let mut s = String::new();
    for p in &parts {
        s.push('/');
        s.push_str(p);
    }
    if s.is_empty() {
        s.push('/');
    }
    s
}

fn cwd() -> String {
    match sched::try_current() {
        Some(t) => t.fs.lock().cwd.clone(),
        None => String::from("/"),
    }
}

fn join(parent: &str, name: &str) -> String {
    if parent == "/" {
        alloc::format!("/{name}")
    } else {
        alloc::format!("{parent}/{name}")
    }
}

const MAX_SYMLINKS: usize = 8;

struct Walk {
    /// (canonical path, inode) from the root down to the current dir.
    stack: Vec<(String, Arc<dyn Inode>)>,
}

impl Walk {
    fn start(path: &str) -> KResult<Walk> {
        let mut w = Walk {
            stack: alloc::vec![(String::from("/"), root())],
        };
        if !path.starts_with('/') {
            let c = cwd();
            w.descend_all(&c, true, &mut 0)?;
        }
        Ok(w)
    }

    fn top(&self) -> &(String, Arc<dyn Inode>) {
        self.stack.last().unwrap()
    }

    fn step(
        &mut self,
        name: &str,
        follow: bool,
        queue: &mut VecDeque<String>,
        links: &mut usize,
    ) -> KResult<()> {
        match name {
            "" | "." => return Ok(()),
            ".." => {
                if self.stack.len() > 1 {
                    self.stack.pop();
                }
                return Ok(());
            }
            _ => {}
        }
        if name.len() > 255 {
            return Err(Errno::ENAMETOOLONG);
        }
        let (dpath, dir) = self.top().clone();
        if !dir.is_dir() {
            return Err(Errno::ENOTDIR);
        }
        check_access(&dir.stat(), MAY_EXEC)?;
        let child = dir.lookup(name)?;
        let cpath = join(&dpath, name);
        if follow && child.stat().mode & S_IFMT == S_IFLNK {
            *links += 1;
            if *links > MAX_SYMLINKS {
                return Err(Errno::ELOOP);
            }
            let target = child.readlink()?;
            if target.starts_with('/') {
                self.stack.truncate(1);
            }
            for c in target.split('/').rev() {
                queue.push_front(String::from(c));
            }
            return Ok(());
        }
        let child = mounted_at(&cpath).unwrap_or(child);
        self.stack.push((cpath, child));
        Ok(())
    }

    fn descend_all(&mut self, path: &str, follow_last: bool, links: &mut usize) -> KResult<()> {
        let mut queue: VecDeque<String> = path.split('/').map(String::from).collect();
        while let Some(c) = queue.pop_front() {
            let last = queue.iter().all(|c| c.is_empty() || c == ".");
            self.step(&c, !last || follow_last, &mut queue, links)?;
        }
        Ok(())
    }
}

/// Resolves `path` to an inode and its canonical path.
pub fn resolve(path: &str, follow_last: bool) -> KResult<(Arc<dyn Inode>, String)> {
    if path.is_empty() {
        return Err(Errno::ENOENT);
    }
    let mut w = Walk::start(path)?;
    w.descend_all(path, follow_last, &mut 0)?;
    let (p, i) = w.stack.pop().unwrap();
    Ok((i, p))
}

pub fn lookup(path: &str) -> KResult<Arc<dyn Inode>> {
    resolve(path, true).map(|r| r.0)
}

/// Resolves all but the last component. Returns (parent dir, its canonical
/// path, last component name).
pub fn resolve_parent(path: &str) -> KResult<(Arc<dyn Inode>, String, String)> {
    if path.is_empty() {
        return Err(Errno::ENOENT);
    }
    let trimmed = path.trim_end_matches('/');
    let (dir_part, name) = match trimmed.rfind('/') {
        Some(i) => (&trimmed[..i + 1], &trimmed[i + 1..]),
        None => ("", trimmed),
    };
    if name.is_empty() {
        // "/" itself
        return Err(Errno::EEXIST);
    }
    if name.len() > 255 {
        return Err(Errno::ENAMETOOLONG);
    }
    let mut w = Walk::start(path)?;
    w.descend_all(dir_part, true, &mut 0)?;
    let (p, i) = w.stack.pop().unwrap();
    if !i.is_dir() {
        return Err(Errno::ENOTDIR);
    }
    Ok((i, p, name.to_string()))
}

/// Joins a directory path and a name.
pub fn path_join(dir: &str, name: &str) -> String {
    join(dir, name)
}

/// Whether `name` refers to `.` or `..` (invalid as a final component for
/// create/remove operations).
pub fn is_dot(name: &str) -> bool {
    name == "." || name == ".."
}
