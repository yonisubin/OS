//! Two stacks connected by a simulated Ethernet link that can lose,
//! duplicate, reorder and delay frames.

use crate::stack::{Route, Stack};
use crate::tcp::State;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

struct Link {
    a: Stack,
    b: Stack,
    /// In flight: (deliver at, to b?, frame).
    wire: VecDeque<(u64, bool, Vec<u8>)>,
    now: u64,
    rng: u64,
    loss: u32,
    dup: u32,
    reorder: u32,
}

impl Link {
    fn new(loss: u32, dup: u32, reorder: u32) -> Link {
        let mut a = Stack::new();
        let mut b = Stack::new();
        let ea = a.add_iface("eth0", [2, 0, 0, 0, 0, 1], false);
        let eb = b.add_iface("eth0", [2, 0, 0, 0, 0, 2], false);
        a.set_addr(ea, [10, 0, 0, 1], 24);
        b.set_addr(eb, [10, 0, 0, 2], 24);
        a.ifaces[ea].up = true;
        b.ifaces[eb].up = true;
        a.tcp.iss_seed = 11;
        b.tcp.iss_seed = 99;
        Link {
            a,
            b,
            wire: VecDeque::new(),
            now: 0,
            rng: 0x1234_5678_9abc_def1,
            loss,
            dup,
            reorder,
        }
    }

    fn rand(&mut self) -> u32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 33) as u32 % 1000
    }

    /// Advances time by 1 ms, moving frames across the wire.
    fn step(&mut self) {
        self.now += 1;
        self.a.poll(self.now);
        self.b.poll(self.now);
        let mut out: Vec<(bool, Vec<u8>)> = Vec::new();
        while let Some((_, f)) = self.a.tx.pop_front() {
            out.push((true, f));
        }
        while let Some((_, f)) = self.b.tx.pop_front() {
            out.push((false, f));
        }
        for (to_b, f) in out {
            if self.rand() < self.loss {
                continue;
            }
            let delay = 2 + if self.rand() < self.reorder {
                self.rand() as u64 % 20
            } else {
                0
            };
            let at = self.now + delay;
            if self.rand() < self.dup {
                self.wire.push_back((at + 1, to_b, f.clone()));
            }
            self.wire.push_back((at, to_b, f));
        }
        let now = self.now;
        let (ready, rest): (Vec<_>, Vec<_>) = self.wire.drain(..).partition(|(t, _, _)| *t <= now);
        self.wire = rest.into();
        for (_, to_b, f) in ready {
            if to_b {
                self.b.input(1, &f);
            } else {
                self.a.input(1, &f);
            }
        }
    }
}

fn transfer(loss: u32, dup: u32, reorder: u32, size: usize) {
    let mut l = Link::new(loss, dup, reorder);
    let lst = l.b.tcp_listen([0; 4], 80, 4).unwrap();
    let c = l.a.tcp_connect(([0; 4], 0), ([10, 0, 0, 2], 80)).unwrap();
    let mut server = None;
    for _ in 0..20_000 {
        l.step();
        if server.is_none() {
            server = l.b.tcp_accept(lst).unwrap();
        }
        if server.is_some() && l.a.tcp.state(c) == Some(State::Established) {
            break;
        }
    }
    let s = server.expect("accepted");
    let data: Vec<u8> = (0..size).map(|i| (i * 7 + i / 251) as u8).collect();
    let mut sent = 0;
    let mut got: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    let mut back = 0usize;
    let mut closed = false;
    for _ in 0..2_000_000 {
        if sent < data.len() {
            if let Ok(n) = l.a.tcp_send(c, &data[sent..]) {
                sent += n;
            }
        } else if !closed {
            l.a.tcp_shutdown(c).unwrap();
            closed = true;
        }
        loop {
            match l.b.tcp_recv(s, &mut buf, false) {
                Ok(0) => break,
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(_) => break,
            }
        }
        // Echo a little back on the reverse path.
        if back < 1000 && l.b.tcp_send(s, b"ok").is_ok() {
            back += 2;
        }
        let _ = l.a.tcp_recv(c, &mut buf, false);
        l.step();
        if got.len() == data.len() && l.b.tcp.state(s) == Some(State::CloseWait) {
            break;
        }
    }
    assert_eq!(got.len(), data.len(), "all bytes arrive");
    assert!(got == data, "bytes intact and in order");
    // Close the other direction and let both ends finish.
    l.b.tcp_close(s);
    for _ in 0..30_000 {
        l.step();
    }
    assert!(
        matches!(
            l.a.tcp.state(c),
            Some(State::TimeWait) | Some(State::Closed)
        ),
        "client state {:?}",
        l.a.tcp.state(c)
    );
}

#[test]
fn tcp_clean_link() {
    transfer(0, 0, 0, 1 << 20);
}

#[test]
fn tcp_lossy_link() {
    transfer(50, 20, 100, 1 << 20);
}

