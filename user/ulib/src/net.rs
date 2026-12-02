//! Sockets: raw system calls, small wrappers for Unix-domain and IPv4
//! sockets, address helpers, and interface and route configuration.

use crate::sys::{self, Errno, SysResult};
use abi::net::*;
use abi::nr;
use alloc::string::String;
use alloc::vec::Vec;

fn check(r: isize) -> SysResult<usize> {
    if (-4095..0).contains(&r) {
        Err(Errno(-r as i32))
    } else {
        Ok(r as usize)
    }
}

fn call(n: usize, a: [usize; 6]) -> SysResult<usize> {
    // SAFETY: callers pass pointers derived from live references.
    check(unsafe { sys::syscall6(n, a) })
}

/// A socket address in its C form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Addr {
    /// Unix path, or `@name` for the abstract namespace.
    Unix(String),
    /// IPv4 address and port.
    Inet([u8; 4], u16),
}

impl Addr {
    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::new();
        match self {
            Addr::Unix(p) => {
                v.extend_from_slice(&AF_UNIX.to_le_bytes());
                if let Some(n) = p.strip_prefix('@') {
                    v.push(0);
                    v.extend_from_slice(n.as_bytes());
                } else {
                    v.extend_from_slice(p.as_bytes());
                    v.push(0);
                }
            }
            Addr::Inet(ip, port) => {
                v.extend_from_slice(&AF_INET.to_le_bytes());
                v.extend_from_slice(&port.to_be_bytes());
                v.extend_from_slice(ip);
                v.extend_from_slice(&[0; 8]);
            }
        }
        v
    }

    pub fn decode(raw: &[u8]) -> Option<Addr> {
        if raw.len() < 2 {
            return None;
        }
        match u16::from_le_bytes([raw[0], raw[1]]) {
            AF_UNIX => {
                let p = &raw[2..];
                if p.first() == Some(&0) && p.len() > 1 {
                    return Some(Addr::Unix(alloc::format!(
                        "@{}",
                        String::from_utf8_lossy(&p[1..])
                    )));
                }
                let end = p.iter().position(|&b| b == 0).unwrap_or(p.len());
                Some(Addr::Unix(String::from_utf8_lossy(&p[..end]).into_owned()))
            }
            AF_INET if raw.len() >= 8 => Some(Addr::Inet(
                [raw[4], raw[5], raw[6], raw[7]],
                u16::from_be_bytes([raw[2], raw[3]]),
            )),
            _ => None,
        }
    }
}

impl core::fmt::Display for Addr {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            Addr::Unix(p) if p.is_empty() => f.write_str("(unnamed)"),
            Addr::Unix(p) => f.write_str(p),
            Addr::Inet(ip, port) => write!(f, "{}.{}.{}.{}:{port}", ip[0], ip[1], ip[2], ip[3]),
        }
    }
}

pub fn socket(domain: u16, ty: u32, proto: u32) -> SysResult<i32> {
    call(
        nr::SOCKET,
        [domain as usize, ty as usize, proto as usize, 0, 0, 0],
    )
    .map(|f| f as i32)
}

pub fn socketpair(domain: u16, ty: u32) -> SysResult<[i32; 2]> {
    let mut sv = [0i32; 2];
    call(
        nr::SOCKETPAIR,
        [
            domain as usize,
            ty as usize,
            0,
            sv.as_mut_ptr() as usize,
            0,
            0,
        ],
    )?;
    Ok(sv)
}

pub fn bind(fd: i32, a: &Addr) -> SysResult<()> {
    let r = a.encode();
    call(
        nr::BIND,
        [fd as usize, r.as_ptr() as usize, r.len(), 0, 0, 0],
    )
    .map(|_| ())
}

pub fn listen(fd: i32, backlog: i32) -> SysResult<()> {
    call(nr::LISTEN, [fd as usize, backlog as usize, 0, 0, 0, 0]).map(|_| ())
}

pub fn accept(fd: i32, flags: u32) -> SysResult<(i32, Option<Addr>)> {
    let mut buf = [0u8; 128];
    let mut len: u32 = buf.len() as u32;
    let r = call(
        nr::ACCEPT4,
        [
            fd as usize,
            buf.as_mut_ptr() as usize,
            &mut len as *mut u32 as usize,
            flags as usize,
            0,
            0,
        ],
    )?;
    Ok((
        r as i32,
        Addr::decode(&buf[..(len as usize).min(buf.len())]),
    ))
}

