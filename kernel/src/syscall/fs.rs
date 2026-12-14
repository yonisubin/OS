//! File system calls.

use super::*;
use crate::fs::vfs::{check_access, SetAttr, MAY_EXEC, MAY_READ, MAY_WRITE};
use crate::fs::{self, pipe, poll, vfs, File};
use abi::fcntl::*;
use abi::mode::*;
use alloc::sync::Arc;

/// Largest single transfer handled per read/write call.
const IO_CHUNK: usize = 64 * 1024;

fn file(fd: i32) -> KResult<Arc<File>> {
    sched::current().files.lock().get(fd)
}

/// Turns a (dirfd, path) pair into a path usable by the VFS.
fn at_path(dirfd: i32, path: &str) -> KResult<String> {
    if path.starts_with('/') || dirfd == AT_FDCWD {
        return Ok(String::from(path));
    }
    let dir = file(dirfd)?;
    if !dir.inode.is_dir() {
        return Err(Errno::ENOTDIR);
    }
    Ok(vfs::path_join(&dir.path, path))
}

fn user_path(dirfd: i32, ptr: usize) -> KResult<String> {
    let p = read_path(ptr)?;
    at_path(dirfd, &p)
}

pub fn read(fd: i32, buf: usize, len: usize) -> KResult<usize> {
    let f = file(fd)?;
    let len = len.min(IO_CHUNK);
    let mut kbuf = crate::error::try_zeroed(len)?;
    let n = f.read(&mut kbuf)?;
    copy_out(buf, &kbuf[..n])?;
    Ok(n)
}

pub fn write(fd: i32, buf: usize, len: usize) -> KResult<usize> {
    let f = file(fd)?;
    let mut done = 0;
    while done < len {
        let n = (len - done).min(IO_CHUNK);
        let data = copy_in(buf + done, n)?;
        match f.write(&data) {
            Ok(w) => {
                done += w;
                if w < n {
                    break;
                }
            }
            Err(e) if done == 0 => return Err(e),
            Err(_) => break,
        }
    }
    Ok(done)
}

fn iovecs(iov: usize, cnt: usize) -> KResult<Vec<(usize, usize)>> {
    if cnt > 1024 {
        return Err(Errno::EINVAL);
    }
    (0..cnt)
        .map(|i| {
            let base: usize = read_user(iov + i * 8)?;
            let len: usize = read_user(iov + i * 8 + 4)?;
            Ok((base, len))
        })
        .collect()
}

pub fn readv(fd: i32, iov: usize, cnt: usize) -> KResult<usize> {
    let mut total = 0;
    for (b, l) in iovecs(iov, cnt)? {
        let n = read(fd, b, l)?;
        total += n;
        if n < l {
            break;
        }
    }
    Ok(total)
}

pub fn writev(fd: i32, iov: usize, cnt: usize) -> KResult<usize> {
    let mut total = 0;
    for (b, l) in iovecs(iov, cnt)? {
        let n = write(fd, b, l)?;
        total += n;
        if n < l {
            break;
        }
    }
    Ok(total)
}

pub fn close(fd: i32) -> KResult<usize> {
    let f = sched::current().files.lock().close(fd)?;
    drop(f);
    Ok(0)
}

pub fn dup(fd: i32) -> KResult<usize> {
    let t = sched::current();
    let mut files = t.files.lock();
    let f = files.get(fd)?;
    files.insert(f, false).map(|n| n as usize)
}

pub fn dup3(old: i32, new: i32, flags: u32) -> KResult<usize> {
    if old == new {
        return Err(Errno::EINVAL);
    }
    let t = sched::current();
    let mut files = t.files.lock();
    let f = files.get(old)?;
    files.insert_at(new, f, flags & O_CLOEXEC != 0)?;
    Ok(new as usize)
}

