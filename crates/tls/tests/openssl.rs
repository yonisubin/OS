//! Certificate checks against a test PKI made by `tests/tls/mkcerts.sh`,
//! and handshakes with `openssl s_server`. Skipped when the host has no
//! `openssl`.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tls::verify::{verify_chain, CertError, TrustStore};
use tls::x509::Certificate;
use tls::{Io, TlsStream};

fn pki() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("tls-pki");
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/tls/mkcerts.sh");
        match Command::new("sh").arg(script).arg(&dir).status() {
            Ok(s) if s.success() => Some(dir),
            _ => {
                eprintln!("skipping: openssl not available");
                None
            }
        }
    })
    .as_deref()
}

fn cert(dir: &Path, name: &str) -> Certificate {
    let pem = std::fs::read(dir.join(format!("{name}.pem"))).unwrap();
    let der = tls::pem::decode_all(&pem, "CERTIFICATE").remove(0);
    Certificate::parse(&der).unwrap()
}

fn store(dir: &Path) -> TrustStore {
    TrustStore::from_pem(&std::fs::read(dir.join("ca.pem")).unwrap())
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[test]
fn parse_fields() {
    let Some(d) = pki() else { return };
    let ec = cert(d, "ec");
    assert_eq!(ec.key.describe(), "ECDSA P-256");
    assert_eq!(ec.dns_names, vec!["localhost"]);
    assert_eq!(ec.ip_addrs, vec![vec![127, 0, 0, 1], vec![10, 0, 2, 2]]);
    assert_eq!(ec.basic, Some((false, None)));
    assert_eq!(ec.common_name().as_deref(), Some("ec test"));
    assert!(ec.not_before <= now() && now() < ec.not_after);
    assert_eq!(cert(d, "rsa").key.describe(), "RSA 2048 bits");
    assert_eq!(cert(d, "ed").key.describe(), "Ed25519");
    let int = cert(d, "int");
    assert_eq!(int.key.describe(), "ECDSA P-384");
    assert_eq!(int.basic.map(|b| b.0), Some(true));
    assert_eq!(int.key_usage.map(|k| k & (1 << 5) != 0), Some(true));
    assert_eq!(int.subject_text(), "CN=Rux32 Test Intermediate, O=Rux32");
    assert_eq!(ec.issuer, int.subject);
}

#[test]
fn chains() {
    let Some(d) = pki() else { return };
    let (s, int, t) = (store(d), cert(d, "int"), now());
    for leaf in ["ec", "rsa", "ed"] {
        let chain = [cert(d, leaf), int.clone()];
        assert_eq!(verify_chain(&chain, &s, "localhost", t), Ok(()), "{leaf}");
        assert_eq!(verify_chain(&chain, &s, "LOCALHOST.", t), Ok(()));
        assert_eq!(verify_chain(&chain, &s, "10.0.2.2", t), Ok(()));
        assert!(matches!(
            verify_chain(&chain, &s, "example.com", t),
            Err(CertError::NameMismatch(_))
        ));
    }
    let chain = [cert(d, "ec"), int.clone()];
    // The intermediate missing, no trusted roots, wrong times.
    assert_eq!(
        verify_chain(&chain[..1], &s, "localhost", t),
        Err(CertError::UnknownIssuer)
    );
    assert_eq!(
        verify_chain(&chain, &TrustStore::default(), "localhost", t),
        Err(CertError::UnknownIssuer)
    );
    assert_eq!(
        verify_chain(&chain, &s, "localhost", t + 20 * 365 * 86400),
        Err(CertError::Expired)
    );
    assert_eq!(
        verify_chain(&chain, &s, "localhost", 0),
        Err(CertError::NotYetValid)
    );
    // The root sent along but not trusted (as by an intercepting proxy).
    let with_root = [cert(d, "ec"), int.clone(), cert(d, "ca")];
    assert_eq!(
        verify_chain(&with_root, &TrustStore::default(), "localhost", t),
        Err(CertError::UnknownIssuer)
    );
    assert_eq!(verify_chain(&with_root, &s, "localhost", t), Ok(()));
    // A tampered signature.
    let mut bad = cert(d, "ec");
    let n = bad.signature.len();
    bad.signature[n - 5] ^= 1;
    assert_eq!(
        verify_chain(&[bad, int.clone()], &s, "localhost", t),
        Err(CertError::BadSignature)
    );
    // Issued by a leaf, which may not issue certificates.
    let evil = [cert(d, "evil"), cert(d, "ec"), int.clone()];
    assert_eq!(
        verify_chain(&evil, &s, "localhost", t),
        Err(CertError::NotCa)
    );
    // The wrong-name certificate lists what it is for.
    let wrong = [cert(d, "wrong"), int];
    assert_eq!(
        verify_chain(&wrong, &s, "localhost", t),
        Err(CertError::NameMismatch("wrong.example".into()))
    );
}

#[test]
fn wildcards() {
    use tls::verify::dns_match;
    assert!(dns_match("*.example.com", "www.example.com"));
    assert!(!dns_match("*.example.com", "example.com"));
    assert!(!dns_match("*.example.com", "a.b.example.com"));
    assert!(!dns_match("*.com", "example.com"));
    assert!(dns_match("Example.COM", "example.com"));
}

struct Tcp(TcpStream);

impl Io for Tcp {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        self.0.read(buf).map_err(|e| e.to_string())
    }
    fn write_all(&mut self, data: &[u8]) -> Result<(), String> {
        Write::write_all(&mut self.0, data).map_err(|e| e.to_string())
    }
}

struct Urandom;

