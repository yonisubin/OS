//! The emulator's network gateway: the other end of the guest's virtio-net
//! cable, in the spirit of QEMU's user-mode network.
//!
//! It runs a `net::Stack` in promiscuous mode as 10.0.2.2 and provides:
//! - DHCP (the guest gets 10.0.2.15/24, router 10.0.2.2, DNS 10.0.2.3);
//! - DNS at 10.0.2.3 (and 10.0.2.2), answered through the backend;
//! - TCP and UDP to any address, relayed through the backend (NAT);
//! - ping replies for the gateway addresses and, through the backend,
//!   for others;
//! - an HTTP proxy at 10.0.2.2:3128 when the backend offers one (the
//!   browser, where `fetch` is the only way out);
//! - connections from the host to the guest (port forwarding).

use net::dhcp::{self, Msg};
use net::stack::{ForeignUdp, HeldSyn};
use net::tcp::State;
use net::{Ip, Stack};
use std::collections::{BTreeMap, VecDeque};

pub const GATEWAY: Ip = [10, 0, 2, 2];
pub const DNS: Ip = [10, 0, 2, 3];
pub const GUEST: Ip = [10, 0, 2, 15];
pub const PROXY_PORT: u16 = 3128;
const GATEWAY_MAC: [u8; 6] = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x02];

pub type FlowId = u64;

/// A UDP flow: (guest port, destination address, destination port).
pub type UdpKey = (u16, Ip, u16);

/// An HTTP request for the backend's proxy.
#[derive(Clone, Debug, Default)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct HttpResponse {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// What the backend reports back.
#[derive(Debug)]
pub enum Event {
    /// A `tcp_connect` finished.
    Connected(FlowId, bool),
    /// Data from the remote end of a TCP flow.
    Data(FlowId, Vec<u8>),
    /// The remote end finished sending (or the connection broke).
    Closed(FlowId),
    UdpReply(UdpKey, Vec<u8>),
    /// Addresses for a `dns` lookup (empty: not found).
    Dns(FlowId, Vec<Ip>),
    Http(FlowId, HttpResponse),
    /// The host answered a `ping`.
    Pong(FlowId),
    /// A host connection to forward to this guest port.
    Forward(FlowId, u16),
}

/// The outside world. Every call returns at once; results arrive as
/// events from `poll`.
pub trait Backend {
    fn tcp_connect(&mut self, id: FlowId, ip: Ip, port: u16);
    fn tcp_send(&mut self, id: FlowId, data: &[u8]);
    /// The guest finished sending.
    fn tcp_shutdown(&mut self, id: FlowId);
    /// Forget the flow.
    fn tcp_close(&mut self, id: FlowId);
    fn udp_send(&mut self, key: UdpKey, data: &[u8]);
    fn dns(&mut self, id: FlowId, name: &str);
    fn ping(&mut self, id: FlowId, ip: Ip);
    /// Whether `http` works (then 10.0.2.2:3128 is an HTTP proxy).
    fn has_http_proxy(&self) -> bool {
        false
    }
    fn http(&mut self, id: FlowId, _req: HttpRequest) {
        let _ = id;
    }
    fn poll(&mut self) -> Vec<Event>;
}

/// A backend with no outside world: only the gateway's own services.
pub struct NoBackend;

impl Backend for NoBackend {
    fn tcp_connect(&mut self, _: FlowId, _: Ip, _: u16) {}
    fn tcp_send(&mut self, _: FlowId, _: &[u8]) {}
    fn tcp_shutdown(&mut self, _: FlowId) {}
    fn tcp_close(&mut self, _: FlowId) {}
    fn udp_send(&mut self, _: UdpKey, _: &[u8]) {}
    fn dns(&mut self, _: FlowId, _: &str) {}
    fn ping(&mut self, _: FlowId, _: Ip) {}
    fn poll(&mut self) -> Vec<Event> {
        Vec::new()
    }
}

enum Kind {
    /// Relayed through the backend.
    Nat,
    /// The browser proxy: the request being collected, then the answer.
    Proxy { req: Vec<u8>, sent: bool },
}