pub fn fcntl(fd: i32, cmd: u32, arg: usize) -> KResult<usize> {
    let t = sched::current();
    let mut files = t.files.lock();
    let f = files.get(fd)?;
    match cmd {
        F_DUPFD => files.insert_from(arg, f, false).map(|n| n as usize),
        1030 /* F_DUPFD_CLOEXEC */ => files.insert_from(arg, f, true).map(|n| n as usize),
        F_GETFD => Ok(if files.cloexec(fd)? { FD_CLOEXEC as usize } else { 0 }),
        F_SETFD => files.set_cloexec(fd, arg as u32 & FD_CLOEXEC != 0).map(|_| 0),
        F_GETFL => Ok(f.flags() as usize),
        F_SETFL => {
            let keep = f.flags() & !(O_APPEND | O_NONBLOCK);
            f.flags.store(keep | (arg as u32 & (O_APPEND | O_NONBLOCK)), core::sync::atomic::Ordering::Relaxed);
            Ok(0)
        }
        _ => Err(Errno::EINVAL),
    }
}

pub fn ioctl(fd: i32, req: u32, arg: usize) -> KResult<usize> {
    file(fd)?.inode.ioctl(req, arg)
}

pub fn openat(dirfd: i32, path: usize, flags: u32, mode: u32) -> KResult<usize> {
    let p = user_path(dirfd, path)?;
    let f = fs::open(&p, flags, mode)?;
    let t = sched::current();
    let fd = t.files.lock().insert(f, flags & O_CLOEXEC != 0)?;
    Ok(fd as usize)
}

pub fn lseek(fd: i32, off: i64, whence: u32) -> KResult<usize> {
    let f = file(fd)?;
    if !f.inode.seekable() {
        return Err(Errno::ESPIPE);
    }
    let mut cur = f.offset.lock();
    let base = match whence {
        SEEK_SET => 0,
        SEEK_CUR => *cur as i64,
        SEEK_END => f.inode.stat().size as i64,
        _ => return Err(Errno::EINVAL),
    };
    let new = base + off;
    if new < 0 {
        return Err(Errno::EINVAL);
    }
    *cur = new as u64;
    Ok(new as usize)
}

pub fn pipe2(fds: usize, flags: u32) -> KResult<usize> {
    let (r, w) = pipe::new();
    let nb = flags & O_NONBLOCK;
    let rf = File::new(r, O_RDONLY | nb, "pipe:");
    let wf = File::new(w, O_WRONLY | nb, "pipe:");
    let t = sched::current();
    let cloexec = flags & O_CLOEXEC != 0;
    let (a, b) = {
        let mut files = t.files.lock();
        let a = files.insert(rf, cloexec)?;
        match files.insert(wf, cloexec) {
            Ok(b) => (a, b),
            Err(e) => {
                let _ = files.close(a);
                return Err(e);
            }
        }
    };
    write_user(fds, &[a, b])?;
    Ok(0)
}

pub fn fstat(fd: i32, st: usize) -> KResult<usize> {
    let s = file(fd)?.inode.stat();
    write_user(st, &s)?;
    Ok(0)
}

pub fn fstatat(dirfd: i32, path: usize, st: usize, flags: u32) -> KResult<usize> {
    let p = read_path(path)?;
    let s = if p.is_empty() && flags & 0x1000 != 0 {
        // AT_EMPTY_PATH
        file(dirfd)?.inode.stat()
    } else {
        let p = at_path(dirfd, &p)?;
        vfs::resolve(&p, flags & AT_SYMLINK_NOFOLLOW == 0)?.0.stat()
    };
    write_user(st, &s)?;
    Ok(0)
}

pub fn getdents64(fd: i32, buf: usize, len: usize) -> KResult<usize> {
    let f = file(fd)?;
    if !f.inode.is_dir() {
        return Err(Errno::ENOTDIR);
    }
    let ino = f.inode.stat().ino;
    let mut entries = alloc::vec![
        vfs::DirEntry {
            name: String::from("."),
            ino,
            kind: abi::dt::DIR
        },
        vfs::DirEntry {
            name: String::from(".."),
            ino,
            kind: abi::dt::DIR
        },
    ];
    entries.extend(f.inode.readdir()?);
    let mut off = f.offset.lock();
    let mut out = Vec::new();
    let mut idx = *off as usize;
    while idx < entries.len() {
        let e = &entries[idx];
        let reclen = (abi::DIRENT64_NAME_OFFSET + e.name.len() + 1).next_multiple_of(8);
        if out.len() + reclen > len {
            break;
        }
        let start = out.len();
        out.resize(start + reclen, 0);
        let r = &mut out[start..];
        r[0..8].copy_from_slice(&(e.ino as u64).to_le_bytes());
        r[8..16].copy_from_slice(&((idx + 1) as i64).to_le_bytes());
        r[16..18].copy_from_slice(&(reclen as u16).to_le_bytes());
        r[18] = e.kind;
        r[19..19 + e.name.len()].copy_from_slice(e.name.as_bytes());
        idx += 1;
    }
    if out.is_empty() && idx < entries.len() {
        return Err(Errno::EINVAL);
    }
    *off = idx as u64;
    drop(off);
    copy_out(buf, &out)?;
    Ok(out.len())
}

