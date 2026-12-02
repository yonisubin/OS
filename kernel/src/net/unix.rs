//! Unix-domain sockets: stream connections (byte channels in both
//! directions, with file-descriptor passing) and datagrams.

use super::socket::{Received, SockAddr, Socket};
use crate::error::{Errno, KResult};
use crate::fs::{poll, vfs, File};
use crate::proc::signal;
use crate::sync::{SpinLock, WaitQueue};
use abi::net::*;
use abi::poll::*;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;

const CHAN_CAPACITY: usize = 64 * 1024;
const DGRAM_QUEUE: usize = 128;

/// One direction of a stream connection.
struct Chan {
    buf: VecDeque<u8>,
    /// Passed descriptors and the stream offset they travel with.
    rights: VecDeque<(u64, Vec<Arc<File>>)>,
    written: u64,
    read: u64,
    /// No more data will be written (writer closed or shut down).
    eof: bool,
    /// The reader is gone (writes fail with EPIPE).
    reader_gone: bool,
}

struct ChanShared {
    st: SpinLock<Chan>,
    wq: WaitQueue,
}

impl ChanShared {
    fn new() -> Arc<ChanShared> {
        Arc::new(ChanShared {
            st: SpinLock::new(Chan {
                buf: VecDeque::new(),
                rights: VecDeque::new(),
                written: 0,
                read: 0,
                eof: false,
                reader_gone: false,
            }),
            wq: WaitQueue::new(),
        })
    }

    fn wake(&self) {
        self.wq.wake_all();
        poll::notify();
    }
}

enum State {
    Unbound,
    Bound,
    Listening {
        backlog: VecDeque<(Arc<Socket>, Option<SockAddr>)>,
        max: usize,
    },
    Connected {
        rx: Arc<ChanShared>,
        tx: Arc<ChanShared>,
        peer: Option<SockAddr>,
    },
}

struct Dgram {
    from: Option<SockAddr>,
    data: Vec<u8>,
    rights: Vec<Arc<File>>,
}

pub struct UnixSocket {
    ty: u32,
    st: SpinLock<State>,
    name: SpinLock<Option<String>>,
    /// Woken for accept (listening) and datagram arrival.
    wq: WaitQueue,
    queue: SpinLock<VecDeque<Dgram>>,
    /// Default destination of a connected datagram socket.
    dgram_peer: SpinLock<Option<Weak<Socket>>>,
    shut_rd: SpinLock<bool>,
    /// Credentials (pid, euid, egid) of the peer of a connected stream
    /// socket, and of the process that listened, for SO_PEERCRED.
    peer_cred: SpinLock<Option<Cred>>,
    own_cred: SpinLock<Option<Cred>>,
}

/// Process credentials: (pid, uid, gid).
pub type Cred = (u32, u32, u32);

fn current_cred() -> Cred {
    let t = crate::proc::current();
    let i = t.inner.lock();
    (t.pid, i.euid, i.egid)
}

/// Bound names: canonical path or `@abstract` -> socket.
static NAMES: SpinLock<BTreeMap<String, Weak<Socket>>> = SpinLock::new(BTreeMap::new());

/// /proc/net/unix: bound sockets (`path type state`).
pub fn proc_list() -> String {
    let mut o = String::from("path type state\n");
    for (name, w) in NAMES.lock().iter() {
        let Some(s) = w.upgrade() else { continue };
        let ty = if s.ty == SOCK_STREAM {
            "STREAM"
        } else {
            "DGRAM"
        };
        let st = if s.is_listening() {
            "LISTEN"
        } else {
            "UNCONNECTED"
        };
        o.push_str(&alloc::format!("{name} {ty} {st}\n"));
    }
    o
}

fn key_of(addr: &SockAddr) -> KResult<String> {
    match addr {
        SockAddr::Unix(p) if p.starts_with('@') => Ok(p.clone()),
        SockAddr::Unix(p) if !p.is_empty() => Ok(crate::fs::vfs::absolute(p)),
        _ => Err(Errno::EINVAL),
    }
}

