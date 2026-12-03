//! Drives the virtio GPU and input devices through MMIO registers and
//! virtqueues in guest RAM, the way a guest driver would.

use crate::bus::*;
use crate::gpu::{Gpu, Rect};
use crate::input::{self, Input, Kind};
use crate::virtio::Mmio;

const QSIZE: u32 = 8;
/// Guest RAM used by the test driver: queues at 0x1000.., buffers at 0x8000..
const QUEUES: u32 = RAM_BASE + 0x1000;
const BUFS: u32 = RAM_BASE + 0x8000;

struct Driver {
    bus: Bus,
    base: u32,
    /// Next free buffer address.
    heap: u32,
    avail_idx: [u16; 2],
    used_seen: [u16; 2],
    /// Next descriptor to use, per queue (tests keep < QSIZE in flight).
    next_desc: [u32; 2],
}

impl Driver {
    fn new(slot: u32, setup: impl FnOnce(&mut Bus)) -> Driver {
        let mut bus = Bus::new(4 << 20);
        setup(&mut bus);
        Driver::with_bus(slot, bus)
    }

    /// Initializes the device in `slot` of an existing bus.
    fn with_bus(slot: u32, bus: Bus) -> Driver {
        let mut d = Driver {
            bus,
            base: VIRTIO_BASE + slot * 0x1000,
            heap: BUFS,
            avail_idx: [0; 2],
            used_seen: [0; 2],
            next_desc: [0; 2],
        };
        assert_eq!(d.rd(0), 0x7472_6976);
        assert_eq!(d.rd(4), 2);
        d.wr(0x70, 0);
        d.wr(0x70, 1 | 2);
        d.wr(0x24, 1);
        d.wr(0x20, 1); // VIRTIO_F_VERSION_1
        d.wr(0x70, 1 | 2 | 8);
        for q in 0..2 {
            let (desc, avail, used) = Self::queue_addrs(q);
            d.wr(0x30, q);
            assert!(d.rd(0x34) >= QSIZE);
            d.wr(0x38, QSIZE);
            d.wr(0x80, desc);
            d.wr(0x90, avail);
            d.wr(0xa0, used);
            d.wr(0x44, 1);
        }
        d.wr(0x70, 1 | 2 | 8 | 4);
        d
    }

    fn queue_addrs(q: u32) -> (u32, u32, u32) {
        let b = QUEUES + q * 0x1000;
        (b, b + 0x200, b + 0x400)
    }

    fn rd(&mut self, off: u32) -> u32 {
        self.bus.read(self.base + off, 4).unwrap()
    }

    fn wr(&mut self, off: u32, v: u32) {
        assert!(self.bus.write(self.base + off, 4, v));
    }

    fn alloc(&mut self, data: &[u8], len: usize) -> u32 {
        let a = self.heap;
        let o = (a - RAM_BASE) as usize;
        self.bus.ram[o..o + data.len()].copy_from_slice(data);
        self.heap += (len.max(data.len()) as u32).next_multiple_of(16);
        a
    }

    fn mem(&self, a: u32, n: usize) -> &[u8] {
        let o = (a - RAM_BASE) as usize;
        &self.bus.ram[o..o + n]
    }

    fn put(&mut self, a: u32, v: &[u8]) {
        let o = (a - RAM_BASE) as usize;
        self.bus.ram[o..o + v.len()].copy_from_slice(v);
    }

    /// Makes a chain of (addr, len, writable) buffers available on queue
    /// `q` (without notifying).
    fn offer(&mut self, q: u32, bufs: &[(u32, u32, bool)]) {
        let (desc, avail, _) = Self::queue_addrs(q);
        let head = self.next_desc[q as usize];
        self.next_desc[q as usize] = (head + bufs.len() as u32) % QSIZE;
        for (i, &(addr, len, w)) in bufs.iter().enumerate() {
            let n = (head + i as u32) % QSIZE;
            let mut flags = if w { 2u16 } else { 0 };
            if i + 1 < bufs.len() {
                flags |= 1;
            }
            let next = ((n + 1) % QSIZE) as u16;
            let mut e = Vec::new();
            e.extend_from_slice(&(addr as u64).to_le_bytes());
            e.extend_from_slice(&len.to_le_bytes());
            e.extend_from_slice(&flags.to_le_bytes());
            e.extend_from_slice(&next.to_le_bytes());
            self.put(desc + 16 * n, &e);
        }
        let idx = self.avail_idx[q as usize];
        self.put(
            avail + 4 + 2 * (idx as u32 % QSIZE),
            &(head as u16).to_le_bytes(),
        );
        self.avail_idx[q as usize] = idx.wrapping_add(1);
        self.put(avail + 2, &self.avail_idx[q as usize].to_le_bytes());
    }

