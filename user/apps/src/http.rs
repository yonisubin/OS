//! A small HTTP/1.1 client shared by `wget` and `curl`: URL parsing,
//! requests through an optional proxy (`http_proxy`, `https_proxy`,
//! `no_proxy`), chunked and length-delimited bodies, and redirects.
//! `https` URLs use the in-house TLS 1.3 client (`crates/tls`), checked
//! against `/etc/ssl/certs/ca-bundle.pem` (or `SSL_CERT_FILE`).

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use ulib::net::{self, Addr, Stream};
use ulib::{env, sys};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    /// Path with query, starting with `/`.
    pub path: String,
}

impl Url {
    pub fn parse(s: &str) -> Result<Url, String> {
        let (scheme, rest) = match s.split_once("://") {
            Some((sc, r)) => (sc.to_ascii_lowercase(), r),
            None => (String::from("http"), s),
        };
        let default_port = match scheme.as_str() {
            "http" => 80,
            "https" => 443,
            _ => return Err(format!("{s}: unsupported scheme '{scheme}'")),
        };
        let (hostport, path) = match rest.find(['/', '?']) {
            Some(i) if rest.as_bytes()[i] == b'/' => (&rest[..i], String::from(&rest[i..])),
            Some(i) => (&rest[..i], format!("/{}", &rest[i..])),
            None => (rest, String::from("/")),
        };
        let hostport = hostport.rsplit('@').next().unwrap_or(hostport);
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) => (h, p.parse().map_err(|_| format!("{s}: bad port"))?),
            None => (hostport, default_port),
        };
        if host.is_empty() {
            return Err(format!("{s}: no host name"));
        }
        let path = String::from(path.split('#').next().unwrap_or("/"));
        Ok(Url {
            scheme,
            host: host.to_ascii_lowercase(),
            port,
            path,
        })
    }

    fn default_port(&self) -> bool {
        (self.scheme == "http" && self.port == 80) || (self.scheme == "https" && self.port == 443)
    }

    /// `host` or `host:port` for the Host header.
    pub fn authority(&self) -> String {
        if self.default_port() {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn to_text(&self) -> String {
        format!("{}://{}{}", self.scheme, self.authority(), self.path)
    }

    /// Resolves a `Location` header against this URL.
    pub fn join(&self, loc: &str) -> Result<Url, String> {
        if loc.contains("://") {
            return Url::parse(loc);
        }
        if let Some(rest) = loc.strip_prefix("//") {
            return Url::parse(&format!("{}://{rest}", self.scheme));
        }
        let path = if loc.starts_with('/') {
            String::from(loc)
        } else {
            let base = self.path.split('?').next().unwrap_or("/");
            let dir = &base[..base.rfind('/').map_or(0, |i| i + 1)];
            format!("{dir}{loc}")
        };
        Ok(Url {
            path,
            ..self.clone()
        })
    }

    /// The last path segment, for saving to a file.
    pub fn file_name(&self) -> String {
        let p = self.path.split('?').next().unwrap_or("");
        let name = p.rsplit('/').next().unwrap_or("");
        if name.is_empty() {
            String::from("index.html")
        } else {
            percent_decode(name)
        }
    }
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The proxy to use for `url`, from the environment.
pub fn proxy_for(url: &Url) -> Option<Url> {
    let var = |k: &str| env::var(k).or_else(|| env::var(&k.to_ascii_uppercase()));
    let p = if url.scheme == "https" {
        var("https_proxy")
    } else {
        var("http_proxy")
    }?;
    if p.is_empty() {
        return None;
    }
    if let Some(no) = var("no_proxy") {
        for d in no.split(',').map(|d| d.trim()) {
            let d = d.trim_start_matches('.');
            if d == "*"
                || (!d.is_empty() && (url.host == d || url.host.ends_with(&format!(".{d}"))))
            {
                return None;
            }
        }
    }
    Url::parse(p).ok()
}

#[derive(Clone, Debug, Default)]
pub struct Response {
    pub status: u16,
    pub reason: String,
    /// The status line and headers as received.
    pub head: String,
    pub headers: Vec<(String, String)>,
    /// The final URL (after redirects).
    pub url: Option<Url>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// What to send.
pub struct Request<'a> {
    pub method: &'a str,
    pub headers: &'a [String],
    pub body: Option<&'a [u8]>,
    pub user_agent: &'a str,
    /// Follow up to this many redirects.
    pub max_redirects: u32,
    /// Connect/read timeout in milliseconds (0: none).
    pub timeout_ms: u64,
    /// Skip TLS certificate checks (`curl -k`).
    pub insecure: bool,
    /// Trusted roots for TLS instead of the system bundle.
    pub cacert: Option<&'a str>,
}

/// The system's trusted roots.
pub const CA_BUNDLE: &str = "/etc/ssl/certs/ca-bundle.pem";

/// Errors that mean the server's certificate was refused start with this.
pub const CERT_ERROR: &str = "SSL certificate problem";

/// Loads trusted roots from `path`, `$SSL_CERT_FILE` or the system bundle.
pub fn trust_store(path: Option<&str>) -> Result<tls::TrustStore, String> {
    let p = path.or(env::var("SSL_CERT_FILE")).unwrap_or(CA_BUNDLE);
    let text = ulib::fs::read(p).map_err(|e| format!("{p}: {e}"))?;
    let store = tls::TrustStore::from_pem(&text);
    if store.is_empty() {
        return Err(format!("{p}: no certificates"));
    }
    Ok(store)
}

/// A TCP connection as a TLS transport.
pub struct StreamIo(pub Stream);

impl tls::Io for StreamIo {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        self.0.read(buf).map_err(|e| format!("read: {e}"))
    }
    fn write_all(&mut self, data: &[u8]) -> Result<(), String> {
        self.0.write_all(data).map_err(|e| format!("write: {e}"))
    }
}

/// Opens a TLS connection to `host:port` over `s`.
pub fn tls_connect(
    s: Stream,
    host: &str,
    insecure: bool,
    cacert: Option<&str>,
) -> Result<tls::TlsStream<StreamIo>, String> {
    let store = if insecure && cacert.is_none() {
        None
    } else {
        Some(trust_store(cacert)?)
    };
    tls::TlsStream::connect(
        StreamIo(s),
        host,
        store.as_ref(),
        insecure,
        ulib::time::now(),
        &mut ulib::rand::OsRng,
    )
    .map_err(|e| e.to_string())
}

/// A plain or TLS connection.
enum Conn {
    Plain(Stream),
    Tls(alloc::boxed::Box<tls::TlsStream<StreamIo>>),
}

impl Conn {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        match self {
            Conn::Plain(s) => s.read(buf).map_err(|e| format!("read: {e}")),
            Conn::Tls(t) => t.read(buf).map_err(|e| e.to_string()),
        }
    }

    fn write_all(&mut self, data: &[u8]) -> Result<(), String> {
        match self {
            Conn::Plain(s) => s.write_all(data).map_err(|e| e.to_string()),
            Conn::Tls(t) => t.write_all(data).map_err(|e| e.to_string()),
        }
    }
}