fn creds() -> (u32, u32, u32) {
    let t = sched::current();
    let i = t.inner.lock();
    (i.euid, i.egid, i.umask)
}

fn parent_for_write(path: &str) -> KResult<(Arc<dyn fs::Inode>, String, String)> {
    let (dir, dpath, name) = vfs::resolve_parent(path)?;
    check_access(&dir.stat(), MAY_WRITE | MAY_EXEC)?;
    Ok((dir, dpath, name))
}

pub fn mkdirat(dirfd: i32, path: usize, mode: u32) -> KResult<usize> {
    let p = user_path(dirfd, path)?;
    let (dir, _, name) = parent_for_write(&p)?;
    if vfs::is_dot(&name) {
        return Err(Errno::EEXIST);
    }
    let (uid, gid, umask) = creds();
    dir.create(&name, S_IFDIR | (mode & 0o7777 & !umask), 0, uid, gid)?;
    Ok(0)
}

pub fn mknodat(dirfd: i32, path: usize, mode: u32, rdev: u32) -> KResult<usize> {
    let p = user_path(dirfd, path)?;
    let kind = mode & S_IFMT;
    if !matches!(kind, S_IFCHR | S_IFBLK | S_IFIFO | S_IFREG) {
        return Err(Errno::EINVAL);
    }
    if kind != S_IFREG && kind != S_IFIFO {
        super::proc::root_required()?;
    }
    let (dir, _, name) = parent_for_write(&p)?;
    let (uid, gid, umask) = creds();
    dir.create(&name, kind | (mode & 0o7777 & !umask), rdev, uid, gid)?;
    Ok(0)
}

pub fn statfs(path: usize, buf: usize) -> KResult<usize> {
    let p = read_path(path)?;
    let s = vfs::lookup(&p)?.statfs();
    write_user(buf, &s)?;
    Ok(0)
}

/// Sticky directories: only the owner of the entry (or dir) may remove it.
fn check_sticky(dir: &Arc<dyn fs::Inode>, name: &str) -> KResult<()> {
    let ds = dir.stat();
    if ds.mode & S_ISVTX == 0 {
        return Ok(());
    }
    let (uid, _, _) = creds();
    if uid == 0 || ds.uid == uid {
        return Ok(());
    }
    if dir.lookup(name)?.stat().uid == uid {
        return Ok(());
    }
    Err(Errno::EPERM)
}

pub fn unlinkat(dirfd: i32, path: usize, flags: u32) -> KResult<usize> {
    let p = user_path(dirfd, path)?;
    let (dir, dpath, name) = parent_for_write(&p)?;
    if vfs::is_dot(&name) {
        return Err(Errno::EINVAL);
    }
    check_sticky(&dir, &name)?;
    if flags & AT_REMOVEDIR != 0 {
        let full = vfs::path_join(&dpath, &name);
        if vfs::mounts().iter().any(|(_, m, _)| *m == full) {
            return Err(Errno::EBUSY);
        }
        dir.rmdir(&name)?;
    } else {
        dir.unlink(&name)?;
    }
    Ok(0)
}

pub fn linkat(olddir: i32, old: usize, newdir: i32, new: usize) -> KResult<usize> {
    let op = user_path(olddir, old)?;
    let np = user_path(newdir, new)?;
    let (target, _) = vfs::resolve(&op, false)?;
    let (dir, _, name) = parent_for_write(&np)?;
    if target.fs_id() != dir.fs_id() {
        return Err(Errno::EXDEV);
    }
    dir.link(&name, &target)?;
    Ok(0)
}

