//! tlsinfo: connect with TLS 1.3 and describe the connection.
//!
//! Usage: tlsinfo [-k] [--cacert FILE] HOST[:PORT]
//!
//! Prints the cipher suite, the negotiated application protocol, each
//! certificate the server sent (subject, issuer, key, validity) and
//! whether the chain verifies for HOST. -k connects even when it does not.
//! Exits 0 when the certificate verifies, 1 otherwise.
#![no_std]
#![no_main]

use apps::http;
use ulib::net::{self, Addr, Stream};
use ulib::prelude::*;

fn date(t: i64) -> String {
    let (y, mo, d, h, mi, ..) = ulib::time::civil(t);
    format!("{y}-{mo:02}-{d:02} {h:02}:{mi:02} UTC")
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let mut insecure = false;
    let mut cacert: Option<String> = None;
    let mut target: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-k" | "--insecure" => insecure = true,
            "--cacert" => {
                i += 1;
                cacert = args.get(i).cloned();
            }
            a if !a.starts_with('-') => target = Some(String::from(a)),
            a => {
                eprintln!("tlsinfo: unknown option {a}");
                return 2;
            }
        }
        i += 1;
    }
    let Some(target) = target else {
        eprintln!("usage: tlsinfo [-k] [--cacert FILE] HOST[:PORT]");
        return 2;
    };
    let (host, port) = match target.rsplit_once(':') {
        Some((h, p)) => match p.parse() {
            Ok(p) => (String::from(h), p),
            Err(_) => {
                eprintln!("tlsinfo: bad port {p}");
                return 2;
            }
        },
        None => (target.clone(), 443),
    };
    let Some(ip) = net::resolve(&host) else {
        eprintln!("tlsinfo: {host}: unknown host");
        return 1;
    };
    let s = match Stream::connect(&Addr::Inet(ip, port)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("tlsinfo: connecting to {host}:{port}: {e}");
            return 1;
        }
    };
    let _ = net::set_recv_timeout(s.0, 20_000);
    // Always check the chain, so the result can be shown even with -k.
    let store = match http::trust_store(cacert.as_deref()) {
        Ok(st) => st,
        Err(e) => {
            eprintln!("tlsinfo: {e}");
            return 1;
        }
    };
    let t0 = ulib::time::uptime_ms();
    let mut tls = match tls::TlsStream::connect(
        http::StreamIo(s),
        &host,
        Some(&store),
        insecure,
        ulib::time::now(),
        &mut ulib::rand::OsRng,
    ) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("tlsinfo: {e}");
            return 1;
        }
    };
    let c = &tls.client;
    println!("connected to {host}:{port} ({})", net::ip_str(ip));
    println!("protocol  TLS 1.3");
    println!("cipher    {}", c.suite_name());
    println!("alpn      {}", c.alpn().unwrap_or("(none)"));
    println!("handshake {} ms", ulib::time::uptime_ms() - t0);
    for (n, cert) in c.chain().iter().enumerate() {
        println!("certificate {n}:");
        println!("  subject {}", cert.subject_text());
        println!("  issuer  {}", cert.issuer_text());
        println!("  key     {}", cert.key.describe());
        println!(
            "  valid   {} to {}",
            date(cert.not_before),
            date(cert.not_after)
        );
        if !cert.dns_names.is_empty() {
            let mut names = cert.dns_names.clone();
            if names.len() > 6 {
                let more = names.len() - 6;
                names.truncate(6);
                names.push(format!("... {more} more"));
            }
            println!("  names   {}", names.join(", "));
        }
    }
    let ok = matches!(c.verified(), Some(Ok(())));
    match c.verified() {
        Some(Ok(())) => println!("verify    ok ({} trusted roots)", store.len()),
        Some(Err(e)) => println!("verify    FAILED: {e}"),
        None => println!("verify    not checked"),
    }
    tls.close();
    if ok {
        0
    } else {
        1
    }
}
