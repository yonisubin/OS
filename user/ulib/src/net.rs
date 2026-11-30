//! Unix domain stream sockets (with descriptor passing) and shared memory
//! buffers (memfds mapped with `MAP_SHARED`).

use crate::fs::File;
use crate::sys::{self, Errno, SysResult};
use abi::nr;
use abi::socket::*;
use alloc::vec::Vec;

fn sc(n: usize, a: [usize; 6]) -> SysResult<usize> {
    // SAFETY: callers pass pointers derived from live references.
    let r = unsafe { sys::syscall6(n, a) };
    if r < 0 {
        Err(Errno(-r as i32))
    } else {
        Ok(r as usize)
    }
}

fn addr(path: &str) -> SysResult<(SockAddrUn, usize)> {
    let b = path.as_bytes();
    if b.len() >= 108 {
        return Err(Errno(abi::errno::ENAMETOOLONG));
    }
    let mut a = SockAddrUn {
        family: AF_UNIX as u16,
        path: [0; 108],
    };
    a.path[..b.len()].copy_from_slice(b);
    Ok((a, 2 + b.len() + 1))
}

/// A listening socket.
pub struct UnixListener {
    pub file: File,
}

impl UnixListener {
    pub fn bind(path: &str) -> SysResult<UnixListener> {
        let fd = sc(
            nr::SOCKET,
            [
                AF_UNIX as usize,
                (SOCK_STREAM | SOCK_CLOEXEC) as usize,
                0,
                0,
                0,
                0,
            ],
        )?;
        let file = File::from_raw(fd as i32);
        let (a, len) = addr(path)?;
        sc(nr::BIND, [fd, &a as *const _ as usize, len, 0, 0, 0])?;
        sc(nr::LISTEN, [fd, 16, 0, 0, 0, 0])?;
        Ok(UnixListener { file })
    }

    pub fn fd(&self) -> i32 {
        self.file.fd()
    }

    /// Accepts a connection (`nonblock`: return EAGAIN instead of waiting).
    pub fn accept(&self, nonblock: bool) -> SysResult<UnixStream> {
        let mut flags = SOCK_CLOEXEC;
        if nonblock {
            flags |= SOCK_NONBLOCK;
        }
        // The listener's own flags decide blocking; set them to match.
        crate::sys::fcntl(
            self.fd(),
            abi::fcntl::F_SETFL,
            if nonblock {
                abi::fcntl::O_NONBLOCK as usize
            } else {
                0
            },
        )?;
        let fd = sc(
            nr::ACCEPT4,
            [self.fd() as usize, 0, 0, flags as usize, 0, 0],
        )?;
        Ok(UnixStream {
            file: File::from_raw(fd as i32),
        })
    }
}

/// A connected stream socket.
pub struct UnixStream {
    pub file: File,
}

impl UnixStream {
    pub fn connect(path: &str) -> SysResult<UnixStream> {
        let fd = sc(
            nr::SOCKET,
            [
                AF_UNIX as usize,
                (SOCK_STREAM | SOCK_CLOEXEC) as usize,
                0,
                0,
                0,
                0,
            ],
        )?;
        let file = File::from_raw(fd as i32);
        let (a, len) = addr(path)?;
        sc(nr::CONNECT, [fd, &a as *const _ as usize, len, 0, 0, 0])?;
        Ok(UnixStream { file })
    }

    /// Two connected sockets.
    pub fn pair() -> SysResult<(UnixStream, UnixStream)> {
        let mut sv = [0i32; 2];
        sc(
            nr::SOCKETPAIR,
            [
                AF_UNIX as usize,
                (SOCK_STREAM | SOCK_CLOEXEC) as usize,
                0,
                sv.as_mut_ptr() as usize,
                0,
                0,
            ],
        )?;
        Ok((
            UnixStream {
                file: File::from_raw(sv[0]),
            },
            UnixStream {
                file: File::from_raw(sv[1]),
            },
        ))
    }

    pub fn fd(&self) -> i32 {
        self.file.fd()
    }

    pub fn set_nonblocking(&self, on: bool) -> SysResult<()> {
        let v = if on {
            abi::fcntl::O_NONBLOCK as usize
        } else {
            0
        };
        crate::sys::fcntl(self.fd(), abi::fcntl::F_SETFL, v).map(|_| ())
    }

