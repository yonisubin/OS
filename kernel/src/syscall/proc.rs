//! Process-related system calls.

use super::*;
use crate::mm::paging::{PTE_R, PTE_W, PTE_X};
use crate::mm::{page_round_up, PAGE_SIZE};
use crate::proc::{process, task};
use abi::signal::{SigAction, NSIG, SIGKILL, SIGSTOP};

pub fn clone(flags: usize, stack: usize, ptid: usize, tls: usize, ctid: usize) -> KResult<usize> {
    use abi::clone::*;
    if flags == SIGCHLD_ONLY {
        return process::fork().map(|p| p as usize);
    }
    let extra = CLONE_SYSVSEM
        | CLONE_SETTLS
        | CLONE_PARENT_SETTID
        | CLONE_CHILD_SETTID
        | CLONE_CHILD_CLEARTID;
    if flags & THREAD_FLAGS != THREAD_FLAGS || flags & !(THREAD_FLAGS | extra) != 0 {
        return Err(Errno::EINVAL);
    }
    let opt = |f: usize, v: usize| (flags & f != 0).then_some(v);
    process::clone_thread(process::ThreadArgs {
        stack,
        tls: opt(CLONE_SETTLS, tls),
        parent_tid: opt(CLONE_PARENT_SETTID, ptid),
        child_tid: opt(CLONE_CHILD_SETTID, ctid),
        clear_tid: opt(CLONE_CHILD_CLEARTID, ctid),
    })
    .map(|t| t as usize)
}

pub fn set_tid_address(addr: usize) -> KResult<usize> {
    let t = sched::current();
    t.clear_child_tid
        .store(addr, core::sync::atomic::Ordering::Relaxed);
    Ok(t.pid as usize)
}

pub fn futex(addr: usize, op: u32, val: u32, timeout: usize) -> KResult<usize> {
    use abi::futex::*;
    let t = sched::current();
    match op & !(PRIVATE_FLAG | CLOCK_REALTIME) {
        WAIT => {
            let ns = if timeout != 0 {
                let ts: abi::Timespec = read_user(timeout)?;
                if ts.sec < 0 || !(0..1_000_000_000).contains(&ts.nsec) {
                    return Err(Errno::EINVAL);
                }
                Some(ts.sec as u64 * 1_000_000_000 + ts.nsec as u64)
            } else {
                None
            };
            crate::proc::futex::wait(&t.mm, addr, val, ns)
        }
        WAKE => Ok(crate::proc::futex::wake(&t.mm, addr, val)),
        _ => Err(Errno::ENOSYS),
    }
}

/// `tgkill`/`tkill`: a signal to one thread (`tgid` 0 for any process).
pub fn tgkill(tgid: u32, tid: u32, sig: u32) -> KResult<usize> {
    if sig >= abi::signal::NSIG {
        return Err(Errno::EINVAL);
    }
    let t = task::find(tid).ok_or(Errno::ESRCH)?;
    if (tgid != 0 && t.tgid != tgid) || t.state() == task::State::Dead {
        return Err(Errno::ESRCH);
    }
    crate::proc::signal::send(&t, sig);
    Ok(0)
}

pub fn execve(path: usize, argv: usize, envp: usize) -> KResult<()> {
    let path = read_path(path)?;
    let argv = read_str_array(argv)?;
    let envp = read_str_array(envp)?;
    let path = crate::fs::absolute(&path);
    crate::proc::exec::exec(&path, &argv, &envp)
}

pub fn wait4(pid: i32, status: usize, options: u32) -> KResult<usize> {
    match process::wait(pid, options)? {
        Some((p, st)) => {
            if status != 0 {
                write_user(status, &st)?;
            }
            Ok(p as usize)
        }
        None => Ok(0),
    }
}

fn is_root() -> bool {
    sched::current().inner.lock().euid == 0
}

pub fn setuid(uid: u32) -> KResult<usize> {
    let t = sched::current();
    let mut i = t.inner.lock();
    if i.euid == 0 {
        i.uid = uid;
        i.euid = uid;
    } else if uid == i.uid {
        // Unprivileged: may only return to the real user id.
        i.euid = uid;
    } else {
        return Err(Errno::EPERM);
    }
    Ok(0)
}

pub fn setgid(gid: u32) -> KResult<usize> {
    let t = sched::current();
    let mut i = t.inner.lock();
    if i.euid == 0 {
        i.gid = gid;
        i.egid = gid;
    } else if gid == i.gid {
        i.egid = gid;
    } else {
        return Err(Errno::EPERM);
    }
    Ok(0)
}

