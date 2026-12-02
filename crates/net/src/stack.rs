//! The IPv4 stack: interfaces, routing, ARP, IPv4 (with reassembly),
//! ICMP and UDP sockets. TCP lives in `tcp.rs` and plugs in here.
//!
//! The stack does no I/O itself. Received frames go in through `input`,
//! frames to send come out of `tx`, and `poll(now_ms)` runs timers and
//! loopback delivery.

use crate::tcp::Tcp;
use crate::wire::*;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    AddrInUse,
    AddrNotAvail,
    NoRoute,
    MsgSize,
    NotConnected,
    IsConnected,
    Invalid,
    WouldBlock,
    ConnRefused,
    ConnReset,
    TimedOut,
    BadHandle,
    Closed,
}

pub type Result<T> = core::result::Result<T, Error>;

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub rx_packets: u64,
    pub rx_bytes: u64,
    pub tx_packets: u64,
    pub tx_bytes: u64,
    pub rx_dropped: u64,
}

#[derive(Clone, Debug)]
pub struct Iface {
    pub name: String,
    pub mac: Mac,
    pub ip: Option<Ip>,
    pub prefix: u8,
    pub up: bool,
    pub loopback: bool,
    pub mtu: usize,
    pub stats: Stats,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub dst: Ip,
    pub prefix: u8,
    pub gw: Option<Ip>,
    pub iface: usize,
}

struct Pending {
    iface: usize,
    next_hop: Ip,
    packets: Vec<Vec<u8>>,
    sent_at: u64,
    tries: u32,
}

struct Reasm {
    key: (Ip, Ip, u16, u8),
    data: Vec<u8>,
    have: Vec<(usize, usize)>,
    total: Option<usize>,
    deadline: u64,
}

pub struct IcmpSock {
    pub ident: u16,
    pub rx: VecDeque<(Ip, Vec<u8>)>,
    pub ttl: u8,
}

pub struct UdpSock {
    pub local: Option<(Ip, u16)>,
    pub remote: Option<(Ip, u16)>,
    pub rx: VecDeque<(Ip, u16, Vec<u8>)>,
    pub broadcast: bool,
    pub reuse: bool,
    /// Bound to this interface (for DHCP before an address exists).
    pub bound_iface: Option<usize>,
    pub error: Option<Error>,
}

/// A slab of sockets addressed by small integer handles.
pub struct Slab<T> {
    items: Vec<Option<T>>,
}

impl<T> Default for Slab<T> {
    fn default() -> Self {
        Slab { items: Vec::new() }
    }
}