pub fn symlinkat(target: usize, dirfd: i32, path: usize) -> KResult<usize> {
    let t = read_path(target)?;
    let p = user_path(dirfd, path)?;
    let (dir, _, name) = parent_for_write(&p)?;
    let (uid, gid, _) = creds();
    dir.symlink(&name, &t, uid, gid)?;
    Ok(0)
}

pub fn readlinkat(dirfd: i32, path: usize, buf: usize, len: usize) -> KResult<usize> {
    let p = user_path(dirfd, path)?;
    let (inode, _) = vfs::resolve(&p, false)?;
    let target = inode.readlink()?;
    let n = target.len().min(len);
    copy_out(buf, &target.as_bytes()[..n])?;
    Ok(n)
}

pub fn renameat(olddir: i32, old: usize, newdir: i32, new: usize) -> KResult<usize> {
    let op = user_path(olddir, old)?;
    let np = user_path(newdir, new)?;
    let (odir, opath, oname) = parent_for_write(&op)?;
    let (ndir, npath, nname) = parent_for_write(&np)?;
    if vfs::is_dot(&oname) || vfs::is_dot(&nname) {
        return Err(Errno::EINVAL);
    }
    let src = vfs::path_join(&opath, &oname);
    let dst = vfs::path_join(&npath, &nname);
    if dst.starts_with(&src) && dst.as_bytes().get(src.len()) == Some(&b'/') {
        return Err(Errno::EINVAL); // moving a directory into itself
    }
    if odir.fs_id() != ndir.fs_id() {
        return Err(Errno::EXDEV);
    }
    check_sticky(&odir, &oname)?;
    odir.rename(&oname, &ndir, &nname)?;
    Ok(0)
}

fn owner_or_root(st: &abi::Stat) -> KResult<()> {
    let (uid, _, _) = creds();
    if uid == 0 || uid == st.uid {
        Ok(())
    } else {
        Err(Errno::EPERM)
    }
}

pub fn fchmodat(dirfd: i32, path: usize, mode: u32) -> KResult<usize> {
    let p = user_path(dirfd, path)?;
    let inode = vfs::lookup(&p)?;
    owner_or_root(&inode.stat())?;
    inode.set_attr(SetAttr {
        mode: Some(mode),
        ..Default::default()
    })?;
    Ok(0)
}

pub fn fchownat(dirfd: i32, path: usize, uid: u32, gid: u32) -> KResult<usize> {
    let p = user_path(dirfd, path)?;
    let inode = vfs::lookup(&p)?;
    let (me, _, _) = creds();
    if me != 0 {
        return Err(Errno::EPERM);
    }
    inode.set_attr(SetAttr {
        uid: (uid != u32::MAX).then_some(uid),
        gid: (gid != u32::MAX).then_some(gid),
        ..Default::default()
    })?;
    Ok(0)
}

pub fn faccessat(dirfd: i32, path: usize, mode: u32) -> KResult<usize> {
    let p = user_path(dirfd, path)?;
    let inode = vfs::lookup(&p)?;
    let mut mask = 0;
    if mode & R_OK != 0 {
        mask |= MAY_READ;
    }
    if mode & W_OK != 0 {
        mask |= MAY_WRITE;
    }
    if mode & X_OK != 0 {
        mask |= MAY_EXEC;
    }
    check_access(&inode.stat(), mask)?;
    Ok(0)
}

pub fn ftruncate(fd: i32, len: usize) -> KResult<usize> {
    let f = file(fd)?;
    if !f.writable() {
        return Err(Errno::EBADF);
    }
    f.inode.truncate(len as u64)?;
    crate::fs::pagecache::truncated(&*f.inode, len as u64);
    Ok(0)
}

pub fn chdir(path: usize) -> KResult<usize> {
    let p = read_path(path)?;
    let (inode, canon) = vfs::resolve(&p, true)?;
    if !inode.is_dir() {
        return Err(Errno::ENOTDIR);
    }
    check_access(&inode.stat(), MAY_EXEC)?;
    sched::current().fs.lock().cwd = canon;
    Ok(0)
}