pub fn setpgid(pid: u32, pgid: u32) -> KResult<usize> {
    let me = sched::current();
    let target = if pid == 0 || pid == me.pid {
        me.clone()
    } else {
        let t = task::find(pid).ok_or(Errno::ESRCH)?;
        if t.ppid() != me.pid {
            return Err(Errno::ESRCH);
        }
        t
    };
    let pgid = if pgid == 0 { target.pid } else { pgid };
    let my_sid = me.inner.lock().sid;
    let mut ti = target.inner.lock();
    if ti.sid != my_sid || ti.sid == target.pid {
        return Err(Errno::EPERM);
    }
    ti.pgid = pgid;
    Ok(0)
}

pub fn getpgid(pid: u32) -> KResult<usize> {
    let t = if pid == 0 {
        sched::current()
    } else {
        task::find(pid).ok_or(Errno::ESRCH)?
    };
    let pg = t.inner.lock().pgid;
    Ok(pg as usize)
}

pub fn getsid(pid: u32) -> KResult<usize> {
    let t = if pid == 0 {
        sched::current()
    } else {
        task::find(pid).ok_or(Errno::ESRCH)?
    };
    let s = t.inner.lock().sid;
    Ok(s as usize)
}

pub fn setsid() -> KResult<usize> {
    let me = sched::current();
    let pid = me.pid;
    let leader = task::all()
        .iter()
        .any(|t| t.pid != pid && t.inner.lock().pgid == pid);
    let mut i = me.inner.lock();
    if i.pgid == pid && leader {
        return Err(Errno::EPERM);
    }
    i.sid = pid;
    i.pgid = pid;
    Ok(pid as usize)
}

pub fn umask(mask: u32) -> KResult<usize> {
    let t = sched::current();
    let mut i = t.inner.lock();
    let old = i.umask;
    i.umask = mask & 0o777;
    Ok(old as usize)
}

pub fn sigaction(sig: u32, act: usize, old: usize) -> KResult<usize> {
    if sig == 0 || sig >= NSIG {
        return Err(Errno::EINVAL);
    }
    let new = if act != 0 {
        if sig == SIGKILL || sig == SIGSTOP {
            return Err(Errno::EINVAL);
        }
        Some(read_user::<SigAction>(act)?)
    } else {
        None
    };
    let t = sched::current();
    let prev = {
        let mut acts = t.sigactions.lock();
        let prev = acts[sig as usize];
        if let Some(a) = new {
            acts[sig as usize] = a;
            if a.handler == abi::signal::SIG_IGN {
                drop(acts);
                for th in t.group.live() {
                    th.signals.lock().pending &= !crate::proc::signal::bit(sig);
                }
            }
        }
        prev
    };
    if old != 0 {
        write_user(old, &prev)?;
    }
    Ok(0)
}

pub fn sigprocmask(how: u32, set: usize, old: usize) -> KResult<usize> {
    let t = sched::current();
    let new = if set != 0 {
        Some(read_user::<u32>(set)?)
    } else {
        None
    };
    let prev = {
        let mut s = t.signals.lock();
        let prev = s.mask;
        if let Some(m) = new {
            s.mask = match how {
                abi::signal::SIG_BLOCK => prev | m,
                abi::signal::SIG_UNBLOCK => prev & !m,
                abi::signal::SIG_SETMASK => m,
                _ => return Err(Errno::EINVAL),
            };
            s.mask &= !(crate::proc::signal::bit(SIGKILL) | crate::proc::signal::bit(SIGSTOP));
        }
        prev
    };
    if old != 0 {
        write_user(old, &prev)?;
    }
    Ok(0)
}

pub fn brk(addr: usize) -> KResult<usize> {
    with_mm(|mm| Ok(if addr == 0 { mm.brk } else { mm.set_brk(addr) }))
}

fn prot_to_perm(prot: u32) -> usize {
    use abi::mman::*;
    let mut p = 0;
    if prot & PROT_READ != 0 {
        p |= PTE_R;
    }
    if prot & PROT_WRITE != 0 {
        p |= PTE_W | PTE_R;
    }
    if prot & PROT_EXEC != 0 {
        p |= PTE_X;
    }
    p
}

