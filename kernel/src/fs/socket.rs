//! Unix domain stream sockets with descriptor passing (`SCM_RIGHTS`).
//!
//! A connection is a pair of byte streams. Descriptors sent with data are
//! attached to the stream position of that data and handed to whoever
//! receives those bytes with `recvmsg`. Listening sockets are found by
//! path in a table (no file system node is created).

use super::file::File;
use super::vfs::{inode_any, Inode};
use crate::error::{Errno, KResult};
use crate::sync::{SpinLock, WaitQueue};
use abi::mode::S_IFSOCK;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;

/// Bytes buffered per direction.
const CAPACITY: usize = 64 * 1024;
const MAX_BACKLOG: usize = 64;

#[derive(Default)]
struct Stream {
    data: VecDeque<u8>,
    /// Descriptors attached at absolute stream positions.
    rights: VecDeque<(u64, Vec<Arc<File>>)>,
    read_pos: u64,
    write_pos: u64,
    /// No more data will be written (writer closed or shut down).
    write_closed: bool,
    /// Nobody will read (reader closed or shut down).
    read_closed: bool,
}

struct Pair {
    /// `dirs[s]` carries data written by side `s`.
    dirs: [SpinLock<Stream>; 2],
    wq: WaitQueue,
}

/// One end of a connection.
struct Endpoint {
    pair: Arc<Pair>,
    side: usize,
}

impl Endpoint {
    fn new_pair() -> (Endpoint, Endpoint) {
        let p = Arc::new(Pair {
            dirs: [
                SpinLock::new(Stream::default()),
                SpinLock::new(Stream::default()),
            ],
            wq: WaitQueue::new(),
        });
        (
            Endpoint {
                pair: p.clone(),
                side: 0,
            },
            Endpoint { pair: p, side: 1 },
        )
    }

    fn rx(&self) -> &SpinLock<Stream> {
        &self.pair.dirs[1 - self.side]
    }

    fn tx(&self) -> &SpinLock<Stream> {
        &self.pair.dirs[self.side]
    }

    fn wake(&self) {
        self.pair.wq.wake_all();
        super::poll::notify();
    }

    fn shutdown(&self, read: bool, write: bool) {
        if read {
            let mut r = self.rx().lock();
            r.read_closed = true;
            r.data.clear();
            r.rights.clear();
        }
        if write {
            self.tx().lock().write_closed = true;
        }
        self.wake();
    }

    fn send(&self, buf: &[u8], files: Vec<Arc<File>>, nonblock: bool) -> KResult<usize> {
        let mut files = Some(files).filter(|f| !f.is_empty());
        let mut written = 0;
        while written < buf.len() || files.is_some() {
            let mut err = None;
            let ok = self.pair.wq.wait_until_or(
                || {
                    let mut s = self.tx().lock();
                    if s.read_closed || s.write_closed {
                        err = Some(Errno::EPIPE);
                        return true;
                    }
                    let space = CAPACITY - s.data.len();
                    if space > 0 || buf.is_empty() {
                        if let Some(f) = files.take() {
                            let pos = s.write_pos;
                            s.rights.push_back((pos, f));
                        }
                        let n = space.min(buf.len() - written);
                        s.data.extend(&buf[written..written + n]);
                        s.write_pos += n as u64;
                        written += n;
                        return true;
                    }
                    if nonblock {
                        err = Some(Errno::EAGAIN);
                        return true;
                    }
                    false
                },
                crate::proc::signal::has_pending,
            );
            self.wake();
            if !ok {
                return if written > 0 {
                    Ok(written)
                } else {
                    Err(Errno::EINTR)
                };
            }
            if let Some(e) = err {
                if e == Errno::EPIPE {
                    let me = crate::proc::current();
                    crate::proc::signal::send(&me, abi::signal::SIGPIPE);
                }
                return if written > 0 { Ok(written) } else { Err(e) };
            }
            if buf.is_empty() {
                break;
            }
        }
        Ok(written)
    }