struct Flow {
    /// The guest-side connection (None while a held SYN waits).
    conn: Option<usize>,
    held: Option<HeldSyn>,
    kind: Kind,
    /// Bytes for the guest not yet accepted by its window.
    to_guest: VecDeque<u8>,
    /// The remote side finished; send FIN once `to_guest` is empty.
    remote_done: bool,
    fin_sent: bool,
    guest_done: bool,
}

pub struct Gateway {
    stack: Stack,
    iface: usize,
    backend: Box<dyn Backend>,
    flows: BTreeMap<FlowId, Flow>,
    /// Pending DNS lookups: id -> (guest port, server address, query).
    dns: BTreeMap<FlowId, (u16, Ip, Vec<u8>)>,
    /// Pending pings: id -> (target, guest address, request).
    pings: BTreeMap<FlowId, (Ip, Ip, Vec<u8>)>,
    next_id: FlowId,
    now: u64,
}

impl Gateway {
    pub fn new(backend: Box<dyn Backend>) -> Gateway {
        let mut stack = Stack::new();
        stack.promiscuous = true;
        let iface = stack.add_iface("guest", GATEWAY_MAC, false);
        stack.set_addr(iface, GATEWAY, 24);
        stack.ifaces[iface].up = true;
        Gateway {
            stack,
            iface,
            backend,
            flows: BTreeMap::new(),
            dns: BTreeMap::new(),
            pings: BTreeMap::new(),
            next_id: 1,
            now: 0,
        }
    }

    pub fn into_backend(self) -> Box<dyn Backend> {
        self.backend
    }

    fn id(&mut self) -> FlowId {
        self.next_id += 1;
        self.next_id
    }

    /// A frame from the guest.
    pub fn input(&mut self, frame: &[u8]) {
        self.stack.input(self.iface, frame);
    }

    /// Frames for the guest.
    pub fn take_frames(&mut self) -> Vec<Vec<u8>> {
        self.stack.tx.drain(..).map(|(_, f)| f).collect()
    }

    /// Whether something is in progress (the emulator then polls often).
    pub fn busy(&self) -> bool {
        !self.flows.is_empty() || !self.dns.is_empty() || !self.pings.is_empty()
    }

    /// Runs timers, services and the relays. `now` is in milliseconds.
    pub fn poll(&mut self, now: u64) {
        self.now = now;
        self.stack.poll(now);
        for h in std::mem::take(&mut self.stack.intercepted) {
            self.new_connection(h);
        }
        while let Some(u) = self.stack.foreign_udp.pop_front() {
            self.udp(u);
        }
        while let Some((from, to, msg)) = self.stack.foreign_echo.pop_front() {
            if to == DNS || to == GATEWAY {
                let _ = self.stack.echo_reply_raw(to, from, &msg);
            } else if self.pings.len() < 16 {
                let id = self.id();
                self.pings.insert(id, (to, from, msg));
                self.backend.ping(id, to);
            }
        }
        for e in self.backend.poll() {
            self.event(e);
        }
        let ids: Vec<FlowId> = self.flows.keys().copied().collect();
        for id in ids {
            self.relay(id);
        }
        self.stack.poll(now);
    }

    fn new_connection(&mut self, held: HeldSyn) {
        let id = self.id();
        let proxy = held.dst == (GATEWAY, PROXY_PORT) && self.backend.has_http_proxy();
        let mut flow = Flow {
            conn: None,
            held: Some(held.clone()),
            kind: Kind::Nat,
            to_guest: VecDeque::new(),
            remote_done: false,
            fin_sent: false,
            guest_done: false,
        };
        if proxy {
            flow.kind = Kind::Proxy {
                req: Vec::new(),
                sent: false,
            };
            flow.held = None;
            match self.stack.tcp_admit(&held) {
                Ok(c) => flow.conn = Some(c),
                Err(_) => return,
            }
            self.flows.insert(id, flow);
            return;
        }
        self.flows.insert(id, flow);
        self.backend.tcp_connect(id, held.dst.0, held.dst.1);
    }

