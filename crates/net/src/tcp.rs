//! TCP (RFC 793 / 9293) with RFC 6298 retransmission timers, Karn's
//! rule, fast retransmit, Reno congestion control (RFC 5681), window
//! scaling (RFC 7323), Nagle's algorithm and an out-of-order queue.

use crate::stack::{Error, Result, Slab};
use crate::wire::*;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Listen,
    SynSent,
    SynRcvd,
    Established,
    FinWait1,
    FinWait2,
    CloseWait,
    Closing,
    LastAck,
    TimeWait,
    Closed,
}

/// netstat row: local, remote, state, receive queue, send queue.
pub type ConnInfo = ((Ip, u16), (Ip, u16), State, usize, usize);

/// Keep-alive timing (Linux defaults): idle time before the first probe,
/// time between probes, and unanswered probes before giving up.
pub const KEEPALIVE: (u64, u64, u32) = (7_200_000, 75_000, 9);

pub const SND_CAP: usize = 64 * 1024;
pub const RCV_CAP: usize = 128 * 1024;
const OUR_WSCALE: u8 = 3;
const DEFAULT_MSS: usize = 536;
const OUR_MSS: u16 = 1460;
const MIN_RTO: u64 = 200;
const MAX_RTO: u64 = 60_000;
const INIT_RTO: u64 = 1000;
const MAX_RETRIES: u32 = 12;
const SYN_RETRIES: u32 = 6;
const TIME_WAIT: u64 = 10_000;

fn lt(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}
fn le(a: u32, b: u32) -> bool {
    !lt(b, a)
}

pub struct Conn {
    pub state: State,
    pub local: (Ip, u16),
    pub remote: (Ip, u16),
    // Listening sockets.
    pub accept_queue: VecDeque<usize>,
    pub backlog: usize,
    pub parent: Option<usize>,
    // Send side.
    iss: u32,
    snd_una: u32,
    snd_nxt: u32,
    /// Highest sequence number sent (snd_nxt rewinds on timeouts).
    snd_max: u32,
    /// Sequence number of our FIN once it has been sent.
    fin_seq: Option<u32>,
    snd_wnd: u32,
    snd_wl1: u32,
    snd_wl2: u32,
    /// Bytes from `snd_una` on (sent but unacknowledged, then unsent).
    snd_buf: VecDeque<u8>,
    fin_queued: bool,
    fin_sent: bool,
    mss: usize,
    snd_shift: u8,
    rcv_shift: u8,
    // Receive side.
    rcv_nxt: u32,
    pub rcv_buf: VecDeque<u8>,
    ooo: BTreeMap<u32, Vec<u8>>,
    pub fin_received: bool,
    last_adv: usize,
    // Timers and congestion control.
    srtt: u64,
    rttvar: u64,
    rto: u64,
    rtt_sample: Option<(u32, u64)>,
    retx_at: Option<u64>,
    retries: u32,
    persist_at: Option<u64>,
    cwnd: usize,
    ssthresh: usize,
    dupacks: u32,
    time_wait_until: u64,
    pub nodelay: bool,
    pub error: Option<Error>,
    /// The application closed the socket; free it when the connection ends.
    pub orphan: bool,
    ack_now: bool,
    /// SO_KEEPALIVE: probe an idle connection.
    pub keepalive: bool,
    last_rx: u64,
    ka_probes: u32,
}

#[derive(Default)]
pub struct Tcp {
    pub conns: Slab<Conn>,
    /// Keep-alive timing override (tests); `None` uses `KEEPALIVE`.
    pub keepalive_timing: Option<(u64, u64, u32)>,
    pub out: Vec<(Ip, Ip, Vec<u8>)>,
    pub changed: bool,
    pub iss_seed: u32,
}

impl Conn {
    fn new(state: State, local: (Ip, u16), remote: (Ip, u16), iss: u32) -> Conn {
        Conn {
            state,
            local,
            remote,
            accept_queue: VecDeque::new(),
            backlog: 0,
            parent: None,
            iss,
            snd_una: iss,
            snd_nxt: iss,
            snd_max: iss,
            fin_seq: None,
            snd_wnd: 0,
            snd_wl1: 0,
            snd_wl2: 0,
            snd_buf: VecDeque::new(),
            fin_queued: false,
            fin_sent: false,
            mss: DEFAULT_MSS,
            snd_shift: 0,
            rcv_shift: 0,
            rcv_nxt: 0,
            rcv_buf: VecDeque::new(),
            ooo: BTreeMap::new(),
            fin_received: false,
            last_adv: 0,
            srtt: 0,
            rttvar: 0,
            rto: INIT_RTO,
            rtt_sample: None,
            retx_at: None,
            retries: 0,
            persist_at: None,
            cwnd: 4 * DEFAULT_MSS,
            ssthresh: usize::MAX,
            dupacks: 0,
            time_wait_until: 0,
            nodelay: false,
            error: None,
            orphan: false,
            ack_now: false,
            keepalive: false,
            last_rx: 0,
            ka_probes: 0,
        }
    }