impl<T> Slab<T> {
    pub fn insert(&mut self, v: T) -> usize {
        if let Some(i) = self.items.iter().position(|x| x.is_none()) {
            self.items[i] = Some(v);
            return i;
        }
        self.items.push(Some(v));
        self.items.len() - 1
    }
    pub fn get(&self, i: usize) -> Option<&T> {
        self.items.get(i).and_then(|x| x.as_ref())
    }
    pub fn get_mut(&mut self, i: usize) -> Option<&mut T> {
        self.items.get_mut(i).and_then(|x| x.as_mut())
    }
    pub fn remove(&mut self, i: usize) -> Option<T> {
        self.items.get_mut(i).and_then(|x| x.take())
    }
    pub fn iter(&self) -> impl Iterator<Item = (usize, &T)> {
        self.items
            .iter()
            .enumerate()
            .filter_map(|(i, x)| x.as_ref().map(|v| (i, v)))
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (usize, &mut T)> {
        self.items
            .iter_mut()
            .enumerate()
            .filter_map(|(i, x)| x.as_mut().map(|v| (i, v)))
    }
}

pub struct Stack {
    pub ifaces: Vec<Iface>,
    pub routes: Vec<Route>,
    pub arp: BTreeMap<Ip, (Mac, u64, usize)>,
    pending: Vec<Pending>,
    reasm: Vec<Reasm>,
    /// Frames to transmit: (interface, Ethernet frame).
    pub tx: VecDeque<(usize, Vec<u8>)>,
    loop_q: VecDeque<Vec<u8>>,
    pub now: u64,
    ip_id: u16,
    next_port: u16,
    next_ident: u16,
    pub icmp: Slab<IcmpSock>,
    pub udp: Slab<UdpSock>,
    pub tcp: Tcp,
    /// Incremented whenever socket state may have changed (wake-ups).
    pub events: u64,
    /// Gateway mode (the emulator's NAT): accept packets for any address,
    /// answer ARP for neighbours, and hand traffic that no socket wants to
    /// the owner through the queues below.
    pub promiscuous: bool,
    /// Connection attempts nobody listens for (promiscuous): the SYN is
    /// held here until the owner calls `tcp_admit` (accept it) or
    /// `tcp_refuse`. Repeated SYNs for a held attempt are dropped.
    pub intercepted: Vec<HeldSyn>,
    /// UDP datagrams no socket wanted (promiscuous).
    pub foreign_udp: VecDeque<ForeignUdp>,
    /// Echo requests to other addresses (promiscuous): (from, to, message).
    pub foreign_echo: VecDeque<(Ip, Ip, Vec<u8>)>,
}

/// A held connection attempt (promiscuous mode).
#[derive(Clone, Debug)]
pub struct HeldSyn {
    pub src: (Ip, u16),
    pub dst: (Ip, u16),
    segment: Vec<u8>,
}

/// A UDP datagram for an address or port nobody listens on.
#[derive(Clone, Debug)]
pub struct ForeignUdp {
    pub src: (Ip, u16),
    pub dst: (Ip, u16),
    pub data: Vec<u8>,
}

pub const ARP_TTL: u64 = 300_000;
const ARP_RETRY: u64 = 1000;
const ARP_TRIES: u32 = 3;
const UDP_QUEUE: usize = 64;
const DEFAULT_TTL: u8 = 64;

impl Default for Stack {
    fn default() -> Self {
        Self::new()
    }
}

impl Stack {
    pub fn new() -> Stack {
        let mut s = Stack {
            ifaces: Vec::new(),
            routes: Vec::new(),
            arp: BTreeMap::new(),
            pending: Vec::new(),
            reasm: Vec::new(),
            tx: VecDeque::new(),
            loop_q: VecDeque::new(),
            now: 0,
            ip_id: 1,
            next_port: 49152,
            next_ident: 1,
            icmp: Slab::default(),
            udp: Slab::default(),
            tcp: Tcp::default(),
            events: 0,
            promiscuous: false,
            intercepted: Vec::new(),
            foreign_udp: VecDeque::new(),
            foreign_echo: VecDeque::new(),
        };
        let lo = s.add_iface("lo", [0; 6], true);
        s.set_addr(lo, [127, 0, 0, 1], 8);
        s.ifaces[lo].up = true;
        s.ifaces[lo].mtu = 65535;
        s
    }

    pub fn add_iface(&mut self, name: &str, mac: Mac, loopback: bool) -> usize {
        self.ifaces.push(Iface {
            name: String::from(name),
            mac,
            ip: None,
            prefix: 0,
            up: false,
            loopback,
            mtu: 1500,
            stats: Stats::default(),
        });
        self.ifaces.len() - 1
    }

    pub fn iface_by_name(&self, name: &str) -> Option<usize> {
        self.ifaces.iter().position(|i| i.name == name)
    }

    pub fn set_addr(&mut self, iface: usize, ip: Ip, prefix: u8) {
        if let Some(i) = self.ifaces.get_mut(iface) {
            i.ip = if ip == [0; 4] { None } else { Some(ip) };
            i.prefix = prefix.min(32);
        }
    }

    pub fn add_route(&mut self, r: Route) -> Result<()> {
        if r.iface >= self.ifaces.len() {
            return Err(Error::Invalid);
        }
        self.routes
            .retain(|x| !(x.dst == r.dst && x.prefix == r.prefix));
        self.routes.push(r);
        Ok(())
    }

