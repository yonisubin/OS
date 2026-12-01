//! nslookup: query a DNS server for a host name or address.
//!
//! Usage: nslookup [-type=TYPE] NAME [SERVER]
//!
//! Queries SERVER (default: the first nameserver in /etc/resolv.conf).
//! An IPv4 address as NAME does a reverse (PTR) lookup. TYPE is A (the
//! default), NS, CNAME, PTR, MX or TXT.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::dns::{self, Data};
use ulib::net::{self, Addr};
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut qtype = None;
    let mut rest = Vec::new();
    for a in &args[1..] {
        if let Some(t) = a
            .strip_prefix("-type=")
            .or_else(|| a.strip_prefix("-query="))
        {
            match dns::type_by_name(t) {
                Some(t) => qtype = Some(t),
                None => {
                    eprintln!("nslookup: unknown query type {t}");
                    return 2;
                }
            }
        } else {
            rest.push(a.as_str());
        }
    }
    let Some(&name) = rest.first() else {
        eprintln!("usage: nslookup [-type=TYPE] name [server]");
        return 2;
    };
    let server = match rest.get(1) {
        Some(s) => match net::resolve(s) {
            Some(ip) => ip,
            None => {
                eprintln!("nslookup: {s}: unknown server");
                return 2;
            }
        },
        None => match dns::nameservers().first() {
            Some(&ip) => ip,
            None => {
                eprintln!("nslookup: no nameserver in /etc/resolv.conf");
                return 1;
            }
        },
    };
    let (qname, qtype) = match net::parse_ip(name) {
        Some(ip) => (dns::reverse_name(ip), qtype.unwrap_or(dns::TYPE_PTR)),
        None => (String::from(name), qtype.unwrap_or(dns::TYPE_A)),
    };
    let s = net::ip_str(server);
    println!("Server:\t\t{s}");
    println!("Address:\t{s}#53");
    println!();
    let a = match dns::query(Addr::Inet(server, 53), &qname, qtype) {
        Ok(a) => a,
        Err(e) => {
            println!(";; connection timed out; no servers could be reached ({e})");
            return 1;
        }
    };
    if a.rcode == dns::NXDOMAIN {
        println!("** server can't find {name}: NXDOMAIN");
        return 1;
    }
    if a.answers.is_empty() {
        println!("*** Can't find {name}: No answer");
        return 1;
    }
    if !a.authoritative {
        println!("Non-authoritative answer:");
    }
    for r in &a.answers {
        match &r.data {
            Data::A(ip) => {
                println!("Name:\t{}", r.name);
                println!("Address: {}", net::ip_str(*ip));
            }
            Data::Name(n) => match r.kind {
                dns::TYPE_CNAME => println!("{}\tcanonical name = {n}.", r.name),
                dns::TYPE_PTR => println!("{}\tname = {n}.", r.name),
                _ => println!("{}\tnameserver = {n}.", r.name),
            },
            Data::Mx(p, n) => println!("{}\tmail exchanger = {p} {n}.", r.name),
            Data::Txt(t) => println!("{}\ttext = \"{t}\"", r.name),
            Data::Other(d) => {
                println!("{}\t{} ({} bytes)", r.name, dns::type_name(r.kind), d.len())
            }
        }
    }
    0
}
