//! httpd: a small static web server.
//!
//! Usage: httpd [-f] [-v] [-p PORT] [-h DIR]
//!
//! Serves the files under DIR (default /var/www) on PORT (default 80;
//! ports below 1024 need root). A directory is answered with its
//! index.html or a listing. Each connection is handled by its own process.
//! Without -f the server detaches and runs in the background; -v logs
//! each request to standard error. Supports GET and HEAD.
#![no_std]
#![no_main]

use apps::http::percent_decode;
#[allow(unused_imports)]
use apps::*;
use ulib::net::{self, Addr, Stream};
use ulib::prelude::*;

fn content_type(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "txt" | "md" | "rs" | "c" | "h" | "sh" | "conf" => "text/plain; charset=utf-8",
        "css" => "text/css",
        "js" => "text/javascript",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "wasm" => "application/wasm",
        "gz" => "application/gzip",
        "tar" => "application/x-tar",
        _ => "application/octet-stream",
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn reply(
    s: &Stream,
    code: u16,
    reason: &str,
    ctype: &str,
    body: &[u8],
    head_only: bool,
    extra: &str,
) {
    let h = format!(
        "HTTP/1.1 {code} {reason}\r\nServer: Rux32-httpd\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(h.as_bytes());
    if !head_only {
        let _ = s.write_all(body);
    }
}

fn error(s: &Stream, code: u16, reason: &str, head_only: bool) {
    let body = format!(
        "<!doctype html>\n<title>{code} {reason}</title>\n<h1>{code} {reason}</h1>\n<hr><address>Rux32 httpd</address>\n"
    );
    reply(
        s,
        code,
        reason,
        "text/html; charset=utf-8",
        body.as_bytes(),
        head_only,
        "",
    );
}

fn listing(dir: &str, url_path: &str) -> String {
    let mut names: Vec<(String, bool)> = fs::read_dir(dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.name != "." && e.name != "..")
        .map(|e| {
            let full = format!("{dir}/{}", e.name);
            let is_dir =
                fs::stat(&full).is_ok_and(|st| st.mode & abi::mode::S_IFMT == abi::mode::S_IFDIR);
            (e.name, is_dir)
        })
        .collect();
    names.sort();
    let t = html_escape(url_path);
    let mut o =
        format!("<!doctype html>\n<title>Index of {t}</title>\n<h1>Index of {t}</h1>\n<ul>\n");
    if url_path != "/" {
        o.push_str("<li><a href=\"../\">../</a></li>\n");
    }
    for (n, d) in names {
        let slash = if d { "/" } else { "" };
        let e = html_escape(&n);
        o.push_str(&format!("<li><a href=\"{e}{slash}\">{e}{slash}</a></li>\n"));
    }
    o.push_str("</ul>\n<hr><address>Rux32 httpd</address>\n");
    o
}

/// Reads the request head (up to the blank line).
fn read_head(s: &Stream) -> Option<String> {
    let mut data = Vec::new();
    let mut buf = [0u8; 2048];
    while !data.windows(4).any(|w| w == b"\r\n\r\n") && !data.windows(2).any(|w| w == b"\n\n") {
        if data.len() > 16384 {
            return None;
        }
        let n = s.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
    }
    Some(String::from_utf8_lossy(&data).into_owned())
}

fn serve(s: &Stream, root: &str, peer: &str, verbose: bool) {
    let _ = net::set_recv_timeout(s.0, 10_000);
    let Some(head) = read_head(s) else {
        return;
    };
    let line = head.lines().next().unwrap_or("");
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    let head_only = method == "HEAD";
    let log = |code: u16, len: usize| {
        if verbose {
            eprintln!("{peer} \"{line}\" {code} {len}");
        }
    };
    if method != "GET" && !head_only {
        error(s, 405, "Method Not Allowed", false);
        log(405, 0);
        return;
    }
    // Absolute URLs (from proxies) are reduced to their path.
    let target = match target.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("/", |i| &rest[i..]),
        None => target,
    };
    let path = percent_decode(target.split(['?', '#']).next().unwrap_or("/"));
    if !path.starts_with('/') || path.split('/').any(|c| c == "..") {
        error(s, 403, "Forbidden", head_only);
        log(403, 0);
        return;
    }
    let mut fs_path = format!("{root}{path}");
    let st = match fs::stat(&fs_path) {
        Ok(st) => st,
        Err(_) => {
            error(s, 404, "Not Found", head_only);
            log(404, 0);
            return;
        }
    };
    if st.mode & abi::mode::S_IFMT == abi::mode::S_IFDIR {
        if !path.ends_with('/') {
            let loc = format!("Location: {path}/\r\n");
            reply(
                s,
                301,
                "Moved Permanently",
                "text/plain",
                b"",
                head_only,
                &loc,
            );
            log(301, 0);
            return;
        }
        let index = format!("{fs_path}index.html");
        match fs::stat(&index) {
            Ok(_) => fs_path = index,
            Err(_) => {
                let body = listing(fs_path.trim_end_matches('/'), &path);
                reply(
                    s,
                    200,
                    "OK",
                    "text/html; charset=utf-8",
                    body.as_bytes(),
                    head_only,
                    "",
                );
                log(200, body.len());
                return;
            }
        }
    }
    match fs::read(&fs_path) {
        Ok(data) => {
            reply(s, 200, "OK", content_type(&fs_path), &data, head_only, "");
            log(200, data.len());
        }
        Err(e) if e.0 == abi::errno::EACCES => {
            error(s, 403, "Forbidden", head_only);
            log(403, 0);
        }
        Err(_) => {
            error(s, 404, "Not Found", head_only);
            log(404, 0);
        }
    }
}

#[no_mangle]
pub fn main() -> i32 {
    let args = env::args();
    let (opts, _) = match getopt(args, "fvp:h:") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("httpd: {e}");
            return 2;
        }
    };
    let has = |c: char| opts.iter().any(|o| o.0 == c);
    let port: u16 = opts
        .iter()
        .find(|o| o.0 == 'p')
        .and_then(|o| o.1.parse().ok())
        .unwrap_or(80);
    let root = opts
        .iter()
        .find(|o| o.0 == 'h')
        .map_or(String::from("/var/www"), |o| o.1.clone());
    let root = String::from(root.trim_end_matches('/'));
    let verbose = has('v');
    let lst = match net::Listener::bind(&Addr::Inet([0; 4], port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("httpd: port {port}: {e}");
            return 1;
        }
    };
    if !has('f') {
        match sys::fork() {
            Ok(0) => {
                let _ = sys::setsid();
            }
            Ok(pid) => {
                println!("httpd: serving {root} on port {port} (pid {pid})");
                return 0;
            }
            Err(e) => {
                eprintln!("httpd: fork: {e}");
                return 1;
            }
        }
    } else if verbose {
        eprintln!("httpd: serving {root} on port {port}");
    }
    loop {
        // Reap finished connection handlers.
        while let Ok((pid, _)) = sys::wait4(-1, abi::wait::WNOHANG) {
            if pid == 0 {
                break;
            }
        }
        let (conn, peer) = match lst.accept() {
            Ok(v) => v,
            Err(e) if e.0 == abi::errno::EINTR => continue,
            Err(e) => {
                eprintln!("httpd: accept: {e}");
                continue;
            }
        };
        let peer = match peer {
            Some(Addr::Inet(ip, _)) => net::ip_str(ip),
            _ => String::from("-"),
        };
        match sys::fork() {
            Ok(0) => {
                serve(&conn, &root, &peer, verbose);
                drop(conn);
                process::exit(0);
            }
            Ok(_) => drop(conn),
            Err(_) => serve(&conn, &root, &peer, verbose),
        }
    }
}