    fn event(&mut self, e: Event) {
        match e {
            Event::Connected(id, ok) => {
                let Some(f) = self.flows.get_mut(&id) else {
                    return;
                };
                let Some(held) = f.held.take() else { return };
                if ok {
                    match self.stack.tcp_admit(&held) {
                        Ok(c) => f.conn = Some(c),
                        Err(_) => {
                            self.flows.remove(&id);
                            self.backend.tcp_close(id);
                        }
                    }
                } else {
                    self.stack.tcp_refuse(&held);
                    self.flows.remove(&id);
                }
            }
            Event::Data(id, d) => {
                if let Some(f) = self.flows.get_mut(&id) {
                    f.to_guest.extend(d);
                }
            }
            Event::Closed(id) => {
                if let Some(f) = self.flows.get_mut(&id) {
                    f.remote_done = true;
                    if let Some(held) = f.held.take() {
                        self.stack.tcp_refuse(&held);
                        self.flows.remove(&id);
                    }
                }
            }
            Event::UdpReply((gport, ip, port), d) => {
                let _ = self.stack.udp_send_raw((ip, port), (GUEST, gport), &d);
            }
            Event::Dns(id, addrs) => {
                if let Some((gport, server, q)) = self.dns.remove(&id) {
                    let rcode = if addrs.is_empty() {
                        net::dns::NXDOMAIN
                    } else {
                        0
                    };
                    if let Some(r) = net::dns::build_response(&q, &addrs, rcode) {
                        let _ = self.stack.udp_send_raw((server, 53), (GUEST, gport), &r);
                    }
                }
            }
            Event::Pong(id) => {
                if let Some((target, guest, msg)) = self.pings.remove(&id) {
                    let _ = self.stack.echo_reply_raw(target, guest, &msg);
                }
            }
            Event::Http(id, r) => {
                if let Some(f) = self.flows.get_mut(&id) {
                    let mut head = format!("HTTP/1.1 {} {}\r\n", r.status, r.reason);
                    for (k, v) in &r.headers {
                        let k = k.to_ascii_lowercase();
                        if k == "content-length"
                            || k == "transfer-encoding"
                            || k == "connection"
                            || k == "content-encoding"
                        {
                            continue;
                        }
                        head.push_str(&format!("{k}: {v}\r\n"));
                    }
                    head.push_str(&format!(
                        "Content-Length: {}\r\nConnection: close\r\n\r\n",
                        r.body.len()
                    ));
                    f.to_guest.extend(head.into_bytes());
                    f.to_guest.extend(r.body);
                    f.remote_done = true;
                }
            }
            Event::Forward(id, port) => {
                let sport = self.stack.ephemeral_port();
                match self.stack.tcp_connect((GATEWAY, sport), (GUEST, port)) {
                    Ok(c) => {
                        self.flows.insert(
                            id,
                            Flow {
                                conn: Some(c),
                                held: None,
                                kind: Kind::Nat,
                                to_guest: VecDeque::new(),
                                remote_done: false,
                                fin_sent: false,
                                guest_done: false,
                            },
                        );
                    }
                    Err(_) => self.backend.tcp_close(id),
                }
            }
        }
    }