pub fn connect(fd: i32, a: &Addr) -> SysResult<()> {
    let r = a.encode();
    call(
        nr::CONNECT,
        [fd as usize, r.as_ptr() as usize, r.len(), 0, 0, 0],
    )
    .map(|_| ())
}

pub fn send_to(fd: i32, data: &[u8], to: Option<&Addr>, flags: u32) -> SysResult<usize> {
    let raw = to.map(|a| a.encode());
    let (p, l) = raw
        .as_ref()
        .map_or((0, 0), |r| (r.as_ptr() as usize, r.len()));
    call(
        nr::SENDTO,
        [
            fd as usize,
            data.as_ptr() as usize,
            data.len(),
            flags as usize,
            p,
            l,
        ],
    )
}

pub fn recv_from(fd: i32, buf: &mut [u8], flags: u32) -> SysResult<(usize, Option<Addr>)> {
    let mut a = [0u8; 128];
    let mut len: u32 = a.len() as u32;
    let n = call(
        nr::RECVFROM,
        [
            fd as usize,
            buf.as_mut_ptr() as usize,
            buf.len(),
            flags as usize,
            a.as_mut_ptr() as usize,
            &mut len as *mut u32 as usize,
        ],
    )?;
    Ok((n, Addr::decode(&a[..(len as usize).min(a.len())])))
}

pub fn shutdown(fd: i32, how: u32) -> SysResult<()> {
    call(nr::SHUTDOWN, [fd as usize, how as usize, 0, 0, 0, 0]).map(|_| ())
}

fn name_call(n: usize, fd: i32) -> SysResult<Addr> {
    let mut a = [0u8; 128];
    let mut len: u32 = a.len() as u32;
    call(
        n,
        [
            fd as usize,
            a.as_mut_ptr() as usize,
            &mut len as *mut u32 as usize,
            0,
            0,
            0,
        ],
    )?;
    Addr::decode(&a[..(len as usize).min(a.len())]).ok_or(Errno(abi::errno::EINVAL))
}

pub fn local_addr(fd: i32) -> SysResult<Addr> {
    name_call(nr::GETSOCKNAME, fd)
}

pub fn peer_addr(fd: i32) -> SysResult<Addr> {
    name_call(nr::GETPEERNAME, fd)
}

pub fn set_opt_int(fd: i32, level: u32, name: u32, v: i32) -> SysResult<()> {
    call(
        nr::SETSOCKOPT,
        [
            fd as usize,
            level as usize,
            name as usize,
            &v as *const i32 as usize,
            4,
            0,
        ],
    )
    .map(|_| ())
}

pub fn set_opt_bytes(fd: i32, level: u32, name: u32, v: &[u8]) -> SysResult<()> {
    call(
        nr::SETSOCKOPT,
        [
            fd as usize,
            level as usize,
            name as usize,
            v.as_ptr() as usize,
            v.len(),
            0,
        ],
    )
    .map(|_| ())
}

pub fn get_opt_int(fd: i32, level: u32, name: u32) -> SysResult<i32> {
    let mut v: i32 = 0;
    let mut len: u32 = 4;
    call(
        nr::GETSOCKOPT,
        [
            fd as usize,
            level as usize,
            name as usize,
            &mut v as *mut i32 as usize,
            &mut len as *mut u32 as usize,
            0,
        ],
    )?;
    Ok(v)
}

/// Sets SO_RCVTIMEO in milliseconds (0 = none).
pub fn set_recv_timeout(fd: i32, ms: u64) -> SysResult<()> {
    let tv = abi::Timeval {
        sec: (ms / 1000) as i64,
        usec: (ms % 1000 * 1000) as i64,
    };
    call(
        nr::SETSOCKOPT,
        [
            fd as usize,
            SOL_SOCKET as usize,
            SO_RCVTIMEO as usize,
            &tv as *const abi::Timeval as usize,
            core::mem::size_of::<abi::Timeval>(),
            0,
        ],
    )
    .map(|_| ())
}