/// Finds the socket bound to `addr` (the file system node must exist).
fn lookup(addr: &SockAddr) -> KResult<Arc<Socket>> {
    let key = key_of(addr)?;
    if !key.starts_with('@') {
        let node = vfs::lookup(&key)?;
        if node.stat().mode & abi::mode::S_IFMT != abi::mode::S_IFSOCK {
            return Err(Errno::ECONNREFUSED);
        }
        crate::fs::vfs::check_access(&node.stat(), crate::fs::vfs::MAY_WRITE)?;
    }
    NAMES
        .lock()
        .get(&key)
        .and_then(Weak::upgrade)
        .ok_or(Errno::ECONNREFUSED)
}

fn wait_on(
    wq: &WaitQueue,
    nonblock: bool,
    timeout: u64,
    mut ready: impl FnMut() -> bool,
) -> KResult<()> {
    if ready() {
        return Ok(());
    }
    if nonblock {
        return Err(Errno::EAGAIN);
    }
    if timeout == 0 {
        if wq.wait_until_or(&mut ready, signal::has_pending) {
            return Ok(());
        }
        return Err(Errno::EINTR);
    }
    // With a timeout: wait on the tick queue as well.
    let deadline = crate::timer::ticks() + timeout;
    loop {
        if ready() {
            return Ok(());
        }
        if signal::has_pending() {
            return Err(Errno::EINTR);
        }
        if crate::timer::ticks() >= deadline {
            return Err(Errno::EAGAIN);
        }
        crate::timer::sleep_ticks(1);
    }
}

impl UnixSocket {
    pub fn new(ty: u32) -> UnixSocket {
        UnixSocket {
            ty,
            st: SpinLock::new(State::Unbound),
            name: SpinLock::new(None),
            wq: WaitQueue::new(),
            queue: SpinLock::new(VecDeque::new()),
            dgram_peer: SpinLock::new(None),
            shut_rd: SpinLock::new(false),
            peer_cred: SpinLock::new(None),
            own_cred: SpinLock::new(None),
        }
    }

    fn me(sock: &Socket) -> &UnixSocket {
        match &sock.proto {
            super::socket::Proto::Unix(u) => u,
            super::socket::Proto::Inet(_) => unreachable!("not a unix socket"),
        }
    }

    pub fn bind(&self, sock: &Arc<Socket>, addr: SockAddr) -> KResult<()> {
        if self.name.lock().is_some() {
            return Err(Errno::EINVAL);
        }
        let key = key_of(&addr)?;
        if !key.starts_with('@') {
            // Create the socket node in the file system.
            let (dir, _, name) = vfs::resolve_parent(&key)?;
            vfs::check_access(&dir.stat(), vfs::MAY_WRITE | vfs::MAY_EXEC)?;
            let (uid, gid, umask) = {
                let t = crate::proc::current();
                let i = t.inner.lock();
                (i.euid, i.egid, i.umask)
            };
            match dir.create(&name, abi::mode::S_IFSOCK | (0o777 & !umask), 0, uid, gid) {
                Ok(_) => {}
                Err(e) if e == Errno::EEXIST => return Err(Errno::EADDRINUSE),
                Err(e) => return Err(e),
            }
        }
        let mut names = NAMES.lock();
        if names.get(&key).and_then(Weak::upgrade).is_some() {
            return Err(Errno::EADDRINUSE);
        }
        names.insert(key.clone(), Arc::downgrade(sock));
        drop(names);
        *self.name.lock() = Some(key);
        let mut st = self.st.lock();
        if matches!(*st, State::Unbound) {
            *st = State::Bound;
        }
        Ok(())
    }

    pub fn listen(&self, backlog: usize) -> KResult<()> {
        if self.ty != SOCK_STREAM {
            return Err(Errno::EOPNOTSUPP);
        }
        let mut st = self.st.lock();
        match &mut *st {
            State::Bound => {
                *self.own_cred.lock() = Some(current_cred());
                *st = State::Listening {
                    backlog: VecDeque::new(),
                    max: backlog.clamp(1, 128),
                };
                Ok(())
            }
            State::Listening { max, .. } => {
                *max = backlog.clamp(1, 128);
                Ok(())
            }
            State::Unbound => Err(Errno::EINVAL),
            State::Connected { .. } => Err(Errno::EISCONN),
        }
    }

