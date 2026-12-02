//! Sockets as files: a `Socket` is an inode whose operations dispatch to a
//! protocol implementation.

use super::inet::InetSocket;
use super::unix::UnixSocket;
use crate::error::{Errno, KResult};
use crate::fs::vfs::{inode_any, Inode};
use crate::fs::File;
use crate::sync::SpinLock;
use abi::net::*;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

/// A socket address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SockAddr {
    /// Unix: a path, `@name` for the abstract namespace, or empty
    /// (unnamed).
    Unix(String),
    /// IPv4 address and port.
    Inet([u8; 4], u16),
}

/// A received message.
pub struct Received {
    pub len: usize,
    pub from: Option<SockAddr>,
    pub rights: Vec<Arc<File>>,
    pub truncated: bool,
}

pub enum Proto {
    Unix(UnixSocket),
    Inet(InetSocket),
}

/// Socket options common to all protocols.
#[derive(Default, Clone, Copy)]
pub struct Opts {
    pub reuse_addr: bool,
    pub broadcast: bool,
    pub keepalive: bool,
    pub nodelay: bool,
    /// Receive/send timeouts in ticks (0 = none).
    pub rcv_timeout: u64,
    pub snd_timeout: u64,
}

pub struct Socket {
    pub ino: u32,
    pub domain: u16,
    pub ty: u32,
    pub proto: Proto,
    pub opts: SpinLock<Opts>,
}

static NEXT_INO: AtomicU32 = AtomicU32::new(0x6000_0000);

pub fn next_ino() -> u32 {
    NEXT_INO.fetch_add(1, Ordering::Relaxed)
}

impl Socket {
    pub fn new(domain: u16, ty: u32, proto: Proto) -> Arc<Socket> {
        Arc::new(Socket {
            ino: next_ino(),
            domain,
            ty,
            proto,
            opts: SpinLock::new(Opts::default()),
        })
    }

    /// Creates a socket for `socket(2)`.
    pub fn create(domain: u16, ty: u32, protocol: u32) -> KResult<Arc<Socket>> {
        match domain {
            AF_UNIX => {
                if ty != SOCK_STREAM && ty != SOCK_DGRAM {
                    return Err(Errno::EPROTOTYPE);
                }
                if protocol != 0 {
                    return Err(Errno::EPROTONOSUPPORT);
                }
                Ok(Socket::new(domain, ty, Proto::Unix(UnixSocket::new(ty))))
            }
            AF_INET => Ok(Socket::new(
                domain,
                ty,
                Proto::Inet(InetSocket::new(ty, protocol)?),
            )),
            _ => Err(Errno::EAFNOSUPPORT),
        }
    }

    pub fn bind(self: &Arc<Self>, addr: SockAddr) -> KResult<()> {
        match &self.proto {
            Proto::Unix(u) => u.bind(self, addr),
            Proto::Inet(i) => i.bind(addr, &self.opts.lock()),
        }
    }

    pub fn listen(self: &Arc<Self>, backlog: usize) -> KResult<()> {
        match &self.proto {
            Proto::Unix(u) => u.listen(backlog),
            Proto::Inet(i) => i.listen(backlog),
        }
    }

    pub fn accept(self: &Arc<Self>, nonblock: bool) -> KResult<(Arc<Socket>, Option<SockAddr>)> {
        match &self.proto {
            Proto::Unix(u) => u.accept(nonblock),
            Proto::Inet(i) => {
                // Accepted sockets inherit the listener's options.
                let (sock, peer) = i.accept(nonblock, self.timeout(true))?;
                let o = *self.opts.lock();
                *sock.opts.lock() = o;
                sock.apply_opts(&o);
                Ok((sock, peer))
            }
        }
    }

    pub fn connect(self: &Arc<Self>, addr: SockAddr, nonblock: bool) -> KResult<()> {
        match &self.proto {
            Proto::Unix(u) => u.connect(self, addr, nonblock),
            Proto::Inet(i) => {
                let r = i.connect(addr, nonblock, self.timeout(false));
                i.apply_opts(&self.opts.lock());
                r
            }
        }
    }