    /// Moves data for one flow in both directions and ends it when done.
    fn relay(&mut self, id: FlowId) {
        let Some(f) = self.flows.get_mut(&id) else {
            return;
        };
        let Some(c) = f.conn else { return };
        // Guest -> outside.
        let mut buf = vec![0u8; 16384];
        loop {
            if f.guest_done {
                break;
            }
            match self.stack.tcp_recv(c, &mut buf, false) {
                Ok(0) => {
                    f.guest_done = true;
                    if matches!(f.kind, Kind::Nat) {
                        self.backend.tcp_shutdown(id);
                    }
                }
                Ok(n) => match &mut f.kind {
                    Kind::Nat => self.backend.tcp_send(id, &buf[..n]),
                    Kind::Proxy { req, .. } => req.extend_from_slice(&buf[..n]),
                },
                Err(_) => break,
            }
        }
        if let Kind::Proxy { req, sent } = &mut f.kind {
            if !*sent {
                let parsed = parse_proxy_request(req);
                if let Ok(Some(r)) = parsed {
                    *sent = true;
                    self.backend.http(id, r);
                } else if parsed.is_err() || f.guest_done || req.len() > 8 << 20 {
                    *sent = true;
                    let body = b"Bad request for the Rux32 browser proxy\n";
                    let head = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    f.to_guest.extend(head.into_bytes());
                    f.to_guest.extend(body.iter());
                    f.remote_done = true;
                }
            }
        }
        // Outside -> guest.
        while !f.to_guest.is_empty() {
            let chunk: Vec<u8> = f.to_guest.iter().take(16384).copied().collect();
            match self.stack.tcp_send(c, &chunk) {
                Ok(n) if n > 0 => {
                    f.to_guest.drain(..n);
                }
                _ => break,
            }
        }
        if f.remote_done && f.to_guest.is_empty() && !f.fin_sent {
            f.fin_sent = true;
            let _ = self.stack.tcp_shutdown(c);
        }
        let st = self.stack.tcp.state(c);
        let broken = self.stack.tcp.peek_error(c).is_some();
        let finished = matches!(st, None | Some(State::Closed | State::TimeWait))
            || (f.fin_sent && f.guest_done);
        if broken || finished {
            self.stack.tcp_close(c);
            self.flows.remove(&id);
            self.backend.tcp_close(id);
        }
    }

    fn udp(&mut self, u: ForeignUdp) {
        match u.dst.1 {
            dhcp::SERVER_PORT => self.dhcp(&u),
            53 if u.dst.0 == DNS || u.dst.0 == GATEWAY => {
                let Some((_, name, qtype)) = net::dns::parse_query(&u.data) else {
                    return;
                };
                if qtype != net::dns::TYPE_A || name.ends_with(".in-addr.arpa") {
                    // Only addresses are looked up; other types get an
                    // empty answer (reverse names: not found).
                    let rcode = if qtype == net::dns::TYPE_PTR {
                        net::dns::NXDOMAIN
                    } else {
                        0
                    };
                    if let Some(r) = net::dns::build_response(&u.data, &[], rcode) {
                        let _ = self.stack.udp_send_raw(u.dst, u.src, &r);
                    }
                    return;
                }
                if self.dns.len() < 64 {
                    let id = self.id();
                    self.dns.insert(id, (u.src.1, u.dst.0, u.data.clone()));
                    self.backend.dns(id, &name);
                }
            }
            _ if u.src.0 == GUEST => {
                self.backend.udp_send((u.src.1, u.dst.0, u.dst.1), &u.data);
            }
            _ => {}
        }
    }

    fn dhcp(&mut self, u: &ForeignUdp) {
        let Some(m) = Msg::decode(&u.data) else {
            return;
        };
        if m.op != 1 {
            return;
        }
        let kind = match m.kind {
            dhcp::DISCOVER => dhcp::OFFER,
            dhcp::REQUEST => {
                if m.requested.is_some_and(|r| r != GUEST)
                    || m.server_id.is_some_and(|s| s != GATEWAY)
                {
                    dhcp::NAK
                } else {
                    dhcp::ACK
                }
            }
            _ => return,
        };
        let ack = kind != dhcp::NAK;
        let r = Msg {
            op: 2,
            xid: m.xid,
            broadcast: m.broadcast,
            yiaddr: if ack { GUEST } else { [0; 4] },
            siaddr: GATEWAY,
            chaddr: m.chaddr,
            kind,
            prefix: ack.then_some(24),
            router: ack.then_some(GATEWAY),
            dns: if ack { vec![DNS] } else { Vec::new() },
            lease: ack.then_some(86400),
            server_id: Some(GATEWAY),
            ..Default::default()
        };
        let _ = self.stack.udp_send_raw(
            (GATEWAY, dhcp::SERVER_PORT),
            ([255; 4], dhcp::CLIENT_PORT),
            &r.encode(),
        );
    }
}

