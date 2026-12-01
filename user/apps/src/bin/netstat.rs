//! netstat: list network connections and listening sockets (also `ss`).
//!
//! Usage: netstat [-t] [-u] [-x] [-l] [-a] [-n] [-r] [-i]
//!        ss [-t] [-u] [-x] [-l] [-a] [-n]
//!
//! -t TCP, -u UDP, -x Unix sockets (all three when none is given); -l only
//! listening sockets, -a listening and connected ones (default:
//! connected only). -n is accepted for compatibility (addresses are
//! always numeric). -r prints the routing table, -i interface counters.
#![no_std]
#![no_main]

#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

fn table(path: &str) -> Vec<Vec<String>> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .skip(1)
        .map(|l| l.split_whitespace().map(String::from).collect())
        .collect()
}

fn star(a: &str) -> String {
    a.replace("0.0.0.0:0", "0.0.0.0:*")
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let ss = fs::basename(&args[0]) == "ss";
    let (flags, _) = parse_flags(args);
    let f = |c: char| flags.contains(&c);
    if f('r') {
        return process::run("/bin/route", &["route", "-n"]).unwrap_or(1);
    }
    if f('i') {
        println!(
            "{:<8}{:>8}{:>12}{:>8}{:>12}{:>8}",
            "Iface", "MTU", "RX-OK", "RX-DRP", "TX-OK", ""
        );
        for i in ulib::net::ifaces() {
            println!(
                "{:<8}{:>8}{:>12}{:>8}{:>12}",
                i.name, i.mtu, i.rx_packets, i.rx_dropped, i.tx_packets
            );
        }
        return 0;
    }
    let none = !f('t') && !f('u') && !f('x');
    let (tcp, udp, unix) = (f('t') || none, f('u') || none, f('x') || none);
    let (listening, all) = (f('l'), f('a'));
    let show = |is_listen: bool| all || (listening == is_listen);
    let mut out = Out::new();
    if ss {
        out.line(&format!(
            "{:<6}{:<11}{:>7} {:>7} {:<22}{:<22}",
            "Netid", "State", "Recv-Q", "Send-Q", "Local Address:Port", "Peer Address:Port"
        ));
    } else {
        let what = if listening && !all {
            "only servers"
        } else if all {
            "servers and established"
        } else {
            "w/o servers"
        };
        out.line(&format!("Active Internet connections ({what})"));
        out.line(&format!(
            "{:<6}{:>7}{:>7} {:<24}{:<24}State",
            "Proto", "Recv-Q", "Send-Q", "Local Address", "Foreign Address"
        ));
    }
    let row = |out: &mut Out, proto: &str, rq: &str, sq: &str, l: &str, r: &str, st: &str| {
        if ss {
            let st = match st {
                "ESTABLISHED" => "ESTAB",
                "" => "UNCONN",
                s => s,
            };
            out.line(&format!("{proto:<6}{st:<11}{rq:>7} {sq:>7} {l:<22}{r:<22}"));
        } else {
            out.line(&format!("{proto:<6}{rq:>7}{sq:>7} {l:<24}{r:<24}{st}"));
        }
    };
    if tcp {
        for c in table("/proc/net/tcp") {
            if c.len() < 5 {
                continue;
            }
            if show(c[2] == "LISTEN") {
                row(&mut out, "tcp", &c[3], &c[4], &c[0], &star(&c[1]), &c[2]);
            }
        }
    }
    if udp {
        for c in table("/proc/net/udp") {
            if c.len() < 3 {
                continue;
            }
            // Unconnected UDP sockets count as "listening".
            let listen = c[1].ends_with(":0");
            if show(listen) {
                row(&mut out, "udp", &c[2], "0", &c[0], &star(&c[1]), "");
            }
        }
    }
    if unix {
        let rows: Vec<Vec<String>> = table("/proc/net/unix")
            .into_iter()
            .filter(|c| c.len() >= 3 && show(c[2] == "LISTEN"))
            .collect();
        if !rows.is_empty() && !ss {
            out.line("Active UNIX domain sockets");
            out.line(&format!("{:<8}{:<13}Path", "Type", "State"));
        }
        for c in rows {
            if ss {
                row(&mut out, "u_str", "0", "0", &c[0], "*", &c[2]);
            } else {
                out.line(&format!("{:<8}{:<13}{}", c[1], c[2], c[0]));
            }
        }
    }
    0
}