    fn recv(&self, buf: &mut [u8], nonblock: bool) -> KResult<(usize, Vec<Arc<File>>)> {
        let mut result = Ok((0, Vec::new()));
        let ok = self.pair.wq.wait_until_or(
            || {
                let mut s = self.rx().lock();
                if !s.data.is_empty() {
                    let n = buf.len().min(s.data.len());
                    for (i, x) in s.data.drain(..n).enumerate() {
                        buf[i] = x;
                    }
                    let end = s.read_pos + n as u64;
                    let mut files = Vec::new();
                    while s.rights.front().is_some_and(|(p, _)| *p < end) {
                        files.extend(s.rights.pop_front().unwrap().1);
                    }
                    s.read_pos = end;
                    result = Ok((n, files));
                    return true;
                }
                if s.write_closed || buf.is_empty() {
                    result = Ok((0, Vec::new()));
                    return true;
                }
                if nonblock {
                    result = Err(Errno::EAGAIN);
                    return true;
                }
                false
            },
            crate::proc::signal::has_pending,
        );
        if !ok {
            return Err(Errno::EINTR);
        }
        self.wake();
        result
    }

    fn poll(&self) -> u16 {
        use abi::poll::*;
        let mut r = 0;
        {
            let rx = self.rx().lock();
            if !rx.data.is_empty() {
                r |= POLLIN;
            }
            if rx.write_closed {
                r |= POLLIN | POLLHUP;
            }
        }
        let tx = self.tx().lock();
        if tx.read_closed {
            r |= POLLOUT | POLLERR;
        } else if tx.data.len() < CAPACITY {
            r |= POLLOUT;
        }
        r
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.shutdown(true, true);
    }
}

enum State {
    Unbound,
    Bound(String),
    Listening {
        path: String,
        backlog: VecDeque<Endpoint>,
    },
    Connected(Endpoint),
}

pub struct Socket {
    state: SpinLock<State>,
    accept_wq: WaitQueue,
    ino: u32,
}

static NEXT_INO: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(1);
/// Listening sockets by path.
static LISTENERS: SpinLock<Vec<(String, Weak<Socket>)>> = SpinLock::new(Vec::new());

impl Socket {
    fn with_state(state: State) -> Arc<Socket> {
        Arc::new(Socket {
            state: SpinLock::new(state),
            accept_wq: WaitQueue::new(),
            ino: NEXT_INO.fetch_add(1, core::sync::atomic::Ordering::Relaxed),
        })
    }

    pub fn new() -> Arc<Socket> {
        Self::with_state(State::Unbound)
    }

    /// Two connected sockets.
    pub fn pair() -> (Arc<Socket>, Arc<Socket>) {
        let (a, b) = Endpoint::new_pair();
        (
            Self::with_state(State::Connected(a)),
            Self::with_state(State::Connected(b)),
        )
    }

    fn bound_path(&self) -> Option<String> {
        match &*self.state.lock() {
            State::Bound(p) | State::Listening { path: p, .. } => Some(p.clone()),
            _ => None,
        }
    }

    pub fn bind(&self, path: String) -> KResult<()> {
        let mut l = LISTENERS.lock();
        l.retain(|(_, w)| w.strong_count() > 0);
        let taken = l.iter().any(|(p, _)| *p == path);
        let mut st = self.state.lock();
        if !matches!(*st, State::Unbound) {
            return Err(Errno::EINVAL);
        }
        if taken {
            return Err(Errno::EADDRINUSE);
        }
        *st = State::Bound(path);
        Ok(())
    }

    pub fn listen(self: &Arc<Self>) -> KResult<()> {
        let mut st = self.state.lock();
        match &*st {
            State::Listening { .. } => Ok(()),
            State::Bound(p) => {
                let path = p.clone();
                LISTENERS.lock().push((path.clone(), Arc::downgrade(self)));
                *st = State::Listening {
                    path,
                    backlog: VecDeque::new(),
                };
                Ok(())
            }
            _ => Err(Errno::EINVAL),
        }
    }