    /// Used-ring entries (head, written) added since the last call.
    fn used(&mut self, q: u32) -> Vec<(u32, u32)> {
        let (_, _, used) = Self::queue_addrs(q);
        let idx = u16::from_le_bytes(self.mem(used + 2, 2).try_into().unwrap());
        let mut v = Vec::new();
        while self.used_seen[q as usize] != idx {
            let s = used + 4 + 8 * (self.used_seen[q as usize] as u32 % QSIZE);
            let e = self.mem(s, 8);
            v.push((
                u32::from_le_bytes(e[..4].try_into().unwrap()),
                u32::from_le_bytes(e[4..].try_into().unwrap()),
            ));
            self.used_seen[q as usize] = self.used_seen[q as usize].wrapping_add(1);
        }
        v
    }

    /// Sends a request on queue `q` and returns the response.
    fn request(&mut self, q: u32, req: &[u8], resp_len: usize) -> Vec<u8> {
        let r = self.alloc(req, req.len());
        let w = self.alloc(&[], resp_len.max(1));
        let mut bufs = vec![(r, req.len() as u32, false)];
        if resp_len > 0 {
            bufs.push((w, resp_len as u32, true));
        }
        self.offer(q, &bufs);
        self.wr(0x50, q);
        let used = self.used(q);
        assert_eq!(used.len(), 1, "request completed");
        assert_eq!(used[0].1 as usize, resp_len);
        assert_ne!(self.rd(0x60), 0, "interrupt raised");
        self.wr(0x64, 1);
        assert_eq!(self.rd(0x60), 0);
        self.mem(w, resp_len).to_vec()
    }

    fn gpu(&self) -> &Gpu {
        &self.bus.gpu.as_ref().unwrap().dev
    }

    fn gpu_mut(&mut self) -> &mut Gpu {
        &mut self.bus.gpu.as_mut().unwrap().dev
    }

    fn cmd(&mut self, ty: u32, body: &[u32]) -> u32 {
        let mut req = vec![0u8; 24];
        req[..4].copy_from_slice(&ty.to_le_bytes());
        for v in body {
            req.extend_from_slice(&v.to_le_bytes());
        }
        let resp = self.request(0, &req, 24);
        u32::from_le_bytes(resp[..4].try_into().unwrap())
    }
}

fn gpu_driver(w: u32, h: u32) -> Driver {
    Driver::new(GPU_SLOT, |b| b.gpu = Some(Mmio::new(Gpu::new(w, h))))
}

const OK: u32 = 0x1100;

/// Pixel stored in a B8G8R8X8 resource for (x, y).
fn pattern(x: u32, y: u32) -> u32 {
    ((x * 3) & 0xff) << 16 | ((y * 5) & 0xff) << 8 | (x + y) & 0xff
}

/// Creates resource 1 (B8G8R8X8, w x h) whose backing holds `pattern`,
/// split over two guest buffers, and attaches it.
fn create_patterned(d: &mut Driver, w: u32, h: u32) {
    assert_eq!(d.cmd(0x0101, &[1, 2, w, h]), OK);
    let mut px = Vec::new();
    for y in 0..h {
        for x in 0..w {
            px.extend_from_slice(&pattern(x, y).to_le_bytes());
        }
    }
    let half = (px.len() / 2) as u32 + 4; // odd split inside a pixel row
    let a = d.alloc(&px[..half as usize], half as usize);
    let b = d.alloc(&px[half as usize..], px.len() - half as usize);
    let mut req = vec![0u8; 24];
    req[..4].copy_from_slice(&0x0106u32.to_le_bytes());
    for v in [1u32, 2] {
        req.extend_from_slice(&v.to_le_bytes());
    }
    for (addr, len) in [(a, half), (b, px.len() as u32 - half)] {
        req.extend_from_slice(&(addr as u64).to_le_bytes());
        req.extend_from_slice(&len.to_le_bytes());
        req.extend_from_slice(&0u32.to_le_bytes());
    }
    let resp = d.request(0, &req, 24);
    assert_eq!(u32::from_le_bytes(resp[..4].try_into().unwrap()), OK);
}