#[test]
fn tcp_refused_and_ping() {
    let mut l = Link::new(0, 0, 0);
    let c = l.a.tcp_connect(([0; 4], 0), ([10, 0, 0, 2], 9)).unwrap();
    for _ in 0..100 {
        l.step();
    }
    assert_eq!(l.a.tcp.take_error(c), Some(crate::Error::ConnRefused));
    // Ping across the link and on loopback.
    let p = l.a.icmp_open();
    let req = crate::wire::build_icmp(8, 0, 0, 1, b"hi");
    l.a.icmp_send(p, [10, 0, 0, 2], &req).unwrap();
    l.a.icmp_send(p, [127, 0, 0, 1], &req).unwrap();
    for _ in 0..50 {
        l.step();
    }
    assert_eq!(l.a.icmp.get(p).unwrap().rx.len(), 2);
}

#[test]
fn udp_and_routes() {
    let mut l = Link::new(0, 0, 0);
    let ua = l.a.udp_open();
    let ub = l.b.udp_open();
    l.b.udp_bind(ub, [0; 4], 5353).unwrap();
    l.a.udp_send(ua, Some(([10, 0, 0, 2], 5353)), b"query")
        .unwrap();
    for _ in 0..20 {
        l.step();
    }
    let (src, sport, d) = l.b.udp_recv(ub).unwrap().unwrap();
    assert_eq!((src, d.as_slice()), ([10, 0, 0, 1], &b"query"[..]));
    l.b.udp_send(ub, Some((src, sport)), b"answer").unwrap();
    for _ in 0..20 {
        l.step();
    }
    assert_eq!(l.a.udp_recv(ua).unwrap().unwrap().2, b"answer");
    // Unknown port: ICMP unreachable becomes ECONNREFUSED.
    l.a.udp_send(ua, Some(([10, 0, 0, 2], 7)), b"x").unwrap();
    for _ in 0..20 {
        l.step();
    }
    assert_eq!(l.a.udp_recv(ua), Err(crate::Error::ConnRefused));
    // Default route through the peer.
    l.a.add_route(Route {
        dst: [0; 4],
        prefix: 0,
        gw: Some([10, 0, 0, 2]),
        iface: 1,
    })
    .unwrap();
    assert_eq!(l.a.route([8, 8, 8, 8]), Some((1, [10, 0, 0, 2])));
    assert_eq!(l.a.route([10, 0, 0, 9]), Some((1, [10, 0, 0, 9])));
    assert_eq!(l.a.route([127, 0, 0, 1]).map(|r| r.0), Some(0));
}

#[test]
fn loopback_tcp() {
    let mut s = Stack::new();
    let l = s.tcp_listen([127, 0, 0, 1], 7, 2).unwrap();
    let c = s.tcp_connect(([0; 4], 0), ([127, 0, 0, 1], 7)).unwrap();
    let mut acc = None;
    for t in 1..100 {
        s.poll(t);
        if acc.is_none() {
            acc = s.tcp_accept(l).unwrap();
        }
    }
    let a = acc.unwrap();
    s.tcp_send(c, b"loop").unwrap();
    for t in 100..200 {
        s.poll(t);
    }
    let mut b = [0u8; 8];
    assert_eq!(s.tcp_recv(a, &mut b, false), Ok(4));
    assert_eq!(&b[..4], b"loop");
}

#[test]
fn fuzz_does_not_panic() {
    let mut s = Stack::new();
    let e = s.add_iface("eth0", [2, 0, 0, 0, 0, 1], false);
    s.set_addr(e, [10, 0, 0, 1], 24);
    s.ifaces[e].up = true;
    let _ = s.tcp_listen([0; 4], 80, 4);
    let mut x: u64 = 42;
    for i in 0..20_000 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let len = (x % 120) as usize;
        let mut f: Vec<u8> = (0..len).map(|k| (x >> (k % 56)) as u8).collect();
        // Often make it a plausible frame to reach deeper code.
        if f.len() > 34 && i % 2 == 0 {
            f[0..6].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
            f[12] = 8;
            f[13] = 0;
            f[14] = 0x45;
        }
        s.input(e, &f);
        s.poll(i);
    }
}

#[test]
fn tcp_loss_only() {
    transfer(50, 0, 0, 1 << 18);
}
#[test]
fn tcp_duplicates_only() {
    transfer(0, 50, 0, 1 << 18);
}
#[test]
fn tcp_reordering_only() {
    transfer(0, 0, 200, 1 << 18);
}

#[test]
fn tcp_keepalive() {
    let mut l = Link::new(0, 0, 0);
    l.a.tcp.keepalive_timing = Some((1000, 100, 3));
    let lst = l.b.tcp_listen([0; 4], 80, 4).unwrap();
    let c = l.a.tcp_connect(([0; 4], 0), ([10, 0, 0, 2], 80)).unwrap();
    for _ in 0..100 {
        l.step();
    }
    let _s = l.b.tcp_accept(lst).unwrap().expect("accepted");
    l.a.tcp.set_keepalive(c, true);
    // An idle but healthy connection survives: the probes are answered.
    for _ in 0..5000 {
        l.step();
    }
    assert_eq!(l.a.tcp.state(c), Some(State::Established));
    // The peer vanishes: three unanswered probes close the connection.
    l.loss = 1000;
    for _ in 0..1500 {
        l.step();
    }
    assert_eq!(l.a.tcp.state(c), Some(State::Closed));
    assert_eq!(l.a.tcp.take_error(c), Some(crate::Error::TimedOut));
}
