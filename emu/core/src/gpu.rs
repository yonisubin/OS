//! virtio-gpu, 2D subset: one scanout, host-side resources with guest
//! backing pages, transfers, flushes and a hardware cursor.
//!
//! The visible picture is kept in [`Gpu::display`] (one `0x00RRGGBB` word
//! per pixel). Front ends call [`Gpu::render`] (display plus cursor) and
//! [`Gpu::take_damage`] to update only what changed.

use crate::virtio::{self, Chain, Device, Queue};
use std::collections::HashMap;

pub const DEVICE_ID: u32 = 16;

// Control commands.
const GET_DISPLAY_INFO: u32 = 0x0100;
const RESOURCE_CREATE_2D: u32 = 0x0101;
const RESOURCE_UNREF: u32 = 0x0102;
const SET_SCANOUT: u32 = 0x0103;
const RESOURCE_FLUSH: u32 = 0x0104;
const TRANSFER_TO_HOST_2D: u32 = 0x0105;
const RESOURCE_ATTACH_BACKING: u32 = 0x0106;
const RESOURCE_DETACH_BACKING: u32 = 0x0107;
// Cursor commands.
const UPDATE_CURSOR: u32 = 0x0300;
const MOVE_CURSOR: u32 = 0x0301;
// Responses.
const RESP_OK_NODATA: u32 = 0x1100;
const RESP_OK_DISPLAY_INFO: u32 = 0x1101;
const RESP_ERR_UNSPEC: u32 = 0x1200;
const RESP_ERR_OUT_OF_MEMORY: u32 = 0x1201;
const RESP_ERR_INVALID_SCANOUT_ID: u32 = 0x1202;
const RESP_ERR_INVALID_RESOURCE_ID: u32 = 0x1203;
const RESP_ERR_INVALID_PARAMETER: u32 = 0x1205;

const FLAG_FENCE: u32 = 1;
const HDR_LEN: usize = 24;
const MAX_SCANOUTS: usize = 16;
/// Upper bound on host memory used by resources.
const MAX_RESOURCE_BYTES: usize = 64 << 20;
pub const CURSOR_SIZE: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn new(x: u32, y: u32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    /// Intersection with `o` (empty if they don't overlap).
    pub fn intersect(&self, o: &Rect) -> Rect {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x as u64 + self.w as u64).min(o.x as u64 + o.w as u64);
        let y1 = (self.y as u64 + self.h as u64).min(o.y as u64 + o.h as u64);
        if x1 <= x0 as u64 || y1 <= y0 as u64 {
            return Rect::default();
        }
        Rect::new(x0, y0, (x1 - x0 as u64) as u32, (y1 - y0 as u64) as u32)
    }

    pub fn union(&self, o: &Rect) -> Rect {
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = (self.x + self.w).max(o.x + o.w);
        let y1 = (self.y + self.h).max(o.y + o.h);
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    fn contains(&self, o: &Rect) -> bool {
        self.intersect(o) == *o
    }

    fn parse(b: &[u8]) -> Rect {
        Rect::new(le32(b, 0), le32(b, 4), le32(b, 8), le32(b, 12))
    }
}

fn le32(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4)
        .map_or(0, |s| u32::from_le_bytes(s.try_into().unwrap()))
}

fn le64(b: &[u8], o: usize) -> u64 {
    b.get(o..o + 8)
        .map_or(0, |s| u64::from_le_bytes(s.try_into().unwrap()))
}

/// Converts one pixel of `format` to `(0x00RRGGBB, alpha)`.
fn to_xrgb(format: u32, p: &[u8]) -> Option<(u32, u8)> {
    let rgb = |r: u8, g: u8, b: u8| (r as u32) << 16 | (g as u32) << 8 | b as u32;
    Some(match format {
        1 => (rgb(p[2], p[1], p[0]), p[3]),   // B8G8R8A8
        2 => (rgb(p[2], p[1], p[0]), 255),    // B8G8R8X8
        3 => (rgb(p[1], p[2], p[3]), p[0]),   // A8R8G8B8
        4 => (rgb(p[1], p[2], p[3]), 255),    // X8R8G8B8
        67 => (rgb(p[0], p[1], p[2]), p[3]),  // R8G8B8A8
        68 => (rgb(p[3], p[2], p[1]), 255),   // X8B8G8R8
        121 => (rgb(p[3], p[2], p[1]), p[0]), // A8B8G8R8
        134 => (rgb(p[0], p[1], p[2]), 255),  // R8G8B8X8
        _ => return None,
    })
}

