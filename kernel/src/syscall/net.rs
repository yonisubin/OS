//! Socket and shared-memory system calls: Unix domain stream sockets with
//! descriptor passing, and `memfd_create`.

use super::*;
use crate::fs::memfd::MemFd;
use crate::fs::socket::Socket;
use crate::fs::{vfs, File};
use abi::fcntl::{O_CLOEXEC, O_NONBLOCK, O_RDWR};
use abi::socket::*;
use alloc::sync::Arc;

fn file(fd: i32) -> KResult<Arc<File>> {
    sched::current().files.lock().get(fd)
}

/// The socket behind `fd` (and the open file, for its flags).
fn socket(fd: i32) -> KResult<(Arc<File>, Arc<Socket>)> {
    let f = file(fd)?;
    let s = f
        .inode
        .clone()
        .as_any_arc()
        .downcast::<Socket>()
        .map_err(|_| Errno::ENOTSOCK)?;
    Ok((f, s))
}

fn install(s: Arc<Socket>, flags: u32) -> KResult<i32> {
    let f = File::new(s, O_RDWR | (flags & O_NONBLOCK), "socket:");
    sched::current()
        .files
        .lock()
        .insert(f, flags & O_CLOEXEC != 0)
}

fn check_type(domain: u32, ty: u32) -> KResult<u32> {
    if domain != AF_UNIX {
        return Err(Errno::EAFNOSUPPORT);
    }
    if ty & 0xf != SOCK_STREAM {
        return Err(Errno::EPROTONOSUPPORT);
    }
    Ok(ty & (SOCK_NONBLOCK | SOCK_CLOEXEC))
}

pub fn socket_call(domain: u32, ty: u32, _proto: u32) -> KResult<usize> {
    let flags = check_type(domain, ty)?;
    Ok(install(Socket::new(), flags)? as usize)
}

pub fn socketpair(domain: u32, ty: u32, _proto: u32, sv: usize) -> KResult<usize> {
    let flags = check_type(domain, ty)?;
    let (a, b) = Socket::pair();
    let fa = install(a, flags)?;
    let fb = match install(b, flags) {
        Ok(f) => f,
        Err(e) => {
            let _ = sched::current().files.lock().close(fa);
            return Err(e);
        }
    };
    write_user(sv, &[fa, fb])?;
    Ok(0)
}

/// Reads a `sockaddr_un` and returns its absolute path (abstract names,
/// starting with NUL, become "@name").
fn read_addr(addr: usize, len: usize) -> KResult<String> {
    if len < 3 || len > core::mem::size_of::<SockAddrUn>() {
        return Err(Errno::EINVAL);
    }
    let raw = copy_in(addr, len)?;
    if u16::from_le_bytes([raw[0], raw[1]]) as u32 != AF_UNIX {
        return Err(Errno::EAFNOSUPPORT);
    }
    let path = &raw[2..];
    if path[0] == 0 {
        let name = &path[1..];
        return Ok(alloc::format!("@{}", String::from_utf8_lossy(name)));
    }
    let end = path.iter().position(|&b| b == 0).unwrap_or(path.len());
    let p = core::str::from_utf8(&path[..end]).map_err(|_| Errno::EINVAL)?;
    if p.starts_with('/') {
        Ok(String::from(p))
    } else {
        let cwd = sched::current().fs.lock().cwd.clone();
        Ok(vfs::path_join(&cwd, p))
    }
}

pub fn bind(fd: i32, addr: usize, len: usize) -> KResult<usize> {
    let (_, s) = socket(fd)?;
    s.bind(read_addr(addr, len)?)?;
    Ok(0)
}

pub fn listen(fd: i32, _backlog: u32) -> KResult<usize> {
    let (_, s) = socket(fd)?;
    s.listen()?;
    Ok(0)
}

pub fn connect(fd: i32, addr: usize, len: usize) -> KResult<usize> {
    let (_, s) = socket(fd)?;
    s.connect(&read_addr(addr, len)?)?;
    Ok(0)
}

pub fn accept4(fd: i32, addr: usize, addrlen: usize, flags: u32) -> KResult<usize> {
    let (f, s) = socket(fd)?;
    let conn = s.accept(f.flags() & O_NONBLOCK != 0)?;
    if addr != 0 && addrlen != 0 {
        // Peers are unnamed: report just the family.
        let len: u32 = read_user(addrlen)?;
        if len >= 2 {
            write_user(addr, &(AF_UNIX as u16))?;
        }
        write_user(addrlen, &2u32)?;
    }
    Ok(install(conn, flags & (SOCK_NONBLOCK | SOCK_CLOEXEC))? as usize)
}

