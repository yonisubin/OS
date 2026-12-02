//! Socket system calls.

use super::*;
use crate::fs::File;
use crate::net::socket::{self, SockAddr, Socket};
use abi::fcntl::{O_NONBLOCK, O_RDWR};
use abi::net::*;
use alloc::sync::Arc;

fn sock(fd: i32) -> KResult<(Arc<File>, Arc<Socket>)> {
    let f = sched::current().files.lock().get(fd)?;
    let s = socket::of_file(&f)?;
    Ok((f, s))
}

fn install(s: Arc<Socket>, flags: u32) -> KResult<i32> {
    let nb = if flags & SOCK_NONBLOCK != 0 {
        O_NONBLOCK
    } else {
        0
    };
    let f = File::new(s, O_RDWR | nb, "");
    sched::current()
        .files
        .lock()
        .insert(f, flags & SOCK_CLOEXEC != 0)
}

/// Reads a socket address from user memory.
fn read_addr(ptr: usize, len: usize) -> KResult<SockAddr> {
    if ptr == 0 || len < 2 {
        return Err(Errno::EINVAL);
    }
    let raw = copy_in(ptr, len.min(128))?;
    let family = u16::from_le_bytes([raw[0], raw[1]]);
    match family {
        AF_UNIX => {
            let path = &raw[2..];
            if path.first() == Some(&0) && path.len() > 1 {
                // Abstract namespace: the rest of the address is the name.
                let name: alloc::vec::Vec<u8> =
                    path[1..].iter().copied().take_while(|&b| b != 0).collect();
                return Ok(SockAddr::Unix(alloc::format!(
                    "@{}",
                    String::from_utf8_lossy(&name)
                )));
            }
            let end = path.iter().position(|&b| b == 0).unwrap_or(path.len());
            let p = String::from_utf8_lossy(&path[..end]).into_owned();
            if p.is_empty() {
                return Err(Errno::EINVAL);
            }
            Ok(SockAddr::Unix(p))
        }
        AF_INET => {
            if raw.len() < 8 {
                return Err(Errno::EINVAL);
            }
            let port = u16::from_be_bytes([raw[2], raw[3]]);
            Ok(SockAddr::Inet([raw[4], raw[5], raw[6], raw[7]], port))
        }
        _ => Err(Errno::EAFNOSUPPORT),
    }
}

/// Writes a socket address to user memory (`lenp` holds the buffer size
/// and receives the full address length).
fn write_addr(ptr: usize, lenp: usize, a: &SockAddr) -> KResult<()> {
    if ptr == 0 || lenp == 0 {
        return Ok(());
    }
    let cap: u32 = read_user(lenp)?;
    let mut raw = alloc::vec::Vec::new();
    match a {
        SockAddr::Unix(p) => {
            raw.extend_from_slice(&AF_UNIX.to_le_bytes());
            if let Some(n) = p.strip_prefix('@') {
                raw.push(0);
                raw.extend_from_slice(n.as_bytes());
            } else {
                raw.extend_from_slice(p.as_bytes());
                if !p.is_empty() {
                    raw.push(0);
                }
            }
        }
        SockAddr::Inet(ip, port) => {
            raw.extend_from_slice(&AF_INET.to_le_bytes());
            raw.extend_from_slice(&port.to_be_bytes());
            raw.extend_from_slice(ip);
            raw.extend_from_slice(&[0; 8]);
        }
    }
    let n = raw.len().min(cap as usize);
    copy_out(ptr, &raw[..n])?;
    write_user(lenp, &(raw.len() as u32))?;
    Ok(())
}

pub fn socket(domain: u32, ty: u32, protocol: u32) -> KResult<usize> {
    let s = Socket::create(domain as u16, ty & SOCK_TYPE_MASK, protocol)?;
    install(s, ty).map(|fd| fd as usize)
}