/// Sends data and file descriptors (SCM_RIGHTS) over a Unix socket.
pub fn send_fds(fd: i32, data: &[u8], fds: &[i32]) -> SysResult<usize> {
    let iov = [data.as_ptr() as usize, data.len()];
    let hsize = core::mem::size_of::<CmsgHdr>();
    let mut ctrl = alloc::vec![0u8; hsize + fds.len() * 4];
    let h = CmsgHdr {
        len: hsize + fds.len() * 4,
        level: SOL_SOCKET,
        kind: SCM_RIGHTS,
    };
    // SAFETY: CmsgHdr is plain data; the buffer is large enough.
    unsafe { core::ptr::write_unaligned(ctrl.as_mut_ptr() as *mut CmsgHdr, h) };
    for (i, f) in fds.iter().enumerate() {
        ctrl[hsize + i * 4..hsize + i * 4 + 4].copy_from_slice(&f.to_le_bytes());
    }
    let msg = MsgHdr {
        iov: iov.as_ptr() as usize,
        iovlen: 1,
        control: if fds.is_empty() {
            0
        } else {
            ctrl.as_ptr() as usize
        },
        controllen: if fds.is_empty() { 0 } else { ctrl.len() },
        ..Default::default()
    };
    call(
        nr::SENDMSG,
        [fd as usize, &msg as *const MsgHdr as usize, 0, 0, 0, 0],
    )
}

/// Receives data and any passed file descriptors.
pub fn recv_fds(fd: i32, buf: &mut [u8], max_fds: usize) -> SysResult<(usize, Vec<i32>)> {
    let iov = [buf.as_mut_ptr() as usize, buf.len()];
    let hsize = core::mem::size_of::<CmsgHdr>();
    let mut ctrl = alloc::vec![0u8; hsize + max_fds * 4];
    let mut msg = MsgHdr {
        iov: iov.as_ptr() as usize,
        iovlen: 1,
        control: ctrl.as_mut_ptr() as usize,
        controllen: ctrl.len(),
        ..Default::default()
    };
    let n = call(
        nr::RECVMSG,
        [fd as usize, &mut msg as *mut MsgHdr as usize, 0, 0, 0, 0],
    )?;
    let mut fds = Vec::new();
    if msg.controllen >= hsize {
        // SAFETY: the kernel wrote a CmsgHdr at the start of the buffer.
        let h: CmsgHdr = unsafe { core::ptr::read_unaligned(ctrl.as_ptr() as *const CmsgHdr) };
        let k = (h.len.saturating_sub(hsize)) / 4;
        for i in 0..k {
            let o = hsize + i * 4;
            fds.push(i32::from_le_bytes([
                ctrl[o],
                ctrl[o + 1],
                ctrl[o + 2],
                ctrl[o + 3],
            ]));
        }
    }
    Ok((n, fds))
}

/// A connected stream socket (closed when dropped).
pub struct Stream(pub i32);

impl Stream {
    pub fn connect(a: &Addr) -> SysResult<Stream> {
        let domain = if matches!(a, Addr::Unix(_)) {
            AF_UNIX
        } else {
            AF_INET
        };
        let fd = socket(domain, SOCK_STREAM | SOCK_CLOEXEC, 0)?;
        let s = Stream(fd);
        connect(fd, a)?;
        Ok(s)
    }
    pub fn write_all(&self, d: &[u8]) -> SysResult<()> {
        crate::io::write_all(self.0, d)
    }
    pub fn read(&self, b: &mut [u8]) -> SysResult<usize> {
        sys::read(self.0, b)
    }
    pub fn read_to_end(&self) -> SysResult<Vec<u8>> {
        crate::io::read_to_end(self.0)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = sys::close(self.0);
    }
}

/// A listening stream socket.
pub struct Listener(pub i32);

impl Listener {
    pub fn bind(a: &Addr) -> SysResult<Listener> {
        let domain = if matches!(a, Addr::Unix(_)) {
            AF_UNIX
        } else {
            AF_INET
        };
        let fd = socket(domain, SOCK_STREAM | SOCK_CLOEXEC, 0)?;
        let l = Listener(fd);
        let _ = set_opt_int(fd, SOL_SOCKET, SO_REUSEADDR, 1);
        bind(fd, a)?;
        listen(fd, 16)?;
        Ok(l)
    }
    pub fn accept(&self) -> SysResult<(Stream, Option<Addr>)> {
        accept(self.0, SOCK_CLOEXEC).map(|(fd, a)| (Stream(fd), a))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = sys::close(self.0);
    }
}

// ---- IPv4 helpers ----

/// Parses dotted-quad notation.
pub fn parse_ip(s: &str) -> Option<[u8; 4]> {
    let mut ip = [0u8; 4];
    let mut n = 0;
    for part in s.split('.') {
        if n == 4 || part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        ip[n] = part.parse().ok()?;
        n += 1;
    }
    (n == 4).then_some(ip)
}

pub fn ip_str(ip: [u8; 4]) -> String {
    alloc::format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
}

/// Netmask of a prefix length.
pub fn prefix_mask(prefix: u8) -> [u8; 4] {
    let m = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix.min(32) as u32)
    };
    m.to_be_bytes()
}

