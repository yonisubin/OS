//! virtio-gpu driver (2D): one framebuffer resource shown on scanout 0, and
//! the hardware cursor. The framebuffer pages are a `SharedPages` object,
//! so `/dev/fb0` can be mapped into user space; `flush` copies a rectangle
//! to the host and shows it.

use super::{Queue, Transport, DESC_F_NEXT, DESC_F_WRITE};
use crate::mm::shared::SharedPages;
use crate::mm::{frame, phys_to_virt, PAGE_SIZE};
use crate::sync::{Mutex, SpinLock, WaitQueue};
use abi::fb::{FbInfo, FbRect, CURSOR_MAX};
use alloc::sync::Arc;
use alloc::vec::Vec;

const GET_DISPLAY_INFO: u32 = 0x0100;
const RESOURCE_CREATE_2D: u32 = 0x0101;
const SET_SCANOUT: u32 = 0x0103;
const RESOURCE_FLUSH: u32 = 0x0104;
const TRANSFER_TO_HOST_2D: u32 = 0x0105;
const RESOURCE_ATTACH_BACKING: u32 = 0x0106;
const UPDATE_CURSOR: u32 = 0x0300;
const MOVE_CURSOR: u32 = 0x0301;
const RESP_OK_NODATA: u32 = 0x1100;
const RESP_OK_DISPLAY_INFO: u32 = 0x1101;

const FORMAT_B8G8R8A8: u32 = 1;
const FORMAT_B8G8R8X8: u32 = 2;
const FB_RESOURCE: u32 = 1;
const CURSOR_RESOURCE: u32 = 2;
const HDR: usize = 24;
/// Request/response buffers: 4 contiguous pages of requests (enough for
/// the backing list of a 1280x800 framebuffer), one page of responses.
const REQ_ORDER: usize = 2;
const REQ_BYTES: usize = PAGE_SIZE << REQ_ORDER;
/// Largest framebuffer the driver sets up.
const MAX_W: u32 = 1280;
const MAX_H: u32 = 800;

struct Inner {
    control: Queue,
    cursor: Queue,
    /// Kernel addresses of the DMA buffers.
    req: usize,
    resp: usize,
    cursor_req: usize,
    /// 64x64 BGRA cursor image (contiguous pages).
    cursor_img: usize,
}

pub struct Gpu {
    transport: Transport,
    inner: Mutex<Inner>,
    done: WaitQueue,
    pub info: FbInfo,
    pub fb: Arc<SharedPages>,
}

static GPU: SpinLock<Option<Arc<Gpu>>> = SpinLock::new(None);

/// The display, if a GPU was found.
pub fn device() -> Option<Arc<Gpu>> {
    GPU.lock().clone()
}