pub fn socketpair(domain: u32, ty: u32, _protocol: u32, sv: usize) -> KResult<usize> {
    if domain as u16 != AF_UNIX {
        return Err(Errno::EOPNOTSUPP);
    }
    let kind = ty & SOCK_TYPE_MASK;
    if kind != SOCK_STREAM && kind != SOCK_DGRAM {
        return Err(Errno::EPROTOTYPE);
    }
    let (a, b) = crate::net::unix::UnixSocket::pair(kind);
    let fa = install(a, ty)?;
    let fb = match install(b, ty) {
        Ok(f) => f,
        Err(e) => {
            let _ = sched::current().files.lock().close(fa);
            return Err(e);
        }
    };
    write_user(sv, &[fa, fb])?;
    Ok(0)
}

pub fn bind(fd: i32, addr: usize, len: usize) -> KResult<usize> {
    let (_, s) = sock(fd)?;
    s.bind(read_addr(addr, len)?)?;
    Ok(0)
}

pub fn listen(fd: i32, backlog: i32) -> KResult<usize> {
    let (_, s) = sock(fd)?;
    s.listen(backlog.max(1) as usize)?;
    Ok(0)
}

pub fn accept4(fd: i32, addr: usize, lenp: usize, flags: u32) -> KResult<usize> {
    let (f, s) = sock(fd)?;
    let (new, peer) = s.accept(f.flags() & O_NONBLOCK != 0)?;
    if let Some(p) = peer {
        write_addr(addr, lenp, &p)?;
    } else if addr != 0 {
        write_addr(addr, lenp, &SockAddr::Unix(String::new()))?;
    }
    let fl = (if flags & SOCK_NONBLOCK != 0 {
        SOCK_NONBLOCK
    } else {
        0
    }) | (flags & SOCK_CLOEXEC);
    install(new, fl).map(|fd| fd as usize)
}

pub fn connect(fd: i32, addr: usize, len: usize) -> KResult<usize> {
    let (f, s) = sock(fd)?;
    s.connect(read_addr(addr, len)?, f.flags() & O_NONBLOCK != 0)?;
    Ok(0)
}

fn io_flags(f: &File, flags: u32) -> u32 {
    if f.flags() & O_NONBLOCK != 0 {
        flags | MSG_DONTWAIT
    } else {
        flags
    }
}

pub fn sendto(
    fd: i32,
    buf: usize,
    len: usize,
    flags: u32,
    addr: usize,
    alen: usize,
) -> KResult<usize> {
    let (f, s) = sock(fd)?;
    let data = copy_in(buf, len.min(256 * 1024))?;
    let to = if addr != 0 {
        Some(read_addr(addr, alen)?)
    } else {
        None
    };
    s.send(&data, alloc::vec::Vec::new(), to, io_flags(&f, flags))
}

pub fn recvfrom(
    fd: i32,
    buf: usize,
    len: usize,
    flags: u32,
    addr: usize,
    lenp: usize,
) -> KResult<usize> {
    let (f, s) = sock(fd)?;
    let mut kbuf = crate::error::try_zeroed(len.min(256 * 1024))?;
    let r = s.recv(&mut kbuf, io_flags(&f, flags))?;
    copy_out(buf, &kbuf[..r.len])?;
    if let Some(a) = &r.from {
        write_addr(addr, lenp, a)?;
    } else if lenp != 0 {
        write_user(lenp, &0u32)?;
    }
    if flags & MSG_TRUNC != 0 && r.truncated {
        return Ok(len + 1);
    }
    Ok(r.len)
}

fn iov(msg: &MsgHdr) -> KResult<alloc::vec::Vec<(usize, usize)>> {
    if msg.iovlen > 1024 {
        return Err(Errno::EMSGSIZE);
    }
    (0..msg.iovlen)
        .map(|i| {
            let base: usize = read_user(msg.iov + i * 8)?;
            let len: usize = read_user(msg.iov + i * 8 + 4)?;
            Ok((base, len))
        })
        .collect()
}

