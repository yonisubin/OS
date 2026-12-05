//! Host-side network fixtures for the scenarios: a small HTTP server the
//! guest reaches as 10.0.2.2, a TFTP directory for QEMU's built-in server,
//! a forwarded port into the guest, and (when the host has `openssl`)
//! HTTPS servers using the test PKI from `tests/tls/mkcerts.sh`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

pub struct TestNet {
    /// Port of the host HTTP server (guest: 10.0.2.2:port).
    pub http_port: u16,
    /// Host port forwarded to guest port 8080.
    pub fwd_port: u16,
    pub tftp_dir: PathBuf,
    /// `openssl s_server` instances, if openssl is installed.
    pub tls: Option<TlsServers>,
}

/// HTTPS test servers (guest: 10.0.2.2:port), killed when dropped.
pub struct TlsServers {
    /// P-256 leaf; the client's preferred suite (ChaCha20-Poly1305).
    pub ec: u16,
    /// RSA leaf, forced to TLS_AES_256_GCM_SHA384.
    pub rsa: u16,
    /// A certificate for wrong.example only.
    pub wrong: u16,
    children: Vec<Child>,
}

impl Drop for TlsServers {
    fn drop(&mut self) {
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .expect("picking a free port")
}

/// The test PKI directory (made on first use), or None without openssl.
pub fn pki_dir() -> Option<PathBuf> {
    let dir = crate::out_dir().join("tls");
    let script = crate::root().join("tests/tls/mkcerts.sh");
    let ok = Command::new("sh")
        .arg(script)
        .arg(&dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    ok.then_some(dir)
}

impl TlsServers {
    fn start() -> Option<TlsServers> {
        let pki = pki_dir()?;
        let www = pki.join("www");
        std::fs::create_dir_all(&www).ok()?;
        std::fs::write(www.join("hello.txt"), "hello over TLS\n").ok()?;
        std::fs::write(www.join("big.bin"), big_file()).ok()?;
        let mut servers = TlsServers {
            ec: free_port(),
            rsa: free_port(),
            wrong: free_port(),
            children: Vec::new(),
        };
        let spawn = |pki: &Path, leaf: &str, port: u16, extra: &[&str]| {
            Command::new("openssl")
                .current_dir(&www)
                .args(["s_server", "-quiet", "-tls1_3", "-WWW", "-accept"])
                .arg(format!("127.0.0.1:{port}"))
                .arg("-cert")
                .arg(pki.join(format!("{leaf}.pem")))
                .arg("-key")
                .arg(pki.join(format!("{leaf}.key")))
                .arg("-cert_chain")
                .arg(pki.join("int.pem"))
                .args(extra)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()
        };
        for (leaf, port, extra) in [
            ("ec", servers.ec, &[][..]),
            (
                "rsa",
                servers.rsa,
                &["-ciphersuites", "TLS_AES_256_GCM_SHA384"][..],
            ),
            ("wrong", servers.wrong, &[][..]),
        ] {
            servers.children.push(spawn(&pki, leaf, port, extra)?);
        }
        // Wait until they accept connections.
        for port in [servers.ec, servers.rsa, servers.wrong] {
            let mut up = false;
            for _ in 0..100 {
                if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                    up = true;
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            if !up {
                return None;
            }
        }
        Some(servers)
    }
}

/// 300 kB of deterministic test data.
pub fn big_file() -> Vec<u8> {
    (0..300_000usize).map(|i| (i * 7 + i / 251) as u8).collect()
}

pub fn big_sha256() -> String {
    textkit::hash::hex(&textkit::hash::sha256(&big_file()))
}

fn respond(mut s: TcpStream) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut line = String::new();
    if r.read_line(&mut line).is_err() {
        return;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let mut target = parts.next().unwrap_or("/").to_string();
    // Requests through a proxy carry absolute URLs.
    if let Some(rest) = target.split_once("://").map(|x| x.1.to_string()) {
        target = rest.find('/').map_or("/".into(), |i| rest[i..].to_string());
    }
    let mut headers = Vec::new();
    let mut len = 0usize;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().unwrap_or(0);
            }
        }
        headers.push(h.trim_end().to_string());
    }
    let mut body = vec![0u8; len];
    let _ = r.read_exact(&mut body);
    let send = |s: &mut TcpStream, code: &str, extra: &str, data: &[u8]| {
        let head = format!(
            "HTTP/1.1 {code}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
            data.len()
        );
        let _ = s.write_all(head.as_bytes());
        if method != "HEAD" {
            let _ = s.write_all(data);
        }
    };
    match target.as_str() {
        "/hello.txt" => send(
            &mut s,
            "200 OK",
            "Content-Type: text/plain\r\n",
            b"hello from the host\n",
        ),
        "/big.bin" => send(&mut s, "200 OK", "", &big_file()),
        "/testca.pem" => match std::fs::read(crate::out_dir().join("tls/ca.pem")) {
            Ok(pem) => send(&mut s, "200 OK", "", &pem),
            Err(_) => send(&mut s, "404 Not Found", "", b"no test CA\n"),
        },
        "/redirect" => send(&mut s, "302 Found", "Location: /hello.txt\r\n", b"moved\n"),
        "/chunked" => {
            let _ = s.write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n\
                  a\r\nchunk one\n\r\na\r\nchunk two\n\r\n0\r\n\r\n",
            );
        }
        "/echo" => {
            let mut out = format!("method {method}\n").into_bytes();
            for h in &headers {
                if h.to_ascii_lowercase().starts_with("x-")
                    || h.to_ascii_lowercase().starts_with("user-agent")
                {
                    out.extend_from_slice(format!("{h}\n").as_bytes());
                }
            }
            out.extend_from_slice(b"body ");
            out.extend_from_slice(&body);
            out.push(b'\n');
            send(&mut s, "200 OK", "", &out)
        }
        _ => send(&mut s, "404 Not Found", "", b"not found\n"),
    }
}