struct Resource {
    format: u32,
    width: u32,
    height: u32,
    /// Host copy of the pixels (4 bytes each, in `format`).
    data: Vec<u8>,
    /// Guest backing: (guest-physical address, length) entries.
    backing: Vec<(u64, u32)>,
}

impl Resource {
    fn rect(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    /// Copies `out.len()` bytes from offset `off` of the guest backing.
    fn read_backing(&self, ram: &[u8], mut off: u64, out: &mut [u8]) -> bool {
        let mut done = 0;
        for &(addr, len) in &self.backing {
            if done == out.len() {
                break;
            }
            if off >= len as u64 {
                off -= len as u64;
                continue;
            }
            let n = ((len as u64 - off) as usize).min(out.len() - done);
            let Some(src) = virtio::bytes(ram, addr + off, n) else {
                return false;
            };
            out[done..done + n].copy_from_slice(src);
            done += n;
            off = 0;
        }
        done == out.len()
    }
}

#[derive(Clone, Copy)]
struct Scanout {
    resource: u32,
    /// Source rectangle in the resource.
    rect: Rect,
}

/// Hardware cursor state.
#[derive(Clone)]
pub struct Cursor {
    pub x: u32,
    pub y: u32,
    pub hot_x: u32,
    pub hot_y: u32,
    /// `CURSOR_SIZE`² pixels as `0xAARRGGBB`; empty = hidden.
    pub image: Vec<u32>,
}

impl Cursor {
    fn area(&self) -> Rect {
        Rect::new(
            self.x.saturating_sub(self.hot_x),
            self.y.saturating_sub(self.hot_y),
            CURSOR_SIZE,
            CURSOR_SIZE,
        )
    }
}

pub struct Gpu {
    pub width: u32,
    pub height: u32,
    /// What the display shows (without the cursor), row-major `0x00RRGGBB`.
    pub display: Vec<u32>,
    pub cursor: Cursor,
    resources: HashMap<u32, Resource>,
    resource_bytes: usize,
    scanout: Option<Scanout>,
    damage: Vec<Rect>,
    /// Number of flushes so far (lets front ends and tests detect activity).
    pub flushes: u64,
}

impl Gpu {
    pub fn new(width: u32, height: u32) -> Gpu {
        let (width, height) = (width.clamp(64, 4096), height.clamp(64, 4096));
        Gpu {
            width,
            height,
            display: vec![0; (width * height) as usize],
            cursor: Cursor {
                x: 0,
                y: 0,
                hot_x: 0,
                hot_y: 0,
                image: Vec::new(),
            },
            resources: HashMap::new(),
            resource_bytes: 0,
            scanout: None,
            damage: Vec::new(),
            flushes: 0,
        }
    }

    fn screen(&self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }

    fn add_damage(&mut self, r: Rect) {
        let r = r.intersect(&self.screen());
        if r.is_empty() {
            return;
        }
        if self.damage.iter().any(|d| d.contains(&r)) {
            return;
        }
        self.damage.retain(|d| !r.contains(d));
        self.damage.push(r);
        if self.damage.len() > 16 {
            let all = self.damage.iter().fold(r, |a, d| a.union(d));
            self.damage = vec![all];
        }
    }

    /// Screen areas changed since the last call.
    pub fn take_damage(&mut self) -> Vec<Rect> {
        std::mem::take(&mut self.damage)
    }

