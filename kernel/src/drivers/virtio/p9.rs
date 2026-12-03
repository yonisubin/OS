//! virtio-9p transport: one request queue carrying 9P messages; the
//! device's mount tag names the shared folder (see `fs/p9fs.rs`).

use super::{Queue, Transport, CONFIG, DESC_F_NEXT, DESC_F_WRITE};
use crate::error::{Errno, KResult};
use crate::mm::{frame, phys_to_virt, PAGE_SIZE};
use crate::sync::{Mutex, SpinLock, WaitQueue};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

pub const DEVICE_9P: u32 = 9;
/// VIRTIO_9P_MOUNT_TAG.
const F_MOUNT_TAG: u32 = 1;
/// Buffers of 2^4 pages (64 KiB): the largest message (msize).
const BUF_ORDER: usize = 4;
pub const MSIZE: u32 = (PAGE_SIZE << BUF_ORDER) as u32;

struct Inner {
    queue: Queue,
    req: usize,
    resp: usize,
}

pub struct Virtio9p {
    transport: Transport,
    inner: Mutex<Inner>,
    done: WaitQueue,
    pub tag: String,
}

static DEVICES: SpinLock<Vec<Arc<Virtio9p>>> = SpinLock::new(Vec::new());

impl Virtio9p {
    /// # Safety
    /// `base` must map a virtio-mmio device.
    pub unsafe fn probe(base: usize) -> Option<Arc<Virtio9p>> {
        // SAFETY: forwarded from the caller.
        let t = unsafe { Transport::new(base) };
        if t.device_id() != DEVICE_9P || t.version() != 2 {
            return None;
        }
        if !t.begin_init_with(F_MOUNT_TAG) {
            return None;
        }
        let queue = Queue::new(&t, 0)?;
        let cfg = |i: usize| {
            // SAFETY: configuration space bytes of the device.
            unsafe { core::ptr::read_volatile((base + CONFIG + i) as *const u8) }
        };
        let len = (cfg(0) as usize | (cfg(1) as usize) << 8).min(64);
        let tag: Vec<u8> = (0..len).map(|i| cfg(2 + i)).collect();
        let req = phys_to_virt(frame::alloc(BUF_ORDER)?);
        let resp = phys_to_virt(frame::alloc(BUF_ORDER)?);
        t.finish_init();
        let dev = Arc::new(Virtio9p {
            transport: t,
            inner: Mutex::new(Inner { queue, req, resp }),
            done: WaitQueue::new(),
            tag: String::from_utf8_lossy(&tag).into_owned(),
        });
        DEVICES.lock().push(dev.clone());
        Some(dev)
    }

    /// Sends one request and returns the reply (requests are serialized).
    pub fn rpc(&self, req: &[u8]) -> KResult<Vec<u8>> {
        if req.len() > MSIZE as usize {
            return Err(Errno::EINVAL);
        }
        let mut g = self.inner.lock();
        let inner = &mut *g;
        // SAFETY: our own request buffer of MSIZE bytes.
        unsafe {
            core::ptr::copy_nonoverlapping(req.as_ptr(), inner.req as *mut u8, req.len());
        }
        inner
            .queue
            .set_desc(0, inner.req, req.len(), DESC_F_NEXT, 1);
        inner
            .queue
            .set_desc(1, inner.resp, MSIZE as usize, DESC_F_WRITE, 0);
        inner.queue.submit(0);
        self.transport.notify(0);
        let q = &inner.queue;
        if crate::arch::riscv32::interrupts_enabled() && crate::proc::sched::try_current().is_some()
        {
            self.done.wait_until(|| q.has_used());
        } else {
            while !q.has_used() {
                core::hint::spin_loop();
            }
        }
        inner.queue.pop_used();
        // SAFETY: the device wrote the reply into our response buffer.
        let resp = unsafe { core::slice::from_raw_parts(inner.resp as *const u8, MSIZE as usize) };
        let n = p9::msg_len(resp).ok_or(Errno::EIO)?;
        if n < 7 || n > MSIZE as usize {
            return Err(Errno::EIO);
        }
        Ok(resp[..n].to_vec())
    }
}

/// The device with mount tag `tag`.
pub fn find(tag: &str) -> Option<Arc<Virtio9p>> {
    DEVICES.lock().iter().find(|d| d.tag == tag).cloned()
}

pub fn interrupt() {
    let devs = DEVICES.lock().clone();
    for d in devs {
        if d.transport.ack_interrupt() != 0 {
            d.done.wake_all();
        }
    }
}