    fn rcv_window(&self) -> usize {
        RCV_CAP.saturating_sub(self.rcv_buf.len())
    }

    /// Sequence space used by unacknowledged SYN/FIN/data.
    fn in_flight(&self) -> u32 {
        self.snd_nxt.wrapping_sub(self.snd_una)
    }

    fn syn_pending(&self) -> bool {
        matches!(self.state, State::SynSent | State::SynRcvd)
    }

    /// Unsent bytes in `snd_buf`.
    fn unsent(&self) -> usize {
        let flight = self.in_flight() as usize;
        let fin_in_flight = self.fin_sent && flight > 0;
        let sent_data = flight
            .saturating_sub(self.syn_pending() as usize)
            .saturating_sub(fin_in_flight as usize);
        self.snd_buf.len().saturating_sub(sent_data)
    }

    fn header(&self, flags: u8, seq: u32) -> TcpHdr {
        let wnd = self.rcv_window();
        let window = if flags & TCP_SYN != 0 {
            wnd.min(65535) as u16
        } else {
            (wnd >> self.rcv_shift).min(65535) as u16
        };
        TcpHdr {
            src_port: self.local.1,
            dst_port: self.remote.1,
            seq,
            ack: if flags & TCP_ACK != 0 {
                self.rcv_nxt
            } else {
                0
            },
            flags,
            window,
            mss: None,
            wscale: None,
        }
    }

    fn update_rtt(&mut self, sample: u64) {
        if self.srtt == 0 {
            self.srtt = sample.max(1);
            self.rttvar = sample / 2;
        } else {
            let diff = self.srtt.abs_diff(sample);
            self.rttvar = (3 * self.rttvar + diff) / 4;
            self.srtt = (7 * self.srtt + sample) / 8;
        }
        self.rto = (self.srtt + (4 * self.rttvar).max(10)).clamp(MIN_RTO, MAX_RTO);
    }
}

fn emit(out: &mut Vec<(Ip, Ip, Vec<u8>)>, c: &Conn, h: &TcpHdr, data: &[u8]) {
    out.push((
        c.local.0,
        c.remote.0,
        build_tcp(c.local.0, c.remote.0, h, data),
    ));
}

fn send_rst(out: &mut Vec<(Ip, Ip, Vec<u8>)>, src: Ip, dst: Ip, h: &TcpHdr, len: usize) {
    if h.flags & TCP_RST != 0 {
        return;
    }
    let mut r = TcpHdr {
        src_port: h.dst_port,
        dst_port: h.src_port,
        ..Default::default()
    };
    if h.flags & TCP_ACK != 0 {
        r.seq = h.ack;
        r.flags = TCP_RST;
    } else {
        let seglen = len as u32 + (h.flags & TCP_SYN != 0) as u32 + (h.flags & TCP_FIN != 0) as u32;
        r.ack = h.seq.wrapping_add(seglen);
        r.flags = TCP_RST | TCP_ACK;
    }
    out.push((dst, src, build_tcp(dst, src, &r, &[])));
}

impl Tcp {
    fn next_iss(&mut self, now: u64) -> u32 {
        self.iss_seed = self
            .iss_seed
            .wrapping_mul(1_103_515_245)
            .wrapping_add(12345);
        self.iss_seed ^ (now as u32).wrapping_mul(250)
    }

    pub fn port_in_use(&self, port: u16) -> bool {
        self.conns
            .iter()
            .any(|(_, c)| c.local.1 == port && c.state != State::Closed)
    }

    pub fn listen(&mut self, local: (Ip, u16), backlog: usize) -> Result<usize> {
        if self.conns.iter().any(|(_, c)| {
            c.state == State::Listen
                && c.local.1 == local.1
                && (c.local.0 == local.0 || c.local.0 == [0; 4] || local.0 == [0; 4])
        }) {
            return Err(Error::AddrInUse);
        }
        let mut c = Conn::new(State::Listen, local, ([0; 4], 0), 0);
        c.backlog = backlog.clamp(1, 128);
        Ok(self.conns.insert(c))
    }

    pub fn connect(&mut self, now: u64, local: (Ip, u16), remote: (Ip, u16)) -> Result<usize> {
        if self
            .conns
            .iter()
            .any(|(_, c)| c.local == local && c.remote == remote && c.state != State::Closed)
        {
            return Err(Error::AddrInUse);
        }
        let iss = self.next_iss(now);
        let mut c = Conn::new(State::SynSent, local, remote, iss);
        c.snd_nxt = iss.wrapping_add(1);
        c.snd_max = c.snd_nxt;
        let mut h = c.header(TCP_SYN, iss);
        h.mss = Some(OUR_MSS);
        h.wscale = Some(OUR_WSCALE);
        emit(&mut self.out, &c, &h, &[]);
        c.retx_at = Some(now + c.rto);
        c.rtt_sample = Some((iss, now));
        Ok(self.conns.insert(c))
    }