pub fn mmap(addr: usize, len: usize, prot: u32, flags: u32, fd: i32, off: usize) -> KResult<usize> {
    use abi::mman::*;
    if len == 0 {
        return Err(Errno::EINVAL);
    }
    let len = page_round_up(len);
    let perm = prot_to_perm(prot);
    let shared_map = flags & MAP_SHARED != 0;
    // What backs the mapping: a shared object (device memory, memfds,
    // shared anonymous memory), the page cache of a file, a private copy
    // of a file that cannot be cached, or fresh anonymous memory.
    let mut shared = None;
    let mut cache = None;
    let mut data = None;
    if flags & MAP_ANONYMOUS != 0 {
        if shared_map {
            shared = Some(crate::mm::shared::SharedPages::with_pages(len / PAGE_SIZE)?);
        }
    } else {
        if !off.is_multiple_of(PAGE_SIZE) {
            return Err(Errno::EINVAL);
        }
        let file = sched::current().files.lock().get(fd)?;
        if !file.readable() || (shared_map && prot & PROT_WRITE != 0 && !file.writable()) {
            return Err(Errno::EACCES);
        }
        match file.inode.mmap_pages() {
            Ok(p) if shared_map => shared = Some(p),
            Ok(_) | Err(Errno::ENODEV) => {}
            Err(e) => return Err(e),
        }
        if shared.is_none() {
            cache = crate::fs::pagecache::get(&file.inode);
            if cache.is_none() {
                if shared_map {
                    return Err(Errno::ENODEV);
                }
                let mut buf = alloc::vec![0u8; len];
                let n = file.inode.read_at(off as u64, &mut buf, 0)?;
                buf.truncate(n);
                data = Some(buf);
            }
        }
    }
    with_mm(|mm| {
        let start = if flags & MAP_FIXED != 0 {
            if !addr.is_multiple_of(PAGE_SIZE) {
                return Err(Errno::EINVAL);
            }
            mm.unmap_range(addr, addr + len);
            addr
        } else {
            mm.find_free_range(len).ok_or(Errno::ENOMEM)?
        };
        let end = start + len;
        if let Some(obj) = &shared {
            let pgoff = if flags & MAP_ANONYMOUS != 0 {
                0
            } else {
                off / PAGE_SIZE
            };
            mm.add_shared_vma(start, end, perm, obj.clone(), pgoff)?
        } else if let Some(c) = &cache {
            mm.add_file_vma(start, end, perm, c.clone(), off / PAGE_SIZE, shared_map)?
        } else {
            mm.add_vma(start, end, perm, crate::mm::aspace::VmaKind::Anon)?
        }
        if let Some(d) = &data {
            mm.load_bytes(start, d)?;
        }
        Ok(start)
    })
}

pub fn munmap(addr: usize, len: usize) -> KResult<usize> {
    if !addr.is_multiple_of(PAGE_SIZE) || len == 0 {
        return Err(Errno::EINVAL);
    }
    let end = addr + page_round_up(len);
    let caches = with_mm(|mm| {
        let c = mm.file_caches(addr, end);
        mm.unmap_range(addr, end);
        Ok(c)
    })?;
    // Changes made through a shared mapping reach the file when it goes.
    for c in caches {
        c.writeback()?;
    }
    Ok(0)
}

/// `msync`: writes back the files mapped shared in the range.
pub fn msync(addr: usize, len: usize, flags: u32) -> KResult<usize> {
    use abi::mman::*;
    if !addr.is_multiple_of(PAGE_SIZE) || flags & !(MS_ASYNC | MS_SYNC | MS_INVALIDATE) != 0 {
        return Err(Errno::EINVAL);
    }
    let end = addr + page_round_up(len);
    let caches = with_mm(|mm| {
        let mut va = addr;
        while va < end {
            va = mm.find_vma(va).ok_or(Errno::ENOMEM)?.end;
        }
        Ok(mm.file_caches(addr, end))
    })?;
    for c in caches {
        c.writeback()?;
    }
    Ok(0)
}

/// `madvise`: only `MADV_DONTNEED` does anything (private pages are
/// dropped); the other advice is accepted and ignored.
pub fn madvise(addr: usize, len: usize, advice: u32) -> KResult<usize> {
    if !addr.is_multiple_of(PAGE_SIZE) {
        return Err(Errno::EINVAL);
    }
    if advice == abi::mman::MADV_DONTNEED {
        with_mm(|mm| mm.discard(addr, addr + page_round_up(len)))?;
    }
    Ok(0)
}

pub fn mprotect(addr: usize, len: usize, prot: u32) -> KResult<usize> {
    if !addr.is_multiple_of(PAGE_SIZE) {
        return Err(Errno::EINVAL);
    }
    with_mm(|mm| mm.protect(addr, addr + page_round_up(len), prot_to_perm(prot)))?;
    Ok(0)
}

pub fn root_required() -> KResult<()> {
    if is_root() {
        Ok(())
    } else {
        Err(Errno::EPERM)
    }
}