    /// Pixel (x, y) of the display with the cursor drawn on top.
    #[inline]
    fn pixel(&self, x: u32, y: u32, cursor: &Rect) -> u32 {
        let p = self.display[(y * self.width + x) as usize];
        if x < cursor.x || y < cursor.y || x >= cursor.x + cursor.w || y >= cursor.y + cursor.h {
            return p;
        }
        let c = self.cursor.image[((y - cursor.y) * CURSOR_SIZE + (x - cursor.x)) as usize];
        match c >> 24 {
            0 => p,
            a => blend(p, c, a),
        }
    }

    fn cursor_rect(&self) -> Rect {
        if self.cursor.image.is_empty() {
            Rect::default()
        } else {
            self.cursor.area()
        }
    }

    /// The display with the cursor drawn on top.
    pub fn render(&self) -> Vec<u32> {
        let c = self.cursor_rect();
        let mut out = Vec::with_capacity(self.display.len());
        for y in 0..self.height {
            for x in 0..self.width {
                out.push(self.pixel(x, y, &c));
            }
        }
        out
    }

    /// Rectangle `r` of the rendered screen as RGBA bytes (for a browser
    /// canvas), appended to `out`.
    pub fn render_rgba(&self, r: Rect, out: &mut Vec<u8>) {
        let r = r.intersect(&self.screen());
        let c = self.cursor_rect();
        out.reserve((r.w * r.h * 4) as usize);
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                let p = self.pixel(x, y, &c);
                out.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8, 255]);
            }
        }
    }

    /// The rendered screen as a binary PPM (P6) image.
    pub fn screenshot_ppm(&self) -> Vec<u8> {
        let mut v = format!("P6\n{} {}\n255\n", self.width, self.height).into_bytes();
        for p in self.render() {
            v.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
        }
        v
    }

    /// Copies the scanout resource's `r` (resource coordinates) to the
    /// display.
    fn present(&mut self, r: Rect) {
        let Some(s) = self.scanout else { return };
        let Some(res) = self.resources.get(&s.resource) else {
            return;
        };
        let src = r.intersect(&s.rect).intersect(&res.rect());
        if src.is_empty() {
            return;
        }
        for y in src.y..src.y + src.h {
            let dy = y - s.rect.y;
            if dy >= self.height {
                break;
            }
            for x in src.x..src.x + src.w {
                let dx = x - s.rect.x;
                if dx >= self.width {
                    break;
                }
                let o = ((y * res.width + x) * 4) as usize;
                if let Some((p, _)) = to_xrgb(res.format, &res.data[o..o + 4]) {
                    self.display[(dy * self.width + dx) as usize] = p;
                }
            }
        }
        self.add_damage(Rect::new(src.x - s.rect.x, src.y - s.rect.y, src.w, src.h));
    }

    fn create_2d(&mut self, id: u32, format: u32, w: u32, h: u32) -> u32 {
        if id == 0 || self.resources.contains_key(&id) {
            return RESP_ERR_INVALID_RESOURCE_ID;
        }
        if to_xrgb(format, &[0; 4]).is_none() || w == 0 || h == 0 || w > 8192 || h > 8192 {
            return RESP_ERR_INVALID_PARAMETER;
        }
        let bytes = (w * h * 4) as usize;
        if self.resource_bytes + bytes > MAX_RESOURCE_BYTES {
            return RESP_ERR_OUT_OF_MEMORY;
        }
        self.resource_bytes += bytes;
        self.resources.insert(
            id,
            Resource {
                format,
                width: w,
                height: h,
                data: vec![0; bytes],
                backing: Vec::new(),
            },
        );
        RESP_OK_NODATA
    }

    fn unref(&mut self, id: u32) -> u32 {
        let Some(r) = self.resources.remove(&id) else {
            return RESP_ERR_INVALID_RESOURCE_ID;
        };
        self.resource_bytes -= r.data.len();
        if self.scanout.is_some_and(|s| s.resource == id) {
            self.disable_scanout();
        }
        RESP_OK_NODATA
    }

    fn disable_scanout(&mut self) {
        self.scanout = None;
        self.display.fill(0);
        self.add_damage(self.screen());
    }

    fn set_scanout(&mut self, id: u32, res: u32, r: Rect) -> u32 {
        if id != 0 {
            return RESP_ERR_INVALID_SCANOUT_ID;
        }
        if res == 0 {
            self.disable_scanout();
            return RESP_OK_NODATA;
        }
        let Some(resource) = self.resources.get(&res) else {
            return RESP_ERR_INVALID_RESOURCE_ID;
        };
        if r.is_empty() || !resource.rect().contains(&r) {
            return RESP_ERR_INVALID_PARAMETER;
        }
        self.scanout = Some(Scanout {
            resource: res,
            rect: r,
        });
        self.display.fill(0);
        self.add_damage(self.screen());
        self.present(r);
        RESP_OK_NODATA
    }

    fn transfer(&mut self, ram: &[u8], res: u32, r: Rect, offset: u64) -> u32 {
        let Some(resource) = self.resources.get_mut(&res) else {
            return RESP_ERR_INVALID_RESOURCE_ID;
        };
        if !resource.rect().contains(&r) {
            return RESP_ERR_INVALID_PARAMETER;
        }
        let stride = resource.width as u64 * 4;
        let mut row = vec![0u8; r.w as usize * 4];
        for h in 0..r.h {
            if !resource.read_backing(ram, offset + stride * h as u64, &mut row) {
                return RESP_ERR_UNSPEC;
            }
            let dst = (((r.y + h) * resource.width + r.x) * 4) as usize;
            resource.data[dst..dst + row.len()].copy_from_slice(&row);
        }
        RESP_OK_NODATA
    }

    fn flush(&mut self, res: u32, r: Rect) -> u32 {
        if !self.resources.contains_key(&res) {
            return RESP_ERR_INVALID_RESOURCE_ID;
        }
        self.flushes += 1;
        if self.scanout.is_some_and(|s| s.resource == res) {
            self.present(r);
        }
        RESP_OK_NODATA
    }

    fn attach_backing(&mut self, req: &[u8]) -> u32 {
        let (id, n) = (le32(req, HDR_LEN), le32(req, HDR_LEN + 4) as usize);
        let Some(res) = self.resources.get_mut(&id) else {
            return RESP_ERR_INVALID_RESOURCE_ID;
        };
        if n > 16384 || req.len() < HDR_LEN + 8 + 16 * n {
            return RESP_ERR_INVALID_PARAMETER;
        }
        res.backing = (0..n)
            .map(|i| {
                let e = HDR_LEN + 8 + 16 * i;
                (le64(req, e), le32(req, e + 8))
            })
            .collect();
        RESP_OK_NODATA
    }

    /// Executes one control request; returns the response.
    fn control(&mut self, ram: &[u8], req: &[u8]) -> Vec<u8> {
        let cmd = le32(req, 0);
        let body = |o: usize| req.get(HDR_LEN + o..).unwrap_or(&[]);
        let mut resp = vec![0u8; HDR_LEN];
        let status = if req.len() < HDR_LEN {
            RESP_ERR_UNSPEC
        } else {
            match cmd {
                GET_DISPLAY_INFO => {
                    resp.resize(HDR_LEN + 24 * MAX_SCANOUTS, 0);
                    let mode = [0, 0, self.width, self.height, 1, 0];
                    for (i, v) in mode.iter().enumerate() {
                        resp[HDR_LEN + 4 * i..HDR_LEN + 4 * i + 4]
                            .copy_from_slice(&v.to_le_bytes());
                    }
                    RESP_OK_DISPLAY_INFO
                }
                RESOURCE_CREATE_2D => {
                    let b = body(0);
                    self.create_2d(le32(b, 0), le32(b, 4), le32(b, 8), le32(b, 12))
                }
                RESOURCE_UNREF => self.unref(le32(body(0), 0)),
                SET_SCANOUT => {
                    let b = body(0);
                    self.set_scanout(le32(b, 16), le32(b, 20), Rect::parse(b))
                }
                RESOURCE_FLUSH => {
                    let b = body(0);
                    self.flush(le32(b, 16), Rect::parse(b))
                }
                TRANSFER_TO_HOST_2D => {
                    let b = body(0);
                    self.transfer(ram, le32(b, 24), Rect::parse(b), le64(b, 16))
                }
                RESOURCE_ATTACH_BACKING => self.attach_backing(req),
                RESOURCE_DETACH_BACKING => match self.resources.get_mut(&le32(body(0), 0)) {
                    Some(r) => {
                        r.backing.clear();
                        RESP_OK_NODATA
                    }
                    None => RESP_ERR_INVALID_RESOURCE_ID,
                },
                _ => RESP_ERR_UNSPEC,
            }
        };
        resp[0..4].copy_from_slice(&status.to_le_bytes());
        let flags = le32(req, 4);
        if flags & FLAG_FENCE != 0 {
            // Requests complete immediately, so fences are already signalled.
            resp[4..8].copy_from_slice(&FLAG_FENCE.to_le_bytes());
            resp[8..16].copy_from_slice(&le64(req, 8).to_le_bytes());
        }
        resp
    }

    fn cursor_cmd(&mut self, req: &[u8]) {
        let cmd = le32(req, 0);
        let b = req.get(HDR_LEN..).unwrap_or(&[]);
        if le32(b, 0) != 0 {
            return; // scanout id
        }
        let old = self.cursor.area();
        let had = !self.cursor.image.is_empty();
        self.cursor.x = le32(b, 4);
        self.cursor.y = le32(b, 8);
        if cmd == UPDATE_CURSOR {
            let id = le32(b, 16);
            self.cursor.hot_x = le32(b, 20);
            self.cursor.hot_y = le32(b, 24);
            self.cursor.image.clear();
            if let Some(r) = self.resources.get(&id) {
                let mut img = vec![0u32; (CURSOR_SIZE * CURSOR_SIZE) as usize];
                for y in 0..r.height.min(CURSOR_SIZE) {
                    for x in 0..r.width.min(CURSOR_SIZE) {
                        let o = ((y * r.width + x) * 4) as usize;
                        if let Some((p, a)) = to_xrgb(r.format, &r.data[o..o + 4]) {
                            img[(y * CURSOR_SIZE + x) as usize] = (a as u32) << 24 | p;
                        }
                    }
                }
                self.cursor.image = img;
            }
        } else if cmd != MOVE_CURSOR {
            return;
        }
        if had {
            self.add_damage(old);
        }
        if !self.cursor.image.is_empty() {
            self.add_damage(self.cursor.area());
        }
    }
}