    pub fn accept(&mut self, l: usize) -> Result<Option<usize>> {
        let c = self.conns.get_mut(l).ok_or(Error::BadHandle)?;
        if c.state != State::Listen {
            return Err(Error::Invalid);
        }
        Ok(c.accept_queue.pop_front())
    }

    pub fn send(&mut self, now: u64, h: usize, data: &[u8]) -> Result<usize> {
        let c = self.conns.get_mut(h).ok_or(Error::BadHandle)?;
        if let Some(e) = c.error {
            return Err(e);
        }
        match c.state {
            State::Established | State::CloseWait => {}
            State::SynSent | State::SynRcvd => return Err(Error::WouldBlock),
            State::Listen => return Err(Error::NotConnected),
            _ => return Err(Error::Closed),
        }
        if c.fin_queued {
            return Err(Error::Closed);
        }
        let n = data.len().min(SND_CAP.saturating_sub(c.snd_buf.len()));
        if n == 0 && !data.is_empty() {
            return Err(Error::WouldBlock);
        }
        c.snd_buf.extend(&data[..n]);
        self.output(now, h);
        Ok(n)
    }

    /// Reads received data: Ok(0) means end of stream.
    pub fn recv(&mut self, now: u64, h: usize, buf: &mut [u8], peek: bool) -> Result<usize> {
        let c = self.conns.get_mut(h).ok_or(Error::BadHandle)?;
        if c.rcv_buf.is_empty() {
            if c.fin_received {
                return Ok(0);
            }
            if let Some(e) = c.error {
                return Err(e);
            }
            return match c.state {
                State::Closed | State::TimeWait | State::LastAck | State::Closing => Ok(0),
                State::Listen => Err(Error::NotConnected),
                _ => Err(Error::WouldBlock),
            };
        }
        let n = buf.len().min(c.rcv_buf.len());
        if peek {
            for (i, b) in c.rcv_buf.iter().take(n).enumerate() {
                buf[i] = *b;
            }
            return Ok(n);
        }
        for (i, b) in c.rcv_buf.drain(..n).enumerate() {
            buf[i] = b;
        }
        // Window update when it has opened noticeably (pointless once the
        // peer has finished sending).
        let w = c.rcv_window();
        if !c.fin_received
            && (w >= c.last_adv + c.mss.max(RCV_CAP / 4) || (c.last_adv < c.mss && w >= c.mss))
        {
            c.ack_now = true;
            self.output(now, h);
        }
        Ok(n)
    }

    pub fn shutdown_write(&mut self, now: u64, h: usize) -> Result<()> {
        let c = self.conns.get_mut(h).ok_or(Error::BadHandle)?;
        match c.state {
            State::Established => c.state = State::FinWait1,
            State::CloseWait => c.state = State::LastAck,
            State::SynSent | State::Listen => {
                c.state = State::Closed;
                return Ok(());
            }
            State::SynRcvd => c.state = State::FinWait1,
            _ => return Ok(()),
        }
        c.fin_queued = true;
        self.output(now, h);
        Ok(())
    }

    /// The application is done with the socket.
    pub fn close(&mut self, now: u64, h: usize) {
        let Some(c) = self.conns.get_mut(h) else {
            return;
        };
        if c.state == State::Listen {
            let q: Vec<usize> = c.accept_queue.drain(..).collect();
            self.conns.remove(h);
            for k in q {
                self.abort(k);
            }
            // Children still handshaking belong to nobody now.
            let kids: Vec<usize> = self
                .conns
                .iter()
                .filter(|(_, c)| c.parent == Some(h))
                .map(|(i, _)| i)
                .collect();
            for k in kids {
                self.abort(k);
            }
            return;
        }
        c.orphan = true;
        if !c.rcv_buf.is_empty() {
            // Unread data: reset (RFC 2525).
            self.abort(h);
            return;
        }
        let _ = self.shutdown_write(now, h);
        self.reap(h);
    }

    /// Sends RST and forgets the connection.
    pub fn abort(&mut self, h: usize) {
        if let Some(c) = self.conns.get(h) {
            if !matches!(
                c.state,
                State::Listen | State::Closed | State::SynSent | State::TimeWait
            ) {
                let hd = c.header(TCP_RST | TCP_ACK, c.snd_nxt);
                emit(&mut self.out, c, &hd, &[]);
            }
        }
        self.conns.remove(h);
        self.changed = true;
    }

    fn reap(&mut self, h: usize) {
        if let Some(c) = self.conns.get(h) {
            if c.orphan && c.state == State::Closed {
                self.conns.remove(h);
            }
        }
    }

    // ---- queries ----

    pub fn state(&self, h: usize) -> Option<State> {
        self.conns.get(h).map(|c| c.state)
    }

