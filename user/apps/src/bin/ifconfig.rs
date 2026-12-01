//! ifconfig: show or configure network interfaces.
//!
//! Usage: ifconfig [-a] [IFACE [ADDRESS[/PREFIX]] [netmask MASK] [up|down]]
//!
//! Without arguments, shows the interfaces that are up (-a: all of them).
//! With an interface name only, shows that interface. Otherwise sets its
//! address, netmask and state (root only).
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::net;
use ulib::prelude::*;

fn flag_names(i: &net::Iface) -> String {
    let mut v = Vec::new();
    if i.up() {
        v.push("UP");
    }
    if i.loopback() {
        v.push("LOOPBACK");
    } else {
        v.push("BROADCAST");
    }
    if i.up() {
        v.push("RUNNING");
    }
    v.join(",")
}

fn show(i: &net::Iface) {
    println!(
        "{}: flags={}<{}>  mtu {}",
        i.name,
        i.flags,
        flag_names(i),
        i.mtu
    );
    if i.addr != [0; 4] {
        let mask = net::prefix_mask(i.prefix);
        print!(
            "        inet {}  netmask {}",
            net::ip_str(i.addr),
            net::ip_str(mask)
        );
        if !i.loopback() {
            let b = [
                i.addr[0] | !mask[0],
                i.addr[1] | !mask[1],
                i.addr[2] | !mask[2],
                i.addr[3] | !mask[3],
            ];
            print!("  broadcast {}", net::ip_str(b));
        }
        println!();
    }
    if i.loopback() {
        println!("        loop");
    } else {
        println!("        ether {}", i.mac);
    }
    println!(
        "        RX packets {}  bytes {} ({})  dropped {}",
        i.rx_packets,
        i.rx_bytes,
        human_size(i.rx_bytes),
        i.rx_dropped
    );
    println!(
        "        TX packets {}  bytes {} ({})",
        i.tx_packets,
        i.tx_bytes,
        human_size(i.tx_bytes)
    );
    println!();
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut rest: Vec<&str> = args[1..].iter().map(|s| s.as_str()).collect();
    let all = rest.first() == Some(&"-a");
    if all {
        rest.remove(0);
    }
    let list = net::ifaces();
    let Some(name) = rest.first().copied() else {
        for i in list.iter().filter(|i| all || i.up()) {
            show(i);
        }
        return 0;
    };
    let Some(iface) = list.iter().find(|i| i.name == name) else {
        eprintln!("ifconfig: {name}: no such interface");
        return 1;
    };
    if rest.len() == 1 {
        show(iface);
        return 0;
    }
    let fail = |what: &str, e: Errno| {
        eprintln!("ifconfig: {name}: {what}: {e}");
        1
    };
    let mut k = 1;
    while k < rest.len() {
        let w = rest[k];
        match w {
            "up" | "down" => {
                if let Err(e) = net::set_up(name, w == "up") {
                    return fail(w, e);
                }
            }
            "netmask" => {
                k += 1;
                let Some(m) = rest.get(k).and_then(|m| net::parse_ip(m)) else {
                    eprintln!("ifconfig: netmask needs an address");
                    return 1;
                };
                let Some(p) = net::mask_prefix(m) else {
                    eprintln!("ifconfig: {}: bad netmask", rest[k]);
                    return 1;
                };
                let cur = net::ifaces()
                    .into_iter()
                    .find(|i| i.name == name)
                    .map_or([0; 4], |i| i.addr);
                if let Err(e) = net::set_addr(name, cur, Some(p)) {
                    return fail("netmask", e);
                }
            }
            a => {
                let Some((ip, p)) = net::parse_cidr(a) else {
                    eprintln!("ifconfig: {a}: bad address");
                    return 1;
                };
                if let Err(e) = net::set_addr(name, ip, p) {
                    return fail("address", e);
                }
            }
        }
        k += 1;
    }
    0
}