#[test]
fn gpu_reports_display_and_config() {
    let mut d = gpu_driver(320, 200);
    assert_eq!(d.rd(8), 16);
    assert_eq!(d.rd(0x108), 1, "num_scanouts");
    let mut req = vec![0u8; 24];
    req[0] = 0x00;
    req[1] = 0x01; // GET_DISPLAY_INFO
    let resp = d.request(0, &req, 24 + 16 * 24);
    let w = |i: usize| u32::from_le_bytes(resp[i..i + 4].try_into().unwrap());
    assert_eq!(w(0), 0x1101);
    assert_eq!((w(24), w(28), w(32), w(36), w(40)), (0, 0, 320, 200, 1));
    assert_eq!(w(48 + 16), 0, "second scanout disabled");
}

#[test]
fn gpu_transfer_flush_and_damage() {
    let (w, h) = (100, 70);
    let mut d = gpu_driver(w, h);
    create_patterned(&mut d, w, h);
    assert_eq!(d.cmd(0x0103, &[0, 0, w, h, 0, 1]), OK, "set scanout");
    d.gpu_mut().take_damage();
    assert!(
        d.gpu().display.iter().all(|&p| p == 0),
        "nothing transferred yet"
    );

    // Transfer and flush everything.
    assert_eq!(d.cmd(0x0105, &[0, 0, w, h, 0, 0, 1, 0]), OK);
    assert_eq!(d.cmd(0x0104, &[0, 0, w, h, 1, 0]), OK);
    for y in 0..h {
        for x in 0..w {
            assert_eq!(
                d.gpu().display[(y * w + x) as usize],
                pattern(x, y),
                "({x},{y})"
            );
        }
    }
    assert_eq!(d.gpu_mut().take_damage(), [Rect::new(0, 0, w, h)]);
    assert_eq!(d.gpu().flushes, 1);

    // Change the guest pixels, transfer only a sub-rectangle (with the
    // offset Linux and Rux32 pass: the rectangle's first byte), flush it.
    let r = Rect::new(10, 20, 5, 3);
    let mut px = Vec::new();
    for _ in 0..w * h {
        px.extend_from_slice(&0x00ab_cdefu32.to_le_bytes());
    }
    let new = d.alloc(&px, px.len());
    let mut req = vec![0u8; 24];
    req[..4].copy_from_slice(&0x0106u32.to_le_bytes());
    for v in [1u32, 1, new, 0, px.len() as u32, 0] {
        req.extend_from_slice(&v.to_le_bytes());
    }
    assert_eq!(d.cmd(0x0107, &[1, 0]), OK, "detach");
    d.request(0, &req, 24);
    let offset = (r.y * w + r.x) * 4;
    assert_eq!(d.cmd(0x0105, &[r.x, r.y, r.w, r.h, offset, 0, 1, 0]), OK);
    assert_eq!(d.cmd(0x0104, &[0, 0, w, h, 1, 0]), OK);
    let changed: usize = d.gpu().display.iter().filter(|&&p| p == 0xab_cdef).count();
    assert_eq!(changed, 15);
    assert_eq!(d.gpu().display[(21 * w + 12) as usize], 0xab_cdef);
    assert_eq!(d.gpu().display[(19 * w + 12) as usize], pattern(12, 19));
    let shot = d.gpu().screenshot_ppm();
    assert!(shot.starts_with(b"P6\n100 70\n255\n"));
    assert_eq!(shot.len(), 14 + (w * h * 3) as usize);
}