    /// SO_PEERCRED: who is at the other end of a stream connection.
    pub fn peer_cred(&self) -> Option<Cred> {
        *self.peer_cred.lock()
    }

    pub fn is_listening(&self) -> bool {
        matches!(*self.st.lock(), State::Listening { .. })
    }

    pub fn accept(&self, nonblock: bool) -> KResult<(Arc<Socket>, Option<SockAddr>)> {
        if !self.is_listening() {
            return Err(Errno::EINVAL);
        }
        let mut got = None;
        wait_on(&self.wq, nonblock, 0, || {
            if let State::Listening { backlog, .. } = &mut *self.st.lock() {
                got = backlog.pop_front();
            }
            got.is_some()
        })?;
        Ok(got.unwrap())
    }

    pub fn connect(&self, sock: &Arc<Socket>, addr: SockAddr, _nonblock: bool) -> KResult<()> {
        let target = lookup(&addr)?;
        let other = Self::me(&target);
        if self.ty == SOCK_DGRAM {
            if other.ty != SOCK_DGRAM {
                return Err(Errno::EPROTOTYPE);
            }
            *self.dgram_peer.lock() = Some(Arc::downgrade(&target));
            return Ok(());
        }
        if other.ty != SOCK_STREAM {
            return Err(Errno::EPROTOTYPE);
        }
        if matches!(*self.st.lock(), State::Connected { .. }) {
            return Err(Errno::EISCONN);
        }
        let (a2b, b2a) = (ChanShared::new(), ChanShared::new());
        let my_name = self.name.lock().clone().map(SockAddr::Unix);
        let server = Socket::new(
            AF_UNIX,
            SOCK_STREAM,
            super::socket::Proto::Unix(UnixSocket::new(SOCK_STREAM)),
        );
        {
            let s = Self::me(&server);
            *s.st.lock() = State::Connected {
                rx: a2b.clone(),
                tx: b2a.clone(),
                peer: my_name.clone(),
            };
            *s.name.lock() = other.name.lock().clone();
            *s.peer_cred.lock() = Some(current_cred());
        }
        {
            let mut st = other.st.lock();
            let State::Listening { backlog, max } = &mut *st else {
                return Err(Errno::ECONNREFUSED);
            };
            if backlog.len() >= *max {
                return Err(Errno::ECONNREFUSED);
            }
            backlog.push_back((server, my_name));
        }
        other.wq.wake_all();
        poll::notify();
        *self.st.lock() = State::Connected {
            rx: b2a,
            tx: a2b,
            peer: Some(addr),
        };
        *self.peer_cred.lock() = *other.own_cred.lock();
        let _ = sock;
        Ok(())
    }

    /// Connects two new sockets to each other (`socketpair`).
    pub fn pair(ty: u32) -> (Arc<Socket>, Arc<Socket>) {
        let a = Socket::new(AF_UNIX, ty, super::socket::Proto::Unix(UnixSocket::new(ty)));
        let b = Socket::new(AF_UNIX, ty, super::socket::Proto::Unix(UnixSocket::new(ty)));
        if ty == SOCK_STREAM {
            let (x, y) = (ChanShared::new(), ChanShared::new());
            *Self::me(&a).st.lock() = State::Connected {
                rx: x.clone(),
                tx: y.clone(),
                peer: None,
            };
            *Self::me(&b).st.lock() = State::Connected {
                rx: y,
                tx: x,
                peer: None,
            };
            *Self::me(&a).peer_cred.lock() = Some(current_cred());
            *Self::me(&b).peer_cred.lock() = Some(current_cred());
        } else {
            *Self::me(&a).dgram_peer.lock() = Some(Arc::downgrade(&b));
            *Self::me(&b).dgram_peer.lock() = Some(Arc::downgrade(&a));
        }
        (a, b)
    }