    pub fn readable(&self, h: usize) -> bool {
        self.conns.get(h).is_some_and(|c| {
            !c.rcv_buf.is_empty()
                || c.fin_received
                || c.error.is_some()
                || !c.accept_queue.is_empty()
                || c.state == State::Closed
        })
    }

    pub fn writable(&self, h: usize) -> bool {
        self.conns.get(h).is_some_and(|c| {
            (matches!(c.state, State::Established | State::CloseWait) && c.snd_buf.len() < SND_CAP)
                || c.error.is_some()
        })
    }

    pub fn take_error(&mut self, h: usize) -> Option<Error> {
        self.conns.get_mut(h).and_then(|c| c.error.take())
    }

    pub fn peek_error(&self, h: usize) -> Option<Error> {
        self.conns.get(h).and_then(|c| c.error)
    }

    pub fn set_keepalive(&mut self, h: usize, on: bool) {
        if let Some(c) = self.conns.get_mut(h) {
            c.keepalive = on;
        }
    }

    pub fn set_nodelay(&mut self, h: usize, on: bool) {
        if let Some(c) = self.conns.get_mut(h) {
            c.nodelay = on;
        }
    }

    /// Unacknowledged plus unsent bytes (for SIOCOUTQ-like reporting).
    pub fn send_queue(&self, h: usize) -> usize {
        self.conns.get(h).map_or(0, |c| c.snd_buf.len())
    }

    // ---- segment processing ----

    pub fn input(&mut self, now: u64, src: Ip, dst: Ip, seg: &[u8]) -> Vec<(Ip, Ip, Vec<u8>)> {
        if let Some((h, data)) = parse_tcp(src, dst, seg) {
            self.segment(now, src, dst, &h, data);
        }
        core::mem::take(&mut self.out)
    }

    fn find(&self, src: Ip, dst: Ip, h: &TcpHdr) -> Option<usize> {
        self.conns
            .iter()
            .find(|(_, c)| {
                c.state != State::Listen
                    && c.local == (dst, h.dst_port)
                    && c.remote == (src, h.src_port)
            })
            .map(|(i, _)| i)
            .or_else(|| {
                self.conns
                    .iter()
                    .find(|(_, c)| {
                        c.state == State::Listen
                            && c.local.1 == h.dst_port
                            && (c.local.0 == dst || c.local.0 == [0; 4])
                    })
                    .map(|(i, _)| i)
            })
    }

    /// Whether a segment from `src:sport` to `dst:dport` belongs to an
    /// existing connection or listener.
    pub fn has_conn_for(&self, src: Ip, dst: Ip, sport: u16, dport: u16) -> bool {
        let h = TcpHdr {
            src_port: sport,
            dst_port: dport,
            seq: 0,
            ack: 0,
            flags: 0,
            window: 0,
            mss: None,
            wscale: None,
        };
        self.find(src, dst, &h).is_some()
    }

    fn segment(&mut self, now: u64, src: Ip, dst: Ip, h: &TcpHdr, data: &[u8]) {
        let Some(id) = self.find(src, dst, h) else {
            send_rst(&mut self.out, src, dst, h, data.len());
            return;
        };
        self.changed = true;
        if let Some(c) = self.conns.get_mut(id) {
            c.last_rx = now;
            c.ka_probes = 0;
        }
        let st = self.conns.get(id).unwrap().state;
        match st {
            State::Listen => {
                if h.flags & TCP_RST != 0 {
                    return;
                }
                if h.flags & TCP_ACK != 0 || h.flags & TCP_SYN == 0 {
                    send_rst(&mut self.out, src, dst, h, data.len());
                    return;
                }
                let l = self.conns.get(id).unwrap();
                let pending = self
                    .conns
                    .iter()
                    .filter(|(_, c)| c.parent == Some(id))
                    .count();
                if l.accept_queue.len() + pending >= l.backlog {
                    return; // drop; the peer will retry
                }
                let iss = self.next_iss(now);
                let mut c = Conn::new(State::SynRcvd, (dst, h.dst_port), (src, h.src_port), iss);
                c.parent = Some(id);
                c.rcv_nxt = h.seq.wrapping_add(1);
                c.snd_nxt = iss.wrapping_add(1);
                c.snd_max = c.snd_nxt;
                if let Some(m) = h.mss {
                    c.mss = (m as usize).clamp(64, OUR_MSS as usize);
                }
                if let Some(s) = h.wscale {
                    c.snd_shift = s;
                    c.rcv_shift = OUR_WSCALE;
                }
                c.snd_wnd = h.window as u32;
                c.cwnd = 4 * c.mss;
                let mut hd = c.header(TCP_SYN | TCP_ACK, iss);
                hd.mss = Some(OUR_MSS);
                if h.wscale.is_some() {
                    hd.wscale = Some(OUR_WSCALE);
                }
                emit(&mut self.out, &c, &hd, &[]);
                c.retx_at = Some(now + c.rto);
                c.rtt_sample = Some((iss, now));
                self.conns.insert(c);
            }
            State::SynSent => self.syn_sent(now, id, h),
            _ => self.synchronized(now, id, h, data),
        }
    }

