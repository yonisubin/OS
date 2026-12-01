//! host: look up a host name or address with DNS.
//!
//! Usage: host [-t TYPE] NAME [SERVER]
//!
//! Prints the addresses of NAME (and its aliases and mail servers), or the
//! names of an IPv4 address. Names in /etc/hosts are answered from there
//! unless a SERVER or a type is given.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::dns::{self, Data};
use ulib::net::{self, Addr};
use ulib::prelude::*;

fn print(name: &str, a: &dns::Answer) -> bool {
    for r in &a.answers {
        match &r.data {
            Data::A(ip) => println!("{} has address {}", r.name, net::ip_str(*ip)),
            Data::Name(n) => match r.kind {
                dns::TYPE_CNAME => println!("{} is an alias for {n}.", r.name),
                dns::TYPE_PTR => println!("{} domain name pointer {n}.", r.name),
                _ => println!("{} name server {n}.", r.name),
            },
            Data::Mx(p, n) => println!("{} mail is handled by {p} {n}.", r.name),
            Data::Txt(t) => println!("{} descriptive text \"{t}\"", r.name),
            Data::Other(_) => println!("{} has {} record", r.name, dns::type_name(r.kind)),
        }
    }
    if a.rcode == dns::NXDOMAIN {
        println!("Host {name} not found: 3(NXDOMAIN)");
        return false;
    }
    true
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (opts, rest) = match getopt(args, "t:v") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("host: {e}");
            return 2;
        }
    };
    let qtype = match opts.iter().find(|o| o.0 == 't') {
        Some((_, t)) => match dns::type_by_name(t) {
            Some(t) => Some(t),
            None => {
                eprintln!("host: invalid type: {t}");
                return 2;
            }
        },
        None => None,
    };
    let Some(name) = rest.first() else {
        eprintln!("usage: host [-t type] name [server]");
        return 2;
    };
    let servers = match rest.get(1) {
        Some(s) => match net::resolve(s) {
            Some(ip) => vec![ip],
            None => {
                eprintln!("host: {s}: unknown server");
                return 1;
            }
        },
        None => dns::nameservers(),
    };
    if rest.len() < 2 && qtype.is_none() {
        if let Some(ip) = net::lookup_hosts(name) {
            println!("{name} has address {}", net::ip_str(ip));
            return 0;
        }
    }
    if servers.is_empty() {
        println!("Host {name} not found (no nameserver configured)");
        return 1;
    }
    let ask = |n: &str, t: u16| -> Result<dns::Answer, Errno> {
        let mut last = Errno(abi::errno::ETIMEDOUT);
        for &s in &servers {
            match dns::query(Addr::Inet(s, 53), n, t) {
                Ok(a) => return Ok(a),
                Err(e) => last = e,
            }
        }
        Err(last)
    };
    let types: Vec<u16> = match (qtype, net::parse_ip(name)) {
        (Some(t), _) => vec![t],
        (None, Some(_)) => vec![dns::TYPE_PTR],
        (None, None) => vec![dns::TYPE_A, dns::TYPE_MX],
    };
    let qname = match net::parse_ip(name) {
        Some(ip) => dns::reverse_name(ip),
        None => name.clone(),
    };
    for t in types {
        match ask(&qname, t) {
            Ok(a) => {
                if !print(name, &a) {
                    return 1;
                }
            }
            Err(e) => {
                println!(";; connection timed out; no servers could be reached ({e})");
                return 1;
            }
        }
    }
    0
}
