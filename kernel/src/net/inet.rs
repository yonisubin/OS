//! Internet sockets (ICMP echo, UDP, TCP) on top of the `net` crate's
//! protocol stack, plus the network devices that feed it.
//!
//! The stack lives behind one lock. Every socket operation runs through
//! `with`, which afterwards delivers loopback traffic, hands queued frames
//! to the devices and wakes waiters when the stack reports a change. The
//! `netd` kernel thread polls the devices and runs the protocol timers on
//! every tick.

use super::socket::{Opts, Proto, Received, SockAddr, Socket};
use crate::drivers::virtio::net::VirtioNet;
use crate::error::{Errno, KResult};
use crate::fs::poll;
use crate::proc::signal;
use crate::sync::{SpinLock, WaitQueue};
use abi::net::*;
use abi::poll::*;
use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};
use net::tcp::State;
use net::{Error, Ip, Route, Stack};

static STACK: SpinLock<Option<Stack>> = SpinLock::new(None);
/// Woken whenever the stack's state changes.
static WQ: WaitQueue = WaitQueue::new();
/// Network devices: (interface index, device).
static DEVS: SpinLock<Vec<(usize, Arc<VirtioNet>)>> = SpinLock::new(Vec::new());
/// Frames a device had no room for yet.
static TX_BACKLOG: SpinLock<VecDeque<(usize, Vec<u8>)>> = SpinLock::new(VecDeque::new());
const TX_BACKLOG_MAX: usize = 512;

/// Wakes `netd`: device interrupts and timer ticks.
static NETD_WQ: WaitQueue = WaitQueue::new();
static KICK: AtomicBool = AtomicBool::new(false);

const ANY: Ip = [0; 4];

/// Interrupt handler for network devices.
pub fn interrupt() {
    for (_, d) in DEVS.lock().iter() {
        d.ack_interrupt();
    }
    KICK.store(true, Ordering::Relaxed);
    NETD_WQ.wake_all();
}

/// Called on every timer tick.
pub fn on_tick() {
    KICK.store(true, Ordering::Relaxed);
    NETD_WQ.wake_all();
}

fn now_ms() -> u64 {
    crate::timer::ticks() * (1000 / crate::timer::HZ)
}

/// Runs `f` on the stack, then flushes its output and wakes waiters.
pub fn with<R>(f: impl FnOnce(&mut Stack) -> R) -> R {
    let (r, changed, frames) = {
        let mut g = STACK.lock();
        let s = g.get_or_insert_with(Stack::new);
        let before = s.events;
        s.now = now_ms();
        let r = f(s);
        if s.has_loopback() {
            s.poll(now_ms());
        }
        let frames: Vec<_> = s.tx.drain(..).collect();
        (r, s.events != before, frames)
    };
    transmit(frames);
    if changed {
        wake();
    }
    r
}

fn wake() {
    WQ.wake_all();
    poll::notify();
}

fn transmit(frames: Vec<(usize, Vec<u8>)>) {
    if frames.is_empty() && TX_BACKLOG.lock().is_empty() {
        return;
    }
    let devs = DEVS.lock().clone();
    let mut q = TX_BACKLOG.lock();
    q.extend(frames);
    while let Some((i, f)) = q.pop_front() {
        let Some((_, d)) = devs.iter().find(|(k, _)| *k == i) else {
            continue;
        };
        if !d.transmit(&f) {
            q.push_front((i, f));
            break;
        }
    }
    while q.len() > TX_BACKLOG_MAX {
        q.pop_front();
    }
}

/// Registers a probed network device as `eth<N>`.
pub fn add_device(dev: Arc<VirtioNet>) -> String {
    let mut devs = DEVS.lock();
    let name = format!("eth{}", devs.len());
    let mac = dev.mac;
    let idx = with(|s| s.add_iface(&name, mac, false));
    devs.push((idx, dev));
    name
}

/// The `netd` kernel thread: receives frames and runs protocol timers.
pub fn netd() {
    let mut last_arp = 0;
    loop {
        let devs = DEVS.lock().clone();
        let mut frames: Vec<(usize, Vec<u8>)> = Vec::new();
        for (i, d) in &devs {
            d.receive(|f| frames.push((*i, f.to_vec())));
        }
        let got = !frames.is_empty();
        with(|s| {
            for (i, f) in &frames {
                s.input(*i, f);
            }
            s.poll(now_ms());
            if s.now >= last_arp + 60_000 {
                last_arp = s.now;
                s.expire_arp();
            }
        });
        if got {
            poll::notify();
        }
        // Blocked socket calls re-check on every tick (timers, timeouts).
        WQ.wake_all();
        NETD_WQ.wait_until(|| KICK.swap(false, Ordering::Relaxed));
    }
}