#[test]
fn gpu_scanout_offset_and_partial_flush_damage() {
    // A 200x100 resource shown at offset (50, 10) on a 100x80 display.
    let mut d = gpu_driver(100, 80);
    create_patterned(&mut d, 200, 100);
    assert_eq!(d.cmd(0x0105, &[0, 0, 200, 100, 0, 0, 1, 0]), OK);
    assert_eq!(d.cmd(0x0103, &[50, 10, 100, 80, 0, 1]), OK);
    assert_eq!(d.gpu().display[0], pattern(50, 10));
    assert_eq!(d.gpu().display[99 + 79 * 100], pattern(149, 89));
    d.gpu_mut().take_damage();
    assert_eq!(d.cmd(0x0104, &[60, 20, 10, 10, 1, 0]), OK);
    assert_eq!(d.gpu_mut().take_damage(), [Rect::new(10, 10, 10, 10)]);
    // Flushing outside the scanout changes nothing.
    assert_eq!(d.cmd(0x0104, &[0, 0, 40, 5, 1, 0]), OK);
    assert!(d.gpu_mut().take_damage().is_empty());
}

#[test]
fn gpu_errors_and_fences() {
    let mut d = gpu_driver(64, 64);
    assert_eq!(
        d.cmd(0x0105, &[0, 0, 1, 1, 0, 0, 9, 0]),
        0x1203,
        "unknown resource"
    );
    assert_eq!(d.cmd(0x0101, &[0, 2, 8, 8]), 0x1203, "resource id 0");
    assert_eq!(d.cmd(0x0101, &[3, 999, 8, 8]), 0x1205, "bad format");
    assert_eq!(d.cmd(0x0101, &[3, 2, 8, 8]), OK);
    assert_eq!(d.cmd(0x0101, &[3, 2, 8, 8]), 0x1203, "duplicate id");
    assert_eq!(d.cmd(0x0103, &[0, 0, 8, 8, 1, 3]), 0x1202, "scanout 1");
    assert_eq!(d.cmd(0x0103, &[0, 0, 9, 8, 0, 3]), 0x1205, "rect too big");
    assert_eq!(d.cmd(0x0105, &[4, 4, 8, 8, 0, 0, 3, 0]), 0x1205, "outside");
    assert_eq!(
        d.cmd(0x0105, &[0, 0, 8, 8, 0, 0, 3, 0]),
        0x1200,
        "no backing"
    );
    assert_eq!(d.cmd(0x9999, &[]), 0x1200);
    assert_eq!(d.cmd(0x0102, &[3, 0]), OK, "unref");
    assert_eq!(d.cmd(0x0102, &[3, 0]), 0x1203);

    let mut req = vec![0u8; 24];
    req[..4].copy_from_slice(&0x0100u32.to_le_bytes());
    req[4] = 1; // VIRTIO_GPU_FLAG_FENCE
    req[8..16].copy_from_slice(&0x1234_5678_9abcu64.to_le_bytes());
    let resp = d.request(0, &req, 24 + 16 * 24);
    assert_eq!(resp[4], 1);
    assert_eq!(&resp[8..16], &0x1234_5678_9abcu64.to_le_bytes());
}