fn le32(b: &[u8], off: usize) -> u32 {
    b.get(off..off + 4)
        .map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn put32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn put64(buf: &mut [u8], off: usize, v: u64) {
    buf[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

/// A request: command header plus little-endian u32 fields.
fn request(cmd: u32, fields: &[u32]) -> Vec<u8> {
    let mut v = alloc::vec![0u8; HDR + 4 * fields.len()];
    put32(&mut v, 0, cmd);
    for (i, f) in fields.iter().enumerate() {
        put32(&mut v, HDR + 4 * i, *f);
    }
    v
}

impl Gpu {
    /// Initializes the GPU at the mapped MMIO address `base` and shows a
    /// black framebuffer of at most `want` pixels.
    ///
    /// # Safety
    /// `base` must map a virtio-mmio register block.
    pub unsafe fn probe(base: usize, want: Option<(u32, u32)>) -> Option<Arc<Gpu>> {
        // SAFETY: forwarded from the caller.
        let t = unsafe { Transport::new(base) };
        if t.device_id() != super::DEVICE_GPU || t.version() != 2 || !t.begin_init() {
            return None;
        }
        let control = Queue::new(&t, 0)?;
        let cursor = Queue::new(&t, 1)?;
        t.finish_init();
        let inner = Inner {
            control,
            cursor,
            req: phys_to_virt(frame::alloc(REQ_ORDER)?),
            resp: phys_to_virt(frame::alloc_page()?),
            cursor_req: phys_to_virt(frame::alloc_page()?),
            cursor_img: phys_to_virt(frame::alloc(2)?),
        };
        let mut gpu = Gpu {
            transport: t,
            inner: Mutex::new(inner),
            done: WaitQueue::new(),
            info: FbInfo::default(),
            fb: SharedPages::new(),
        };
        // Display size: what the host reports, limited by `want` and MAX.
        let resp = gpu.command(&request(GET_DISPLAY_INFO, &[]), HDR + 24 * 16);
        let (mut w, mut h) = (800, 600);
        if resp
            .as_ref()
            .is_some_and(|r| le32(r, 0) == RESP_OK_DISPLAY_INFO)
        {
            let r = resp.unwrap();
            let (dw, dh) = (le32(&r, HDR + 8), le32(&r, HDR + 12));
            if dw >= 64 && dh >= 64 {
                (w, h) = (dw, dh);
            }
        }
        if let Some((ww, wh)) = want {
            (w, h) = (w.min(ww.max(64)), h.min(wh.max(64)));
        }
        let (w, h) = (w.min(MAX_W) & !7, h.min(MAX_H));
        let size = (w * h * 4) as usize;
        gpu.fb = SharedPages::with_pages(size.div_ceil(PAGE_SIZE)).ok()?;
        gpu.info = FbInfo {
            width: w,
            height: h,
            stride: w * 4,
            bits_per_pixel: 32,
            size: (size.div_ceil(PAGE_SIZE) * PAGE_SIZE) as u32,
        };
        let ok = |r: Option<Vec<u8>>| r.is_some_and(|r| le32(&r, 0) == RESP_OK_NODATA);
        if !ok(gpu.command(
            &request(RESOURCE_CREATE_2D, &[FB_RESOURCE, FORMAT_B8G8R8X8, w, h]),
            HDR,
        )) || !gpu.attach(FB_RESOURCE, &gpu.fb.frames())
            || !ok(gpu.command(&request(SET_SCANOUT, &[0, 0, w, h, 0, FB_RESOURCE]), HDR))
        {
            return None;
        }
        // Cursor resource with its own (kernel-only) backing.
        let cursor_pa = crate::mm::virt_to_phys(gpu.inner.lock().cursor_img);
        let cursor_pages: Vec<usize> = (0..4).map(|i| cursor_pa + i * PAGE_SIZE).collect();
        let _ = ok(gpu.command(
            &request(
                RESOURCE_CREATE_2D,
                &[CURSOR_RESOURCE, FORMAT_B8G8R8A8, CURSOR_MAX, CURSOR_MAX],
            ),
            HDR,
        )) && gpu.attach(CURSOR_RESOURCE, &cursor_pages);
        let gpu = Arc::new(gpu);
        gpu.flush(FbRect { x: 0, y: 0, w, h });
        *GPU.lock() = Some(gpu.clone());
        Some(gpu)
    }

    /// Attaches pages (coalesced into contiguous runs) as a resource's backing.
    fn attach(&self, resource: u32, pages: &[usize]) -> bool {
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for &pa in pages {
            match runs.last_mut() {
                Some((start, len)) if *start + *len == pa => *len += PAGE_SIZE,
                _ => runs.push((pa, PAGE_SIZE)),
            }
        }
        if HDR + 8 + 16 * runs.len() > REQ_BYTES {
            return false;
        }
        let mut req = request(RESOURCE_ATTACH_BACKING, &[resource, runs.len() as u32]);
        for (pa, len) in runs {
            let o = req.len();
            req.resize(o + 16, 0);
            put64(&mut req, o, pa as u64);
            put32(&mut req, o + 8, len as u32);
        }
        self.command(&req, HDR)
            .is_some_and(|r| le32(&r, 0) == RESP_OK_NODATA)
    }

    fn wait(&self, mut done: impl FnMut() -> bool) {
        if crate::arch::riscv32::interrupts_enabled() && crate::proc::sched::try_current().is_some()
        {
            self.done.wait_until(&mut done);
        } else {
            while !done() {
                core::hint::spin_loop();
            }
        }
    }

    /// Sends control requests as one batch and waits for all of them;
    /// returns the responses (`resp_len` bytes each).
    fn batch(&self, reqs: &[&[u8]], resp_len: usize) -> Option<Vec<Vec<u8>>> {
        let n = reqs.len();
        if n == 0 || n > super::QUEUE_SIZE / 2 {
            return None;
        }
        let slot_req = REQ_BYTES / n;
        let slot_resp = PAGE_SIZE / n;
        if reqs.iter().any(|r| r.len() > slot_req) || resp_len > slot_resp {
            return None;
        }
        let mut g = self.inner.lock();
        let inner = &mut *g;
        for (i, r) in reqs.iter().enumerate() {
            let rq = inner.req + i * slot_req;
            let rs = inner.resp + i * slot_resp;
            // SAFETY: our DMA buffers, sized above.
            unsafe {
                core::ptr::copy_nonoverlapping(r.as_ptr(), rq as *mut u8, r.len());
                core::ptr::write_bytes(rs as *mut u8, 0, resp_len);
            }
            let d = (2 * i) as u16;
            inner
                .control
                .set_desc(d as usize, rq, r.len(), DESC_F_NEXT, d + 1);
            inner
                .control
                .set_desc(d as usize + 1, rs, resp_len, DESC_F_WRITE, 0);
            inner.control.submit(d);
        }
        self.transport.notify(0);
        let mut left = n;
        let q = &mut inner.control as *mut Queue;
        self.wait(|| {
            // SAFETY: the queue is only used under the mutex we hold; the
            // closure runs on this thread.
            while unsafe { (*q).pop_used_elem() }.is_some() {
                left -= 1;
            }
            left == 0
        });
        let out = (0..n)
            .map(|i| {
                let rs = inner.resp + i * slot_resp;
                // SAFETY: the device wrote the response.
                unsafe { core::slice::from_raw_parts(rs as *const u8, resp_len).to_vec() }
            })
            .collect();
        Some(out)
    }

    fn command(&self, req: &[u8], resp_len: usize) -> Option<Vec<u8>> {
        self.batch(&[req], resp_len)?.pop()
    }

    /// Shows rectangle `r` of the framebuffer.
    pub fn flush(&self, r: FbRect) {
        let (w, h) = (self.info.width, self.info.height);
        if r.x >= w || r.y >= h || r.w == 0 || r.h == 0 {
            return;
        }
        let rw = r.w.min(w - r.x);
        let rh = r.h.min(h - r.y);
        let offset = (r.y * self.info.stride + r.x * 4) as u64;
        let mut t = request(
            TRANSFER_TO_HOST_2D,
            &[r.x, r.y, rw, rh, 0, 0, FB_RESOURCE, 0],
        );
        put64(&mut t, HDR + 16, offset);
        let f = request(RESOURCE_FLUSH, &[r.x, r.y, rw, rh, FB_RESOURCE, 0]);
        let _ = self.batch(&[&t, &f], HDR);
    }

    /// Sets the cursor image (`0xAARRGGBB`, `w` x `h` ≤ 64x64) and hotspot;
    /// an empty image hides the cursor.
    pub fn set_cursor(&self, pixels: &[u32], w: u32, h: u32, hot: (u32, u32), pos: (u32, u32)) {
        let img = self.inner.lock().cursor_img;
        let visible = w > 0 && h > 0;
        if visible {
            let mut buf = alloc::vec![0u32; (CURSOR_MAX * CURSOR_MAX) as usize];
            for y in 0..h.min(CURSOR_MAX) {
                for x in 0..w.min(CURSOR_MAX) {
                    buf[(y * CURSOR_MAX + x) as usize] = pixels[(y * w + x) as usize];
                }
            }
            // SAFETY: the cursor image buffer holds 64x64 pixels.
            unsafe {
                core::ptr::copy_nonoverlapping(buf.as_ptr(), img as *mut u32, buf.len());
            }
            let _ = self.command(
                &request(
                    TRANSFER_TO_HOST_2D,
                    &[0, 0, CURSOR_MAX, CURSOR_MAX, 0, 0, CURSOR_RESOURCE, 0],
                ),
                HDR,
            );
        }
        let res = if visible { CURSOR_RESOURCE } else { 0 };
        self.cursor_cmd(UPDATE_CURSOR, pos, res, hot);
    }

    pub fn move_cursor(&self, pos: (u32, u32)) {
        self.cursor_cmd(MOVE_CURSOR, pos, 0, (0, 0));
    }

    fn cursor_cmd(&self, cmd: u32, pos: (u32, u32), res: u32, hot: (u32, u32)) {
        let req = request(cmd, &[0, pos.0, pos.1, 0, res, hot.0, hot.1, 0]);
        let mut g = self.inner.lock();
        let inner = &mut *g;
        // SAFETY: our DMA page.
        unsafe {
            core::ptr::copy_nonoverlapping(req.as_ptr(), inner.cursor_req as *mut u8, req.len())
        };
        inner.cursor.set_desc(0, inner.cursor_req, req.len(), 0, 0);
        inner.cursor.submit(0);
        self.transport.notify(1);
        let q = &mut inner.cursor as *mut Queue;
        // SAFETY: as in `batch`.
        self.wait(|| unsafe { (*q).pop_used_elem() }.is_some());
    }
}

/// PLIC handler.
pub fn interrupt() {
    if let Some(g) = device() {
        if g.transport.ack_interrupt() != 0 {
            g.done.wake_all();
        }
    }
}