    pub fn connect(&self, path: &str) -> KResult<()> {
        match &*self.state.lock() {
            State::Connected(_) => return Err(Errno::EISCONN),
            State::Listening { .. } => return Err(Errno::EINVAL),
            _ => {}
        }
        let server = LISTENERS
            .lock()
            .iter()
            .find(|(p, _)| p == path)
            .and_then(|(_, w)| w.upgrade())
            .ok_or(Errno::ECONNREFUSED)?;
        let (mine, theirs) = Endpoint::new_pair();
        {
            let mut st = server.state.lock();
            match &mut *st {
                State::Listening { backlog, .. } if backlog.len() < MAX_BACKLOG => {
                    backlog.push_back(theirs)
                }
                _ => return Err(Errno::ECONNREFUSED),
            }
        }
        server.accept_wq.wake_all();
        super::poll::notify();
        *self.state.lock() = State::Connected(mine);
        Ok(())
    }

    pub fn accept(&self, nonblock: bool) -> KResult<Arc<Socket>> {
        let mut result = Err(Errno::EAGAIN);
        let ok = self.accept_wq.wait_until_or(
            || {
                let mut st = self.state.lock();
                match &mut *st {
                    State::Listening { backlog, .. } => {
                        if let Some(e) = backlog.pop_front() {
                            result = Ok(e);
                            true
                        } else if nonblock {
                            result = Err(Errno::EAGAIN);
                            true
                        } else {
                            false
                        }
                    }
                    _ => {
                        result = Err(Errno::EINVAL);
                        true
                    }
                }
            },
            crate::proc::signal::has_pending,
        );
        if !ok {
            return Err(Errno::EINTR);
        }
        Ok(Self::with_state(State::Connected(result?)))
    }

    fn with_endpoint<R>(&self, f: impl FnOnce(&Endpoint) -> KResult<R>) -> KResult<R> {
        // The endpoint lives as long as the socket; we hold an Arc to the
        // socket through the open file while using it, so take a raw view
        // without keeping the state lock across blocking calls.
        let ep = match &*self.state.lock() {
            State::Connected(e) => e as *const Endpoint,
            _ => return Err(Errno::ENOTCONN),
        };
        // SAFETY: a Connected state never changes, so the endpoint stays
        // valid while `self` is alive.
        f(unsafe { &*ep })
    }

    pub fn send(&self, buf: &[u8], files: Vec<Arc<File>>, nonblock: bool) -> KResult<usize> {
        self.with_endpoint(|e| e.send(buf, files, nonblock))
    }

    pub fn recv(&self, buf: &mut [u8], nonblock: bool) -> KResult<(usize, Vec<Arc<File>>)> {
        self.with_endpoint(|e| e.recv(buf, nonblock))
    }

    pub fn shutdown(&self, how: u32) -> KResult<()> {
        use abi::socket::*;
        self.with_endpoint(|e| {
            e.shutdown(
                how == SHUT_RD || how == SHUT_RDWR,
                how == SHUT_WR || how == SHUT_RDWR,
            );
            Ok(())
        })
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        if self.bound_path().is_some() {
            LISTENERS.lock().retain(|(_, w)| w.strong_count() > 0);
        }
    }
}

impl Inode for Socket {
    fn stat(&self) -> abi::Stat {
        abi::Stat {
            mode: S_IFSOCK | 0o777,
            ino: self.ino,
            nlink: 1,
            blksize: 4096,
            ..Default::default()
        }
    }

    fn read_at(&self, _: u64, buf: &mut [u8], flags: u32) -> KResult<usize> {
        // Descriptors sent along with the bytes are discarded by read().
        Ok(self.recv(buf, flags & abi::fcntl::O_NONBLOCK != 0)?.0)
    }

    fn write_at(&self, _: u64, buf: &[u8], flags: u32) -> KResult<usize> {
        self.send(buf, Vec::new(), flags & abi::fcntl::O_NONBLOCK != 0)
    }

    fn poll(&self) -> u16 {
        match &*self.state.lock() {
            State::Connected(e) => e.poll(),
            State::Listening { backlog, .. } if !backlog.is_empty() => abi::poll::POLLIN,
            _ => 0,
        }
    }

    inode_any!();
}