struct Reader {
    s: Conn,
    buf: Vec<u8>,
    pos: usize,
    eof: bool,
}

impl Reader {
    fn fill(&mut self) -> Result<bool, String> {
        if self.eof {
            return Ok(false);
        }
        if self.pos > 0 && self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        }
        let mut tmp = [0u8; 8192];
        let n = self.s.read(&mut tmp)?;
        if n == 0 {
            self.eof = true;
            return Ok(false);
        }
        self.buf.extend_from_slice(&tmp[..n]);
        Ok(true)
    }

    fn line(&mut self) -> Result<Option<String>, String> {
        loop {
            if let Some(i) = self.buf[self.pos..].iter().position(|&b| b == b'\n') {
                let l = String::from_utf8_lossy(&self.buf[self.pos..self.pos + i]).into_owned();
                self.pos += i + 1;
                return Ok(Some(String::from(l.trim_end_matches('\r'))));
            }
            if !self.fill()? {
                return Ok(None);
            }
        }
    }

    /// Passes up to `max` bytes (None: until end of stream) to `sink`.
    fn copy(
        &mut self,
        max: Option<u64>,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    ) -> Result<u64, String> {
        let mut done = 0u64;
        loop {
            if max.is_some_and(|m| done >= m) {
                return Ok(done);
            }
            if self.pos == self.buf.len() && !self.fill()? {
                return match max {
                    Some(m) if done < m => Err(String::from("connection closed early")),
                    _ => Ok(done),
                };
            }
            let avail = self.buf.len() - self.pos;
            let take = max.map_or(avail, |m| avail.min((m - done) as usize));
            sink(&self.buf[self.pos..self.pos + take])?;
            self.pos += take;
            done += take as u64;
        }
    }
}

fn connect(host: &str, port: u16, timeout_ms: u64) -> Result<Stream, String> {
    let ip = net::resolve(host).ok_or_else(|| format!("{host}: unknown host"))?;
    let s = Stream::connect(&Addr::Inet(ip, port))
        .map_err(|e| format!("connecting to {host} ({}):{port}: {e}", net::ip_str(ip)))?;
    if timeout_ms > 0 {
        let _ = net::set_recv_timeout(s.0, timeout_ms);
    }
    Ok(s)
}