impl TestNet {
    pub fn start() -> TestNet {
        let l = TcpListener::bind("127.0.0.1:0").expect("binding the test HTTP server");
        let http_port = l.local_addr().unwrap().port();
        thread::spawn(move || {
            for s in l.incoming().flatten() {
                thread::spawn(move || respond(s));
            }
        });
        let fwd_port = free_port();
        let tftp_dir = crate::out_dir().join("tftp");
        let _ = std::fs::create_dir_all(&tftp_dir);
        std::fs::write(tftp_dir.join("boot.txt"), "served by tftp\n".repeat(100)).unwrap();
        let tls = TlsServers::start();
        if tls.is_none() {
            eprintln!("note: no openssl on the host; HTTPS scenario steps are skipped");
        }
        TestNet {
            http_port,
            fwd_port,
            tftp_dir,
            tls,
        }
    }

    /// QEMU `-netdev user` options.
    pub fn qemu_opts(&self) -> Vec<String> {
        vec![
            format!("hostfwd=tcp:127.0.0.1:{}-:8080", self.fwd_port),
            format!("tftp={}", self.tftp_dir.display()),
        ]
    }

    /// Replaces `{{HTTP}}`, `{{FWD}}`, `{{BIG_SHA256}}` and the HTTPS
    /// servers (`{{HTTPS}}`, `{{HTTPS_RSA}}`, `{{HTTPS_WRONG}}`) in a line.
    pub fn expand(&self, line: &str) -> String {
        if !line.contains("{{") {
            return line.to_string();
        }
        let (ec, rsa, wrong) = self
            .tls
            .as_ref()
            .map_or((0, 0, 0), |t| (t.ec, t.rsa, t.wrong));
        line.replace("{{HTTPS}}", &format!("10.0.2.2:{ec}"))
            .replace("{{HTTPS_RSA}}", &format!("10.0.2.2:{rsa}"))
            .replace("{{HTTPS_WRONG}}", &format!("10.0.2.2:{wrong}"))
            .replace("{{HTTP}}", &format!("10.0.2.2:{}", self.http_port))
            .replace("{{FWD}}", &self.fwd_port.to_string())
            .replace("{{BIG_SHA256}}", &big_sha256())
    }

    /// GETs `path` from the guest through the forwarded port.
    pub fn get_from_guest(&self, path: &str) -> Result<String, String> {
        let mut s = TcpStream::connect(("127.0.0.1", self.fwd_port)).map_err(|e| e.to_string())?;
        s.set_read_timeout(Some(Duration::from_secs(10))).ok();
        write!(
            s,
            "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        s.read_to_end(&mut out).map_err(|e| e.to_string())?;
        if out.is_empty() {
            return Err("empty reply".into());
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    }
}