impl crypto::rand::Rng for Urandom {
    fn fill(&mut self, buf: &mut [u8]) {
        std::fs::File::open("/dev/urandom")
            .unwrap()
            .read_exact(buf)
            .unwrap();
    }
}

struct Server(Child, u16);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts `openssl s_server -WWW` in the PKI directory.
fn server(d: &Path, leaf: &str, extra: &[&str]) -> Server {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let child = Command::new("openssl")
        .current_dir(d)
        .args(["s_server", "-quiet", "-tls1_3", "-WWW", "-accept"])
        .arg(format!("127.0.0.1:{port}"))
        .args([
            "-cert",
            &format!("{leaf}.pem"),
            "-key",
            &format!("{leaf}.key"),
        ])
        .args(["-cert_chain", "int.pem"])
        .args(extra)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    Server(child, port)
}

fn connect(port: u16) -> TcpStream {
    let t = Instant::now();
    loop {
        if let Ok(s) = TcpStream::connect(("127.0.0.1", port)) {
            s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            return s;
        }
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "s_server did not start"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// GETs `path` over TLS; returns (suite, body).
fn get(srv: &Server, d: &Path, path: &str) -> Result<(String, Vec<u8>), tls::Error> {
    let st = store(d);
    let mut s = TlsStream::connect(
        Tcp(connect(srv.1)),
        "localhost",
        Some(&st),
        false,
        now(),
        &mut Urandom,
    )?;
    s.write_all(format!("GET /{path} HTTP/1.0\r\n\r\n").as_bytes())?;
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = s.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok((s.client.suite_name().to_string(), out))
}

fn body_of(resp: &[u8]) -> &[u8] {
    let i = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    &resp[i + 4..]
}

#[test]
fn openssl_suites_and_keys() {
    let Some(d) = pki() else { return };
    let big: Vec<u8> = (0..300_000u32).map(|i| (i * 7 + i / 251) as u8).collect();
    std::fs::write(d.join("big.bin"), &big).unwrap();
    for leaf in ["ec", "rsa", "ed"] {
        for suite in [
            "TLS_CHACHA20_POLY1305_SHA256",
            "TLS_AES_128_GCM_SHA256",
            "TLS_AES_256_GCM_SHA384",
        ] {
            let srv = server(d, leaf, &["-ciphersuites", suite]);
            let (got, resp) =
                get(&srv, d, "big.bin").unwrap_or_else(|e| panic!("{leaf} {suite}: {e}"));
            assert_eq!(got, suite);
            assert!(resp.starts_with(b"HTTP/1.0 200 ok"), "{leaf} {suite}");
            assert!(body_of(&resp) == &big[..], "{leaf} {suite}: body differs");
        }
    }
}

#[test]
fn openssl_hello_retry() {
    let Some(d) = pki() else { return };
    // A stateless server answers the first ClientHello with a
    // HelloRetryRequest carrying a cookie.
    let srv = server(d, "ec", &["-stateless"]);
    std::fs::write(d.join("hrr.txt"), "after a retry\n").unwrap();
    let (_, resp) = get(&srv, d, "hrr.txt").unwrap();
    assert_eq!(body_of(&resp), b"after a retry\n");
}

#[test]
fn openssl_rejections() {
    let Some(d) = pki() else { return };
    let srv = server(d, "wrong", &[]);
    match get(&srv, d, "x") {
        Err(tls::Error::Cert(CertError::NameMismatch(_))) => {}
        other => panic!("expected a name mismatch, got {:?}", other.map(|r| r.0)),
    }
    // Insecure mode records the problem and carries on.
    let srv = server(d, "ec", &[]);
    std::fs::write(d.join("k.txt"), "insecure\n").unwrap();
    let mut s = TlsStream::connect(
        Tcp(connect(srv.1)),
        "localhost",
        Some(&TrustStore::default()),
        true,
        now(),
        &mut Urandom,
    )
    .unwrap();
    assert_eq!(s.client.verified(), Some(&Err(CertError::UnknownIssuer)));
    assert_eq!(s.client.alpn(), None);
    s.write_all(b"GET /k.txt HTTP/1.0\r\n\r\n").unwrap();
    let mut buf = [0u8; 512];
    let mut resp = Vec::new();
    loop {
        let n = s.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        resp.extend_from_slice(&buf[..n]);
    }
    assert_eq!(body_of(&resp), b"insecure\n");
}

#[test]
fn bundled_roots_parse() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../user/rootfs/etc/ssl/certs/ca-bundle.pem");
    let text = std::fs::read(path).unwrap();
    let blocks = tls::pem::decode_all(&text, "CERTIFICATE").len();
    let store = TrustStore::from_pem(&text);
    let failed: Vec<String> = tls::pem::decode_all(&text, "CERTIFICATE")
        .iter()
        .filter(|d| Certificate::parse(d).is_err())
        .map(|d| format!("{} bytes", d.len()))
        .collect();
    assert!(failed.is_empty(), "unparsed roots: {failed:?}");
    assert_eq!(store.len(), blocks);
    assert!(blocks > 100);
    // Every root is self-issued; all but the rare P-521 ones have a key
    // type we can use.
    let mut unusable = 0;
    for r in &store.roots {
        assert!(r.is_self_issued(), "{}", r.subject_text());
        if r.key == tls::x509::PublicKey::Unsupported {
            unusable += 1;
        }
    }
    assert!(unusable <= 2, "{unusable} roots with unsupported keys");
    let isrg = store
        .roots
        .iter()
        .find(|r| r.subject_text() == "CN=ISRG Root X1, O=Internet Security Research Group");
    assert!(isrg.is_some());
}
