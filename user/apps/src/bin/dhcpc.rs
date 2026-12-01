//! dhcpc: configure a network interface with DHCP.
//!
//! Usage: dhcpc [-q] [-n] [-t TRIES] [IFACE]
//!
//! Broadcasts a DHCP discover on IFACE (default eth0), requests the
//! offered address, then sets the interface address and netmask, the
//! default route and /etc/resolv.conf. -n only prints the lease without
//! applying it; -q prints nothing on success; -t sets how many times each
//! message is sent (default 4, two seconds apart). Needs root.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use netproto::dhcp::{self, Msg};
use ulib::net::{self, Addr};
use ulib::prelude::*;

fn parse_mac(s: &str) -> [u8; 6] {
    let mut m = [0u8; 6];
    for (i, p) in s.split(':').take(6).enumerate() {
        m[i] = u8::from_str_radix(p, 16).unwrap_or(0);
    }
    m
}

/// Sends `msg` (broadcast) and waits for a reply of one of `kinds`.
fn exchange(fd: i32, msg: &Msg, kinds: &[u8], tries: u32) -> Option<Msg> {
    let bcast = Addr::Inet([255; 4], dhcp::SERVER_PORT);
    let mut buf = vec![0u8; 1500];
    for _ in 0..tries {
        if let Err(e) = net::send_to(fd, &msg.encode(), Some(&bcast), 0) {
            eprintln!("dhcpc: send: {e}");
            return None;
        }
        let deadline = ulib::time::uptime_ms() + 2000;
        while ulib::time::uptime_ms() < deadline {
            let Ok((n, _)) = net::recv_from(fd, &mut buf, 0) else {
                break;
            };
            if let Some(r) = Msg::decode(&buf[..n]) {
                if r.op == 2 && r.xid == msg.xid && kinds.contains(&r.kind) {
                    return Some(r);
                }
            }
        }
    }
    None
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (opts, rest) = match getopt(args, "qnt:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("dhcpc: {e}");
            return 2;
        }
    };
    let quiet = opts.iter().any(|o| o.0 == 'q');
    let dry = opts.iter().any(|o| o.0 == 'n');
    let tries = opts
        .iter()
        .find(|o| o.0 == 't')
        .and_then(|o| o.1.parse().ok())
        .unwrap_or(4u32)
        .max(1);
    let ifc = rest.first().map_or("eth0", |s| s.as_str());
    let Some(info) = net::ifaces().into_iter().find(|i| i.name == ifc) else {
        eprintln!("dhcpc: {ifc}: no such interface");
        return 1;
    };
    if !info.up() {
        if let Err(e) = net::set_up(ifc, true) {
            eprintln!("dhcpc: {ifc}: {e}");
            return 1;
        }
    }
    use abi::net::*;
    let fd = match net::socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0) {
        Ok(fd) => fd,
        Err(e) => {
            eprintln!("dhcpc: socket: {e}");
            return 1;
        }
    };
    let setup = (|| {
        net::set_opt_int(fd, SOL_SOCKET, SO_REUSEADDR, 1)?;
        net::set_opt_int(fd, SOL_SOCKET, SO_BROADCAST, 1)?;
        let mut dev = [0u8; 16];
        dev[..ifc.len().min(15)].copy_from_slice(&ifc.as_bytes()[..ifc.len().min(15)]);
        net::set_opt_bytes(fd, SOL_SOCKET, SO_BINDTODEVICE, &dev)?;
        net::bind(fd, &Addr::Inet([0; 4], dhcp::CLIENT_PORT))?;
        net::set_recv_timeout(fd, 500)
    })();
    if let Err(e) = setup {
        eprintln!("dhcpc: {ifc}: {e}");
        return 1;
    }
    let mut r = [0u8; 4];
    let _ = sys::getrandom(&mut r);
    let host = sys::uname()
        .ok()
        .map(|u| {
            let end = u.nodename.iter().position(|&b| b == 0).unwrap_or(65);
            String::from_utf8_lossy(&u.nodename[..end]).into_owned()
        })
        .filter(|h| !h.is_empty());
    let mut msg = Msg {
        op: 1,
        xid: u32::from_le_bytes(r),
        broadcast: true,
        chaddr: parse_mac(&info.mac),
        kind: dhcp::DISCOVER,
        hostname: host,
        ..Default::default()
    };
    let Some(offer) = exchange(fd, &msg, &[dhcp::OFFER], tries) else {
        eprintln!("dhcpc: {ifc}: no DHCP offer");
        let _ = sys::close(fd);
        return 1;
    };
    msg.kind = dhcp::REQUEST;
    msg.requested = Some(offer.yiaddr);
    msg.server_id = offer.server_id.or(Some(offer.siaddr));
    let Some(ack) = exchange(fd, &msg, &[dhcp::ACK, dhcp::NAK], tries) else {
        eprintln!("dhcpc: {ifc}: no reply to the request");
        let _ = sys::close(fd);
        return 1;
    };
    let _ = sys::close(fd);
    if ack.kind == dhcp::NAK {
        eprintln!("dhcpc: {ifc}: the server refused the address");
        return 1;
    }
    let prefix = ack.prefix.unwrap_or(24);
    let server = ack.server_id.unwrap_or(ack.siaddr);
    if !quiet || dry {
        let mut line = format!(
            "dhcpc: {ifc}: leased {}/{prefix} from {}",
            net::ip_str(ack.yiaddr),
            net::ip_str(server)
        );
        if let Some(g) = ack.router {
            line.push_str(&format!(", router {}", net::ip_str(g)));
        }
        if !ack.dns.is_empty() {
            let d: Vec<String> = ack.dns.iter().map(|&a| net::ip_str(a)).collect();
            line.push_str(&format!(", dns {}", d.join(" ")));
        }
        if let Some(l) = ack.lease {
            line.push_str(&format!(", lease {l} s"));
        }
        println!("{line}");
    }
    if dry {
        return 0;
    }
    if let Err(e) = net::set_addr(ifc, ack.yiaddr, Some(prefix)) {
        eprintln!("dhcpc: {ifc}: setting the address: {e}");
        return 1;
    }
    if let Some(g) = ack.router {
        let _ = net::del_route([0; 4], 0);
        if let Err(e) = net::add_route([0; 4], 0, Some(g), Some(ifc)) {
            eprintln!("dhcpc: default route: {e}");
        }
    }
    if !ack.dns.is_empty() {
        let mut conf = String::from("# Written by dhcpc.\n");
        if let Some(d) = &ack.domain {
            conf.push_str(&format!("search {d}\n"));
        }
        for d in &ack.dns {
            conf.push_str(&format!("nameserver {}\n", net::ip_str(*d)));
        }
        if let Err(e) = fs::write("/etc/resolv.conf", conf.as_bytes()) {
            eprintln!("dhcpc: /etc/resolv.conf: {e}");
        }
    }
    0
}