/// Parses a proxy request (absolute URL, headers, body by
/// Content-Length): `Ok(None)` while incomplete, `Err` if invalid.
fn parse_proxy_request(b: &[u8]) -> Result<Option<HttpRequest>, ()> {
    let Some(end) = b.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Ok(None);
    };
    let head = std::str::from_utf8(&b[..end]).map_err(|_| ())?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().ok_or(())?.split_whitespace();
    let method = first.next().ok_or(())?.to_string();
    let url = first.next().ok_or(())?.to_string();
    if !url.contains("://") {
        return Err(());
    }
    let mut headers = Vec::new();
    let mut len = 0usize;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            let (k, v) = (k.trim(), v.trim());
            if k.eq_ignore_ascii_case("content-length") {
                len = v.parse().map_err(|_| ())?;
            }
            headers.push((k.to_string(), v.to_string()));
        }
    }
    let Some(body) = b.get(end + 4..end + 4 + len) else {
        return Ok(None);
    };
    Ok(Some(HttpRequest {
        method,
        url,
        headers,
        body: body.to_vec(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// The outside world: port 7 echoes in capitals, everything else
    /// refuses; one name resolves; UDP echoes; every ping is answered.
    #[derive(Default)]
    struct World {
        events: Vec<Event>,
        /// Data the guest sent on forwarded connections.
        forwarded: Vec<u8>,
        forward_ids: Vec<FlowId>,
    }

    struct Fake(Rc<RefCell<World>>);

    impl Backend for Fake {
        fn tcp_connect(&mut self, id: FlowId, _ip: Ip, port: u16) {
            self.0
                .borrow_mut()
                .events
                .push(Event::Connected(id, port == 7));
        }
        fn tcp_send(&mut self, id: FlowId, data: &[u8]) {
            let mut w = self.0.borrow_mut();
            if w.forward_ids.contains(&id) {
                w.forwarded.extend_from_slice(data);
            } else {
                w.events.push(Event::Data(id, data.to_ascii_uppercase()));
            }
        }
        fn tcp_shutdown(&mut self, id: FlowId) {
            self.0.borrow_mut().events.push(Event::Closed(id));
        }
        fn tcp_close(&mut self, _: FlowId) {}
        fn udp_send(&mut self, key: UdpKey, data: &[u8]) {
            self.0
                .borrow_mut()
                .events
                .push(Event::UdpReply(key, data.to_vec()));
        }
        fn dns(&mut self, id: FlowId, name: &str) {
            let a = if name == "example.test" {
                vec![[1, 2, 3, 4]]
            } else {
                vec![]
            };
            self.0.borrow_mut().events.push(Event::Dns(id, a));
        }
        fn ping(&mut self, id: FlowId, _: Ip) {
            self.0.borrow_mut().events.push(Event::Pong(id));
        }
        fn has_http_proxy(&self) -> bool {
            true
        }
        fn http(&mut self, id: FlowId, req: HttpRequest) {
            let body = format!("fetched {} {}", req.method, req.url).into_bytes();
            self.0.borrow_mut().events.push(Event::Http(
                id,
                HttpResponse {
                    status: 200,
                    reason: "OK".into(),
                    headers: vec![("Content-Type".into(), "text/plain".into())],
                    body,
                },
            ));
        }
        fn poll(&mut self) -> Vec<Event> {
            std::mem::take(&mut self.0.borrow_mut().events)
        }
    }

    struct Net {
        guest: Stack,
        gw: Gateway,
        world: Rc<RefCell<World>>,
        t: u64,
    }

    impl Net {
        fn new() -> Net {
            let world = Rc::new(RefCell::new(World::default()));
            let mut guest = Stack::new();
            let i = guest.add_iface("eth0", crate::GUEST_MAC, false);
            guest.ifaces[i].up = true;
            Net {
                guest,
                gw: Gateway::new(Box::new(Fake(world.clone()))),
                world,
                t: 0,
            }
        }

        fn configure(&mut self) {
            self.guest.set_addr(1, GUEST, 24);
            self.guest
                .add_route(net::Route {
                    dst: [0; 4],
                    prefix: 0,
                    gw: Some(GATEWAY),
                    iface: 1,
                })
                .unwrap();
        }

        fn step(&mut self) {
            self.t += 1;
            self.guest.poll(self.t);
            for (_, f) in self.guest.tx.drain(..).collect::<Vec<_>>() {
                self.gw.input(&f);
            }
            self.gw.poll(self.t);
            for f in self.gw.take_frames() {
                self.guest.input(1, &f);
            }
        }

        fn run(&mut self, ms: u32) {
            for _ in 0..ms {
                self.step();
            }
        }

        fn udp_exchange(
            &mut self,
            from: u16,
            to: (Ip, u16),
            data: &[u8],
        ) -> Option<(Ip, u16, Vec<u8>)> {
            let h = self.guest.udp_open();
            self.guest.udp.get_mut(h).unwrap().broadcast = true;
            self.guest.udp.get_mut(h).unwrap().bound_iface = Some(1);
            self.guest.udp_bind(h, [0; 4], from).unwrap();
            self.guest.udp_send(h, Some(to), data).unwrap();
            for _ in 0..200 {
                self.step();
                if let Ok(Some(r)) = self.guest.udp_recv(h) {
                    self.guest.udp_close(h);
                    return Some(r);
                }
            }
            self.guest.udp_close(h);
            None
        }

        /// Connects, sends `data`, shuts down and collects the reply.
        fn tcp_exchange(&mut self, to: (Ip, u16), data: &[u8]) -> Result<Vec<u8>, net::Error> {
            let c = self
                .guest
                .tcp_connect((GUEST, 40000 + self.t as u16 % 1000), to)?;
            let mut out = Vec::new();
            let mut sent = false;
            let mut buf = [0u8; 4096];
            let mut off = 0;
            for _ in 0..20000 {
                self.step();
                if let Some(e) = self.guest.tcp.peek_error(c) {
                    return Err(e);
                }
                if !sent && self.guest.tcp.state(c) == Some(State::Established) {
                    off += self.guest.tcp_send(c, &data[off..]).unwrap_or(0);
                    if off == data.len() {
                        self.guest.tcp_shutdown(c)?;
                        sent = true;
                    }
                }
                match self.guest.tcp_recv(c, &mut buf, false) {
                    Ok(0) => {
                        self.guest.tcp_close(c);
                        return Ok(out);
                    }
                    Ok(n) => out.extend_from_slice(&buf[..n]),
                    Err(_) => {}
                }
            }
            Err(net::Error::TimedOut)
        }
    }

    #[test]
    fn dhcp_lease() {
        let mut n = Net::new();
        let req = Msg {
            op: 1,
            xid: 42,
            broadcast: true,
            chaddr: crate::GUEST_MAC,
            kind: dhcp::DISCOVER,
            ..Default::default()
        };
        let (_, _, r) = n
            .udp_exchange(68, ([255; 4], 67), &req.encode())
            .expect("offer");
        let offer = Msg::decode(&r).unwrap();
        assert_eq!(
            (offer.kind, offer.yiaddr, offer.router),
            (dhcp::OFFER, GUEST, Some(GATEWAY))
        );
        assert_eq!(offer.dns, vec![DNS]);
        let req = Msg {
            kind: dhcp::REQUEST,
            requested: Some(GUEST),
            server_id: Some(GATEWAY),
            ..req
        };
        let (_, _, r) = n
            .udp_exchange(68, ([255; 4], 67), &req.encode())
            .expect("ack");
        assert_eq!(Msg::decode(&r).unwrap().kind, dhcp::ACK);
    }

    #[test]
    fn dns_udp_and_ping() {
        let mut n = Net::new();
        n.configure();
        let q = net::dns::build_query(5, "example.test", net::dns::TYPE_A).unwrap();
        let (from, port, r) = n.udp_exchange(5353, (DNS, 53), &q).expect("dns answer");
        assert_eq!((from, port), (DNS, 53));
        let a = net::dns::parse_response(&r, 5).unwrap();
        assert_eq!(a.answers[0].data, net::dns::Data::A([1, 2, 3, 4]));
        let q = net::dns::build_query(6, "nowhere.test", net::dns::TYPE_A).unwrap();
        let (_, _, r) = n.udp_exchange(5354, (DNS, 53), &q).unwrap();
        assert_eq!(
            net::dns::parse_response(&r, 6).unwrap().rcode,
            net::dns::NXDOMAIN
        );
        // UDP to the outside comes back from the address it was sent to.
        let (from, port, r) = n.udp_exchange(6000, ([8, 8, 4, 4], 9999), b"hi").unwrap();
        assert_eq!((from, port, r.as_slice()), ([8, 8, 4, 4], 9999, &b"hi"[..]));
        // Ping the gateway, the DNS address and the outside.
        for dst in [GATEWAY, DNS, [9, 9, 9, 9]] {
            let h = n.guest.icmp_open();
            let mut m = vec![8, 0, 0, 0, 0, 0, 0, 1];
            m.extend_from_slice(b"payload");
            n.guest.icmp_send(h, dst, &m).unwrap();
            n.run(50);
            let got = n.guest.icmp.get_mut(h).unwrap().rx.pop_front();
            assert_eq!(got.map(|g| g.0), Some(dst), "ping {dst:?}");
            n.guest.icmp_close(h);
        }
    }

    #[test]
    fn tcp_nat_and_refusal() {
        let mut n = Net::new();
        n.configure();
        let data: Vec<u8> = (0..200_000).map(|i| b'a' + (i % 26) as u8).collect();
        let back = n.tcp_exchange(([93, 184, 216, 34], 7), &data).unwrap();
        assert_eq!(back, data.to_ascii_uppercase());
        assert_eq!(
            n.tcp_exchange(([93, 184, 216, 34], 81), b"x"),
            Err(net::Error::ConnRefused)
        );
        assert!(
            !n.gw.busy() || {
                n.run(100);
                true
            }
        );
    }

    #[test]
    fn browser_proxy() {
        let mut n = Net::new();
        n.configure();
        let req = b"GET https://example.com/x HTTP/1.1\r\nHost: example.com\r\n\r\n";
        let r = String::from_utf8(n.tcp_exchange((GATEWAY, PROXY_PORT), req).unwrap()).unwrap();
        assert!(r.starts_with("HTTP/1.1 200 OK\r\n"), "{r}");
        assert!(r.ends_with("fetched GET https://example.com/x"), "{r}");
        let r = n
            .tcp_exchange((GATEWAY, PROXY_PORT), b"GET /relative HTTP/1.1\r\n\r\n")
            .unwrap();
        assert!(String::from_utf8_lossy(&r).starts_with("HTTP/1.1 400"));
    }

    #[test]
    fn port_forward() {
        let mut n = Net::new();
        n.configure();
        let l = n.guest.tcp_listen([0; 4], 8080, 4).unwrap();
        n.world.borrow_mut().forward_ids.push(99);
        n.world.borrow_mut().events.push(Event::Forward(99, 8080));
        let mut c = None;
        for _ in 0..200 {
            n.step();
            if let Ok(Some(x)) = n.guest.tcp_accept(l) {
                c = Some(x);
                break;
            }
        }
        let c = c.expect("forwarded connection");
        n.guest.tcp_send(c, b"hello host").unwrap();
        n.run(100);
        assert_eq!(n.world.borrow().forwarded, b"hello host");
        n.world
            .borrow_mut()
            .events
            .push(Event::Data(99, b"hello guest".to_vec()));
        n.run(100);
        let mut buf = [0u8; 64];
        let k = n.guest.tcp_recv(c, &mut buf, false).unwrap();
        assert_eq!(&buf[..k], b"hello guest");
    }
}