pub fn shutdown(fd: i32, how: u32) -> KResult<usize> {
    let (_, s) = socket(fd)?;
    s.shutdown(how)?;
    Ok(0)
}

fn iovecs(msg: &MsgHdr) -> KResult<Vec<IoVec>> {
    if msg.iovlen > 64 {
        return Err(Errno::EINVAL);
    }
    (0..msg.iovlen)
        .map(|i| read_user::<IoVec>(msg.iov + i * core::mem::size_of::<IoVec>()))
        .collect()
}

const CMSG_HDR: usize = core::mem::size_of::<CmsgHdr>();

pub fn sendmsg(fd: i32, msgp: usize, flags: u32) -> KResult<usize> {
    let (f, s) = socket(fd)?;
    let msg: MsgHdr = read_user(msgp)?;
    let mut data = Vec::new();
    for v in iovecs(&msg)? {
        if data.len() + v.len > 256 * 1024 {
            return Err(Errno::EINVAL);
        }
        data.extend(copy_in(v.base, v.len)?);
    }
    // Control messages: only SCM_RIGHTS.
    let mut files = Vec::new();
    let mut off = 0;
    while off + CMSG_HDR <= msg.controllen {
        let h: CmsgHdr = read_user(msg.control + off)?;
        if h.len < CMSG_HDR || off + h.len > msg.controllen {
            return Err(Errno::EINVAL);
        }
        if h.level == SOL_SOCKET && h.kind == SCM_RIGHTS {
            let n = (h.len - CMSG_HDR) / 4;
            if files.len() + n > MAX_FDS {
                return Err(Errno::EINVAL);
            }
            for i in 0..n {
                let fd: i32 = read_user(msg.control + off + CMSG_HDR + 4 * i)?;
                files.push(file(fd)?);
            }
        }
        off += h.len.next_multiple_of(4);
    }
    let nonblock = f.flags() & O_NONBLOCK != 0 || flags & MSG_DONTWAIT != 0;
    s.send(&data, files, nonblock)
}

pub fn recvmsg(fd: i32, msgp: usize, flags: u32) -> KResult<usize> {
    let (f, s) = socket(fd)?;
    let mut msg: MsgHdr = read_user(msgp)?;
    let iov = iovecs(&msg)?;
    let total: usize = iov.iter().map(|v| v.len).sum::<usize>().min(256 * 1024);
    let mut buf = crate::error::try_zeroed(total)?;
    let nonblock = f.flags() & O_NONBLOCK != 0 || flags & MSG_DONTWAIT != 0;
    let (n, files) = s.recv(&mut buf, nonblock)?;
    let mut done = 0;
    for v in &iov {
        if done == n {
            break;
        }
        let k = v.len.min(n - done);
        copy_out(v.base, &buf[done..done + k])?;
        done += k;
    }
    msg.flags = 0;
    let need = CMSG_HDR + 4 * files.len();
    if files.is_empty() {
        msg.controllen = 0;
    } else if msg.control == 0 || msg.controllen < need {
        msg.flags |= 8; // MSG_CTRUNC: the descriptors are dropped
        msg.controllen = 0;
    } else {
        let cloexec = flags & MSG_CMSG_CLOEXEC != 0;
        let mut fds = Vec::new();
        {
            let t = sched::current();
            let mut table = t.files.lock();
            for f in files {
                match table.insert(f, cloexec) {
                    Ok(fd) => fds.push(fd),
                    Err(_) => break,
                }
            }
        }
        let h = CmsgHdr {
            len: CMSG_HDR + 4 * fds.len(),
            level: SOL_SOCKET,
            kind: SCM_RIGHTS,
        };
        write_user(msg.control, &h)?;
        for (i, fd) in fds.iter().enumerate() {
            write_user(msg.control + CMSG_HDR + 4 * i, fd)?;
        }
        msg.controllen = h.len;
    }
    write_user(msgp, &msg)?;
    Ok(n)
}

pub fn memfd_create(_name: usize, flags: u32) -> KResult<usize> {
    let f = File::new(MemFd::new(), O_RDWR, "memfd:");
    let cloexec = flags & abi::memfd::MFD_CLOEXEC != 0;
    Ok(sched::current().files.lock().insert(f, cloexec)? as usize)
}