fn errno(e: Error) -> Errno {
    match e {
        Error::AddrInUse => Errno::EADDRINUSE,
        Error::AddrNotAvail => Errno::EADDRNOTAVAIL,
        Error::NoRoute => Errno::ENETUNREACH,
        Error::MsgSize => Errno::EMSGSIZE,
        Error::NotConnected => Errno::ENOTCONN,
        Error::IsConnected => Errno::EISCONN,
        Error::Invalid => Errno::EINVAL,
        Error::WouldBlock => Errno::EAGAIN,
        Error::ConnRefused => Errno::ECONNREFUSED,
        Error::ConnReset => Errno::ECONNRESET,
        Error::TimedOut => Errno::ETIMEDOUT,
        Error::BadHandle => Errno::EBADF,
        Error::Closed => Errno::EPIPE,
    }
}

/// Blocks until `ready` returns true (it is re-checked on every stack
/// change), honouring non-blocking mode, a timeout in ticks and signals.
fn wait(nonblock: bool, timeout: u64, mut ready: impl FnMut() -> bool) -> KResult<()> {
    if ready() {
        return Ok(());
    }
    if nonblock {
        return Err(Errno::EAGAIN);
    }
    // `netd` wakes the queue on every tick, so deadlines are noticed.
    let deadline = (timeout > 0).then(|| crate::timer::ticks() + timeout);
    let mut timed_out = false;
    let woke = WQ.wait_until_or(&mut ready, || {
        if deadline.is_some_and(|d| crate::timer::ticks() >= d) {
            timed_out = true;
            return true;
        }
        signal::has_pending()
    });
    if woke {
        Ok(())
    } else if timed_out {
        Err(Errno::EAGAIN)
    } else {
        Err(Errno::EINTR)
    }
}

const P_ICMP: u8 = 1;
const P_TCP: u8 = 6;
const P_UDP: u8 = 17;

#[derive(Default)]
struct St {
    /// Stack handle (ICMP and UDP: from creation; TCP: once listening or
    /// connecting).
    h: Option<usize>,
    /// Address given to bind (TCP).
    local: Option<(Ip, u16)>,
    listening: bool,
    /// Default destination of an ICMP socket.
    peer: Option<Ip>,
    shut_rd: bool,
    shut_wr: bool,
}

pub struct InetSocket {
    proto: u8,
    st: SpinLock<St>,
}

impl InetSocket {
    /// Creates the protocol part of `socket(AF_INET, ty, protocol)`.
    pub fn new(ty: u32, protocol: u32) -> KResult<InetSocket> {
        let proto = match (ty, protocol) {
            (SOCK_STREAM, 0) | (SOCK_STREAM, IPPROTO_TCP) => P_TCP,
            (SOCK_DGRAM, 0) | (SOCK_DGRAM, IPPROTO_UDP) => P_UDP,
            (SOCK_DGRAM, IPPROTO_ICMP) => P_ICMP,
            (SOCK_STREAM, _) | (SOCK_DGRAM, _) => return Err(Errno::EPROTONOSUPPORT),
            _ => return Err(Errno::EPROTOTYPE),
        };
        let h = match proto {
            P_ICMP => Some(with(|s| s.icmp_open())),
            P_UDP => Some(with(|s| s.udp_open())),
            _ => None,
        };
        Ok(InetSocket {
            proto,
            st: SpinLock::new(St {
                h,
                ..Default::default()
            }),
        })
    }

    fn tcp_conn(h: usize) -> InetSocket {
        InetSocket {
            proto: P_TCP,
            st: SpinLock::new(St {
                h: Some(h),
                ..Default::default()
            }),
        }
    }

    fn handle(&self) -> Option<usize> {
        self.st.lock().h
    }