#[test]
fn gpu_cursor_and_reset() {
    let mut d = gpu_driver(128, 128);
    // 64x64 B8G8R8A8 cursor: opaque red top-left pixel, rest transparent.
    assert_eq!(d.cmd(0x0101, &[7, 1, 64, 64]), OK);
    let mut px = vec![0u8; 64 * 64 * 4];
    px[..4].copy_from_slice(&[0, 0, 255, 255]);
    px[4..8].copy_from_slice(&[255, 0, 0, 128]); // half-transparent blue
    let a = d.alloc(&px, px.len());
    let mut req = vec![0u8; 24];
    req[..4].copy_from_slice(&0x0106u32.to_le_bytes());
    for v in [7u32, 1, a, 0, px.len() as u32, 0] {
        req.extend_from_slice(&v.to_le_bytes());
    }
    d.request(0, &req, 24);
    assert_eq!(d.cmd(0x0105, &[0, 0, 64, 64, 0, 0, 7, 0]), OK);

    d.gpu_mut().take_damage(); // full-screen damage from the device reset
                               // UPDATE_CURSOR on the cursor queue: no response is written.
    let mut req = vec![0u8; 24];
    req[..4].copy_from_slice(&0x0300u32.to_le_bytes());
    for v in [0u32, 30, 40, 0, 7, 0, 0, 0] {
        req.extend_from_slice(&v.to_le_bytes());
    }
    d.request(1, &req, 0);
    let img = d.gpu().render();
    assert_eq!(img[40 * 128 + 30], 0xff_0000);
    assert_eq!(img[40 * 128 + 31], 0x00_0080);
    assert_eq!(img[40 * 128 + 32], 0);
    assert!(
        d.gpu().display.iter().all(|&p| p == 0),
        "cursor is an overlay"
    );
    let dmg = d.gpu_mut().take_damage();
    assert!(dmg.contains(&Rect::new(30, 40, 64, 64)), "{dmg:?}");

    // MOVE_CURSOR damages the old and new positions.
    req[..4].copy_from_slice(&0x0301u32.to_le_bytes());
    req[28..32].copy_from_slice(&100u32.to_le_bytes());
    d.request(1, &req, 0);
    let dmg = d.gpu_mut().take_damage();
    assert!(dmg.iter().any(|r| r.x == 30), "{dmg:?}");
    assert!(dmg.iter().any(|r| r.x == 100), "{dmg:?}");
    assert_eq!(d.gpu().render()[40 * 128 + 100], 0xff_0000);
    let mut rgba = Vec::new();
    d.gpu().render_rgba(Rect::new(99, 40, 3, 1), &mut rgba);
    assert_eq!(rgba, [0, 0, 0, 255, 255, 0, 0, 255, 0, 0, 128, 255]);

    // Device reset forgets resources and the cursor.
    d.wr(0x70, 0);
    assert!(d.gpu().cursor.image.is_empty());
}

fn input_driver(kind: Kind) -> Driver {
    let slot = if kind == Kind::Keyboard {
        KEYBOARD_SLOT
    } else {
        TABLET_SLOT
    };
    Driver::new(slot, |b| {
        let m = Some(Mmio::new(Input::new(kind)));
        if kind == Kind::Keyboard {
            b.keyboard = m
        } else {
            b.tablet = m
        }
    })
}

/// Selects a config item and returns its payload.
fn input_config(d: &mut Driver, select: u8, subsel: u8) -> Vec<u8> {
    assert!(d.bus.write(d.base + 0x100, 1, select as u32));
    assert!(d.bus.write(d.base + 0x101, 1, subsel as u32));
    let size = d.bus.read(d.base + 0x102, 1).unwrap() as usize;
    (0..size)
        .map(|i| d.bus.read(d.base + 0x108 + i as u32, 1).unwrap() as u8)
        .collect()
}

#[test]
fn input_config_space() {
    let mut d = input_driver(Kind::Tablet);
    assert_eq!(d.rd(8), 18);
    assert_eq!(input_config(&mut d, 1, 0), b"rux-emu tablet");
    let abs = input_config(&mut d, 0x11, input::EV_ABS as u8);
    assert_eq!(abs, [0b11]);
    let keys = input_config(&mut d, 0x11, input::EV_KEY as u8);
    assert_eq!(keys.len(), 0x112 / 8 + 1);
    assert_eq!(keys[0x110 / 8], 0b111);
    let info = input_config(&mut d, 0x12, input::ABS_Y as u8);
    assert_eq!(info.len(), 20);
    assert_eq!(&info[4..8], &input::ABS_MAX.to_le_bytes());
    assert!(input_config(&mut d, 0x12, 5).is_empty());

    let mut d = input_driver(Kind::Keyboard);
    assert_eq!(input_config(&mut d, 1, 0), b"rux-emu keyboard");
    let keys = input_config(&mut d, 0x11, input::EV_KEY as u8);
    assert_eq!(keys[30 / 8] & (1 << (30 % 8)), 1 << (30 % 8), "KEY_A");
    assert!(input_config(&mut d, 0x11, input::EV_ABS as u8).is_empty());
    let ids = input_config(&mut d, 3, 0);
    assert_eq!(ids.len(), 8);
}