    fn syn_sent(&mut self, now: u64, id: usize, h: &TcpHdr) {
        let c = self.conns.get_mut(id).unwrap();
        if h.flags & TCP_ACK != 0 && (le(h.ack, c.iss) || lt(c.snd_nxt, h.ack)) {
            if h.flags & TCP_RST == 0 {
                let r = TcpHdr {
                    src_port: c.local.1,
                    dst_port: c.remote.1,
                    seq: h.ack,
                    flags: TCP_RST,
                    ..Default::default()
                };
                emit(&mut self.out, c, &r, &[]);
            }
            return;
        }
        if h.flags & TCP_RST != 0 {
            if h.flags & TCP_ACK != 0 {
                c.error = Some(Error::ConnRefused);
                c.state = State::Closed;
                c.retx_at = None;
                self.reap(id);
            }
            return;
        }
        if h.flags & TCP_SYN == 0 {
            return;
        }
        c.rcv_nxt = h.seq.wrapping_add(1);
        if let Some(m) = h.mss {
            c.mss = (m as usize).clamp(64, OUR_MSS as usize);
        }
        if let Some(s) = h.wscale {
            c.snd_shift = s;
            c.rcv_shift = OUR_WSCALE;
        }
        c.cwnd = 4 * c.mss;
        if h.flags & TCP_ACK != 0 {
            c.snd_una = h.ack;
            c.snd_wnd = (h.window as u32) << c.snd_shift;
            c.snd_wl1 = h.seq;
            c.snd_wl2 = h.ack;
            if let Some((s, t)) = c.rtt_sample.take() {
                if le(s, h.ack) && c.retries == 0 {
                    c.update_rtt(now - t);
                }
            }
            c.state = State::Established;
            c.retx_at = None;
            c.retries = 0;
            c.ack_now = true;
            self.output(now, id);
        } else {
            // Simultaneous open.
            c.state = State::SynRcvd;
            let mut hd = c.header(TCP_SYN | TCP_ACK, c.iss);
            hd.mss = Some(OUR_MSS);
            emit(&mut self.out, c, &hd, &[]);
        }
    }