/// Prefix length of a netmask (`None` if the mask is not contiguous).
pub fn mask_prefix(mask: [u8; 4]) -> Option<u8> {
    let m = u32::from_be_bytes(mask);
    let p = m.leading_ones();
    (m.checked_shl(p).unwrap_or(0) == 0).then_some(p as u8)
}

/// Parses `a.b.c.d/prefix` (prefix optional).
pub fn parse_cidr(s: &str) -> Option<([u8; 4], Option<u8>)> {
    match s.split_once('/') {
        Some((a, p)) => {
            let p: u8 = p.parse().ok()?;
            (p <= 32).then_some((parse_ip(a)?, Some(p)))
        }
        None => Some((parse_ip(s)?, None)),
    }
}

/// Looks a host name up: a dotted quad, /etc/hosts, `localhost`, then
/// DNS (see `crate::dns`).
pub fn resolve(name: &str) -> Option<[u8; 4]> {
    if let Some(ip) = parse_ip(name) {
        return Some(ip);
    }
    if let Some(ip) = lookup_hosts(name) {
        return Some(ip);
    }
    crate::dns::resolve_a(name).ok()?.first().copied()
}

/// Looks a name up in /etc/hosts (and `localhost`).
pub fn lookup_hosts(name: &str) -> Option<[u8; 4]> {
    if let Ok(t) = crate::fs::read_to_string("/etc/hosts") {
        for l in t.lines() {
            let l = l.split('#').next().unwrap_or("");
            let mut f = l.split_whitespace();
            if let Some(ip) = f.next().and_then(parse_ip) {
                if f.any(|n| n.eq_ignore_ascii_case(name)) {
                    return Some(ip);
                }
            }
        }
    }
    name.eq_ignore_ascii_case("localhost")
        .then_some([127, 0, 0, 1])
}

/// The address of an `Addr::Inet`.
pub fn inet(ip: [u8; 4], port: u16) -> Addr {
    Addr::Inet(ip, port)
}

// ---- interfaces and routes ----

/// One interface, as listed in /proc/net/ifaces and /proc/net/dev.
#[derive(Clone, Debug, Default)]
pub struct Iface {
    pub name: String,
    pub addr: [u8; 4],
    pub prefix: u8,
    pub mac: String,
    pub flags: u16,
    pub mtu: u32,
    pub rx_bytes: u64,
    pub rx_packets: u64,
    pub rx_dropped: u64,
    pub tx_bytes: u64,
    pub tx_packets: u64,
}

impl Iface {
    pub fn up(&self) -> bool {
        self.flags & IFF_UP != 0
    }
    pub fn loopback(&self) -> bool {
        self.flags & IFF_LOOPBACK != 0
    }
}

fn table(path: &str) -> Vec<Vec<String>> {
    crate::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .skip(1)
        .map(|l| l.split_whitespace().map(String::from).collect())
        .collect()
}

pub fn ifaces() -> Vec<Iface> {
    let mut v: Vec<Iface> = table("/proc/net/ifaces")
        .into_iter()
        .filter(|f| f.len() >= 6)
        .map(|f| Iface {
            name: f[0].clone(),
            addr: parse_ip(&f[1]).unwrap_or([0; 4]),
            prefix: f[2].parse().unwrap_or(0),
            mac: f[3].clone(),
            flags: u16::from_str_radix(f[4].trim_start_matches("0x"), 16).unwrap_or(0),
            mtu: f[5].parse().unwrap_or(0),
            ..Default::default()
        })
        .collect();
    for f in table("/proc/net/dev") {
        if let Some(i) = v.iter_mut().find(|i| f.first() == Some(&i.name)) {
            let n = |k: usize| f.get(k).and_then(|x| x.parse().ok()).unwrap_or(0);
            i.rx_bytes = n(1);
            i.rx_packets = n(2);
            i.rx_dropped = n(3);
            i.tx_bytes = n(4);
            i.tx_packets = n(5);
        }
    }
    v
}

/// A routing table row (`dest prefix gateway iface`).
#[derive(Clone, Debug)]
pub struct RouteInfo {
    pub dst: [u8; 4],
    pub prefix: u8,
    pub gw: [u8; 4],
    pub dev: String,
}

pub fn routes() -> Vec<RouteInfo> {
    table("/proc/net/route")
        .into_iter()
        .filter(|f| f.len() >= 4)
        .map(|f| RouteInfo {
            dst: parse_ip(&f[0]).unwrap_or([0; 4]),
            prefix: f[1].parse().unwrap_or(0),
            gw: parse_ip(&f[2]).unwrap_or([0; 4]),
            dev: f[3].clone(),
        })
        .collect()
}