/// Performs one request (no redirects). The body goes to `sink`.
fn once(
    url: &Url,
    req: &Request,
    on_head: &mut dyn FnMut(&Response) -> Result<(), String>,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), String>,
) -> Result<Response, String> {
    let proxy = proxy_for(url);
    let (host, port, target) = match &proxy {
        Some(p) => (p.host.clone(), p.port, url.to_text()),
        None => (url.host.clone(), url.port, url.path.clone()),
    };
    let s = connect(&host, port, req.timeout_ms)?;
    let mut s = if url.scheme == "https" && proxy.is_none() {
        Conn::Tls(alloc::boxed::Box::new(tls_connect(
            s,
            &url.host,
            req.insecure,
            req.cacert,
        )?))
    } else {
        Conn::Plain(s)
    };
    let mut head = format!(
        "{} {target} HTTP/1.1\r\nHost: {}\r\n",
        req.method,
        url.authority()
    );
    let has = |n: &str| {
        req.headers.iter().any(|h| {
            h.split(':')
                .next()
                .is_some_and(|k| k.trim().eq_ignore_ascii_case(n))
        })
    };
    if !has("user-agent") {
        head.push_str(&format!("User-Agent: {}\r\n", req.user_agent));
    }
    if !has("accept") {
        head.push_str("Accept: */*\r\n");
    }
    for h in req.headers {
        head.push_str(h);
        head.push_str("\r\n");
    }
    if let Some(b) = req.body {
        if !has("content-type") {
            head.push_str("Content-Type: application/x-www-form-urlencoded\r\n");
        }
        head.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    head.push_str("Connection: close\r\n\r\n");
    let mut msg = head.into_bytes();
    if let Some(b) = req.body {
        msg.extend_from_slice(b);
    }
    s.write_all(&msg)
        .map_err(|e| format!("sending the request: {e}"))?;
    let mut r = Reader {
        s,
        buf: Vec::new(),
        pos: 0,
        eof: false,
    };
    // Status line (skipping 1xx interim responses) and headers.
    let mut resp;
    loop {
        let status = r.line()?.ok_or("no response from the server")?;
        let mut parts = status.splitn(3, ' ');
        let ver = parts.next().unwrap_or("");
        if !ver.starts_with("HTTP/") {
            return Err(format!("not an HTTP response: {status}"));
        }
        resp = Response {
            status: parts
                .next()
                .and_then(|c| c.parse().ok())
                .ok_or("bad status line")?,
            reason: String::from(parts.next().unwrap_or("")),
            head: format!("{status}\n"),
            headers: Vec::new(),
            url: Some(url.clone()),
        };
        while let Some(l) = r.line()? {
            if l.is_empty() {
                break;
            }
            resp.head.push_str(&l);
            resp.head.push('\n');
            if let Some((k, v)) = l.split_once(':') {
                resp.headers
                    .push((String::from(k.trim()), String::from(v.trim())));
            }
        }
        if !(100..200).contains(&resp.status) {
            break;
        }
    }
    on_head(&resp)?;
    if req.method == "HEAD" || resp.status == 204 || resp.status == 304 {
        return Ok(resp);
    }
    let chunked = resp
        .header("transfer-encoding")
        .is_some_and(|t| t.to_ascii_lowercase().contains("chunked"));
    if chunked {
        loop {
            let size_line = r.line()?.ok_or("connection closed in a chunk header")?;
            let size = u64::from_str_radix(size_line.split(';').next().unwrap_or("").trim(), 16)
                .map_err(|_| format!("bad chunk size '{size_line}'"))?;
            if size == 0 {
                // Trailers until the empty line.
                while let Some(l) = r.line()? {
                    if l.is_empty() {
                        break;
                    }
                }
                break;
            }
            r.copy(Some(size), sink)?;
            r.line()?;
        }
    } else if let Some(len) = resp.header("content-length").and_then(|l| l.parse().ok()) {
        r.copy(Some(len), sink)?;
    } else {
        r.copy(None, sink)?;
    }
    Ok(resp)
}

/// Fetches `url`, following redirects. `on_head` sees every response's
/// headers; only the final body reaches `sink`.
pub fn fetch(
    url: &Url,
    req: &Request,
    on_head: &mut dyn FnMut(&Response) -> Result<(), String>,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), String>,
) -> Result<Response, String> {
    let mut url = url.clone();
    let mut method = String::from(req.method);
    let mut body = req.body;
    for hop in 0..=req.max_redirects {
        let r = Request {
            method: &method,
            body,
            ..*req
        };
        let redirect_next = hop < req.max_redirects;
        // A redirect's own body is discarded.
        let is_redirect = core::cell::Cell::new(false);
        let resp = once(
            &url,
            &r,
            &mut |h| {
                is_redirect.set(
                    redirect_next
                        && matches!(h.status, 301 | 302 | 303 | 307 | 308)
                        && h.header("location").is_some(),
                );
                on_head(h)
            },
            &mut |d| if is_redirect.get() { Ok(()) } else { sink(d) },
        );
        let resp = match resp {
            Ok(r) if is_redirect.get() => r,
            other => return other,
        };
        let loc = resp.header("location").unwrap_or("/");
        url = url.join(loc)?;
        if matches!(resp.status, 301..=303) && method != "HEAD" {
            method = String::from("GET");
            body = None;
        }
    }
    Err(String::from("too many redirects"))
}

/// Writes all of `data` to `fd`.
pub fn write_fd(fd: i32, data: &[u8]) -> Result<(), String> {
    ulib::io::write_all(fd, data).map_err(|e| e.to_string())
}

/// Opens `path` for writing (truncating), or standard output for `-`.
pub fn open_output(path: &str) -> Result<i32, String> {
    if path == "-" {
        return Ok(1);
    }
    let f = ulib::fs::File::create(path).map_err(|e| format!("{path}: {e}"))?;
    Ok(f.into_raw())
}

pub fn close_output(fd: i32) {
    if fd > 2 {
        let _ = sys::close(fd);
    }
}
