//! curl: transfer a URL over HTTP.
//!
//! Usage: curl [-s] [-S] [-i] [-I] [-L] [-f] [-v] [-o FILE] [-O]
//!             [-X METHOD] [-d DATA] [-H HEADER] [-A AGENT] [-m SECS]
//!             [-k] [--cacert FILE] URL...
//!
//! Writes the body to standard output, or to FILE (-o) or a file named
//! after the URL (-O). -i includes the response headers, -I fetches only
//! the headers (HEAD), -L follows redirects, -f fails (exit 22) on HTTP
//! errors, -d sends DATA with POST (@FILE reads it from a file), -H adds a
//! header, -X sets the method, -v shows the request and response headers,
//! -s is silent, -S still shows errors when silent. Proxies come from
//! `http_proxy`/`https_proxy`. HTTPS certificates are checked against
//! /etc/ssl/certs/ca-bundle.pem (or `SSL_CERT_FILE`, or --cacert FILE);
//! -k skips the check. A refused certificate exits with status 60, another
//! TLS failure with 35.
#![no_std]
#![no_main]

use apps::http::{self, Request, Url};
#[allow(unused_imports)]
use apps::*;
use ulib::prelude::*;

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    // curl allows options after the URL: collect them all.
    let mut opts: Vec<(char, String)> = Vec::new();
    let mut urls: Vec<String> = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a.len() > 1 && a.starts_with('-') && !a.starts_with("--") {
            let spec = "sSiILfvkOo:X:d:H:A:m:";
            let chars: Vec<char> = a[1..].chars().collect();
            let mut k = 0;
            while k < chars.len() {
                let c = chars[k];
                let Some(pos) = spec.find(c) else {
                    eprintln!("curl: option -{c}: is unknown");
                    return 2;
                };
                if spec[pos + 1..].starts_with(':') {
                    let rest: String = chars[k + 1..].iter().collect();
                    let v = if !rest.is_empty() {
                        rest
                    } else {
                        i += 1;
                        match args.get(i) {
                            Some(v) => v.clone(),
                            None => {
                                eprintln!("curl: option -{c}: requires parameter");
                                return 2;
                            }
                        }
                    };
                    opts.push((c, v));
                    break;
                }
                opts.push((c, String::new()));
                k += 1;
            }
        } else if let Some(long) = a.strip_prefix("--") {
            let map = [
                ("silent", 's'),
                ("include", 'i'),
                ("head", 'I'),
                ("location", 'L'),
                ("fail", 'f'),
                ("verbose", 'v'),
                ("remote-name", 'O'),
                ("output", 'o'),
                ("request", 'X'),
                ("data", 'd'),
                ("header", 'H'),
                ("user-agent", 'A'),
                ("max-time", 'm'),
                ("show-error", 'S'),
                ("insecure", 'k'),
                ("cacert", '#'),
            ];
            let Some(&(_, c)) = map.iter().find(|(n, _)| *n == long) else {
                eprintln!("curl: option --{long}: is unknown");
                return 2;
            };
            if "oXdHAm#".contains(c) {
                i += 1;
                opts.push((c, args.get(i).cloned().unwrap_or_default()));
            } else {
                opts.push((c, String::new()));
            }
        } else {
            urls.push(a.clone());
        }
        i += 1;
    }
    let has = |c: char| opts.iter().any(|o| o.0 == c);
    let silent = has('s');
    let show_err = !silent || has('S');
    let verbose = has('v');
    let head_only = has('I');
    let include = has('i') || head_only;
    let fail_on_error = has('f');
    let mut headers: Vec<String> = Vec::new();
    let mut data: Option<Vec<u8>> = None;
    let mut method: Option<String> = None;
    let mut agent = String::from("curl/8.0 (Rux32)");
    let mut out_file: Option<String> = None;
    let mut timeout_ms = 0;
    let mut cacert: Option<String> = None;
    for (c, v) in &opts {
        match c {
            '#' => cacert = Some(v.clone()),
            'H' => headers.push(v.clone()),
            'X' => method = Some(v.clone()),
            'A' => agent = v.clone(),
            'o' => out_file = Some(v.clone()),
            'm' => timeout_ms = v.parse::<u64>().unwrap_or(0) * 1000,
            'd' => {
                let bytes = match v.strip_prefix('@') {
                    Some(f) => match read_input(f) {
                        Ok(b) => b,
                        Err(e) => {
                            eprintln!("curl: {f}: {e}");
                            return 26;
                        }
                    },
                    None => v.clone().into_bytes(),
                };
                let d = data.get_or_insert_with(Vec::new);
                if !d.is_empty() {
                    d.push(b'&');
                }
                d.extend_from_slice(&bytes);
            }
            _ => {}
        }
    }
    if urls.is_empty() {
        eprintln!("curl: no URL specified");
        return 2;
    }
    let method = method.unwrap_or_else(|| {
        String::from(if head_only {
            "HEAD"
        } else if data.is_some() {
            "POST"
        } else {
            "GET"
        })
    });
    let mut status = 0;
    for u in &urls {
        let url = match Url::parse(u) {
            Ok(u) => u,
            Err(e) => {
                if show_err {
                    eprintln!("curl: (3) {e}");
                }
                status = 3;
                continue;
            }
        };
        let path = out_file
            .clone()
            .or_else(|| has('O').then(|| url.file_name()))
            .unwrap_or_else(|| String::from("-"));
        if verbose {
            eprintln!("> {method} {} HTTP/1.1", url.path);
            eprintln!("> Host: {}", url.authority());
            for h in &headers {
                eprintln!("> {h}");
            }
            eprintln!(">");
        }
        // Shared by the header and body callbacks.
        let fd: core::cell::Cell<Option<i32>> = core::cell::Cell::new(None);
        let http_error = core::cell::Cell::new(false);
        let out = |b: &[u8]| -> Result<(), String> {
            let f = match fd.get() {
                Some(f) => f,
                None => {
                    let f = http::open_output(&path)?;
                    fd.set(Some(f));
                    f
                }
            };
            http::write_fd(f, b)
        };
        let req = Request {
            method: &method,
            headers: &headers,
            body: data.as_deref(),
            user_agent: &agent,
            max_redirects: if has('L') { 50 } else { 0 },
            timeout_ms,
            insecure: has('k'),
            cacert: cacert.as_deref(),
        };
        let r = http::fetch(
            &url,
            &req,
            &mut |h| {
                http_error.set(h.status >= 400);
                if verbose {
                    for l in h.head.lines() {
                        eprintln!("< {l}");
                    }
                    eprintln!("<");
                }
                if include && !(fail_on_error && http_error.get()) {
                    let mut t = h.head.replace('\n', "\r\n");
                    t.push_str("\r\n");
                    out(t.as_bytes())?;
                }
                Ok(())
            },
            &mut |d| {
                if fail_on_error && http_error.get() {
                    return Ok(());
                }
                out(d)
            },
        );
        if let Some(f) = fd.get() {
            http::close_output(f);
        }
        match r {
            Ok(resp) if fail_on_error && resp.status >= 400 => {
                if show_err {
                    eprintln!(
                        "curl: (22) The requested URL returned error: {}",
                        resp.status
                    );
                }
                status = 22;
            }
            Ok(_) => {}
            Err(e) => {
                let code = if e.starts_with(http::CERT_ERROR) {
                    60
                } else if e.starts_with("TLS") {
                    35
                } else {
                    7
                };
                if show_err {
                    eprintln!("curl: ({code}) {e}");
                }
                status = code;
            }
        }
    }
    status
}