pub fn sendmsg(fd: i32, msgp: usize, flags: u32) -> KResult<usize> {
    let (f, s) = sock(fd)?;
    let msg: MsgHdr = read_user(msgp)?;
    let mut data = alloc::vec::Vec::new();
    for (b, l) in iov(&msg)? {
        data.extend(copy_in(b, l)?);
    }
    // SCM_RIGHTS control messages.
    let mut rights = alloc::vec::Vec::new();
    let mut off = 0;
    while off + core::mem::size_of::<CmsgHdr>() <= msg.controllen {
        let h: CmsgHdr = read_user(msg.control + off)?;
        if h.len < core::mem::size_of::<CmsgHdr>() {
            break;
        }
        if h.level == SOL_SOCKET && h.kind == SCM_RIGHTS {
            let n = (h.len - core::mem::size_of::<CmsgHdr>()) / 4;
            for i in 0..n {
                let fdv: i32 =
                    read_user(msg.control + off + core::mem::size_of::<CmsgHdr>() + i * 4)?;
                rights.push(sched::current().files.lock().get(fdv)?);
            }
        }
        off += (h.len + 3) & !3;
    }
    if !rights.is_empty() && s.domain != AF_UNIX {
        return Err(Errno::EOPNOTSUPP);
    }
    let to = if msg.name != 0 {
        Some(read_addr(msg.name, msg.namelen as usize)?)
    } else {
        None
    };
    s.send(&data, rights, to, io_flags(&f, flags))
}

pub fn recvmsg(fd: i32, msgp: usize, flags: u32) -> KResult<usize> {
    let (f, s) = sock(fd)?;
    let mut msg: MsgHdr = read_user(msgp)?;
    let vecs = iov(&msg)?;
    let total: usize = vecs.iter().map(|(_, l)| l).sum();
    let mut kbuf = crate::error::try_zeroed(total.min(256 * 1024))?;
    let r = s.recv(&mut kbuf, io_flags(&f, flags))?;
    let mut done = 0;
    for (b, l) in vecs {
        if done >= r.len {
            break;
        }
        let n = l.min(r.len - done);
        copy_out(b, &kbuf[done..done + n])?;
        done += n;
    }
    if msg.name != 0 {
        if let Some(a) = &r.from {
            let lenp = msgp + core::mem::offset_of!(MsgHdr, namelen);
            write_user(lenp, &msg.namelen)?;
            write_addr(msg.name, lenp, a)?;
            msg.namelen = read_user(lenp)?;
        } else {
            msg.namelen = 0;
        }
    }
    msg.flags = if r.truncated { MSG_TRUNC } else { 0 };
    // Deliver passed descriptors.
    let hsize = core::mem::size_of::<CmsgHdr>();
    if !r.rights.is_empty() && msg.control != 0 && msg.controllen >= hsize + 4 {
        let room = (msg.controllen - hsize) / 4;
        let cloexec = flags & 0x4000_0000 != 0; // MSG_CMSG_CLOEXEC
        let mut fds = alloc::vec::Vec::new();
        {
            let me = sched::current();
            let mut table = me.files.lock();
            for file in r.rights.into_iter().take(room) {
                fds.push(table.insert(file, cloexec)?);
            }
        }
        let h = CmsgHdr {
            len: hsize + fds.len() * 4,
            level: SOL_SOCKET,
            kind: SCM_RIGHTS,
        };
        write_user(msg.control, &h)?;
        for (i, fdv) in fds.iter().enumerate() {
            write_user(msg.control + hsize + i * 4, fdv)?;
        }
        msg.controllen = h.len;
    } else {
        msg.controllen = 0;
    }
    write_user(msgp, &msg)?;
    Ok(r.len)
}

pub fn shutdown(fd: i32, how: u32) -> KResult<usize> {
    let (_, s) = sock(fd)?;
    s.shutdown(how)?;
    Ok(0)
}