    pub fn del_route(&mut self, dst: Ip, prefix: u8) -> Result<()> {
        let n = self.routes.len();
        self.routes
            .retain(|x| !(x.dst == dst && x.prefix == prefix));
        if self.routes.len() == n {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn is_local(&self, ip: Ip) -> bool {
        ip[0] == 127 || self.ifaces.iter().any(|i| i.up && i.ip == Some(ip))
    }

    /// The interface and next hop for `dst`: connected networks first,
    /// then the longest matching route.
    pub fn route(&self, dst: Ip) -> Option<(usize, Ip)> {
        let mut best: Option<(u8, usize, Ip)> = None;
        for (k, i) in self.ifaces.iter().enumerate() {
            if let (true, Some(ip)) = (i.up, i.ip) {
                if same_net(ip, dst, i.prefix) && best.is_none_or(|b| i.prefix > b.0) {
                    best = Some((i.prefix, k, dst));
                }
            }
        }
        for r in &self.routes {
            if !self.ifaces[r.iface].up || !same_net(r.dst, dst, r.prefix) {
                continue;
            }
            if best.is_none_or(|b| r.prefix > b.0) {
                best = Some((r.prefix, r.iface, r.gw.unwrap_or(dst)));
            }
        }
        best.map(|(_, i, h)| (i, h))
    }

    /// Source address for sending to `dst`.
    pub fn source_for(&self, dst: Ip) -> Option<Ip> {
        if dst[0] == 127 {
            return Some([127, 0, 0, 1]);
        }
        if self.is_local(dst) {
            return Some(dst);
        }
        let (i, _) = self.route(dst)?;
        self.ifaces[i].ip
    }

    fn next_id(&mut self) -> u16 {
        self.ip_id = self.ip_id.wrapping_add(1);
        self.ip_id
    }

    /// Sends an IPv4 packet. `via` forces an interface (broadcasts).
    pub fn send_ip(
        &mut self,
        src: Option<Ip>,
        dst: Ip,
        proto: u8,
        payload: &[u8],
        ttl: u8,
        via: Option<usize>,
    ) -> Result<()> {
        let id = self.next_id();
        if dst != [255; 4] && self.is_local(dst) && via.is_none() {
            let s = src.unwrap_or(dst);
            let pkt = build_ipv4(s, dst, proto, id, ttl, payload);
            let lo = &mut self.ifaces[0].stats;
            lo.tx_packets += 1;
            lo.tx_bytes += pkt.len() as u64;
            self.loop_q.push_back(pkt);
            return Ok(());
        }
        let (iface, hop) = if dst == [255; 4] {
            let i = via
                .or_else(|| self.ifaces.iter().position(|i| i.up && !i.loopback))
                .ok_or(Error::NoRoute)?;
            (i, dst)
        } else if let Some(i) = via {
            (i, self.route(dst).map_or(dst, |r| r.1))
        } else {
            self.route(dst).ok_or(Error::NoRoute)?
        };
        let s = src.or(self.ifaces[iface].ip).unwrap_or([0; 4]);
        if payload.len() + 20 > self.ifaces[iface].mtu {
            return Err(Error::MsgSize);
        }
        let pkt = build_ipv4(s, dst, proto, id, ttl, payload);
        self.send_on(iface, hop, pkt);
        Ok(())
    }

    fn send_on(&mut self, iface: usize, hop: Ip, pkt: Vec<u8>) {
        let mac = if hop == [255; 4] {
            Some(BROADCAST_MAC)
        } else if let (Some(ip), p) = (self.ifaces[iface].ip, self.ifaces[iface].prefix) {
            // Directed broadcast of the local network.
            let bcast = u32::from_be_bytes(ip) | !u32::from_be_bytes(mask_of(p));
            if p < 31 && u32::from_be_bytes(hop) == bcast {
                Some(BROADCAST_MAC)
            } else {
                self.arp.get(&hop).filter(|e| e.1 > self.now).map(|e| e.0)
            }
        } else {
            self.arp.get(&hop).filter(|e| e.1 > self.now).map(|e| e.0)
        };
        match mac {
            Some(m) => self.emit(iface, m, ETH_IPV4, &pkt),
            None => {
                if let Some(p) = self
                    .pending
                    .iter_mut()
                    .find(|p| p.next_hop == hop && p.iface == iface)
                {
                    if p.packets.len() < 16 {
                        p.packets.push(pkt);
                    }
                } else {
                    self.pending.push(Pending {
                        iface,
                        next_hop: hop,
                        packets: alloc::vec![pkt],
                        sent_at: self.now,
                        tries: 1,
                    });
                    self.arp_request(iface, hop);
                }
            }
        }
    }

    fn emit(&mut self, iface: usize, dst: Mac, ethertype: u16, payload: &[u8]) {
        let i = &mut self.ifaces[iface];
        let f = build_eth(dst, i.mac, ethertype, payload);
        i.stats.tx_packets += 1;
        i.stats.tx_bytes += f.len() as u64;
        self.tx.push_back((iface, f));
    }

    fn arp_request(&mut self, iface: usize, ip: Ip) {
        let i = &self.ifaces[iface];
        let a = Arp {
            op: ARP_REQUEST,
            sha: i.mac,
            spa: i.ip.unwrap_or([0; 4]),
            tha: [0; 6],
            tpa: ip,
        };
        let p = build_arp(&a);
        self.emit(iface, BROADCAST_MAC, ETH_ARP, &p);
    }

    /// Processes a received Ethernet frame.
    pub fn input(&mut self, iface: usize, frame: &[u8]) {
        let Some(eth) = parse_eth(frame) else {
            return;
        };
        {
            let i = &mut self.ifaces[iface];
            if !i.up {
                return;
            }
            if eth.dst != i.mac && eth.dst != BROADCAST_MAC {
                return;
            }
            i.stats.rx_packets += 1;
            i.stats.rx_bytes += frame.len() as u64;
        }
        match eth.ethertype {
            ETH_ARP => self.arp_input(iface, eth.payload),
            ETH_IPV4 => {
                let Some(ip) = parse_ipv4(eth.payload) else {
                    self.ifaces[iface].stats.rx_dropped += 1;
                    return;
                };
                let my = self.ifaces[iface].ip;
                let for_us = self.promiscuous
                    || Some(ip.dst) == my
                    || ip.dst == [255; 4]
                    || my.is_none()
                    || my.is_some_and(|m| {
                        let p = self.ifaces[iface].prefix;
                        u32::from_be_bytes(ip.dst)
                            == u32::from_be_bytes(m) | !u32::from_be_bytes(mask_of(p))
                    });
                if !for_us {
                    self.ifaces[iface].stats.rx_dropped += 1;
                    return;
                }
                // Learn the sender's hardware address from traffic on our net.
                if let Some(m) = my {
                    if same_net(m, ip.src, self.ifaces[iface].prefix) && ip.src != [0; 4] {
                        self.arp
                            .insert(ip.src, (eth.src, self.now + ARP_TTL, iface));
                    }
                }
                let pkt = eth.payload.to_vec();
                self.ip_input(iface, &pkt);
            }
            _ => {}
        }
    }

    fn arp_input(&mut self, iface: usize, p: &[u8]) {
        let Some(a) = parse_arp(p) else { return };
        let my = self.ifaces[iface].ip;
        // In gateway mode, answer for every other address on the network.
        let proxy = self.promiscuous
            && a.tpa != a.spa
            && a.tpa != [0; 4]
            && my.is_some_and(|m| same_net(m, a.tpa, self.ifaces[iface].prefix));
        if a.spa != [0; 4] && (Some(a.tpa) == my || proxy || self.arp.contains_key(&a.spa)) {
            self.arp.insert(a.spa, (a.sha, self.now + ARP_TTL, iface));
            // Flush packets waiting for this address.
            if let Some(k) = self.pending.iter().position(|p| p.next_hop == a.spa) {
                let p = self.pending.remove(k);
                for pkt in p.packets {
                    self.emit(p.iface, a.sha, ETH_IPV4, &pkt);
                }
            }
        }
        if a.op == ARP_REQUEST && (Some(a.tpa) == my || proxy) {
            let r = Arp {
                op: ARP_REPLY,
                sha: self.ifaces[iface].mac,
                spa: a.tpa,
                tha: a.sha,
                tpa: a.spa,
            };
            let b = build_arp(&r);
            self.emit(iface, a.sha, ETH_ARP, &b);
        }
    }

    fn ip_input(&mut self, iface: usize, raw: &[u8]) {
        let Some(ip) = parse_ipv4(raw) else { return };
        if ip.more_frags || ip.frag_off > 0 {
            let key = (ip.src, ip.dst, ip.id, ip.proto);
            let deadline = self.now + 30_000;
            let k = match self.reasm.iter().position(|r| r.key == key) {
                Some(k) => k,
                None => {
                    if self.reasm.len() >= 16 {
                        self.reasm.remove(0);
                    }
                    self.reasm.push(Reasm {
                        key,
                        data: Vec::new(),
                        have: Vec::new(),
                        total: None,
                        deadline,
                    });
                    self.reasm.len() - 1
                }
            };
            let r = &mut self.reasm[k];
            let end = ip.frag_off + ip.payload.len();
            if end > 65535 {
                self.reasm.remove(k);
                return;
            }
            if r.data.len() < end {
                r.data.resize(end, 0);
            }
            r.data[ip.frag_off..end].copy_from_slice(ip.payload);
            r.have.push((ip.frag_off, end));
            if !ip.more_frags {
                r.total = Some(end);
            }
            let Some(total) = r.total else { return };
            r.have.sort();
            let mut covered = 0;
            for &(a, b) in &r.have {
                if a > covered {
                    return;
                }
                covered = covered.max(b);
            }
            if covered < total {
                return;
            }
            let r = self.reasm.remove(k);
            let (src, dst, proto) = (ip.src, ip.dst, ip.proto);
            self.deliver(iface, src, dst, proto, &r.data[..total]);
            return;
        }
        let (src, dst, proto, payload) = (ip.src, ip.dst, ip.proto, ip.payload.to_vec());
        self.deliver(iface, src, dst, proto, &payload);
    }

    fn deliver(&mut self, iface: usize, src: Ip, dst: Ip, proto: u8, payload: &[u8]) {
        match proto {
            PROTO_ICMP => self.icmp_input(src, dst, payload),
            PROTO_UDP => self.udp_input(iface, src, dst, payload),
            PROTO_TCP => {
                if self.promiscuous && self.intercept_tcp(src, dst, payload) {
                    return;
                }
                let out = self.tcp.input(self.now, src, dst, payload);
                self.flush_tcp(out);
            }
            _ => {}
        }
    }

    fn icmp_input(&mut self, src: Ip, dst: Ip, p: &[u8]) {
        let Some(m) = parse_icmp(p) else { return };
        match m.kind {
            ICMP_ECHO_REQUEST if self.promiscuous && !self.is_local(dst) => {
                if self.foreign_echo.len() < 64 {
                    self.foreign_echo.push_back((src, dst, p.to_vec()));
                    self.events += 1;
                }
            }
            ICMP_ECHO_REQUEST if dst != [255; 4] => {
                let reply = build_icmp(ICMP_ECHO_REPLY, 0, m.id, m.seq, m.payload);
                let _ = self.send_ip(Some(dst), src, PROTO_ICMP, &reply, DEFAULT_TTL, None);
            }
            ICMP_ECHO_REPLY => {
                for (_, s) in self.icmp.iter_mut() {
                    if s.ident == m.id && s.rx.len() < 64 {
                        s.rx.push_back((src, p.to_vec()));
                        self.events += 1;
                    }
                }
            }
            ICMP_UNREACHABLE => {
                // The original IP header + 8 bytes follow: refuse UDP.
                if let Some(orig) = parse_ipv4_lenient(m.payload) {
                    if orig.0 == PROTO_UDP && orig.2.len() >= 4 {
                        let sport = u16::from_be_bytes([orig.2[0], orig.2[1]]);
                        for (_, s) in self.udp.iter_mut() {
                            if s.local.is_some_and(|l| l.1 == sport) {
                                s.error = Some(Error::ConnRefused);
                                self.events += 1;
                            }
                        }
                    }
                    if orig.0 == PROTO_TCP {
                        self.tcp.unreachable(orig.1, orig.2);
                        self.events += 1;
                    }
                }
            }
            _ => {}
        }
    }

    fn udp_input(&mut self, _iface: usize, src: Ip, dst: Ip, p: &[u8]) {
        let Some(u) = parse_udp(src, dst, p) else {
            return;
        };
        let bcast = dst == [255; 4] || !self.is_local(dst);
        let mut delivered = false;
        for (_, s) in self.udp.iter_mut() {
            let Some((lip, lport)) = s.local else {
                continue;
            };
            if lport != u.dst_port || (lip != [0; 4] && lip != dst && !bcast) {
                continue;
            }
            if let Some((rip, rport)) = s.remote {
                if rip != src || rport != u.src_port {
                    continue;
                }
            }
            if s.rx.len() < UDP_QUEUE {
                s.rx.push_back((src, u.src_port, u.payload.to_vec()));
            }
            delivered = true;
            self.events += 1;
            if !bcast {
                break;
            }
        }
        if !delivered && self.promiscuous {
            if self.foreign_udp.len() < 256 {
                self.foreign_udp.push_back(ForeignUdp {
                    src: (src, u.src_port),
                    dst: (dst, u.dst_port),
                    data: u.payload.to_vec(),
                });
                self.events += 1;
            }
            return;
        }
        if !delivered && !bcast {
            // Port unreachable: IP header + first 8 bytes of the datagram.
            let hdr = build_ipv4(src, dst, PROTO_UDP, 0, DEFAULT_TTL, &p[..p.len().min(8)]);
            let msg = build_icmp(ICMP_UNREACHABLE, 3, 0, 0, &hdr);
            let _ = self.send_ip(Some(dst), src, PROTO_ICMP, &msg, DEFAULT_TTL, None);
        }
    }

    /// Runs timers and loopback delivery. Call often (every few ms).
    pub fn poll(&mut self, now: u64) {
        self.now = now;
        let mut guard = 0;
        while let Some(pkt) = self.loop_q.pop_front() {
            let lo = &mut self.ifaces[0].stats;
            lo.rx_packets += 1;
            lo.rx_bytes += pkt.len() as u64;
            self.ip_input(0, &pkt);
            guard += 1;
            if guard > 256 {
                break;
            }
        }
        // ARP retries.
        let mut k = 0;
        while k < self.pending.len() {
            if self.now >= self.pending[k].sent_at + ARP_RETRY {
                if self.pending[k].tries >= ARP_TRIES {
                    let p = self.pending.remove(k);
                    self.tcp.unreachable(p.next_hop, &[]);
                    self.events += 1;
                    continue;
                }
                self.pending[k].tries += 1;
                self.pending[k].sent_at = self.now;
                let (i, h) = (self.pending[k].iface, self.pending[k].next_hop);
                self.arp_request(i, h);
            }
            k += 1;
        }
        let now = self.now;
        self.reasm.retain(|r| r.deadline > now);
        let out = self.tcp.poll(now);
        self.flush_tcp(out);
    }

    /// Sends segments produced by TCP.
    pub(crate) fn flush_tcp(&mut self, out: Vec<(Ip, Ip, Vec<u8>)>) {
        if !out.is_empty() || self.tcp.changed {
            self.events += 1;
            self.tcp.changed = false;
        }
        for (src, dst, seg) in out {
            let _ = self.send_ip(Some(src), dst, PROTO_TCP, &seg, DEFAULT_TTL, None);
        }
    }

    /// Whether there is work for `poll` right now (loopback traffic).
    pub fn has_loopback(&self) -> bool {
        !self.loop_q.is_empty()
    }

    // ---- ICMP echo sockets (ping) ----

    pub fn icmp_open(&mut self) -> usize {
        let ident = self.next_ident;
        self.next_ident = self.next_ident.wrapping_add(1).max(1);
        self.icmp.insert(IcmpSock {
            ident,
            rx: VecDeque::new(),
            ttl: DEFAULT_TTL,
        })
    }

    /// Sends an ICMP message (8-byte header included); the identifier of
    /// echo requests is replaced by the socket's.
    pub fn icmp_send(&mut self, h: usize, dst: Ip, msg: &[u8]) -> Result<usize> {
        let s = self.icmp.get(h).ok_or(Error::BadHandle)?;
        if msg.len() < 8 {
            return Err(Error::Invalid);
        }
        let (ident, ttl) = (s.ident, s.ttl);
        let seq = u16::from_be_bytes([msg[6], msg[7]]);
        let pkt = build_icmp(msg[0], msg[1], ident, seq, &msg[8..]);
        let src = self.source_for(dst);
        self.send_ip(src, dst, PROTO_ICMP, &pkt, ttl, None)?;
        Ok(msg.len())
    }

    pub fn icmp_close(&mut self, h: usize) {
        self.icmp.remove(h);
    }

    // ---- UDP ----

    pub fn udp_open(&mut self) -> usize {
        self.udp.insert(UdpSock {
            local: None,
            remote: None,
            rx: VecDeque::new(),
            broadcast: false,
            reuse: false,
            bound_iface: None,
            error: None,
        })
    }

    fn port_in_use(&self, ip: Ip, port: u16, except: usize) -> bool {
        self.udp.iter().any(|(i, s)| {
            i != except
                && s.local.is_some_and(|(lip, lp)| {
                    lp == port && (lip == ip || lip == [0; 4] || ip == [0; 4]) && !s.reuse
                })
        })
    }

    pub fn ephemeral_port(&mut self) -> u16 {
        for _ in 0..16384 {
            let p = self.next_port;
            self.next_port = if self.next_port == 65535 {
                49152
            } else {
                self.next_port + 1
            };
            if !self.port_in_use([0; 4], p, usize::MAX) && !self.tcp.port_in_use(p) {
                return p;
            }
        }
        0
    }

    pub fn udp_bind(&mut self, h: usize, ip: Ip, port: u16) -> Result<()> {
        if ip != [0; 4] && !self.is_local(ip) && ip != [255; 4] {
            return Err(Error::AddrNotAvail);
        }
        if self.udp.get(h).ok_or(Error::BadHandle)?.local.is_some() {
            return Err(Error::Invalid);
        }
        let port = if port == 0 {
            self.ephemeral_port()
        } else {
            port
        };
        let reuse = self.udp.get(h).is_some_and(|s| s.reuse);
        if !reuse && self.port_in_use(ip, port, h) {
            return Err(Error::AddrInUse);
        }
        self.udp.get_mut(h).ok_or(Error::BadHandle)?.local = Some((ip, port));
        Ok(())
    }

    pub fn udp_connect(&mut self, h: usize, ip: Ip, port: u16) -> Result<()> {
        if self.udp.get(h).ok_or(Error::BadHandle)?.local.is_none() {
            self.udp_bind(h, [0; 4], 0)?;
        }
        self.udp.get_mut(h).ok_or(Error::BadHandle)?.remote = Some((ip, port));
        Ok(())
    }

    pub fn udp_send(&mut self, h: usize, to: Option<(Ip, u16)>, data: &[u8]) -> Result<usize> {
        if self.udp.get(h).ok_or(Error::BadHandle)?.local.is_none() {
            self.udp_bind(h, [0; 4], 0)?;
        }
        let s = self.udp.get(h).ok_or(Error::BadHandle)?;
        let (dst, dport) = to.or(s.remote).ok_or(Error::NotConnected)?;
        if dst == [255; 4] && !s.broadcast {
            return Err(Error::Invalid);
        }
        let (lip, lport) = s.local.unwrap();
        let via = s.bound_iface;
        if data.len() > 65507 {
            return Err(Error::MsgSize);
        }
        let src = if lip != [0; 4] {
            lip
        } else {
            self.source_for(dst).unwrap_or([0; 4])
        };
        let seg = build_udp(src, dst, lport, dport, data);
        self.send_ip(Some(src), dst, PROTO_UDP, &seg, DEFAULT_TTL, via)?;
        Ok(data.len())
    }

    pub fn udp_recv(&mut self, h: usize) -> Result<Option<(Ip, u16, Vec<u8>)>> {
        let s = self.udp.get_mut(h).ok_or(Error::BadHandle)?;
        if let Some(e) = s.error.take() {
            return Err(e);
        }
        Ok(s.rx.pop_front())
    }

    pub fn udp_close(&mut self, h: usize) {
        self.udp.remove(h);
    }

    /// Gateway mode: holds a SYN for an address and port nobody listens
    /// on (see `intercepted`). Returns true if the segment was taken.
    fn intercept_tcp(&mut self, src: Ip, dst: Ip, seg: &[u8]) -> bool {
        let Some((h, _)) = parse_tcp(src, dst, seg) else {
            return false;
        };
        if h.flags & TCP_SYN == 0 || h.flags & TCP_ACK != 0 {
            return false;
        }
        if self.tcp.has_conn_for(src, dst, h.src_port, h.dst_port) {
            return false;
        }
        let (s, d) = ((src, h.src_port), (dst, h.dst_port));
        if !self.intercepted.iter().any(|x| x.src == s && x.dst == d) && self.intercepted.len() < 64
        {
            self.intercepted.push(HeldSyn {
                src: s,
                dst: d,
                segment: seg.to_vec(),
            });
            self.events += 1;
        }
        true
    }

    /// Accepts a held connection: returns the established-to-be connection
    /// handle (it completes the handshake on its own).
    pub fn tcp_admit(&mut self, held: &HeldSyn) -> Result<usize> {
        let l = self.tcp.listen(held.dst, 1)?;
        let out = self
            .tcp
            .input(self.now, held.src.0, held.dst.0, &held.segment);
        self.flush_tcp(out);
        // The handshake's first step created a child of the listener.
        let child = self
            .tcp
            .conns
            .iter()
            .find(|(_, c)| c.parent == Some(l))
            .map(|(i, _)| i);
        if let Some(c) = child {
            if let Some(cc) = self.tcp.conns.get_mut(c) {
                cc.parent = None;
            }
        }
        self.tcp.conns.remove(l);
        child.ok_or(Error::Invalid)
    }

    /// Refuses a held connection (the guest gets a reset).
    pub fn tcp_refuse(&mut self, held: &HeldSyn) {
        let out = self
            .tcp
            .input(self.now, held.src.0, held.dst.0, &held.segment);
        self.flush_tcp(out);
    }

    /// Sends a UDP datagram from any address (gateway mode replies).
    pub fn udp_send_raw(&mut self, src: (Ip, u16), dst: (Ip, u16), data: &[u8]) -> Result<()> {
        if data.len() > 65507 {
            return Err(Error::MsgSize);
        }
        let seg = build_udp(src.0, dst.0, src.1, dst.1, data);
        self.send_ip(Some(src.0), dst.0, PROTO_UDP, &seg, DEFAULT_TTL, None)
    }

    /// Answers an echo request taken from `foreign_echo`.
    pub fn echo_reply_raw(&mut self, from: Ip, to: Ip, request: &[u8]) -> Result<()> {
        let m = parse_icmp(request).ok_or(Error::Invalid)?;
        let reply = build_icmp(ICMP_ECHO_REPLY, 0, m.id, m.seq, m.payload);
        self.send_ip(Some(from), to, PROTO_ICMP, &reply, DEFAULT_TTL, None)
    }

    /// Removes expired ARP entries (call occasionally).
    pub fn expire_arp(&mut self) {
        let now = self.now;
        self.arp.retain(|_, e| e.1 > now);
    }
}

/// Parses an IPv4 header quoted inside an ICMP error (no length or
/// checksum checks): (protocol, destination, first payload bytes).
fn parse_ipv4_lenient(p: &[u8]) -> Option<(u8, Ip, &[u8])> {
    if p.len() < 20 {
        return None;
    }
    let ihl = (p[0] & 15) as usize * 4;
    if ihl < 20 || p.len() < ihl {
        return None;
    }
    Some((p[9], p[16..20].try_into().ok()?, &p[ihl..]))
}

// ---- TCP wrappers (they flush produced segments) ----

impl Stack {
    fn flush(&mut self) {
        let out = core::mem::take(&mut self.tcp.out);
        self.flush_tcp(out);
    }

    pub fn tcp_listen(&mut self, ip: Ip, port: u16, backlog: usize) -> Result<usize> {
        if ip != [0; 4] && !self.is_local(ip) {
            return Err(Error::AddrNotAvail);
        }
        let port = if port == 0 {
            self.ephemeral_port()
        } else {
            port
        };
        self.tcp.listen((ip, port), backlog)
    }

    /// Connects from `local` (port 0 = ephemeral, address 0 = automatic).
    pub fn tcp_connect(&mut self, local: (Ip, u16), remote: (Ip, u16)) -> Result<usize> {
        let src = if local.0 != [0; 4] {
            local.0
        } else {
            self.source_for(remote.0).ok_or(Error::NoRoute)?
        };
        let port = if local.1 == 0 {
            self.ephemeral_port()
        } else {
            local.1
        };
        let h = self.tcp.connect(self.now, (src, port), remote)?;
        self.flush();
        Ok(h)
    }

    pub fn tcp_accept(&mut self, l: usize) -> Result<Option<usize>> {
        self.tcp.accept(l)
    }

    pub fn tcp_send(&mut self, h: usize, data: &[u8]) -> Result<usize> {
        let r = self.tcp.send(self.now, h, data);
        self.flush();
        r
    }

    pub fn tcp_recv(&mut self, h: usize, buf: &mut [u8], peek: bool) -> Result<usize> {
        let r = self.tcp.recv(self.now, h, buf, peek);
        self.flush();
        r
    }

    pub fn tcp_shutdown(&mut self, h: usize) -> Result<()> {
        let r = self.tcp.shutdown_write(self.now, h);
        self.flush();
        r
    }

    pub fn tcp_close(&mut self, h: usize) {
        self.tcp.close(self.now, h);
        self.flush();
    }

    pub fn tcp_abort(&mut self, h: usize) {
        self.tcp.abort(h);
        self.flush();
    }
}