    fn synchronized(&mut self, now: u64, id: usize, h: &TcpHdr, data: &[u8]) {
        let c = self.conns.get_mut(id).unwrap();
        if c.state == State::Closed {
            return;
        }
        let seglen =
            data.len() as u32 + (h.flags & TCP_SYN != 0) as u32 + (h.flags & TCP_FIN != 0) as u32;
        // Acceptability check (RFC 793 3.3, with the receive window).
        let wnd = c.rcv_window() as u32;
        let acceptable = if seglen == 0 {
            if wnd == 0 {
                h.seq == c.rcv_nxt
            } else {
                le(c.rcv_nxt, h.seq) && lt(h.seq, c.rcv_nxt.wrapping_add(wnd))
            }
        } else {
            wnd > 0
                && ((le(c.rcv_nxt, h.seq) && lt(h.seq, c.rcv_nxt.wrapping_add(wnd)))
                    || (le(c.rcv_nxt, h.seq.wrapping_add(seglen - 1))
                        && lt(h.seq.wrapping_add(seglen - 1), c.rcv_nxt.wrapping_add(wnd))))
        };
        if !acceptable {
            if h.flags & TCP_RST == 0 {
                c.ack_now = true;
                self.output(now, id);
            }
            return;
        }
        if h.flags & TCP_RST != 0 {
            // RFC 1337: a reset cannot cut TIME-WAIT short.
            if c.state == State::TimeWait {
                return;
            }
            if c.state == State::SynRcvd && c.parent.is_some() {
                self.conns.remove(id);
                return;
            }
            c.error = Some(if c.state == State::SynRcvd {
                Error::ConnRefused
            } else {
                Error::ConnReset
            });
            c.state = State::Closed;
            c.retx_at = None;
            c.snd_buf.clear();
            self.reap(id);
            return;
        }
        if h.flags & TCP_SYN != 0 && c.state != State::SynRcvd {
            // Duplicate SYN in a synchronized state: challenge ACK.
            c.ack_now = true;
            self.output(now, id);
            return;
        }
        if h.flags & TCP_ACK == 0 {
            return;
        }
        // ACK processing.
        if c.state == State::SynRcvd {
            if le(c.snd_una, h.ack) && le(h.ack, c.snd_max) {
                c.state = State::Established;
                c.snd_wnd = (h.window as u32) << c.snd_shift;
                c.snd_wl1 = h.seq;
                c.snd_wl2 = h.ack;
                if let Some(p) = c.parent {
                    if let Some(l) = self.conns.get_mut(p) {
                        l.accept_queue.push_back(id);
                    }
                }
            } else {
                let r = TcpHdr {
                    src_port: c.local.1,
                    dst_port: c.remote.1,
                    seq: h.ack,
                    flags: TCP_RST,
                    ..Default::default()
                };
                emit(&mut self.out, c, &r, &[]);
                return;
            }
        }
        let c = self.conns.get_mut(id).unwrap();
        if lt(c.snd_una, h.ack) && le(h.ack, c.snd_max) {
            let acked = h.ack.wrapping_sub(c.snd_una) as usize;
            let mut data_acked = acked;
            if c.syn_pending() || c.snd_una == c.iss {
                data_acked = data_acked.saturating_sub(1);
            }
            let fin_acked = c.fin_seq.is_some_and(|f| h.ack == f.wrapping_add(1));
            if lt(c.snd_nxt, h.ack) {
                // Acknowledges data sent before a retransmission rewind.
                c.snd_nxt = h.ack;
            }
            if fin_acked {
                c.fin_sent = true;
            }
            if fin_acked {
                data_acked = data_acked.saturating_sub(1);
            }
            let take = data_acked.min(c.snd_buf.len());
            c.snd_buf.drain(..take);
            c.snd_una = h.ack;
            if let Some((s, t)) = c.rtt_sample {
                if lt(s, h.ack) {
                    if c.retries == 0 {
                        c.update_rtt(now - t);
                    }
                    c.rtt_sample = None;
                }
            }
            if c.retries > 0 && c.srtt > 0 {
                // Progress after a timeout: undo the exponential backoff.
                c.rto = (c.srtt + (4 * c.rttvar).max(10)).clamp(MIN_RTO, MAX_RTO);
            }
            c.retries = 0;
            c.dupacks = 0;
            // Congestion control.
            if c.cwnd < c.ssthresh {
                c.cwnd += acked.min(c.mss);
            } else {
                c.cwnd += (c.mss * c.mss / c.cwnd.max(1)).max(1);
            }
            c.retx_at = if c.snd_max != c.snd_una {
                Some(now + c.rto)
            } else {
                None
            };
            if fin_acked {
                match c.state {
                    State::FinWait1 => c.state = State::FinWait2,
                    State::Closing => {
                        c.state = State::TimeWait;
                        c.time_wait_until = now + TIME_WAIT;
                    }
                    State::LastAck => {
                        c.state = State::Closed;
                        c.retx_at = None;
                    }
                    _ => {}
                }
            }
        } else if h.ack == c.snd_una
            && data.is_empty()
            && c.snd_max != c.snd_una
            && (h.window as u32) << c.snd_shift == c.snd_wnd
        {
            c.dupacks += 1;
            if c.dupacks == 3 {
                let flight = c.in_flight() as usize;
                c.ssthresh = (flight / 2).max(2 * c.mss);
                c.cwnd = c.ssthresh + 3 * c.mss;
                c.rtt_sample = None;
                let seq = c.snd_una;
                Self::retransmit(&mut self.out, c, seq);
            } else if c.dupacks > 3 {
                c.cwnd += c.mss;
            }
        } else if lt(c.snd_max, h.ack) {
            c.ack_now = true;
            self.output(now, id);
            return;
        }
        let c = self.conns.get_mut(id).unwrap();
        // Window update (RFC 793 SND.WL1/WL2 rule).
        if lt(c.snd_wl1, h.seq) || (c.snd_wl1 == h.seq && le(c.snd_wl2, h.ack)) {
            c.snd_wnd = (h.window as u32) << c.snd_shift;
            c.snd_wl1 = h.seq;
            c.snd_wl2 = h.ack;
            if c.snd_wnd > 0 {
                c.persist_at = None;
            }
        }
        if c.state == State::Closed {
            self.reap(id);
            return;
        }
        // Data.
        let c = self.conns.get_mut(id).unwrap();
        if !data.is_empty()
            && matches!(
                c.state,
                State::Established | State::FinWait1 | State::FinWait2
            )
        {
            if h.seq == c.rcv_nxt || lt(h.seq, c.rcv_nxt) {
                let skip = c.rcv_nxt.wrapping_sub(h.seq) as usize;
                if skip < data.len() {
                    let room = c.rcv_window();
                    let part = &data[skip..(skip + room).min(data.len())];
                    c.rcv_buf.extend(part);
                    c.rcv_nxt = c.rcv_nxt.wrapping_add(part.len() as u32);
                }
                // Pull in queued out-of-order segments.
                while let Some((&s, _)) = c.ooo.iter().next() {
                    if lt(c.rcv_nxt, s) {
                        break;
                    }
                    let d = c.ooo.remove(&s).unwrap();
                    let skip = c.rcv_nxt.wrapping_sub(s) as usize;
                    if skip < d.len() {
                        let room = c.rcv_window();
                        let part = &d[skip..(skip + room).min(d.len())];
                        c.rcv_buf.extend(part);
                        c.rcv_nxt = c.rcv_nxt.wrapping_add(part.len() as u32);
                    }
                }
            } else if c.ooo.len() < 64 {
                c.ooo.insert(h.seq, data.to_vec());
            }
            c.ack_now = true;
        }
        // FIN (only once all data before it has arrived).
        if h.flags & TCP_FIN != 0
            && h.seq.wrapping_add(data.len() as u32) == c.rcv_nxt
            && !c.fin_received
        {
            c.rcv_nxt = c.rcv_nxt.wrapping_add(1);
            c.fin_received = true;
            c.ack_now = true;
            match c.state {
                State::Established | State::SynRcvd => c.state = State::CloseWait,
                State::FinWait1 => {
                    if c.fin_sent && c.snd_una == c.snd_nxt {
                        c.state = State::TimeWait;
                        c.time_wait_until = now + TIME_WAIT;
                    } else {
                        c.state = State::Closing;
                    }
                }
                State::FinWait2 => {
                    c.state = State::TimeWait;
                    c.time_wait_until = now + TIME_WAIT;
                }
                _ => {}
            }
        } else if h.flags & TCP_FIN != 0 && c.fin_received {
            c.ack_now = true;
        }
        self.output(now, id);
    }

