//! The desktop network backend: guest connections become host sockets.
//!
//! Like QEMU's user-mode network, no privileges are needed: TCP and UDP
//! go out through ordinary sockets, names are resolved with the host's
//! resolver, and 10.0.2.2 means the host itself. Each connection has a
//! thread that reads from the host socket; results come back through a
//! channel that `poll` drains.

use rux_emu_core::netgw::{Backend, Event, FlowId, UdpKey};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{
    IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket,
};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::Duration;

enum Msg {
    Event(Event),
    Stream(FlowId, TcpStream),
}

pub struct HostBackend {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    tcp: HashMap<FlowId, TcpStream>,
    udp: HashMap<UdpKey, UdpSocket>,
}

/// The host address for a guest destination (10.0.2.2 is the host).
fn host_addr(ip: [u8; 4], port: u16) -> SocketAddr {
    let ip = if ip == [10, 0, 2, 2] {
        Ipv4Addr::LOCALHOST
    } else {
        Ipv4Addr::from(ip)
    };
    SocketAddr::new(IpAddr::V4(ip), port)
}

/// Reads a host stream until it ends, reporting data and the end.
fn pump(id: FlowId, mut s: TcpStream, tx: Sender<Msg>) {
    let mut buf = vec![0u8; 32768];
    loop {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => {
                let _ = tx.send(Msg::Event(Event::Closed(id)));
                return;
            }
            Ok(n) => {
                if tx
                    .send(Msg::Event(Event::Data(id, buf[..n].to_vec())))
                    .is_err()
                {
                    return;
                }
            }
        }
    }
}

impl HostBackend {
    /// `forwards` lists (host address, guest port) pairs to forward.
    pub fn new(forwards: &[(SocketAddr, u16)]) -> Result<HostBackend, String> {
        let (tx, rx) = channel();
        for &(addr, guest_port) in forwards {
            // A port already in use only loses that forward.
            let l = match TcpListener::bind(addr) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("rux-emu: --hostfwd {addr}: {e} (forward skipped)");
                    continue;
                }
            };
            let tx = tx.clone();
            thread::spawn(move || {
                // Forwarded flows get ids from the top of the range.
                let first: FlowId = (1 << 62) + ((guest_port as u64) << 32) + 1;
                for (id, s) in (first..).zip(l.incoming().flatten()) {
                    let Ok(reader) = s.try_clone() else { continue };
                    if tx.send(Msg::Stream(id, s)).is_err()
                        || tx.send(Msg::Event(Event::Forward(id, guest_port))).is_err()
                    {
                        return;
                    }
                    let tx = tx.clone();
                    thread::spawn(move || pump(id, reader, tx));
                }
            });
        }
        Ok(HostBackend {
            tx,
            rx,
            tcp: HashMap::new(),
            udp: HashMap::new(),
        })
    }
}

impl Backend for HostBackend {
    fn tcp_connect(&mut self, id: FlowId, ip: [u8; 4], port: u16) {
        let tx = self.tx.clone();
        thread::spawn(move || {
            match TcpStream::connect_timeout(&host_addr(ip, port), Duration::from_secs(15)) {
                Ok(s) => {
                    let _ = s.set_nodelay(true);
                    let Ok(reader) = s.try_clone() else {
                        let _ = tx.send(Msg::Event(Event::Connected(id, false)));
                        return;
                    };
                    let _ = tx.send(Msg::Stream(id, s));
                    let _ = tx.send(Msg::Event(Event::Connected(id, true)));
                    pump(id, reader, tx);
                }
                Err(_) => {
                    let _ = tx.send(Msg::Event(Event::Connected(id, false)));
                }
            }
        });
    }

    fn tcp_send(&mut self, id: FlowId, data: &[u8]) {
        if let Some(s) = self.tcp.get_mut(&id) {
            if s.write_all(data).is_err() {
                let _ = s.shutdown(Shutdown::Both);
            }
        }
    }