    pub fn send(
        &self,
        data: &[u8],
        rights: Vec<Arc<File>>,
        to: Option<SockAddr>,
        flags: u32,
    ) -> KResult<usize> {
        let r = match &self.proto {
            Proto::Unix(u) => u.send(self, data, rights, to, flags),
            Proto::Inet(i) => {
                let o = *self.opts.lock();
                i.send(data, to, flags & MSG_DONTWAIT != 0, o.snd_timeout, &o)
            }
        };
        if r == Err(Errno::EPIPE) && flags & MSG_NOSIGNAL == 0 {
            let me = crate::proc::current();
            crate::proc::signal::send(&me, abi::signal::SIGPIPE);
        }
        r
    }

    pub fn recv(&self, buf: &mut [u8], flags: u32) -> KResult<Received> {
        match &self.proto {
            Proto::Unix(u) => u.recv(buf, flags, self.timeout(true)),
            Proto::Inet(i) => i.recv(buf, flags, flags & MSG_DONTWAIT != 0, self.timeout(true)),
        }
    }

    pub fn shutdown(&self, how: u32) -> KResult<()> {
        match &self.proto {
            Proto::Unix(u) => u.shutdown(how),
            Proto::Inet(i) => i.shutdown(how),
        }
    }

    pub fn local_addr(&self) -> SockAddr {
        match &self.proto {
            Proto::Unix(u) => u.local_addr(),
            Proto::Inet(i) => i.local_addr(),
        }
    }

    pub fn peer_addr(&self) -> KResult<SockAddr> {
        match &self.proto {
            Proto::Unix(u) => u.peer_addr(),
            Proto::Inet(i) => i.peer_addr(),
        }
    }

    /// Pending error for SO_ERROR (cleared when read).
    pub fn take_error(&self) -> i32 {
        match &self.proto {
            Proto::Unix(_) => 0,
            Proto::Inet(i) => i.take_error(),
        }
    }

    /// Passes changed options on to the protocol.
    pub fn apply_opts(&self, o: &Opts) {
        if let Proto::Inet(i) = &self.proto {
            i.apply_opts(o);
        }
    }

    /// SO_BINDTODEVICE: sends and receives through one interface only
    /// (empty name: any).
    pub fn bind_device(&self, dev: &str) -> KResult<()> {
        match &self.proto {
            Proto::Unix(_) => Err(Errno::ENOPROTOOPT),
            Proto::Inet(i) => i.bind_device(dev),
        }
    }

    pub fn is_listening(&self) -> bool {
        match &self.proto {
            Proto::Unix(u) => u.is_listening(),
            Proto::Inet(i) => i.is_listening(),
        }
    }

    fn timeout(&self, recv: bool) -> u64 {
        let o = self.opts.lock();
        if recv {
            o.rcv_timeout
        } else {
            o.snd_timeout
        }
    }
}

impl Inode for Socket {
    fn stat(&self) -> abi::Stat {
        abi::Stat {
            mode: abi::mode::S_IFSOCK | 0o777,
            ino: self.ino,
            nlink: 1,
            blksize: 4096,
            ..Default::default()
        }
    }

    fn read_at(&self, _: u64, buf: &mut [u8], flags: u32) -> KResult<usize> {
        let f = if flags & abi::fcntl::O_NONBLOCK != 0 {
            MSG_DONTWAIT
        } else {
            0
        };
        self.recv(buf, f).map(|r| r.len)
    }

    fn write_at(&self, _: u64, buf: &[u8], flags: u32) -> KResult<usize> {
        let f = if flags & abi::fcntl::O_NONBLOCK != 0 {
            MSG_DONTWAIT
        } else {
            0
        };
        self.send(buf, Vec::new(), None, f)
    }

    fn ioctl(&self, req: u32, arg: usize) -> KResult<usize> {
        super::inet::ioctl(req, arg)
    }

    fn poll(&self) -> u16 {
        match &self.proto {
            Proto::Unix(u) => u.poll(),
            Proto::Inet(i) => i.poll(),
        }
    }

    inode_any!();
}

/// Returns the socket behind a file, or ENOTSOCK.
pub fn of_file(f: &Arc<File>) -> KResult<Arc<Socket>> {
    f.inode
        .clone()
        .as_any_arc()
        .downcast::<Socket>()
        .map_err(|_| Errno::ENOTSOCK)
}
