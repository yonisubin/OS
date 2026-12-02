//! The browser network backend. A page cannot open TCP or UDP sockets, so
//! the only way out is the gateway's HTTP proxy (10.0.2.2:3128): its
//! requests are handed to JavaScript, which performs them with `fetch`
//! (see `web/worker.js`). Names resolve to stand-in addresses so that
//! tools which look a name up first still work offline.

use rux_emu_core::netgw::{Backend, Event, FlowId, HttpRequest, HttpResponse, UdpKey};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

#[derive(Default)]
pub struct WebNet {
    /// Proxy requests waiting for JavaScript.
    pub pending: VecDeque<(FlowId, HttpRequest)>,
    pub events: Vec<Event>,
    /// Names given stand-in addresses (198.18.0.0/15, for testing).
    names: Vec<String>,
    /// The request last handed out, serialized.
    pub current: Vec<u8>,
}

thread_local! {
    pub static NET: Rc<RefCell<WebNet>> = Rc::new(RefCell::new(WebNet::default()));
}

pub struct WebBackend(pub Rc<RefCell<WebNet>>);

fn stand_in(i: usize) -> [u8; 4] {
    let n = i + 1;
    [198, 18 + (n >> 16) as u8 % 2, (n >> 8) as u8, n as u8]
}

impl Backend for WebBackend {
    fn tcp_connect(&mut self, id: FlowId, _ip: [u8; 4], _port: u16) {
        self.0.borrow_mut().events.push(Event::Connected(id, false));
    }
    fn tcp_send(&mut self, _: FlowId, _: &[u8]) {}
    fn tcp_shutdown(&mut self, _: FlowId) {}
    fn tcp_close(&mut self, _: FlowId) {}
    fn udp_send(&mut self, _: UdpKey, _: &[u8]) {}

    fn dns(&mut self, id: FlowId, name: &str) {
        let mut n = self.0.borrow_mut();
        let name = name.to_ascii_lowercase();
        let i = match n.names.iter().position(|x| *x == name) {
            Some(i) => i,
            None => {
                n.names.push(name);
                n.names.len() - 1
            }
        };
        n.events.push(Event::Dns(id, vec![stand_in(i)]));
    }

    fn ping(&mut self, id: FlowId, ip: [u8; 4]) {
        // Stand-in addresses answer; nothing else is reachable.
        if ip[0] == 198 && (ip[1] & 0xfe) == 18 {
            self.0.borrow_mut().events.push(Event::Pong(id));
        }
    }

    fn has_http_proxy(&self) -> bool {
        true
    }

    fn http(&mut self, id: FlowId, req: HttpRequest) {
        self.0.borrow_mut().pending.push_back((id, req));
    }

    fn poll(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.0.borrow_mut().events)
    }
}

/// Serializes a request for JavaScript: method, URL and headers (name TAB
/// value) on lines, an empty line, then the body.
pub fn serialize(r: &HttpRequest) -> Vec<u8> {
    let mut s = format!("{}\n{}\n", r.method, r.url);
    for (k, v) in &r.headers {
        s.push_str(&format!("{k}\t{v}\n"));
    }
    s.push('\n');
    let mut b = s.into_bytes();
    b.extend_from_slice(&r.body);
    b
}

/// Parses response metadata from JavaScript: the reason phrase, then
/// headers (name TAB value), one per line.
pub fn response(status: u32, meta: &[u8], body: Vec<u8>) -> HttpResponse {
    let meta = String::from_utf8_lossy(meta);
    let mut lines = meta.lines();
    let reason = lines.next().unwrap_or("").to_string();
    let headers = lines
        .filter_map(|l| l.split_once('\t'))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    HttpResponse {
        status: status as u16,
        reason,
        headers,
        body,
    }
}
