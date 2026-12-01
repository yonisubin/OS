//! Unix stream sockets for the window system, on top of `ulib::net`:
//! owned descriptors, non-blocking mode and descriptor passing.

use alloc::vec::Vec;
use ulib::fs::File;
use ulib::net::{self, Addr};
use ulib::sys::{self, SysResult};

const SOCK_FLAGS: u32 = abi::net::SOCK_STREAM | abi::net::SOCK_CLOEXEC;

fn set_cloexec(fd: i32) {
    let _ = sys::fcntl(fd, abi::fcntl::F_SETFD, abi::fcntl::FD_CLOEXEC as usize);
}

/// A listening socket.
pub struct UnixListener {
    pub file: File,
}

impl UnixListener {
    /// Listens on `path`, replacing a stale socket file left behind.
    pub fn bind(path: &str) -> SysResult<UnixListener> {
        let fd = net::socket(abi::net::AF_UNIX, SOCK_FLAGS, 0)?;
        let file = File::from_raw(fd);
        let addr = Addr::Unix(path.into());
        if let Err(e) = net::bind(fd, &addr) {
            if e.0 != abi::errno::EADDRINUSE {
                return Err(e);
            }
            // Someone listening? Then it really is in use.
            if UnixStream::connect(path).is_ok() {
                return Err(e);
            }
            let _ = ulib::fs::remove_file(path);
            net::bind(fd, &addr)?;
        }
        net::listen(fd, 16)?;
        Ok(UnixListener { file })
    }

    pub fn fd(&self) -> i32 {
        self.file.fd()
    }

    /// Accepts a connection (`nonblock`: return EAGAIN instead of waiting).
    pub fn accept(&self, nonblock: bool) -> SysResult<UnixStream> {
        let fl = if nonblock {
            abi::fcntl::O_NONBLOCK as usize
        } else {
            0
        };
        sys::fcntl(self.fd(), abi::fcntl::F_SETFL, fl)?;
        let (fd, _) = net::accept(self.fd(), abi::net::SOCK_CLOEXEC)?;
        Ok(UnixStream {
            file: File::from_raw(fd),
        })
    }
}

/// A connected stream socket.
pub struct UnixStream {
    pub file: File,
}

impl UnixStream {
    pub fn connect(path: &str) -> SysResult<UnixStream> {
        let fd = net::socket(abi::net::AF_UNIX, SOCK_FLAGS, 0)?;
        let file = File::from_raw(fd);
        net::connect(fd, &Addr::Unix(path.into()))?;
        Ok(UnixStream { file })
    }

    /// Two connected sockets.
    pub fn pair() -> SysResult<(UnixStream, UnixStream)> {
        let [a, b] = net::socketpair(abi::net::AF_UNIX, SOCK_FLAGS)?;
        Ok((
            UnixStream {
                file: File::from_raw(a),
            },
            UnixStream {
                file: File::from_raw(b),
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
        sys::fcntl(self.fd(), abi::fcntl::F_SETFL, v).map(|_| ())
    }

    /// Sends bytes plus descriptors (duplicated into the receiver).
    pub fn send(&self, data: &[u8], fds: &[i32]) -> SysResult<usize> {
        net::send_fds(self.fd(), data, fds)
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
        let (n, fds) = net::recv_fds(self.fd(), buf, 16)?;
        Ok((
            n,
            fds.into_iter()
                .map(|fd| {
                    set_cloexec(fd);
                    File::from_raw(fd)
                })
                .collect(),
        ))
    }
}
