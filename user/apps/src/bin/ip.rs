//! ip: show and change interfaces, addresses, routes and neighbours.
//!
//! Usage: ip addr [show [dev IFACE]]
//!        ip addr add|del ADDRESS/PREFIX dev IFACE
//!        ip link [show]
//!        ip link set IFACE up|down
//!        ip route [show]
//!        ip route add|del default|NET/PREFIX [via GATEWAY] [dev IFACE]
//!        ip neigh [show] | ip neigh flush all
//!
//! Object names may be abbreviated (a, l, r, n).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::net;
use ulib::prelude::*;

fn flags(i: &net::Iface) -> String {
    let mut v = Vec::new();
    v.push(if i.loopback() {
        "LOOPBACK"
    } else {
        "BROADCAST"
    });
    if i.up() {
        v.push("UP");
        v.push("LOWER_UP");
    }
    v.join(",")
}

fn show_link(n: usize, i: &net::Iface, addrs: bool) {
    println!(
        "{}: {}: <{}> mtu {} state {}",
        n + 1,
        i.name,
        flags(i),
        i.mtu,
        if i.up() { "UP" } else { "DOWN" }
    );
    let kind = if i.loopback() { "loopback" } else { "ether" };
    println!("    link/{kind} {}", i.mac);
    if addrs && i.addr != [0; 4] {
        println!(
            "    inet {}/{} scope {}",
            net::ip_str(i.addr),
            i.prefix,
            if i.loopback() { "host" } else { "global" }
        );
    }
}

fn opt<'a>(a: &[&'a str], key: &str) -> Option<&'a str> {
    a.iter()
        .position(|x| *x == key)
        .and_then(|k| a.get(k + 1).copied())
}

fn report(r: Result<(), Errno>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("ip: {e}");
            2
        }
    }
}

fn addr(a: &[&str]) -> i32 {
    match a.first().copied().unwrap_or("show") {
        "show" | "list" | "ls" => {
            let dev = opt(a, "dev");
            for (n, i) in net::ifaces().iter().enumerate() {
                if dev.is_none_or(|d| d == i.name) {
                    show_link(n, i, true);
                }
            }
            0
        }
        c @ ("add" | "del") => {
            let (Some(cidr), Some(dev)) = (a.get(1), opt(a, "dev")) else {
                eprintln!("usage: ip addr {c} ADDRESS/PREFIX dev IFACE");
                return 1;
            };
            let Some((ip, p)) = net::parse_cidr(cidr) else {
                eprintln!("ip: {cidr}: bad address");
                return 1;
            };
            let ip = if c == "add" { ip } else { [0; 4] };
            report(net::set_addr(dev, ip, Some(p.unwrap_or(32))))
        }
        x => {
            eprintln!("ip addr: unknown command '{x}'");
            1
        }
    }
}

fn link(a: &[&str]) -> i32 {
    match a.first().copied().unwrap_or("show") {
        "show" | "list" | "ls" => {
            for (n, i) in net::ifaces().iter().enumerate() {
                show_link(n, i, false);
            }
            0
        }
        "set" => {
            let Some(dev) = a.get(1) else {
                eprintln!("usage: ip link set IFACE up|down");
                return 1;
            };
            let dev = if *dev == "dev" {
                a.get(2).copied().unwrap_or("")
            } else {
                dev
            };
            if a.contains(&"up") {
                report(net::set_up(dev, true))
            } else if a.contains(&"down") {
                report(net::set_up(dev, false))
            } else {
                eprintln!("ip link set: say up or down");
                1
            }
        }
        x => {
            eprintln!("ip link: unknown command '{x}'");
            1
        }
    }
}

fn route(a: &[&str]) -> i32 {
    match a.first().copied().unwrap_or("show") {
        "show" | "list" | "ls" => {
            for r in net::routes() {
                let dst = if r.prefix == 0 {
                    String::from("default")
                } else {
                    format!("{}/{}", net::ip_str(r.dst), r.prefix)
                };
                if r.gw != [0; 4] {
                    println!("{dst} via {} dev {}", net::ip_str(r.gw), r.dev);
                } else {
                    println!("{dst} dev {} scope link", r.dev);
                }
            }
            0
        }
        c @ ("add" | "del" | "delete") => {
            let Some(d) = a.get(1) else {
                eprintln!("usage: ip route {c} default|NET/PREFIX [via GW] [dev IFACE]");
                return 1;
            };
            let (dst, p) = if *d == "default" {
                ([0; 4], 0)
            } else {
                match net::parse_cidr(d) {
                    Some((ip, p)) => (ip, p.unwrap_or(32)),
                    None => {
                        eprintln!("ip: {d}: bad prefix");
                        return 1;
                    }
                }
            };
            if c == "add" {
                let gw = opt(a, "via").and_then(net::parse_ip);
                let dev = opt(a, "dev");
                if gw.is_none() && dev.is_none() {
                    eprintln!("ip route add: need via or dev");
                    return 1;
                }
                report(net::add_route(dst, p, gw, dev))
            } else {
                report(net::del_route(dst, p))
            }
        }
        x => {
            eprintln!("ip route: unknown command '{x}'");
            1
        }
    }
}

fn neigh(a: &[&str]) -> i32 {
    match a.first().copied().unwrap_or("show") {
        "show" | "list" | "ls" => {
            for (ip, mac, dev) in net::arp_table() {
                println!("{ip} dev {dev} lladdr {mac} REACHABLE");
            }
            0
        }
        "flush" => report(net::arp_delete([0; 4])),
        x => {
            eprintln!("ip neigh: unknown command '{x}'");
            1
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let a: Vec<&str> = args[1..].iter().map(|s| s.as_str()).collect();
    let Some(obj) = a.first() else {
        eprintln!("usage: ip addr|link|route|neigh [command]");
        return 1;
    };
    let rest = &a[1..];
    let pick = |full: &str| full.starts_with(obj) && !obj.is_empty();
    if pick("address") {
        addr(rest)
    } else if pick("link") {
        link(rest)
    } else if pick("route") {
        route(rest)
    } else if pick("neighbour") || pick("neighbor") {
        neigh(rest)
    } else {
        eprintln!("ip: unknown object '{obj}'");
        1
    }
}