    fn retransmit(out: &mut Vec<(Ip, Ip, Vec<u8>)>, c: &mut Conn, seq: u32) {
        if c.syn_pending() && seq == c.iss {
            let flags = if c.state == State::SynSent {
                TCP_SYN
            } else {
                TCP_SYN | TCP_ACK
            };
            let mut hd = c.header(flags, c.iss);
            hd.mss = Some(OUR_MSS);
            if c.state == State::SynSent || c.snd_shift > 0 || c.rcv_shift > 0 {
                hd.wscale = Some(OUR_WSCALE);
            }
            emit(out, c, &hd, &[]);
            return;
        }
        let n = c.snd_buf.len().min(c.mss);
        let data: Vec<u8> = c.snd_buf.iter().take(n).copied().collect();
        let fin = c.fin_sent && n == c.snd_buf.len();
        let mut flags = TCP_ACK | if n > 0 { TCP_PSH } else { 0 };
        if fin {
            flags |= TCP_FIN;
        }
        let hd = c.header(flags, seq);
        c.last_adv = c.rcv_window();
        emit(out, c, &hd, &data);
    }

    /// Sends what the windows allow, plus pending ACKs.
    fn output(&mut self, now: u64, id: usize) {
        let Some(c) = self.conns.get_mut(id) else {
            return;
        };
        if matches!(c.state, State::Listen | State::SynSent | State::Closed) {
            return;
        }
        let mut sent_any = false;
        if !c.syn_pending() {
            loop {
                let wnd = (c.snd_wnd as usize).min(c.cwnd);
                let flight = c.in_flight() as usize;
                let unsent = c.unsent();
                if unsent == 0 {
                    break;
                }
                let room = wnd.saturating_sub(flight);
                let n = unsent.min(c.mss).min(room);
                if n == 0 {
                    if c.snd_wnd == 0 && flight == 0 && c.persist_at.is_none() {
                        c.persist_at = Some(now + c.rto);
                    }
                    break;
                }
                // Nagle: hold back small segments while data is in flight.
                if n < c.mss && flight > 0 && !c.nodelay && !c.fin_queued {
                    break;
                }
                let off = c.snd_buf.len() - unsent;
                let data: Vec<u8> = c.snd_buf.range(off..off + n).copied().collect();
                let last = n == unsent;
                let mut flags = TCP_ACK | if last { TCP_PSH } else { 0 };
                let seq = c.snd_nxt;
                if last && c.fin_queued && !c.fin_sent {
                    flags |= TCP_FIN;
                    c.fin_sent = true;
                    c.fin_seq = Some(seq.wrapping_add(n as u32));
                }
                let hd = c.header(flags, seq);
                c.last_adv = c.rcv_window();
                emit(&mut self.out, c, &hd, &data);
                c.snd_nxt = c
                    .snd_nxt
                    .wrapping_add(n as u32 + (flags & TCP_FIN != 0) as u32);
                if lt(c.snd_max, c.snd_nxt) {
                    c.snd_max = c.snd_nxt;
                }
                if c.rtt_sample.is_none() {
                    c.rtt_sample = Some((seq, now));
                }
                if c.retx_at.is_none() {
                    c.retx_at = Some(now + c.rto);
                }
                sent_any = true;
            }
            // A bare FIN when all data has been sent.
            if c.fin_queued && !c.fin_sent && c.unsent() == 0 {
                c.fin_sent = true;
                c.fin_seq = Some(c.snd_nxt);
                let hd = c.header(TCP_FIN | TCP_ACK, c.snd_nxt);
                c.last_adv = c.rcv_window();
                emit(&mut self.out, c, &hd, &[]);
                c.snd_nxt = c.snd_nxt.wrapping_add(1);
                if lt(c.snd_max, c.snd_nxt) {
                    c.snd_max = c.snd_nxt;
                }
                if c.retx_at.is_none() {
                    c.retx_at = Some(now + c.rto);
                }
                sent_any = true;
            }
        }
        if c.ack_now && !sent_any {
            let hd = c.header(TCP_ACK, c.snd_nxt);
            c.last_adv = c.rcv_window();
            emit(&mut self.out, c, &hd, &[]);
        }
        c.ack_now = false;
    }

