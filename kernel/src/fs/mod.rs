//! Files and file systems.

pub mod vfs;

pub mod bcache;
pub mod dev;
pub mod ext2fs;
pub mod file;
pub mod gfxdev;
pub mod memfd;
pub mod p9fs;
pub mod pipe;
pub mod poll;
pub mod procfs;
pub mod pty;
pub mod tmpfs;

pub use file::{FdTable, File};
pub use vfs::{absolute, sync_all, Inode};

use crate::error::{Errno, KResult};
use crate::proc::sched;
use abi::fcntl::*;
use abi::mode::*;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use tmpfs::TmpFs;
use vfs::{check_access, MAY_EXEC, MAY_READ, MAY_WRITE};

/// Per-process file system state.
#[derive(Clone)]
pub struct FsContext {
    /// Canonical absolute path of the working directory.
    pub cwd: String,
}

impl Default for FsContext {
    fn default() -> Self {
        FsContext {
            cwd: String::from("/"),
        }
    }
}

/// Registered disks (in probe order): vda, vdb, ...
static DISKS: crate::sync::SpinLock<Vec<Arc<crate::drivers::virtio::blk::VirtioBlk>>> =
    crate::sync::SpinLock::new(Vec::new());

/// Registers a disk as /dev/vdX (device 254:n).
pub fn add_disk(disk: Arc<crate::drivers::virtio::blk::VirtioBlk>) {
    let mut disks = DISKS.lock();
    let n = disks.len() as u32;
    let rdev = dev::mkdev(254, n);
    dev::register_block(
        rdev,
        Arc::new(ext2fs::BlockDevNode {
            disk: disk.clone(),
            rdev,
        }),
    );
    disks.push(disk);
}

/// Mounts the first disk as the root file system if it holds ext2.
/// Returns false (and leaves things alone) otherwise.
pub fn try_disk_root() -> bool {
    let Some(disk) = DISKS.lock().first().cloned() else {
        return false;
    };
    match ext2fs::mount(bcache::CachedDisk::new(disk)) {
        Ok(root) => {
            vfs::set_root(root, "ext2", "/dev/vda");
            mount_standard();
            true
        }
        Err(e) => {
            println!("fs: /dev/vda is not a usable ext2 file system ({e:?})");
            false
        }
    }
}

/// Builds the boot file system: a tmpfs root populated from the initial
/// RAM archive, with /dev, /tmp and /proc mounted on it.
pub fn init_ramfs_root() {
    let root = TmpFs::new_root();
    for e in crate::initrd::entries() {
        let mut dir = root.clone();
        let mut parts: Vec<&str> = e.path.split('/').filter(|p| !p.is_empty()).collect();
        let Some(name) = parts.pop() else { continue };
        for p in parts {
            dir = dir.mkdir_p(p).expect("initrd directory");
        }
        if e.mode as u32 & S_IFMT == S_IFDIR {
            dir.mkdir_p(name).expect("initrd directory");
        } else if e.mode as u32 & S_IFMT == abi::mode::S_IFLNK {
            let target = core::str::from_utf8(e.data).unwrap_or("");
            let _ = dir.symlink(name, target, 0, 0);
        } else {
            dir.add_file(name, e.mode as u32, e.data)
                .expect("initrd file");
        }
    }
    for d in ["dev", "proc", "tmp", "etc", "home", "root", "mnt", "bin"] {
        root.mkdir_p(d).unwrap();
    }
    vfs::set_root(root, "tmpfs", "initramfs");
    mount_standard();
}

/// Mounts /dev (device nodes), /tmp and /proc on the current root.
pub fn mount_standard() {
    let devfs = TmpFs::new_root();
    for (name, kind, rdev, mode) in dev::NODES {
        devfs.create(name, kind | mode, *rdev, 0, 0).unwrap();
    }
    for (i, _) in DISKS.lock().iter().enumerate() {
        let name = alloc::format!("vd{}", (b'a' + i as u8) as char);
        devfs
            .create(&name, S_IFBLK | 0o660, dev::mkdev(254, i as u32), 0, 0)
            .unwrap();
    }
    let _ = devfs.create("pts", S_IFDIR | 0o755, 0, 0, 0);
    for (path, rdev) in dev::extra_nodes() {
        let mut dir: alloc::sync::Arc<dyn vfs::Inode> = devfs.clone();
        let mut parts: alloc::vec::Vec<&str> = path.split('/').collect();
        let name = parts.pop().unwrap_or_default();
        for p in parts {
            dir = match dir.lookup(p) {
                Ok(d) => d,
                Err(_) => match dir.create(p, S_IFDIR | 0o755, 0, 0, 0) {
                    Ok(d) => d,
                    Err(_) => continue,
                },
            };
        }
        let _ = dir.create(name, S_IFCHR | 0o666, rdev, 0, 0);
    }
    let _ = vfs::mount("/dev", devfs.clone(), "devtmpfs", "devtmpfs");
    let tmp = TmpFs::new_root();
    let _ = tmp.set_attr(vfs::SetAttr {
        mode: Some(0o1777),
        ..Default::default()
    });
    let _ = vfs::mount("/tmp", tmp, "tmpfs", "tmpfs");
    let _ = vfs::mount("/proc", procfs::new_root(), "proc", "proc");
    let _ = devfs;
}