pub fn getsockname(fd: i32, addr: usize, lenp: usize) -> KResult<usize> {
    let (_, s) = sock(fd)?;
    write_addr(addr, lenp, &s.local_addr())?;
    Ok(0)
}

pub fn getpeername(fd: i32, addr: usize, lenp: usize) -> KResult<usize> {
    let (_, s) = sock(fd)?;
    write_addr(addr, lenp, &s.peer_addr()?)?;
    Ok(0)
}

pub fn setsockopt(fd: i32, level: u32, name: u32, val: usize, len: usize) -> KResult<usize> {
    let (_, s) = sock(fd)?;
    let int = || -> KResult<i32> {
        if len < 4 {
            return Err(Errno::EINVAL);
        }
        read_user::<i32>(val)
    };
    if (level, name) == (SOL_SOCKET, SO_BINDTODEVICE) {
        let raw = copy_in(val, len.min(16))?;
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        let dev = core::str::from_utf8(&raw[..end]).map_err(|_| Errno::EINVAL)?;
        return s.bind_device(dev).map(|_| 0);
    }
    let mut o = s.opts.lock();
    match (level, name) {
        (SOL_SOCKET, SO_REUSEADDR) => o.reuse_addr = int()? != 0,
        (SOL_SOCKET, SO_BROADCAST) => o.broadcast = int()? != 0,
        (SOL_SOCKET, SO_KEEPALIVE) => o.keepalive = int()? != 0,
        (SOL_SOCKET, SO_RCVTIMEO) | (SOL_SOCKET, SO_SNDTIMEO) => {
            let tv: abi::Timeval = read_user(val)?;
            let ns = tv.sec.max(0) as u64 * 1_000_000_000 + tv.usec.max(0) as u64 * 1000;
            let ticks = crate::timer::ns_to_ticks(ns);
            if name == SO_RCVTIMEO {
                o.rcv_timeout = ticks;
            } else {
                o.snd_timeout = ticks;
            }
        }
        (SOL_SOCKET, SO_SNDBUF) | (SOL_SOCKET, SO_RCVBUF) | (SOL_SOCKET, SO_LINGER) => {}
        (IPPROTO_TCP, TCP_NODELAY) => o.nodelay = int()? != 0,
        _ => return Err(Errno::ENOPROTOOPT),
    }
    let opts = *o;
    drop(o);
    s.apply_opts(&opts);
    Ok(0)
}

pub fn getsockopt(fd: i32, level: u32, name: u32, val: usize, lenp: usize) -> KResult<usize> {
    let (_, s) = sock(fd)?;
    if (level, name) == (SOL_SOCKET, SO_PEERCRED) {
        let socket::Proto::Unix(u) = &s.proto else {
            return Err(Errno::ENOPROTOOPT);
        };
        let (pid, uid, gid) = u.peer_cred().ok_or(Errno::ENOTCONN)?;
        write_user(val, &Ucred { pid, uid, gid })?;
        write_user(lenp, &(core::mem::size_of::<Ucred>() as u32))?;
        return Ok(0);
    }
    let o = *s.opts.lock();
    let v: i32 = match (level, name) {
        (SOL_SOCKET, SO_TYPE) => s.ty as i32,
        (SOL_SOCKET, SO_ERROR) => s.take_error(),
        (SOL_SOCKET, SO_REUSEADDR) => o.reuse_addr as i32,
        (SOL_SOCKET, SO_BROADCAST) => o.broadcast as i32,
        (SOL_SOCKET, SO_KEEPALIVE) => o.keepalive as i32,
        (SOL_SOCKET, SO_ACCEPTCONN) => s.is_listening() as i32,
        (SOL_SOCKET, SO_SNDBUF) | (SOL_SOCKET, SO_RCVBUF) => 65536,
        (IPPROTO_TCP, TCP_NODELAY) => o.nodelay as i32,
        _ => return Err(Errno::ENOPROTOOPT),
    };
    write_user(val, &v)?;
    write_user(lenp, &4u32)?;
    Ok(0)
}