    pub fn send(
        &self,
        _sock: &Socket,
        data: &[u8],
        rights: Vec<Arc<File>>,
        to: Option<SockAddr>,
        flags: u32,
    ) -> KResult<usize> {
        let nonblock = flags & MSG_DONTWAIT != 0;
        if self.ty == SOCK_DGRAM {
            let target = match to {
                Some(a) => lookup(&a)?,
                None => self
                    .dgram_peer
                    .lock()
                    .as_ref()
                    .and_then(Weak::upgrade)
                    .ok_or(Errno::ENOTCONN)?,
            };
            let other = Self::me(&target);
            if data.len() > CHAN_CAPACITY {
                return Err(Errno::EMSGSIZE);
            }
            let from = self.name.lock().clone().map(SockAddr::Unix);
            wait_on(&other.wq, nonblock, 0, || {
                other.queue.lock().len() < DGRAM_QUEUE
            })?;
            other.queue.lock().push_back(Dgram {
                from,
                data: data.to_vec(),
                rights,
            });
            other.wq.wake_all();
            poll::notify();
            return Ok(data.len());
        }
        if to.is_some() {
            return Err(Errno::EISCONN);
        }
        let tx = match &*self.st.lock() {
            State::Connected { tx, .. } => tx.clone(),
            _ => return Err(Errno::ENOTCONN),
        };
        let mut sent = 0;
        let mut rights = Some(rights);
        while sent < data.len() || (data.is_empty() && sent == 0) {
            let mut err = None;
            let r = wait_on(&tx.wq, nonblock && sent == 0, 0, || {
                let c = tx.st.lock();
                if c.reader_gone || c.eof {
                    err = Some(Errno::EPIPE);
                    return true;
                }
                c.buf.len() < CHAN_CAPACITY
            });
            if let Err(e) = r {
                if sent > 0 {
                    break;
                }
                return Err(e);
            }
            if let Some(e) = err {
                if sent > 0 {
                    break;
                }
                return Err(e);
            }
            let mut c = tx.st.lock();
            if let Some(r) = rights.take() {
                if !r.is_empty() {
                    let at = c.written;
                    c.rights.push_back((at, r));
                }
            }
            let n = (CHAN_CAPACITY - c.buf.len()).min(data.len() - sent);
            c.buf.extend(&data[sent..sent + n]);
            c.written += n as u64;
            sent += n;
            drop(c);
            tx.wake();
            if data.is_empty() || nonblock {
                break;
            }
        }
        Ok(sent)
    }

    pub fn recv(&self, buf: &mut [u8], flags: u32, timeout: u64) -> KResult<Received> {
        let nonblock = flags & MSG_DONTWAIT != 0;
        let peek = flags & MSG_PEEK != 0;
        if self.ty == SOCK_DGRAM {
            let mut msg = None;
            wait_on(&self.wq, nonblock, timeout, || {
                let mut q = self.queue.lock();
                msg = if peek {
                    q.front().map(|d| Dgram {
                        from: d.from.clone(),
                        data: d.data.clone(),
                        rights: Vec::new(),
                    })
                } else {
                    q.pop_front()
                };
                msg.is_some() || *self.shut_rd.lock()
            })?;
            let Some(d) = msg else {
                return Ok(Received {
                    len: 0,
                    from: None,
                    rights: Vec::new(),
                    truncated: false,
                });
            };
            self.wq.wake_all();
            poll::notify();
            let n = buf.len().min(d.data.len());
            buf[..n].copy_from_slice(&d.data[..n]);
            return Ok(Received {
                len: n,
                from: d.from,
                rights: d.rights,
                truncated: d.data.len() > n,
            });
        }
        let (rx, peer) = match &*self.st.lock() {
            State::Connected { rx, peer, .. } => (rx.clone(), peer.clone()),
            _ => return Err(Errno::ENOTCONN),
        };
        if buf.is_empty() {
            return Ok(Received {
                len: 0,
                from: peer,
                rights: Vec::new(),
                truncated: false,
            });
        }
        let waitall = flags & MSG_WAITALL != 0;
        let mut got = 0;
        let mut rights = Vec::new();
        loop {
            let shut = *self.shut_rd.lock();
            wait_on(&rx.wq, nonblock && got == 0, timeout, || {
                let c = rx.st.lock();
                !c.buf.is_empty() || c.eof || shut
            })?;
            let mut c = rx.st.lock();
            let n = (buf.len() - got).min(c.buf.len());
            if peek {
                for (i, b) in c.buf.iter().take(n).enumerate() {
                    buf[got + i] = *b;
                }
                return Ok(Received {
                    len: n,
                    from: peer,
                    rights,
                    truncated: false,
                });
            }
            for (i, b) in c.buf.drain(..n).enumerate() {
                buf[got + i] = b;
            }
            let end = c.read + n as u64;
            while c
                .rights
                .front()
                .is_some_and(|(off, _)| *off < end.max(c.read + 1))
            {
                let (_, r) = c.rights.pop_front().unwrap();
                rights.extend(r);
            }
            c.read = end;
            got += n;
            let eof = c.eof;
            drop(c);
            rx.wake();
            if !waitall || got == buf.len() || eof || n == 0 {
                break;
            }
        }
        Ok(Received {
            len: got,
            from: peer,
            rights,
            truncated: false,
        })
    }

