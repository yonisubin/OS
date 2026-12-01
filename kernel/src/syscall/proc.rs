//! Process-related system calls.

use super::*;
use crate::mm::paging::{PTE_R, PTE_W, PTE_X};
use crate::mm::{page_round_up, PAGE_SIZE};
use crate::proc::{process, task};
use abi::signal::{SigAction, NSIG, SIGKILL, SIGSTOP};

pub fn clone(flags: usize) -> KResult<usize> {
    if flags != abi::clone::SIGCHLD_ONLY {
        return Err(Errno::EINVAL);
    }
    process::fork().map(|p| p as usize)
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
        let mut s = t.signals.lock();
        let prev = s.actions[sig as usize];
        if let Some(a) = new {
            s.actions[sig as usize] = a;
            if a.handler == abi::signal::SIG_IGN {
                s.pending &= !crate::proc::signal::bit(sig);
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
    // Shared objects: device memory, memfds and shared anonymous memory.
    let mut shared = None;
    if flags & MAP_SHARED != 0 {
        if !off.is_multiple_of(PAGE_SIZE) {
            return Err(Errno::EINVAL);
        }
        if flags & MAP_ANONYMOUS != 0 {
            shared = Some(crate::mm::shared::SharedPages::with_pages(len / PAGE_SIZE)?);
        } else {
            let file = sched::current().files.lock().get(fd)?;
            if prot & PROT_WRITE != 0 && !file.writable() {
                return Err(Errno::EACCES);
            }
            match file.inode.mmap_pages() {
                Ok(p) => shared = Some(p),
                Err(Errno::ENODEV) => {}
                Err(e) => return Err(e),
            }
        }
    }
    // Other file mappings are private copies (MAP_SHARED of regular files
    // is not supported for writing back).
    let data = if shared.is_none() && flags & MAP_ANONYMOUS == 0 {
        let file = sched::current().files.lock().get(fd)?;
        if flags & MAP_SHARED != 0 && prot & PROT_WRITE != 0 {
            return Err(Errno::EINVAL);
        }
        let mut buf = alloc::vec![0u8; len];
        let n = file.inode.read_at(off as u64, &mut buf, 0)?;
        buf.truncate(n);
        Some(buf)
    } else {
        None
    };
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
        match shared {
            Some(obj) => {
                let pgoff = if flags & MAP_ANONYMOUS != 0 {
                    0
                } else {
                    off / PAGE_SIZE
                };
                mm.add_shared_vma(start, start + len, perm, obj, pgoff)?
            }
            None => mm.add_vma(start, start + len, perm, crate::mm::aspace::VmaKind::Anon)?,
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
    with_mm(|mm| {
        mm.unmap_range(addr, addr + page_round_up(len));
        Ok(0)
    })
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
