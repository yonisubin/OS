//! route: show or change the IPv4 routing table.
//!
//! Usage: route [-n]
//!        route add|del default gw GATEWAY [dev IFACE]
//!        route add|del -net|-host ADDRESS [netmask MASK] [gw GATEWAY] [dev IFACE]
//!
//! ADDRESS may also be written as a.b.c.d/prefix. Directly connected
//! networks come from the interface addresses and are always listed.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::net;
use ulib::prelude::*;

fn show() {
    println!("Kernel IP routing table");
    println!(
        "{:<16}{:<16}{:<16}{:<6}Iface",
        "Destination", "Gateway", "Genmask", "Flags"
    );
    for r in net::routes() {
        let mut flags = String::from("U");
        if r.gw != [0; 4] {
            flags.push('G');
        }
        if r.prefix == 32 {
            flags.push('H');
        }
        let dst = if r.prefix == 0 {
            String::from("default")
        } else {
            net::ip_str(r.dst)
        };
        println!(
            "{:<16}{:<16}{:<16}{:<6}{}",
            dst,
            net::ip_str(r.gw),
            net::ip_str(net::prefix_mask(r.prefix)),
            flags,
            r.dev
        );
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let a: Vec<&str> = args[1..]
        .iter()
        .map(|s| s.as_str())
        .filter(|s| *s != "-n" && *s != "-e")
        .collect();
    if a.is_empty() {
        show();
        return 0;
    }
    let add = match a[0] {
        "add" => true,
        "del" | "delete" => false,
        x => {
            eprintln!("route: unknown command '{x}'");
            return 2;
        }
    };
    let mut dst: Option<([u8; 4], Option<u8>)> = None;
    let mut host = false;
    let mut mask: Option<u8> = None;
    let mut gw = None;
    let mut dev = None;
    let mut k = 1;
    while k < a.len() {
        let next = a.get(k + 1).copied();
        match a[k] {
            "default" => dst = Some(([0; 4], Some(0))),
            "-net" => {}
            "-host" => host = true,
            "netmask" => {
                mask = next.and_then(net::parse_ip).and_then(net::mask_prefix);
                k += 1;
            }
            "gw" => {
                gw = next.and_then(net::resolve);
                k += 1;
            }
            "dev" => {
                dev = next;
                k += 1;
            }
            x => match net::parse_cidr(x) {
                Some(d) => dst = Some(d),
                None => {
                    eprintln!("route: {x}: bad address");
                    return 2;
                }
            },
        }
        k += 1;
    }
    let Some((ip, p)) = dst else {
        eprintln!("route: missing destination");
        return 2;
    };
    let classful = match ip[0] {
        0..=127 => 8,
        128..=191 => 16,
        _ => 24,
    };
    let prefix = p.or(mask).unwrap_or(if host { 32 } else { classful });
    let r = if add {
        if gw.is_none() && dev.is_none() {
            eprintln!("route: need a gateway or a device");
            return 2;
        }
        net::add_route(ip, prefix, gw, dev)
    } else {
        net::del_route(ip, prefix)
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("route: {e}");
            1
        }
    }
}