    pub fn bind(&self, addr: SockAddr, opts: &Opts) -> KResult<()> {
        let SockAddr::Inet(ip, port) = addr else {
            return Err(Errno::EAFNOSUPPORT);
        };
        // Ports below 1024 are reserved for root.
        if port != 0 && port < 1024 && crate::proc::current().inner.lock().euid != 0 {
            return Err(Errno::EACCES);
        }
        let mut st = self.st.lock();
        match self.proto {
            P_UDP => {
                let h = st.h.ok_or(Errno::EBADF)?;
                let reuse = opts.reuse_addr;
                with(|s| {
                    if let Some(u) = s.udp.get_mut(h) {
                        u.reuse = reuse;
                    }
                    s.udp_bind(h, ip, port)
                })
                .map_err(errno)
            }
            P_TCP => {
                if st.h.is_some() || st.local.is_some() {
                    return Err(Errno::EINVAL);
                }
                let reuse = opts.reuse_addr;
                let port = with(|s| {
                    if ip != ANY && ip[0] != 127 && !s.ifaces.iter().any(|i| i.ip == Some(ip)) {
                        return Err(Errno::EADDRNOTAVAIL);
                    }
                    if port == 0 {
                        return Ok(s.ephemeral_port());
                    }
                    // Without SO_REUSEADDR a port in use (even in
                    // TIME_WAIT) cannot be bound again.
                    if s.tcp.port_in_use(port) {
                        let only_waiting = s
                            .tcp
                            .list()
                            .iter()
                            .filter(|c| c.0 .1 == port)
                            .all(|c| matches!(c.2, State::TimeWait | State::Closed));
                        if !(reuse && only_waiting) {
                            return Err(Errno::EADDRINUSE);
                        }
                    }
                    Ok(port)
                })?;
                st.local = Some((ip, port));
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub fn listen(&self, backlog: usize) -> KResult<()> {
        if self.proto != P_TCP {
            return Err(Errno::EOPNOTSUPP);
        }
        let mut st = self.st.lock();
        if st.listening {
            return Ok(());
        }
        if st.h.is_some() {
            return Err(Errno::EINVAL);
        }
        let (ip, port) = match st.local {
            Some(l) => l,
            None => (ANY, with(|s| s.ephemeral_port())),
        };
        let h = with(|s| s.tcp_listen(ip, port, backlog.clamp(1, 128))).map_err(errno)?;
        st.h = Some(h);
        st.local = Some((ip, port));
        st.listening = true;
        Ok(())
    }

    pub fn accept(&self, nonblock: bool, timeout: u64) -> KResult<(Arc<Socket>, Option<SockAddr>)> {
        let h = {
            let st = self.st.lock();
            if !st.listening {
                return Err(Errno::EINVAL);
            }
            st.h.ok_or(Errno::EINVAL)?
        };
        let mut got: Option<Result<usize, Error>> = None;
        wait(nonblock, timeout, || match with(|s| s.tcp_accept(h)) {
            Ok(Some(c)) => {
                got = Some(Ok(c));
                true
            }
            Ok(None) => false,
            Err(e) => {
                got = Some(Err(e));
                true
            }
        })?;
        let c = got.ok_or(Errno::EAGAIN)?.map_err(errno)?;
        let peer = with(|s| s.tcp.remote(c)).map(|(ip, p)| SockAddr::Inet(ip, p));
        let sock = Socket::new(AF_INET, SOCK_STREAM, Proto::Inet(InetSocket::tcp_conn(c)));
        Ok((sock, peer))
    }

    pub fn connect(&self, addr: SockAddr, nonblock: bool, timeout: u64) -> KResult<()> {
        let SockAddr::Inet(ip, port) = addr else {
            return Err(Errno::EAFNOSUPPORT);
        };
        match self.proto {
            P_ICMP => {
                self.st.lock().peer = Some(ip);
                Ok(())
            }
            P_UDP => {
                let h = self.handle().ok_or(Errno::EBADF)?;
                with(|s| s.udp_connect(h, ip, port)).map_err(errno)
            }
            _ => self.tcp_connect(ip, port, nonblock, timeout),
        }
    }

    fn tcp_connect(&self, ip: Ip, port: u16, nonblock: bool, timeout: u64) -> KResult<()> {
        let h = {
            let mut st = self.st.lock();
            if st.listening {
                return Err(Errno::EINVAL);
            }
            if let Some(h) = st.h {
                return match with(|s| s.tcp.state(h)) {
                    Some(State::SynSent) => Err(Errno::EALREADY),
                    _ => Err(Errno::EISCONN),
                };
            }
            if port == 0 {
                return Err(Errno::ECONNREFUSED);
            }
            let local = st.local;
            let h = with(|s| {
                let (lip, lport) = local.unwrap_or((ANY, 0));
                let lip = if lip == ANY {
                    s.source_for(ip).ok_or(Errno::ENETUNREACH)?
                } else {
                    lip
                };
                let lport = if lport == 0 {
                    s.ephemeral_port()
                } else {
                    lport
                };
                s.tcp_connect((lip, lport), (ip, port)).map_err(errno)
            })?;
            st.h = Some(h);
            h
        };
        if nonblock {
            return Err(Errno::EINPROGRESS);
        }
        wait(false, timeout, || {
            with(|s| !matches!(s.tcp.state(h), Some(State::SynSent | State::SynRcvd)))
        })?;
        with(|s| match s.tcp.state(h) {
            Some(State::Established | State::CloseWait) => Ok(()),
            _ => Err(s.tcp.take_error(h).map_or(Errno::ECONNREFUSED, errno)),
        })
    }

    pub fn send(
        &self,
        data: &[u8],
        to: Option<SockAddr>,
        nonblock: bool,
        timeout: u64,
        opts: &Opts,
    ) -> KResult<usize> {
        let to = match to {
            Some(SockAddr::Inet(ip, p)) => Some((ip, p)),
            Some(_) => return Err(Errno::EAFNOSUPPORT),
            None => None,
        };
        let (h, peer, shut_wr) = {
            let st = self.st.lock();
            (st.h, st.peer, st.shut_wr)
        };
        if shut_wr {
            return Err(Errno::EPIPE);
        }
        match self.proto {
            P_ICMP => {
                let h = h.ok_or(Errno::EBADF)?;
                let dst = to.map(|t| t.0).or(peer).ok_or(Errno::EDESTADDRREQ)?;
                with(|s| s.icmp_send(h, dst, data)).map_err(errno)
            }
            P_UDP => {
                let h = h.ok_or(Errno::EBADF)?;
                let bcast = opts.broadcast;
                with(|s| {
                    if let Some(u) = s.udp.get_mut(h) {
                        u.broadcast = bcast;
                    }
                    s.udp_send(h, to, data)
                })
                .map_err(|e| match e {
                    Error::NotConnected => Errno::EDESTADDRREQ,
                    e => errno(e),
                })
            }
            _ => {
                let h = h.ok_or(Errno::ENOTCONN)?;
                let nodelay = opts.nodelay;
                let mut off = 0;
                while off < data.len() {
                    let r = with(|s| {
                        s.tcp.set_nodelay(h, nodelay);
                        s.tcp_send(h, &data[off..])
                    });
                    match r {
                        Ok(n) if n > 0 => off += n,
                        Ok(_) | Err(Error::WouldBlock) => {
                            let w = wait(nonblock, timeout, || {
                                with(|s| {
                                    s.tcp.writable(h)
                                        || !matches!(
                                            s.tcp.state(h),
                                            Some(
                                                State::Established
                                                    | State::CloseWait
                                                    | State::SynSent
                                                    | State::SynRcvd
                                            )
                                        )
                                })
                            });
                            if let Err(e) = w {
                                return if off > 0 { Ok(off) } else { Err(e) };
                            }
                        }
                        Err(e) => {
                            if off > 0 {
                                return Ok(off);
                            }
                            return Err(match e {
                                Error::Closed => Errno::EPIPE,
                                Error::NotConnected => Errno::ENOTCONN,
                                e => errno(e),
                            });
                        }
                    }
                }
                Ok(off)
            }
        }
    }

    pub fn recv(
        &self,
        buf: &mut [u8],
        flags: u32,
        nonblock: bool,
        timeout: u64,
    ) -> KResult<Received> {
        let peek = flags & MSG_PEEK != 0;
        let (h, listening, shut_rd) = {
            let st = self.st.lock();
            (st.h, st.listening, st.shut_rd)
        };
        if shut_rd {
            return Ok(Received {
                len: 0,
                from: None,
                rights: Vec::new(),
                truncated: false,
            });
        }
        match self.proto {
            P_ICMP | P_UDP => {
                let h = h.ok_or(Errno::EBADF)?;
                let icmp = self.proto == P_ICMP;
                let mut got: Option<KResult<(Ip, u16, Vec<u8>)>> = None;
                wait(nonblock, timeout, || {
                    with(|s| {
                        if icmp {
                            let q = &mut s.icmp.get_mut(h)?.rx;
                            let m = if peek {
                                q.front().cloned()
                            } else {
                                q.pop_front()
                            };
                            m.map(|(ip, d)| Ok((ip, 0, d)))
                        } else {
                            let u = s.udp.get_mut(h)?;
                            if let Some(e) = u.error.take() {
                                return Some(Err(errno(e)));
                            }
                            let m = if peek {
                                u.rx.front().cloned()
                            } else {
                                u.rx.pop_front()
                            };
                            m.map(Ok)
                        }
                    })
                    .map(|r| got = Some(r))
                    .is_some()
                })?;
                let (ip, port, d) = got.ok_or(Errno::EAGAIN)??;
                let n = d.len().min(buf.len());
                buf[..n].copy_from_slice(&d[..n]);
                Ok(Received {
                    len: if flags & MSG_TRUNC != 0 { d.len() } else { n },
                    from: Some(SockAddr::Inet(ip, port)),
                    rights: Vec::new(),
                    truncated: d.len() > n,
                })
            }
            _ => {
                let h = h.ok_or(Errno::ENOTCONN)?;
                if listening {
                    return Err(Errno::ENOTCONN);
                }
                let mut res: Option<Result<usize, Error>> = None;
                wait(nonblock, timeout, || {
                    match with(|s| s.tcp_recv(h, buf, peek)) {
                        Err(Error::WouldBlock) => false,
                        r => {
                            res = Some(r);
                            true
                        }
                    }
                })?;
                let n = match res.ok_or(Errno::EAGAIN)? {
                    Ok(n) => n,
                    Err(Error::Closed) => 0,
                    Err(e) => return Err(errno(e)),
                };
                Ok(Received {
                    len: n,
                    from: None,
                    rights: Vec::new(),
                    truncated: false,
                })
            }
        }
    }

    pub fn shutdown(&self, how: u32) -> KResult<()> {
        let mut st = self.st.lock();
        if how == SHUT_RD || how == SHUT_RDWR {
            st.shut_rd = true;
        }
        if how == SHUT_WR || how == SHUT_RDWR {
            st.shut_wr = true;
            if self.proto == P_TCP {
                let h = st.h.ok_or(Errno::ENOTCONN)?;
                if !st.listening {
                    with(|s| s.tcp_shutdown(h)).map_err(errno)?;
                }
            }
        }
        drop(st);
        wake();
        Ok(())
    }

    pub fn local_addr(&self) -> SockAddr {
        let st = self.st.lock();
        let a = match (self.proto, st.h) {
            (P_UDP, Some(h)) => with(|s| s.udp.get(h).and_then(|u| u.local)),
            (P_TCP, Some(h)) if !st.listening => with(|s| s.tcp.local(h)),
            (P_ICMP, Some(h)) => with(|s| s.icmp.get(h).map(|i| (ANY, i.ident))),
            _ => st.local,
        };
        let (ip, p) = a.unwrap_or((ANY, 0));
        SockAddr::Inet(ip, p)
    }

    pub fn peer_addr(&self) -> KResult<SockAddr> {
        let st = self.st.lock();
        let a = match (self.proto, st.h) {
            (P_UDP, Some(h)) => with(|s| s.udp.get(h).and_then(|u| u.remote)),
            (P_TCP, Some(h)) if !st.listening => with(|s| {
                s.tcp
                    .state(h)
                    .filter(|st| !matches!(st, State::SynSent | State::Closed))
                    .and(s.tcp.remote(h))
            }),
            (P_ICMP, _) => st.peer.map(|ip| (ip, 0)),
            _ => None,
        };
        a.map(|(ip, p)| SockAddr::Inet(ip, p))
            .ok_or(Errno::ENOTCONN)
    }

    pub fn take_error(&self) -> i32 {
        let Some(h) = self.handle() else {
            return 0;
        };
        let e = with(|s| match self.proto {
            P_TCP => s.tcp.take_error(h),
            P_UDP => s.udp.get_mut(h).and_then(|u| u.error.take()),
            _ => None,
        });
        e.map_or(0, |e| errno(e).0)
    }

    pub fn is_listening(&self) -> bool {
        self.st.lock().listening
    }

    pub fn apply_opts(&self, o: &Opts) {
        if self.proto != P_TCP {
            return;
        }
        let st = self.st.lock();
        if let (Some(h), false) = (st.h, st.listening) {
            with(|s| {
                s.tcp.set_keepalive(h, o.keepalive);
                s.tcp.set_nodelay(h, o.nodelay);
            });
        }
    }

    pub fn bind_device(&self, dev: &str) -> KResult<()> {
        if crate::proc::current().inner.lock().euid != 0 {
            return Err(Errno::EPERM);
        }
        let h = self.handle();
        let udp = self.proto == P_UDP;
        with(|s| {
            let idx = if dev.is_empty() {
                None
            } else {
                Some(s.iface_by_name(dev).ok_or(Errno::ENODEV)?)
            };
            if let (true, Some(u)) = (udp, h.and_then(|h| s.udp.get_mut(h))) {
                u.bound_iface = idx;
            }
            Ok(())
        })
    }

    pub fn poll(&self) -> u16 {
        let st = self.st.lock();
        let (h, listening, shut_rd) = (st.h, st.listening, st.shut_rd);
        drop(st);
        let mut r = if shut_rd { POLLIN } else { 0 };
        let Some(h) = h else {
            // An unconnected stream socket.
            return r | POLLOUT | POLLHUP;
        };
        with(|s| match self.proto {
            P_ICMP => {
                if s.icmp.get(h).is_some_and(|i| !i.rx.is_empty()) {
                    r |= POLLIN;
                }
                r | POLLOUT
            }
            P_UDP => {
                if let Some(u) = s.udp.get(h) {
                    if !u.rx.is_empty() {
                        r |= POLLIN;
                    }
                    if u.error.is_some() {
                        r |= POLLERR;
                    }
                }
                r | POLLOUT
            }
            _ => {
                if s.tcp.readable(h) {
                    r |= POLLIN;
                }
                if listening {
                    return r;
                }
                if s.tcp.writable(h) {
                    r |= POLLOUT;
                }
                if s.tcp.peek_error(h).is_some() {
                    r |= POLLERR;
                }
                match s.tcp.state(h) {
                    Some(State::Closed) | None => r |= POLLHUP | POLLIN,
                    Some(State::CloseWait | State::LastAck | State::TimeWait) => {
                        r |= POLLIN | POLLRDHUP
                    }
                    _ => {}
                }
                r
            }
        })
    }
}

impl Drop for InetSocket {
    fn drop(&mut self) {
        let Some(h) = self.st.lock().h else {
            return;
        };
        let proto = self.proto;
        with(|s| match proto {
            P_ICMP => s.icmp_close(h),
            P_UDP => s.udp_close(h),
            _ => s.tcp_close(h),
        });
    }
}

// ---- interface configuration ----

fn ifname(raw: &[u8; 16]) -> String {
    let n = raw.iter().position(|&b| b == 0).unwrap_or(16);
    String::from_utf8_lossy(&raw[..n]).into_owned()
}

fn sin(ip: Ip) -> [u8; 16] {
    let mut d = [0u8; 16];
    d[..2].copy_from_slice(&AF_INET.to_le_bytes());
    d[4..8].copy_from_slice(&ip);
    d
}

fn sin_ip(d: &[u8; 16]) -> Ip {
    [d[4], d[5], d[6], d[7]]
}

fn mask_to_prefix(m: Ip) -> u8 {
    u32::from_be_bytes(m).leading_ones() as u8
}

fn iface_flags(i: &net::Iface) -> u16 {
    let mut f = 0;
    if i.up {
        f |= IFF_UP | IFF_RUNNING;
    }
    f |= if i.loopback {
        IFF_LOOPBACK
    } else {
        IFF_BROADCAST
    };
    f
}

/// Interface and routing ioctls (any socket).
pub fn ioctl(req: u32, arg: usize) -> KResult<usize> {
    use crate::syscall::{read_user, write_user};
    let admin = || {
        if crate::proc::current().inner.lock().euid == 0 {
            Ok(())
        } else {
            Err(Errno::EPERM)
        }
    };
    match req {
        SIOCGIFCONF => {
            let mut conf: IfConf = read_user(arg)?;
            let entries: Vec<IfReq> = with(|s| {
                s.ifaces
                    .iter()
                    .filter_map(|i| {
                        let mut r = IfReq::default();
                        let n = i.name.len().min(15);
                        r.name[..n].copy_from_slice(&i.name.as_bytes()[..n]);
                        r.data = sin(i.ip?);
                        Some(r)
                    })
                    .collect()
            });
            let size = core::mem::size_of::<IfReq>();
            if conf.buf == 0 {
                conf.len = (entries.len() * size) as i32;
            } else {
                let room = conf.len.max(0) as usize / size;
                for (k, e) in entries.iter().take(room).enumerate() {
                    write_user(conf.buf + k * size, e)?;
                }
                conf.len = (entries.len().min(room) * size) as i32;
            }
            write_user(arg, &conf)?;
            Ok(0)
        }
        SIOCADDRT | SIOCDELRT => {
            admin()?;
            let rt: RtEntry = read_user(arg)?;
            let prefix = mask_to_prefix(rt.mask);
            let dev = ifname(&rt.dev);
            with(|s| {
                if req == SIOCDELRT {
                    return s.del_route(rt.dst, prefix).map_err(|_| Errno::ESRCH);
                }
                let gw = (rt.flags & RTF_GATEWAY != 0).then_some(rt.gw);
                let iface = if !dev.is_empty() {
                    s.iface_by_name(&dev).ok_or(Errno::ENODEV)?
                } else {
                    let via = gw.ok_or(Errno::EINVAL)?;
                    s.route(via).ok_or(Errno::ENETUNREACH)?.0
                };
                s.add_route(Route {
                    dst: rt.dst,
                    prefix,
                    gw,
                    iface,
                })
                .map_err(errno)
            })?;
            Ok(0)
        }
        SIOCDARP => {
            admin()?;
            let rt: RtEntry = read_user(arg)?;
            with(|s| {
                if rt.dst == ANY {
                    s.arp.clear();
                } else {
                    s.arp.remove(&rt.dst);
                }
            });
            Ok(0)
        }
        SIOCGIFFLAGS | SIOCSIFFLAGS | SIOCGIFADDR | SIOCSIFADDR | SIOCGIFNETMASK
        | SIOCSIFNETMASK | SIOCGIFMTU | SIOCGIFHWADDR | SIOCGIFINDEX => {
            let mut r: IfReq = read_user(arg)?;
            if matches!(req, SIOCSIFFLAGS | SIOCSIFADDR | SIOCSIFNETMASK) {
                admin()?;
            }
            let name = ifname(&r.name);
            with(|s| {
                let k = s.iface_by_name(&name).ok_or(Errno::ENODEV)?;
                let i = &mut s.ifaces[k];
                match req {
                    SIOCGIFFLAGS => {
                        r.data = [0; 16];
                        r.data[..2].copy_from_slice(&iface_flags(i).to_le_bytes());
                    }
                    SIOCSIFFLAGS => {
                        let f = u16::from_le_bytes([r.data[0], r.data[1]]);
                        i.up = f & IFF_UP != 0;
                    }
                    SIOCGIFADDR => r.data = sin(i.ip.ok_or(Errno::EADDRNOTAVAIL)?),
                    SIOCSIFADDR => {
                        let ip = sin_ip(&r.data);
                        // A new address gets its classful default mask
                        // until SIOCSIFNETMASK says otherwise.
                        let prefix = if i.ip.is_some() {
                            i.prefix
                        } else if ip[0] < 128 {
                            8
                        } else if ip[0] < 192 {
                            16
                        } else {
                            24
                        };
                        s.set_addr(k, ip, prefix);
                    }
                    SIOCGIFNETMASK => r.data = sin(net::wire::mask_of(i.prefix)),
                    SIOCSIFNETMASK => {
                        let p = mask_to_prefix(sin_ip(&r.data));
                        let ip = i.ip.unwrap_or(ANY);
                        s.set_addr(k, ip, p);
                    }
                    SIOCGIFMTU => {
                        r.data = [0; 16];
                        r.data[..4].copy_from_slice(&(i.mtu as i32).to_le_bytes());
                    }
                    SIOCGIFHWADDR => {
                        r.data = [0; 16];
                        r.data[..2].copy_from_slice(&1u16.to_le_bytes());
                        r.data[2..8].copy_from_slice(&i.mac);
                    }
                    _ => {
                        r.data = [0; 16];
                        r.data[..4].copy_from_slice(&(k as i32 + 1).to_le_bytes());
                    }
                }
                Ok(())
            })?;
            write_user(arg, &r)?;
            Ok(0)
        }
        _ => Err(Errno::ENOTTY),
    }
}

// ---- /proc/net ----

pub const PROC_FILES: &[&str] = &["arp", "dev", "ifaces", "route", "tcp", "udp", "unix"];

fn ip_s(ip: Ip) -> String {
    net::wire::ip_str(ip)
}

fn mac_s(m: &[u8; 6]) -> String {
    format!(
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        m[0], m[1], m[2], m[3], m[4], m[5]
    )
}

fn state_name(s: State) -> &'static str {
    match s {
        State::Listen => "LISTEN",
        State::SynSent => "SYN_SENT",
        State::SynRcvd => "SYN_RECV",
        State::Established => "ESTABLISHED",
        State::FinWait1 => "FIN_WAIT1",
        State::FinWait2 => "FIN_WAIT2",
        State::CloseWait => "CLOSE_WAIT",
        State::Closing => "CLOSING",
        State::LastAck => "LAST_ACK",
        State::TimeWait => "TIME_WAIT",
        State::Closed => "CLOSE",
    }
}

/// Generates a /proc/net file (Rux32's own simple, whitespace-separated
/// layouts with a header line).
pub fn proc_file(name: &str) -> Option<String> {
    if name == "unix" {
        return Some(super::unix::proc_list());
    }
    with(|s| {
        let mut o = String::new();
        match name {
            "dev" => {
                o.push_str("iface rx_bytes rx_packets rx_dropped tx_bytes tx_packets\n");
                for i in &s.ifaces {
                    let t = &i.stats;
                    o.push_str(&format!(
                        "{} {} {} {} {} {}\n",
                        i.name, t.rx_bytes, t.rx_packets, t.rx_dropped, t.tx_bytes, t.tx_packets
                    ));
                }
            }
            "ifaces" => {
                o.push_str("iface addr prefix mac flags mtu\n");
                for i in &s.ifaces {
                    o.push_str(&format!(
                        "{} {} {} {} {:#x} {}\n",
                        i.name,
                        ip_s(i.ip.unwrap_or(ANY)),
                        i.prefix,
                        mac_s(&i.mac),
                        iface_flags(i),
                        i.mtu
                    ));
                }
            }
            "route" => {
                o.push_str("dest prefix gateway iface\n");
                for (k, i) in s.ifaces.iter().enumerate() {
                    if let (true, Some(ip)) = (i.up, i.ip) {
                        let m = net::wire::mask_of(i.prefix);
                        let net = [ip[0] & m[0], ip[1] & m[1], ip[2] & m[2], ip[3] & m[3]];
                        o.push_str(&format!(
                            "{} {} 0.0.0.0 {}\n",
                            ip_s(net),
                            i.prefix,
                            s.ifaces[k].name
                        ));
                    }
                }
                for r in &s.routes {
                    o.push_str(&format!(
                        "{} {} {} {}\n",
                        ip_s(r.dst),
                        r.prefix,
                        ip_s(r.gw.unwrap_or(ANY)),
                        s.ifaces[r.iface].name
                    ));
                }
            }
            "arp" => {
                o.push_str("address hwaddr iface\n");
                for (ip, (mac, _, i)) in &s.arp {
                    let n = s.ifaces.get(*i).map_or("?", |x| x.name.as_str());
                    o.push_str(&format!("{} {} {}\n", ip_s(*ip), mac_s(mac), n));
                }
            }
            "tcp" => {
                o.push_str("local remote state recv_q send_q\n");
                for (l, r, st, rq, sq) in s.tcp.list() {
                    o.push_str(&format!(
                        "{}:{} {}:{} {} {} {}\n",
                        ip_s(l.0),
                        l.1,
                        ip_s(r.0),
                        r.1,
                        state_name(st),
                        rq,
                        sq
                    ));
                }
            }
            "udp" => {
                o.push_str("local remote recv_q\n");
                for (_, u) in s.udp.iter() {
                    let (l, r) = (u.local.unwrap_or((ANY, 0)), u.remote.unwrap_or((ANY, 0)));
                    o.push_str(&format!(
                        "{}:{} {}:{} {}\n",
                        ip_s(l.0),
                        l.1,
                        ip_s(r.0),
                        r.1,
                        u.rx.iter().map(|d| d.2.len()).sum::<usize>()
                    ));
                }
            }
            _ => return None,
        }
        Some(o)
    })
}