fn creds() -> (u32, u32, u32) {
    match sched::try_current() {
        Some(t) => {
            let i = t.inner.lock();
            (i.euid, i.egid, i.umask)
        }
        None => (0, 0, 0o022),
    }
}

/// Opens (and optionally creates) `path`.
pub fn open(path: &str, flags: u32, mode: u32) -> KResult<Arc<File>> {
    let follow = flags & O_NOFOLLOW == 0;
    let (inode, canon) = match vfs::resolve(path, follow) {
        Ok((i, c)) => {
            if flags & O_CREAT != 0 && flags & O_EXCL != 0 {
                return Err(Errno::EEXIST);
            }
            (i, c)
        }
        Err(Errno::ENOENT) if flags & O_CREAT != 0 => {
            let (dir, dpath, name) = vfs::resolve_parent(path)?;
            if vfs::is_dot(&name) {
                return Err(Errno::EISDIR);
            }
            check_access(&dir.stat(), MAY_WRITE | MAY_EXEC)?;
            let (uid, gid, umask) = creds();
            let i = dir.create(&name, S_IFREG | (mode & 0o7777 & !umask), 0, uid, gid)?;
            (i, vfs::path_join(&dpath, &name))
        }
        Err(e) => return Err(e),
    };
    let st = inode.stat();
    let fmt = st.mode & S_IFMT;
    if fmt == S_IFLNK {
        return Err(Errno::ELOOP);
    }
    if flags & O_DIRECTORY != 0 && fmt != S_IFDIR {
        return Err(Errno::ENOTDIR);
    }
    let acc = flags & O_ACCMODE;
    if fmt == S_IFDIR && acc != O_RDONLY {
        return Err(Errno::EISDIR);
    }
    let mut want = 0;
    if acc != O_WRONLY {
        want |= MAY_READ;
    }
    if acc != O_RDONLY {
        want |= MAY_WRITE;
    }
    check_access(&st, want)?;
    let inode = match fmt {
        S_IFCHR | S_IFBLK => {
            let d = dev::open_device(st.rdev)?;
            if flags & O_NOCTTY == 0 {
                if let Some(tty) = d.as_any().downcast_ref::<crate::tty::Tty>() {
                    tty.on_open();
                }
            }
            d
        }
        _ => inode,
    };
    if flags & O_TRUNC != 0 && fmt == S_IFREG && acc != O_RDONLY {
        inode.truncate(0)?;
    }
    Ok(File::new(inode, flags, &canon))
}

fn read_inode(inode: &Arc<dyn Inode>) -> KResult<Vec<u8>> {
    let size = inode.stat().size as usize;
    let mut buf = crate::error::try_zeroed(size)?;
    let mut done = 0;
    while done < size {
        let n = inode.read_at(done as u64, &mut buf[done..], 0)?;
        if n == 0 {
            break;
        }
        done += n;
    }
    buf.truncate(done);
    Ok(buf)
}

/// Reads an executable for `execve` (must be a regular file with execute
/// permission).
/// Reads an executable and returns its contents and status (the mode's
/// set-user-ID/set-group-ID bits matter to `exec`).
pub fn read_exec_stat(path: &str) -> KResult<(Vec<u8>, abi::Stat)> {
    let inode = vfs::lookup(path)?;
    let st = inode.stat();
    if st.mode & S_IFMT == S_IFDIR {
        return Err(Errno::EISDIR);
    }
    if st.mode & S_IFMT != S_IFREG {
        return Err(Errno::EACCES);
    }
    check_access(&st, MAY_EXEC)?;
    Ok((read_inode(&inode)?, st))
}

/// Mounts a file system of type `fstype` at `target`.
pub fn mount_fs(source: &str, target: &str, fstype: &str, _flags: u32) -> KResult<()> {
    let root: Arc<dyn Inode> = match fstype {
        "tmpfs" => TmpFs::new_root(),
        "proc" => procfs::new_root(),
        "9p" => p9fs::mount(source)?,
        "ext2" => {
            let dev = vfs::lookup(source)?;
            let st = dev.stat();
            if st.mode & S_IFMT != S_IFBLK {
                return Err(Errno::ENOTDIR);
            }
            let node = dev::open_device(st.rdev)?;
            let bd = node
                .as_any()
                .downcast_ref::<ext2fs::BlockDevNode>()
                .ok_or(Errno::ENODEV)?;
            ext2fs::mount(bcache::CachedDisk::new(bd.disk.clone()))?
        }
        _ => return Err(Errno::ENODEV),
    };
    vfs::mount(
        target,
        root,
        fstype,
        if source.is_empty() { fstype } else { source },
    )
}