pub fn getcwd(buf: usize, len: usize) -> KResult<usize> {
    let cwd = sched::current().fs.lock().cwd.clone();
    if cwd.len() + 1 > len {
        return Err(Errno::ERANGE);
    }
    let mut b = cwd.into_bytes();
    b.push(0);
    copy_out(buf, &b)?;
    Ok(b.len())
}

pub fn mount(source: usize, target: usize, fstype: usize, flags: u32) -> KResult<usize> {
    super::proc::root_required()?;
    let src = if source != 0 {
        read_path(source)?
    } else {
        String::new()
    };
    let tgt = read_path(target)?;
    let ty = read_path(fstype)?;
    crate::fs::mount_fs(&src, &tgt, &ty, flags)?;
    Ok(0)
}

pub fn umount(target: usize) -> KResult<usize> {
    super::proc::root_required()?;
    let t = read_path(target)?;
    vfs::umount(&t)?;
    Ok(0)
}

pub fn sync() -> KResult<usize> {
    vfs::sync_all();
    Ok(0)
}

/// `fsync`/`fdatasync`: writes back the file's changed pages.
pub fn fsync(fd: i32) -> KResult<usize> {
    let f = file(fd)?;
    if let Some(c) = crate::fs::pagecache::lookup(&*f.inode) {
        c.writeback()?;
    }
    f.inode.sync()?;
    Ok(0)
}

pub fn fchdir(fd: i32) -> KResult<usize> {
    let f = file(fd)?;
    if !f.inode.is_dir() {
        return Err(Errno::ENOTDIR);
    }
    check_access(&f.inode.stat(), MAY_EXEC)?;
    sched::current().fs.lock().cwd = f.path.clone();
    Ok(0)
}

/// `utimensat`: only the modification time is stored by Rux32 file systems.
pub fn utimensat(dirfd: i32, path: usize, times: usize, _flags: u32) -> KResult<usize> {
    use abi::utime::*;
    let inode = if path == 0 {
        file(dirfd)?.inode.clone()
    } else {
        vfs::lookup(&user_path(dirfd, path)?)?
    };
    let now = (crate::time::realtime_ns() / 1_000_000_000) as i64;
    let mtime = if times == 0 {
        Some(now)
    } else {
        let ts: [abi::Timespec; 2] = read_user(times)?;
        match ts[1].nsec {
            UTIME_OMIT => None,
            UTIME_NOW => Some(now),
            _ => Some(ts[1].sec),
        }
    };
    let st = inode.stat();
    if owner_or_root(&st).is_err() {
        // Others may only set the time to "now", and need write access.
        if times != 0 {
            return Err(Errno::EPERM);
        }
        check_access(&st, MAY_WRITE)?;
    }
    if mtime.is_some() {
        inode.set_attr(SetAttr {
            mtime,
            ..Default::default()
        })?;
    }
    Ok(0)
}

fn poll_timeout(ns: Option<u64>) -> Option<u64> {
    ns.map(|ns| {
        if ns == 0 {
            0
        } else {
            crate::timer::ns_to_ticks(ns)
        }
    })
}

fn read_timeout(ptr: usize) -> KResult<Option<u64>> {
    if ptr == 0 {
        return Ok(None);
    }
    let ts: abi::Timespec = read_user(ptr)?;
    if ts.sec < 0 || !(0..1_000_000_000).contains(&ts.nsec) {
        return Err(Errno::EINVAL);
    }
    Ok(Some(ts.sec as u64 * 1_000_000_000 + ts.nsec as u64))
}

