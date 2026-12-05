//! wget: download files over HTTP.
//!
//! Usage: wget [-q] [-S] [-O FILE] [-U AGENT] [-T SECS] [--header=H]
//!             [--post-data=DATA] [--max-redirect=N]
//!             [--no-check-certificate] [--ca-certificate=FILE] URL...
//!
//! Saves each URL to a file named after it (index.html for a directory),
//! or to FILE with -O (`-O -` writes to standard output). Redirects are
//! followed (up to 20). -S prints the server's response headers. Sites
//! are reached through the proxy in `http_proxy` or `https_proxy` when
//! set; otherwise HTTPS uses TLS 1.3 with certificates checked against
//! /etc/ssl/certs/ca-bundle.pem (or `SSL_CERT_FILE`). Exits 8 when the
//! server answers with an error, 5 when its certificate is refused.
#![no_std]
#![no_main]

use apps::http::{self, Request, Url};
#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (opts, urls) = match getopt(args, "qSO:U:T:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("wget: {e}");
            return 2;
        }
    };
    let mut quiet = false;
    let mut show_headers = false;
    let mut output: Option<String> = None;
    let mut agent = String::from("Wget/1.21 (Rux32)");
    let mut headers: Vec<String> = Vec::new();
    let mut post: Option<String> = None;
    let mut max_redirects = 20;
    let mut timeout_ms = 0;
    let mut insecure = false;
    let mut cacert: Option<String> = None;
    for (o, v) in opts {
        match o {
            'q' => quiet = true,
            'S' => show_headers = true,
            'O' => output = Some(v),
            'U' => agent = v,
            'T' => timeout_ms = v.parse::<u64>().unwrap_or(0) * 1000,
            '-' => {
                let (k, val) = v.split_once('=').unwrap_or((v.as_str(), ""));
                match k {
                    "header" => headers.push(String::from(val)),
                    "post-data" => post = Some(String::from(val)),
                    "max-redirect" => max_redirects = val.parse().unwrap_or(20),
                    "user-agent" => agent = String::from(val),
                    "quiet" => quiet = true,
                    "output-document" => output = Some(String::from(val)),
                    "no-check-certificate" => insecure = true,
                    "ca-certificate" => cacert = Some(String::from(val)),
                    _ => {
                        eprintln!("wget: unknown option --{k}");
                        return 2;
                    }
                }
            }
            _ => {}
        }
    }
    if urls.is_empty() {
        eprintln!("usage: wget [-q] [-O file] url...");
        return 2;
    }
    let mut status = 0;
    for u in &urls {
        let url = match Url::parse(u) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("wget: {e}");
                status = 1;
                continue;
            }
        };
        let path = output.clone().unwrap_or_else(|| url.file_name());
        if !quiet {
            eprintln!("--  {}", url.to_text());
            if let Some(p) = http::proxy_for(&url) {
                eprintln!("Using proxy {}:{}", p.host, p.port);
            }
        }
        let mut fd: Option<i32> = None;
        let mut total = 0u64;
        let mut expected: Option<u64> = None;
        let req = Request {
            method: if post.is_some() { "POST" } else { "GET" },
            headers: &headers,
            body: post.as_deref().map(str::as_bytes),
            user_agent: &agent,
            max_redirects,
            timeout_ms,
            insecure,
            cacert: cacert.as_deref(),
        };
        let r = http::fetch(
            &url,
            &req,
            &mut |h| {
                if !quiet {
                    eprintln!(
                        "HTTP request sent, awaiting response... {} {}",
                        h.status, h.reason
                    );
                }
                if show_headers {
                    for l in h.head.lines() {
                        eprintln!("  {l}");
                    }
                }
                if let (301 | 302 | 303 | 307 | 308, Some(l)) = (h.status, h.header("location")) {
                    if !quiet {
                        eprintln!("Location: {l} [following]");
                    }
                }
                expected = h.header("content-length").and_then(|l| l.parse().ok());
                Ok(())
            },
            &mut |d| {
                if fd.is_none() {
                    fd = Some(http::open_output(&path)?);
                }
                total += d.len() as u64;
                http::write_fd(fd.unwrap(), d)
            },
        );
        match r {
            Ok(resp) if resp.status >= 400 => {
                eprintln!(
                    "wget: server returned error: HTTP {} {}",
                    resp.status, resp.reason
                );
                status = 8;
            }
            Ok(_) => {
                if fd.is_none() {
                    // An empty body still creates the file.
                    match http::open_output(&path) {
                        Ok(f) => fd = Some(f),
                        Err(e) => {
                            eprintln!("wget: {e}");
                            status = 1;
                        }
                    }
                }
                if !quiet {
                    let exp = expected.map_or(String::new(), |e| format!("/{e}"));
                    let shown = if path == "-" { "-" } else { &path };
                    eprintln!("'{shown}' saved [{total}{exp}]");
                }
            }
            Err(e) => {
                eprintln!("wget: {e}");
                status = if e.starts_with(http::CERT_ERROR) {
                    5
                } else {
                    4
                };
            }
        }
        if let Some(f) = fd {
            http::close_output(f);
        }
    }
    status
}