/// Blends `src` (`0x__RRGGBB`) over `dst` with `alpha` (0–255).
fn blend(dst: u32, src: u32, alpha: u32) -> u32 {
    let mut out = 0;
    for shift in [0, 8, 16] {
        let d = (dst >> shift) & 0xff;
        let s = (src >> shift) & 0xff;
        out |= ((s * alpha + d * (255 - alpha)) / 255) << shift;
    }
    out
}

impl Device for Gpu {
    fn device_id(&self) -> u32 {
        DEVICE_ID
    }

    fn num_queues(&self) -> usize {
        2
    }

    fn config_read(&self, off: u32, size: u32) -> u32 {
        // events_read, events_clear, num_scanouts, num_capsets
        let mut cfg = [0u8; 16];
        cfg[8..12].copy_from_slice(&1u32.to_le_bytes());
        virtio::config_bytes(&cfg, off, size)
    }

    fn notify(&mut self, q: usize, queues: &mut [Queue], ram: &mut [u8]) -> bool {
        let mut used = false;
        while let Some(chain) = queues[q].pop(ram) {
            let written = self.handle(q, &chain, ram);
            queues[q].push_used(ram, chain.head, written);
            used = true;
        }
        used
    }

    fn reset(&mut self) {
        let (w, h) = (self.width, self.height);
        *self = Gpu::new(w, h);
        self.add_damage(self.screen());
    }
}

impl Gpu {
    fn handle(&mut self, q: usize, chain: &Chain, ram: &mut [u8]) -> u32 {
        let req = chain.read_all(ram);
        if q == 1 {
            self.cursor_cmd(&req);
            return 0;
        }
        let resp = self.control(ram, &req);
        chain.write_all(ram, &resp)
    }
}