pub fn ppoll(fds: usize, nfds: usize, tmo: usize) -> KResult<usize> {
    use abi::poll::PollFd;
    if nfds > crate::fs::file::MAX_FDS * 4 {
        return Err(Errno::EINVAL);
    }
    let timeout = read_timeout(tmo)?;
    let raw: Vec<PollFd> = (0..nfds)
        .map(|i| read_user(fds + i * core::mem::size_of::<PollFd>()))
        .collect::<KResult<_>>()?;
    let mut set: Vec<poll::Entry> = {
        let me = sched::current();
        let table = me.files.lock();
        raw.iter()
            .map(|p| poll::Entry {
                // Negative descriptors are ignored (never ready).
                file: if p.fd < 0 { None } else { table.get(p.fd).ok() },
                events: if p.fd < 0 { 0 } else { p.events },
                revents: 0,
            })
            .collect()
    };
    // Entries with fd < 0 must not report POLLNVAL.
    let ignored: Vec<bool> = raw.iter().map(|p| p.fd < 0).collect();
    let n = wait_poll(&mut set, &ignored, poll_timeout(timeout))?;
    for (i, e) in set.iter().enumerate() {
        let mut p = raw[i];
        p.revents = if ignored[i] { 0 } else { e.revents };
        write_user(fds + i * core::mem::size_of::<PollFd>(), &p)?;
    }
    Ok(n)
}

fn wait_poll(set: &mut [poll::Entry], ignored: &[bool], ticks: Option<u64>) -> KResult<usize> {
    if ignored.iter().all(|&x| !x) {
        return poll::wait(set, ticks);
    }
    // Poll only the real entries.
    let mut idx = Vec::new();
    let mut sub: Vec<poll::Entry> = Vec::new();
    for (i, e) in set.iter_mut().enumerate() {
        if !ignored[i] {
            idx.push(i);
            sub.push(poll::Entry {
                file: e.file.take(),
                events: e.events,
                revents: 0,
            });
        }
    }
    let n = poll::wait(&mut sub, ticks)?;
    for (k, e) in sub.into_iter().enumerate() {
        set[idx[k]].revents = e.revents;
        set[idx[k]].file = e.file;
    }
    Ok(n)
}

pub fn pselect6(nfds: usize, rfds: usize, wfds: usize, efds: usize, tmo: usize) -> KResult<usize> {
    use abi::poll::*;
    if nfds > crate::fs::file::MAX_FDS {
        return Err(Errno::EINVAL);
    }
    let words = nfds.div_ceil(32);
    let load = |p: usize| -> KResult<Vec<u32>> {
        if p == 0 {
            return Ok(alloc::vec![0; words]);
        }
        (0..words).map(|i| read_user::<u32>(p + i * 4)).collect()
    };
    let (r, w, e) = (load(rfds)?, load(wfds)?, load(efds)?);
    let timeout = read_timeout(tmo)?;
    let bit = |v: &[u32], fd: usize| v[fd / 32] & (1 << (fd % 32)) != 0;
    let mut fdnums = Vec::new();
    let mut set = Vec::new();
    {
        let me = sched::current();
        let table = me.files.lock();
        for fd in 0..nfds {
            let mut ev = 0;
            if bit(&r, fd) {
                ev |= POLLIN;
            }
            if bit(&w, fd) {
                ev |= POLLOUT;
            }
            if bit(&e, fd) {
                ev |= POLLPRI;
            }
            if ev != 0 {
                let f = table.get(fd as i32).map_err(|_| Errno::EBADF)?;
                fdnums.push(fd);
                set.push(poll::Entry {
                    file: Some(f),
                    events: ev,
                    revents: 0,
                });
            }
        }
    }
    poll::wait(&mut set, poll_timeout(timeout))?;
    let (mut ro, mut wo, mut eo) = (
        alloc::vec![0u32; words],
        alloc::vec![0u32; words],
        alloc::vec![0u32; words],
    );
    let mut count = 0;
    for (k, ent) in set.iter().enumerate() {
        let fd = fdnums[k];
        let m = 1 << (fd % 32);
        if ent.revents & (POLLIN | POLLHUP | POLLERR) != 0 && ent.events & POLLIN != 0 {
            ro[fd / 32] |= m;
            count += 1;
        }
        if ent.revents & (POLLOUT | POLLERR) != 0 && ent.events & POLLOUT != 0 {
            wo[fd / 32] |= m;
            count += 1;
        }
        if ent.revents & POLLPRI != 0 {
            eo[fd / 32] |= m;
            count += 1;
        }
    }
    for (p, v) in [(rfds, &ro), (wfds, &wo), (efds, &eo)] {
        if p != 0 {
            for (i, x) in v.iter().enumerate() {
                write_user(p + i * 4, x)?;
            }
        }
    }
    Ok(count)
}