#[test]
fn input_events_wait_for_buffers() {
    let mut d = input_driver(Kind::Keyboard);
    // Two events arrive before the driver offers any buffer.
    let kbd = d.bus.keyboard.as_mut().unwrap();
    kbd.dev.push(input::EV_KEY, 30, 1);
    kbd.dev.push(input::EV_SYN, 0, 0);
    let bufs: Vec<u32> = (0..3).map(|_| d.alloc(&[0xee; 8], 8)).collect();
    for &b in &bufs {
        d.offer(0, &[(b, 8, true)]);
    }
    d.wr(0x50, 0);
    assert_eq!(d.used(0).len(), 2);
    assert_ne!(d.rd(0x60), 0);
    assert_eq!(d.mem(bufs[0], 8), [1, 0, 30, 0, 1, 0, 0, 0]);
    assert_eq!(d.mem(bufs[1], 8), [0; 8]);
    assert_eq!(d.mem(bufs[2], 8), [0xee; 8], "third buffer still free");

    // A later event goes straight into the remaining buffer.
    let kbd = d.bus.keyboard.as_mut().unwrap();
    kbd.dev.push(input::EV_KEY, 30, 0);
    assert!(kbd.dev.deliver(&mut kbd.queues[0], &mut d.bus.ram));
    assert_eq!(d.mem(bufs[2], 8), [1, 0, 30, 0, 0, 0, 0, 0]);

    // Status queue messages (LEDs) are consumed.
    let led = d.alloc(&[0x11, 0, 0, 0, 1, 0, 0, 0], 8);
    d.offer(1, &[(led, 8, false)]);
    d.wr(0x50, 1);
    assert_eq!(d.used(1), [(0, 0)]);
}

#[test]
fn machine_input_helpers_scale_pointer() {
    let cfg = crate::Config {
        kernel: tiny_kernel(),
        disk: None,
        bootargs: String::new(),
        ram_mb: 8,
        display: Some((640, 480)),
        net: false,
        share: false,
    };
    let mut m = crate::Machine::new(&cfg).unwrap();
    assert_eq!(m.display_size(), Some((640, 480)));
    // Before the guest driver is ready, events are dropped.
    m.pointer_move(1, 1);
    // Initialize the tablet like a guest driver, offer six buffers.
    let mut d = Driver::with_bus(TABLET_SLOT, std::mem::replace(&mut m.bus, Bus::new(0)));
    let bufs: Vec<u32> = (0..6).map(|_| d.alloc(&[], 8)).collect();
    for &b in &bufs {
        d.offer(0, &[(b, 8, true)]);
    }
    d.wr(0x50, 0);
    assert!(d.used(0).is_empty(), "the early event was dropped");
    m.bus = std::mem::replace(&mut d.bus, Bus::new(0));
    m.pointer_move(639, 240);
    m.pointer_button(input::BTN_LEFT, true);
    d.bus = std::mem::replace(&mut m.bus, Bus::new(0));
    assert_eq!(d.used(0).len(), 5);
    let ev = |i: usize| d.mem(bufs[i], 8).to_vec();
    let val = |e: &[u8]| u32::from_le_bytes(e[4..8].try_into().unwrap());
    assert_eq!(&ev(0)[..4], &[3, 0, 0, 0]);
    assert_eq!(val(&ev(0)), input::ABS_MAX);
    assert_eq!(&ev(1)[..4], &[3, 0, 1, 0]);
    assert_eq!(val(&ev(1)), 240 * input::ABS_MAX / 479);
    assert_eq!(ev(2), [0; 8], "SYN_REPORT");
    assert_eq!(&ev(3)[..4], &[1, 0, 0x10, 0x01]);
    assert_eq!(val(&ev(3)), 1);
    assert_eq!(ev(4), [0; 8], "SYN_REPORT");
}

/// A minimal valid ELF32 RISC-V kernel (one empty segment at RAM_BASE).
fn tiny_kernel() -> Vec<u8> {
    let mut e = vec![0u8; 52 + 32];
    e[..4].copy_from_slice(b"\x7fELF");
    e[4] = 1;
    e[5] = 1;
    e[18..20].copy_from_slice(&243u16.to_le_bytes());
    e[24..28].copy_from_slice(&RAM_BASE.to_le_bytes());
    e[28..32].copy_from_slice(&52u32.to_le_bytes());
    e[42..44].copy_from_slice(&32u16.to_le_bytes());
    e[44..46].copy_from_slice(&1u16.to_le_bytes());
    e[52..56].copy_from_slice(&1u32.to_le_bytes());
    e[52 + 12..52 + 16].copy_from_slice(&RAM_BASE.to_le_bytes());
    e
}
