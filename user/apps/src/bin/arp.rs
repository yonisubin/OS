//! arp: show or flush the ARP cache.
//!
//! Usage: arp [-a | -n]
//!        arp -d ADDRESS|all
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::net;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    if args.get(1).map(|s| s.as_str()) == Some("-d") {
        let Some(t) = args.get(2) else {
            eprintln!("usage: arp -d address|all");
            return 2;
        };
        let ip = if t == "all" {
            Some([0; 4])
        } else {
            net::resolve(t)
        };
        let Some(ip) = ip else {
            eprintln!("arp: {t}: unknown host");
            return 1;
        };
        return match net::arp_delete(ip) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("arp: {e}");
                1
            }
        };
    }
    let t = net::arp_table();
    if t.is_empty() {
        println!("arp: no entries");
        return 0;
    }
    println!("{:<16}{:<20}Iface", "Address", "HWaddress");
    for (ip, mac, dev) in t {
        println!("{ip:<16}{mac:<20}{dev}");
    }
    0
}