    /// Sends bytes plus descriptors (duplicated into the receiver).
    pub fn send(&self, data: &[u8], fds: &[i32]) -> SysResult<usize> {
        let iov = IoVec {
            base: data.as_ptr() as usize,
            len: data.len(),
        };
        let mut control = [0u8; 12 + 4 * MAX_FDS];
        let mut msg = MsgHdr {
            iov: &iov as *const IoVec as usize,
            iovlen: 1,
            ..Default::default()
        };
        if !fds.is_empty() {
            let h = CmsgHdr {
                len: 12 + 4 * fds.len(),
                level: SOL_SOCKET,
                kind: SCM_RIGHTS,
            };
            control[0..4].copy_from_slice(&(h.len as u32).to_le_bytes());
            control[4..8].copy_from_slice(&h.level.to_le_bytes());
            control[8..12].copy_from_slice(&h.kind.to_le_bytes());
            for (i, fd) in fds.iter().enumerate() {
                control[12 + 4 * i..16 + 4 * i].copy_from_slice(&fd.to_le_bytes());
            }
            msg.control = control.as_ptr() as usize;
            msg.controllen = h.len;
        }
        sc(
            nr::SENDMSG,
            [
                self.fd() as usize,
                &msg as *const MsgHdr as usize,
                0,
                0,
                0,
                0,
            ],
        )
    }

    /// Sends all of `data` (descriptors go with the first part).
    pub fn send_all(&self, data: &[u8], fds: &[i32]) -> SysResult<()> {
        let mut done = self.send(data, fds)?;
        while done < data.len() {
            done += self.send(&data[done..], &[])?;
        }
        Ok(())
    }

    /// Receives bytes and any descriptors sent with them (as owned files).
    pub fn recv(&self, buf: &mut [u8]) -> SysResult<(usize, Vec<File>)> {
        let iov = IoVec {
            base: buf.as_mut_ptr() as usize,
            len: buf.len(),
        };
        let mut control = [0u8; 12 + 4 * MAX_FDS];
        let mut msg = MsgHdr {
            iov: &iov as *const IoVec as usize,
            iovlen: 1,
            control: control.as_mut_ptr() as usize,
            controllen: control.len(),
            ..Default::default()
        };
        let n = sc(
            nr::RECVMSG,
            [
                self.fd() as usize,
                &mut msg as *mut MsgHdr as usize,
                MSG_CMSG_CLOEXEC as usize,
                0,
                0,
                0,
            ],
        )?;
        let mut files = Vec::new();
        if msg.controllen >= 12 {
            let len = u32::from_le_bytes(control[0..4].try_into().unwrap()) as usize;
            let k = (len.min(msg.controllen) - 12) / 4;
            for i in 0..k {
                let fd = i32::from_le_bytes(control[12 + 4 * i..16 + 4 * i].try_into().unwrap());
                files.push(File::from_raw(fd));
            }
        }
        Ok((n, files))
    }
}

/// A shared memory buffer: a memfd mapped read/write.
pub struct SharedMem {
    pub file: File,
    ptr: *mut u8,
    pub len: usize,
}

impl SharedMem {
    /// Creates a zeroed buffer of `len` bytes.
    pub fn create(len: usize) -> SysResult<SharedMem> {
        let name = b"shm\0";
        let fd = sc(
            nr::MEMFD_CREATE,
            [
                name.as_ptr() as usize,
                abi::memfd::MFD_CLOEXEC as usize,
                0,
                0,
                0,
                0,
            ],
        )?;
        let file = File::from_raw(fd as i32);
        sys::ftruncate(file.fd(), len as u64)?;
        Self::map(file, len)
    }

    /// Maps `len` bytes of an existing memfd (e.g. one received from a peer).
    pub fn map(file: File, len: usize) -> SysResult<SharedMem> {
        use abi::mman::*;
        let ptr = sys::mmap(
            0,
            len.max(1),
            PROT_READ | PROT_WRITE,
            MAP_SHARED,
            file.fd(),
            0,
        )?;
        Ok(SharedMem {
            file,
            ptr: ptr as *mut u8,
            len,
        })
    }

    pub fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: the mapping covers `len` bytes and lives as long as self.
        unsafe { core::slice::from_raw_parts_mut(self.ptr, self.len) }
    }

    /// The buffer as 32-bit pixels.
    pub fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: page-aligned mapping of `len` bytes.
        unsafe { core::slice::from_raw_parts_mut(self.ptr as *mut u32, self.len / 4) }
    }

    pub fn pixels_ref(&self) -> &[u32] {
        // SAFETY: as above.
        unsafe { core::slice::from_raw_parts(self.ptr as *const u32, self.len / 4) }
    }
}

impl Drop for SharedMem {
    fn drop(&mut self) {
        let _ = sys::munmap(self.ptr as usize, self.len.max(1));
    }
}