    /// Timers: retransmission, zero-window probes, TIME_WAIT.
    pub fn poll(&mut self, now: u64) -> Vec<(Ip, Ip, Vec<u8>)> {
        let ids: Vec<usize> = self.conns.iter().map(|(i, _)| i).collect();
        for id in ids {
            let Some(c) = self.conns.get_mut(id) else {
                continue;
            };
            if c.state == State::TimeWait && now >= c.time_wait_until {
                c.state = State::Closed;
                self.changed = true;
                let orphan = c.orphan;
                if orphan {
                    self.conns.remove(id);
                }
                continue;
            }
            if let Some(t) = c.persist_at {
                if now >= t && c.snd_wnd == 0 && c.unsent() > 0 {
                    // Zero-window probe: one byte beyond the window.
                    let off = c.snd_buf.len() - c.unsent();
                    let b = [c.snd_buf[off]];
                    let hd = c.header(TCP_ACK, c.snd_nxt);
                    emit(&mut self.out, c, &hd, &b);
                    c.snd_nxt = c.snd_nxt.wrapping_add(1);
                    if lt(c.snd_max, c.snd_nxt) {
                        c.snd_max = c.snd_nxt;
                    }
                    c.retx_at = Some(now + c.rto);
                    c.persist_at = None;
                }
            }
            let (idle, intvl, count) = self.keepalive_timing.unwrap_or(KEEPALIVE);
            if c.keepalive
                && matches!(c.state, State::Established | State::CloseWait)
                && c.snd_max == c.snd_una
                && now >= c.last_rx + idle + c.ka_probes as u64 * intvl
            {
                if c.ka_probes >= count {
                    c.error = Some(Error::TimedOut);
                    c.state = State::Closed;
                    self.changed = true;
                    if c.orphan {
                        self.conns.remove(id);
                    }
                    continue;
                }
                // A probe: an ACK for old data, which the peer must answer.
                let hd = c.header(TCP_ACK, c.snd_una.wrapping_sub(1));
                emit(&mut self.out, c, &hd, &[]);
                c.ka_probes += 1;
            }
            let Some(t) = c.retx_at else { continue };
            let outstanding = c.snd_max != c.snd_una;
            if now < t || !outstanding {
                if !outstanding {
                    c.retx_at = None;
                }
                continue;
            }
            c.retries += 1;
            let limit = if c.syn_pending() {
                SYN_RETRIES
            } else {
                MAX_RETRIES
            };
            if c.retries > limit {
                c.error = Some(Error::TimedOut);
                c.state = State::Closed;
                c.retx_at = None;
                self.changed = true;
                if c.orphan || c.parent.is_some() && c.state == State::SynRcvd {
                    self.conns.remove(id);
                }
                continue;
            }
            // Back off and enter slow start (RFC 5681 3.1).
            let flight = c.snd_max.wrapping_sub(c.snd_una) as usize;
            c.ssthresh = (flight / 2).max(2 * c.mss);
            c.cwnd = c.mss;
            c.rto = (c.rto * 2).min(MAX_RTO);
            c.rtt_sample = None;
            c.dupacks = 0;
            c.retx_at = Some(now + c.rto);
            if c.syn_pending() {
                let seq = c.snd_una;
                Self::retransmit(&mut self.out, c, seq);
            } else {
                // Go back to the first unacknowledged byte and resend
                // from there as the congestion window allows.
                c.snd_nxt = c.snd_una;
                c.fin_sent = false;
                self.output(now, id);
            }
        }
        core::mem::take(&mut self.out)
    }

    /// A destination is unreachable (ARP failure or ICMP error).
    pub fn unreachable(&mut self, dst: Ip, _quoted: &[u8]) {
        for (_, c) in self.conns.iter_mut() {
            if c.state == State::SynSent && c.remote.0 == dst {
                c.error = Some(Error::NoRoute);
                c.state = State::Closed;
                c.retx_at = None;
                self.changed = true;
            }
        }
    }

    pub fn local(&self, h: usize) -> Option<(Ip, u16)> {
        self.conns.get(h).map(|c| c.local)
    }

    pub fn remote(&self, h: usize) -> Option<(Ip, u16)> {
        self.conns.get(h).map(|c| c.remote)
    }

    /// Connections for netstat: (local, remote, state, rx queue, tx queue).
    pub fn list(&self) -> Vec<ConnInfo> {
        self.conns
            .iter()
            .map(|(_, c)| (c.local, c.remote, c.state, c.rcv_buf.len(), c.snd_buf.len()))
            .collect()
    }
}