    pub fn shutdown(&self, how: u32) -> KResult<()> {
        if how > SHUT_RDWR {
            return Err(Errno::EINVAL);
        }
        if how == SHUT_RD || how == SHUT_RDWR {
            *self.shut_rd.lock() = true;
        }
        if let State::Connected { tx, rx, .. } = &*self.st.lock() {
            if how == SHUT_WR || how == SHUT_RDWR {
                tx.st.lock().eof = true;
                tx.wake();
            }
            if how == SHUT_RD || how == SHUT_RDWR {
                rx.st.lock().reader_gone = true;
                rx.wake();
            }
            return Ok(());
        }
        if self.ty == SOCK_STREAM {
            return Err(Errno::ENOTCONN);
        }
        self.wq.wake_all();
        poll::notify();
        Ok(())
    }

    pub fn local_addr(&self) -> SockAddr {
        SockAddr::Unix(self.name.lock().clone().unwrap_or_default())
    }

    pub fn peer_addr(&self) -> KResult<SockAddr> {
        match &*self.st.lock() {
            State::Connected { peer, .. } => {
                Ok(peer.clone().unwrap_or(SockAddr::Unix(String::new())))
            }
            _ => {
                let p = self.dgram_peer.lock().as_ref().and_then(Weak::upgrade);
                match p {
                    Some(s) => Ok(Self::me(&s).local_addr()),
                    None => Err(Errno::ENOTCONN),
                }
            }
        }
    }

    pub fn poll(&self) -> u16 {
        let mut r = 0;
        match &*self.st.lock() {
            State::Listening { backlog, .. } => {
                if !backlog.is_empty() {
                    r |= POLLIN;
                }
            }
            State::Connected { rx, tx, .. } => {
                let c = rx.st.lock();
                if !c.buf.is_empty() || c.eof {
                    r |= POLLIN;
                }
                if c.eof {
                    r |= POLLHUP;
                }
                drop(c);
                let t = tx.st.lock();
                if t.reader_gone {
                    r |= POLLOUT | POLLERR;
                } else if t.buf.len() < CHAN_CAPACITY {
                    r |= POLLOUT;
                }
            }
            _ => {
                if self.ty == SOCK_DGRAM {
                    if !self.queue.lock().is_empty() {
                        r |= POLLIN;
                    }
                    r |= POLLOUT;
                }
            }
        }
        if *self.shut_rd.lock() {
            r |= POLLIN;
        }
        r
    }
}

impl Drop for UnixSocket {
    fn drop(&mut self) {
        if let State::Connected { rx, tx, .. } = &*self.st.lock() {
            tx.st.lock().eof = true;
            rx.st.lock().reader_gone = true;
            tx.wake();
            rx.wake();
        }
        if let Some(name) = self.name.lock().take() {
            let mut names = NAMES.lock();
            if names.get(&name).is_some_and(|w| w.upgrade().is_none()) {
                names.remove(&name);
            }
        }
    }
}
