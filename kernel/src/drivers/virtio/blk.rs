//! virtio block device driver.

use super::{Queue, Transport, CONFIG, DESC_F_NEXT, DESC_F_WRITE};
use crate::error::{Errno, KResult};
use crate::sync::{Mutex, SpinLock, WaitQueue};
use alloc::boxed::Box;
use alloc::sync::Arc;

pub const SECTOR: usize = 512;
const T_IN: u32 = 0;
const T_OUT: u32 = 1;

#[repr(C, align(16))]
struct ReqHeader {
    kind: u32,
    reserved: u32,
    sector: u64,
}

struct Inner {
    queue: Queue,
    header: Box<ReqHeader>,
    status: Box<[u8; 16]>,
}

pub struct VirtioBlk {
    transport: Transport,
    inner: Mutex<Inner>,
    done: WaitQueue,
    /// Size in 512-byte sectors.
    pub capacity: u64,
}

static DEVICES: SpinLock<alloc::vec::Vec<Arc<VirtioBlk>>> = SpinLock::new(alloc::vec::Vec::new());

impl VirtioBlk {
    /// Initializes the device at the mapped MMIO address `base`.
    ///
    /// # Safety
    /// `base` must map a virtio-mmio block device.
    pub unsafe fn probe(base: usize) -> Option<Arc<VirtioBlk>> {
        // SAFETY: forwarded from the caller.
        let t = unsafe { Transport::new(base) };
        if t.device_id() != super::DEVICE_BLOCK || t.version() != 2 {
            return None;
        }
        if !t.begin_init() {
            return None;
        }
        let queue = Queue::new(&t, 0)?;
        t.finish_init();
        let capacity = t.read(CONFIG) as u64 | (t.read(CONFIG + 4) as u64) << 32;
        let dev = Arc::new(VirtioBlk {
            transport: t,
            inner: Mutex::new(Inner {
                queue,
                header: Box::new(ReqHeader {
                    kind: 0,
                    reserved: 0,
                    sector: 0,
                }),
                status: Box::new([0xff; 16]),
            }),
            done: WaitQueue::new(),
            capacity,
        });
        DEVICES.lock().push(dev.clone());
        Some(dev)
    }

    /// Transfers whole sectors starting at `sector`; `buf` must be a
    /// physically contiguous kernel buffer (any heap buffer of at most one
    /// page, or a page-allocated one).
    fn transfer(&self, write: bool, sector: u64, buf: *mut u8, len: usize) -> KResult<()> {
        if !len.is_multiple_of(SECTOR) || sector + (len / SECTOR) as u64 > self.capacity {
            return Err(Errno::EINVAL);
        }
        let mut g = self.inner.lock();
        let inner = &mut *g;
        inner.header.kind = if write { T_OUT } else { T_IN };
        inner.header.sector = sector;
        inner.status[0] = 0xff;
        let hdr = &*inner.header as *const ReqHeader as usize;
        let st = inner.status.as_ptr() as usize;
        inner.queue.set_desc(0, hdr, 16, DESC_F_NEXT, 1);
        let data_flags = DESC_F_NEXT | if write { 0 } else { DESC_F_WRITE };
        inner.queue.set_desc(1, buf as usize, len, data_flags, 2);
        inner.queue.set_desc(2, st, 1, DESC_F_WRITE, 0);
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
        // SAFETY: the device wrote the status byte.
        let status = unsafe { core::ptr::read_volatile(inner.status.as_ptr()) };
        if status != 0 {
            return Err(Errno::EIO);
        }
        Ok(())
    }

    pub fn read_sectors(&self, sector: u64, buf: &mut [u8]) -> KResult<()> {
        // Keep each transfer within one physical page.
        let mut done = 0;
        while done < buf.len() {
            let addr = buf[done..].as_ptr() as usize;
            let in_page = crate::mm::PAGE_SIZE - addr % crate::mm::PAGE_SIZE;
            let n = (buf.len() - done).min(in_page) & !(SECTOR - 1);
            let n = if n == 0 { SECTOR } else { n };
            if addr % crate::mm::PAGE_SIZE + n > crate::mm::PAGE_SIZE {
                // Straddles pages: bounce through a page-aligned buffer.
                let mut tmp = alloc::vec![0u8; crate::mm::PAGE_SIZE];
                self.transfer(false, sector + (done / SECTOR) as u64, tmp.as_mut_ptr(), n)?;
                buf[done..done + n].copy_from_slice(&tmp[..n]);
            } else {
                self.transfer(
                    false,
                    sector + (done / SECTOR) as u64,
                    buf[done..].as_mut_ptr(),
                    n,
                )?;
            }
            done += n;
        }
        Ok(())
    }

    pub fn write_sectors(&self, sector: u64, buf: &[u8]) -> KResult<()> {
        let mut done = 0;
        while done < buf.len() {
            let addr = buf[done..].as_ptr() as usize;
            let in_page = crate::mm::PAGE_SIZE - addr % crate::mm::PAGE_SIZE;
            let n = (buf.len() - done).min(in_page) & !(SECTOR - 1);
            let n = if n == 0 { SECTOR } else { n };
            if addr % crate::mm::PAGE_SIZE + n > crate::mm::PAGE_SIZE {
                let mut tmp = alloc::vec![0u8; crate::mm::PAGE_SIZE];
                tmp[..n].copy_from_slice(&buf[done..done + n]);
                self.transfer(true, sector + (done / SECTOR) as u64, tmp.as_mut_ptr(), n)?;
            } else {
                self.transfer(
                    true,
                    sector + (done / SECTOR) as u64,
                    buf[done..].as_ptr() as *mut u8,
                    n,
                )?;
            }
            done += n;
        }
        Ok(())
    }
}

/// PLIC handler for all virtio-blk devices.
pub fn interrupt() {
    let devs = DEVICES.lock().clone();
    for d in devs {
        if d.transport.ack_interrupt() != 0 {
            d.done.wake_all();
        }
    }
}