/// ARP cache rows: (address, hardware address, interface).
pub fn arp_table() -> Vec<(String, String, String)> {
    table("/proc/net/arp")
        .into_iter()
        .filter(|f| f.len() >= 3)
        .map(|f| (f[0].clone(), f[1].clone(), f[2].clone()))
        .collect()
}

fn ifreq(name: &str) -> IfReq {
    let mut r = IfReq::default();
    let n = name.len().min(15);
    r.name[..n].copy_from_slice(&name.as_bytes()[..n]);
    r
}

fn ctl_socket() -> SysResult<i32> {
    socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0)
}

fn if_ioctl(req: u32, r: &mut IfReq) -> SysResult<()> {
    let fd = ctl_socket()?;
    let res = sys::ioctl(fd, req, r as *mut IfReq as usize);
    let _ = sys::close(fd);
    res.map(|_| ())
}

fn sin_data(ip: [u8; 4]) -> [u8; 16] {
    let mut d = [0u8; 16];
    d[..2].copy_from_slice(&AF_INET.to_le_bytes());
    d[4..8].copy_from_slice(&ip);
    d
}

/// Sets an interface's address (and prefix length, if given).
pub fn set_addr(name: &str, ip: [u8; 4], prefix: Option<u8>) -> SysResult<()> {
    let mut r = ifreq(name);
    r.data = sin_data(ip);
    if_ioctl(SIOCSIFADDR, &mut r)?;
    if let Some(p) = prefix {
        let mut r = ifreq(name);
        r.data = sin_data(prefix_mask(p));
        if_ioctl(SIOCSIFNETMASK, &mut r)?;
    }
    Ok(())
}

/// Brings an interface up or down.
pub fn set_up(name: &str, up: bool) -> SysResult<()> {
    let mut r = ifreq(name);
    if_ioctl(SIOCGIFFLAGS, &mut r)?;
    let mut f = u16::from_le_bytes([r.data[0], r.data[1]]);
    if up {
        f |= IFF_UP;
    } else {
        f &= !IFF_UP;
    }
    r.data[..2].copy_from_slice(&f.to_le_bytes());
    if_ioctl(SIOCSIFFLAGS, &mut r)
}

fn rt_ioctl(req: u32, rt: &RtEntry) -> SysResult<()> {
    let fd = ctl_socket()?;
    let res = sys::ioctl(fd, req, rt as *const RtEntry as usize);
    let _ = sys::close(fd);
    res.map(|_| ())
}

fn rtentry(dst: [u8; 4], prefix: u8, gw: Option<[u8; 4]>, dev: Option<&str>) -> RtEntry {
    let mut rt = RtEntry {
        dst,
        mask: prefix_mask(prefix),
        gw: gw.unwrap_or([0; 4]),
        flags: RTF_UP | if gw.is_some() { RTF_GATEWAY } else { 0 },
        ..Default::default()
    };
    if let Some(d) = dev {
        let n = d.len().min(15);
        rt.dev[..n].copy_from_slice(&d.as_bytes()[..n]);
    }
    rt
}

pub fn add_route(
    dst: [u8; 4],
    prefix: u8,
    gw: Option<[u8; 4]>,
    dev: Option<&str>,
) -> SysResult<()> {
    rt_ioctl(SIOCADDRT, &rtentry(dst, prefix, gw, dev))
}

pub fn del_route(dst: [u8; 4], prefix: u8) -> SysResult<()> {
    rt_ioctl(SIOCDELRT, &rtentry(dst, prefix, None, None))
}

/// Removes an ARP cache entry (0.0.0.0: all of them).
pub fn arp_delete(ip: [u8; 4]) -> SysResult<()> {
    rt_ioctl(SIOCDARP, &rtentry(ip, 32, None, None))
}

/// SO_PEERCRED: (pid, uid, gid) of the process at the other end of a
/// connected Unix stream socket.
pub fn peer_cred(fd: i32) -> SysResult<(u32, u32, u32)> {
    let mut c = Ucred::default();
    let mut len = core::mem::size_of::<Ucred>() as u32;
    call(
        nr::GETSOCKOPT,
        [
            fd as usize,
            SOL_SOCKET as usize,
            SO_PEERCRED as usize,
            &mut c as *mut Ucred as usize,
            &mut len as *mut u32 as usize,
            0,
        ],
    )?;
    Ok((c.pid, c.uid, c.gid))
}