    fn tcp_shutdown(&mut self, id: FlowId) {
        if let Some(s) = self.tcp.get(&id) {
            let _ = s.shutdown(Shutdown::Write);
        }
    }

    fn tcp_close(&mut self, id: FlowId) {
        if let Some(s) = self.tcp.remove(&id) {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    fn udp_send(&mut self, key: UdpKey, data: &[u8]) {
        if !self.udp.contains_key(&key) {
            let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
                return;
            };
            if sock.connect(host_addr(key.1, key.2)).is_err() {
                return;
            }
            let (Ok(reader), tx) = (sock.try_clone(), self.tx.clone()) else {
                return;
            };
            // The flow ends after a minute without replies.
            let _ = reader.set_read_timeout(Some(Duration::from_secs(60)));
            thread::spawn(move || {
                let mut buf = vec![0u8; 65536];
                while let Ok(n) = reader.recv(&mut buf) {
                    if tx
                        .send(Msg::Event(Event::UdpReply(key, buf[..n].to_vec())))
                        .is_err()
                    {
                        return;
                    }
                }
            });
            self.udp.insert(key, sock);
        }
        if let Some(s) = self.udp.get(&key) {
            let _ = s.send(data);
        }
    }

    fn dns(&mut self, id: FlowId, name: &str) {
        let (tx, name) = (self.tx.clone(), name.to_string());
        thread::spawn(move || {
            let addrs: Vec<[u8; 4]> = (name.as_str(), 0)
                .to_socket_addrs()
                .map(|it| {
                    it.filter_map(|a| match a.ip() {
                        IpAddr::V4(v) => Some(v.octets()),
                        IpAddr::V6(_) => None,
                    })
                    .collect()
                })
                .unwrap_or_default();
            let mut uniq: Vec<[u8; 4]> = Vec::new();
            for a in addrs {
                if !uniq.contains(&a) {
                    uniq.push(a);
                }
            }
            let _ = tx.send(Msg::Event(Event::Dns(id, uniq)));
        });
    }

    fn ping(&mut self, id: FlowId, ip: [u8; 4]) {
        // Unprivileged: a host that accepts or refuses a TCP connection
        // is alive.
        let tx = self.tx.clone();
        thread::spawn(move || {
            for port in [80, 443] {
                let r =
                    TcpStream::connect_timeout(&host_addr(ip, port), Duration::from_millis(1500));
                let alive = match r {
                    Ok(_) => true,
                    Err(e) => e.kind() == std::io::ErrorKind::ConnectionRefused,
                };
                if alive {
                    let _ = tx.send(Msg::Event(Event::Pong(id)));
                    return;
                }
            }
        });
    }

    fn poll(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Stream(id, s) => {
                    self.tcp.insert(id, s);
                }
                Msg::Event(e) => out.push(e),
            }
        }
        out
    }
}

/// Parses `--hostfwd tcp:[ADDR]:HOSTPORT-:GUESTPORT`.
pub fn parse_hostfwd(s: &str) -> Result<(SocketAddr, u16), String> {
    let bad = || format!("--hostfwd {s}: expected tcp:[ADDR]:HOSTPORT-:GUESTPORT");
    let rest = s.strip_prefix("tcp:").ok_or_else(bad)?;
    let (host, guest) = rest.split_once("-:").ok_or_else(bad)?;
    let guest: u16 = guest.parse().map_err(|_| bad())?;
    let (addr, port) = match host.rsplit_once(':') {
        Some((a, p)) => (a, p),
        None => ("", host),
    };
    let ip: Ipv4Addr = if addr.is_empty() {
        Ipv4Addr::LOCALHOST
    } else {
        addr.parse().map_err(|_| bad())?
    };
    let port: u16 = port.parse().map_err(|_| bad())?;
    Ok((SocketAddr::new(IpAddr::V4(ip), port), guest))
}
