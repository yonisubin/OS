//! virtio network device: one receive and one transmit queue with
//! page-sized buffers (frames fit in one page).

use super::{Queue, Transport, CONFIG, DESC_F_WRITE, QUEUE_SIZE};
use crate::mm::{frame, phys_to_virt, PAGE_SIZE};
use crate::sync::SpinLock;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// VIRTIO_NET_F_MAC.
const F_MAC: u32 = 1 << 5;
/// `struct virtio_net_hdr` with VIRTIO_F_VERSION_1 (12 bytes).
const HDR: usize = 12;

struct Inner {
    rx: Queue,
    tx: Queue,
    rx_bufs: [usize; QUEUE_SIZE],
    tx_bufs: [usize; QUEUE_SIZE],
    tx_free: Vec<u16>,
}

pub struct VirtioNet {
    transport: Transport,
    inner: SpinLock<Inner>,
    pub mac: [u8; 6],
}

impl VirtioNet {
    /// # Safety
    /// `base` must map a virtio-mmio device.
    pub unsafe fn probe(base: usize) -> Option<Arc<VirtioNet>> {
        // SAFETY: forwarded from the caller.
        let t = unsafe { Transport::new(base) };
        if t.device_id() != super::DEVICE_NET || t.version() != 2 {
            return None;
        }
        if !t.begin_init_with(F_MAC) {
            return None;
        }
        let mut rx = Queue::new(&t, 0)?;
        let tx = Queue::new(&t, 1)?;
        let mut mac = [0u8; 6];
        for (i, m) in mac.iter_mut().enumerate() {
            // SAFETY: device configuration space; byte reads of the MAC.
            *m = unsafe { core::ptr::read_volatile((base + CONFIG + i) as *const u8) };
        }
        let mut rx_bufs = [0usize; QUEUE_SIZE];
        let mut tx_bufs = [0usize; QUEUE_SIZE];
        for i in 0..QUEUE_SIZE {
            rx_bufs[i] = phys_to_virt(frame::alloc_page()?);
            tx_bufs[i] = phys_to_virt(frame::alloc_page()?);
            rx.set_desc(i, rx_bufs[i], PAGE_SIZE, DESC_F_WRITE, 0);
            rx.submit(i as u16);
        }
        t.finish_init();
        t.notify(0);
        Some(Arc::new(VirtioNet {
            transport: t,
            inner: SpinLock::new(Inner {
                rx,
                tx,
                rx_bufs,
                tx_bufs,
                tx_free: (0..QUEUE_SIZE as u16).collect(),
            }),
            mac,
        }))
    }

    /// Queues a frame for transmission; false if all slots are busy.
    pub fn transmit(&self, frame: &[u8]) -> bool {
        let mut g = self.inner.lock();
        let inner = &mut *g;
        while let Some((id, _)) = inner.tx.pop_used_elem() {
            inner.tx_free.push(id);
        }
        let Some(slot) = inner.tx_free.pop() else {
            return false;
        };
        let len = (frame.len() + HDR).min(PAGE_SIZE);
        let buf = inner.tx_bufs[slot as usize];
        // SAFETY: the page belongs to this slot and is not in use.
        unsafe {
            core::ptr::write_bytes(buf as *mut u8, 0, HDR);
            core::ptr::copy_nonoverlapping(frame.as_ptr(), (buf + HDR) as *mut u8, len - HDR);
        }
        inner.tx.set_desc(slot as usize, buf, len, 0, 0);
        inner.tx.submit(slot);
        self.transport.notify(1);
        true
    }

    /// Calls `f` for every received frame and gives the buffers back.
    pub fn receive(&self, mut f: impl FnMut(&[u8])) {
        let mut g = self.inner.lock();
        let inner = &mut *g;
        let mut any = false;
        while let Some((id, len)) = inner.rx.pop_used_elem() {
            let buf = inner.rx_bufs[id as usize % QUEUE_SIZE];
            let len = (len as usize).min(PAGE_SIZE);
            if len > HDR {
                // SAFETY: the device wrote `len` bytes into our page.
                let data =
                    unsafe { core::slice::from_raw_parts((buf + HDR) as *const u8, len - HDR) };
                f(data);
            }
            inner
                .rx
                .set_desc(id as usize, buf, PAGE_SIZE, DESC_F_WRITE, 0);
            inner.rx.submit(id);
            any = true;
        }
        if any {
            self.transport.notify(0);
        }
    }

    /// Acknowledges the device interrupt; true if it was ours.
    pub fn ack_interrupt(&self) -> bool {
        self.transport.ack_interrupt() != 0
    }
}
