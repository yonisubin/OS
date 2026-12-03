//! virtio over MMIO (version 2, "modern") and split virtqueues.

pub mod blk;
pub mod gpu;
pub mod input;
pub mod net;
pub mod p9;

use crate::mm::{frame, phys_to_virt, virt_to_phys, PAGE_SIZE};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

pub const MAGIC: u32 = 0x7472_6976;
pub const DEVICE_NET: u32 = 1;
pub const DEVICE_BLOCK: u32 = 2;
pub const DEVICE_GPU: u32 = 16;
pub const DEVICE_INPUT: u32 = 18;

// Register offsets.
const VERSION: usize = 0x004;
const DEVICE_ID: usize = 0x008;
const DEVICE_FEATURES: usize = 0x010;
const DEVICE_FEATURES_SEL: usize = 0x014;
const DRIVER_FEATURES: usize = 0x020;
const DRIVER_FEATURES_SEL: usize = 0x024;
const QUEUE_SEL: usize = 0x030;
const QUEUE_NUM_MAX: usize = 0x034;
const QUEUE_NUM: usize = 0x038;
const QUEUE_READY: usize = 0x044;
const QUEUE_NOTIFY: usize = 0x050;
const INTERRUPT_STATUS: usize = 0x060;
const INTERRUPT_ACK: usize = 0x064;
const STATUS: usize = 0x070;
const QUEUE_DESC_LOW: usize = 0x080;
const QUEUE_DESC_HIGH: usize = 0x084;
const QUEUE_DRIVER_LOW: usize = 0x090;
const QUEUE_DRIVER_HIGH: usize = 0x094;
const QUEUE_DEVICE_LOW: usize = 0x0a0;
const QUEUE_DEVICE_HIGH: usize = 0x0a4;
pub const CONFIG: usize = 0x100;

const STATUS_ACK: u32 = 1;
const STATUS_DRIVER: u32 = 2;
const STATUS_DRIVER_OK: u32 = 4;
const STATUS_FEATURES_OK: u32 = 8;
const STATUS_FAILED: u32 = 128;

/// VIRTIO_F_VERSION_1 (feature bit 32).
const F_VERSION_1_HI: u32 = 1;

pub const DESC_F_NEXT: u16 = 1;
pub const DESC_F_WRITE: u16 = 2;

/// Number of descriptors per queue.
pub const QUEUE_SIZE: usize = 8;

pub struct Transport {
    base: usize,
}

impl Transport {
    /// # Safety
    /// `base` must be the mapped address of a virtio-mmio register block.
    pub unsafe fn new(base: usize) -> Self {
        Transport { base }
    }

    pub fn read(&self, off: usize) -> u32 {
        // SAFETY: valid MMIO block (constructor contract).
        unsafe { read_volatile((self.base + off) as *const u32) }
    }

    pub fn write(&self, off: usize, v: u32) {
        // SAFETY: as above.
        unsafe { write_volatile((self.base + off) as *mut u32, v) }
    }

    /// Byte access to the device configuration space (offset from CONFIG).
    pub fn config_read8(&self, off: usize) -> u8 {
        // SAFETY: valid MMIO block (constructor contract).
        unsafe { read_volatile((self.base + CONFIG + off) as *const u8) }
    }

    pub fn config_write8(&self, off: usize, v: u8) {
        // SAFETY: as above.
        unsafe { write_volatile((self.base + CONFIG + off) as *mut u8, v) }
    }

    pub fn device_id(&self) -> u32 {
        if self.read(0) != MAGIC {
            return 0;
        }
        self.read(DEVICE_ID)
    }

    pub fn version(&self) -> u32 {
        self.read(VERSION)
    }

    /// Resets and negotiates features (only VIRTIO_F_VERSION_1).
    pub fn begin_init(&self) -> bool {
        self.begin_init_with(0)
    }

    /// Like `begin_init`, also accepting the device-specific feature bits
    /// in `wanted_lo` (bits 0..31) that the device offers.
    pub fn begin_init_with(&self, wanted_lo: u32) -> bool {
        self.write(STATUS, 0);
        self.write(STATUS, STATUS_ACK);
        self.write(STATUS, STATUS_ACK | STATUS_DRIVER);
        self.write(DEVICE_FEATURES_SEL, 1);
        let hi = self.read(DEVICE_FEATURES);
        if hi & F_VERSION_1_HI == 0 {
            self.write(STATUS, STATUS_FAILED);
            return false;
        }
        self.write(DEVICE_FEATURES_SEL, 0);
        let lo = self.read(DEVICE_FEATURES) & wanted_lo;
        self.write(DRIVER_FEATURES_SEL, 0);
        self.write(DRIVER_FEATURES, lo);
        self.write(DRIVER_FEATURES_SEL, 1);
        self.write(DRIVER_FEATURES, F_VERSION_1_HI);
        self.write(STATUS, STATUS_ACK | STATUS_DRIVER | STATUS_FEATURES_OK);
        if self.read(STATUS) & STATUS_FEATURES_OK == 0 {
            self.write(STATUS, STATUS_FAILED);
            return false;
        }
        true
    }

    pub fn finish_init(&self) {
        self.write(
            STATUS,
            STATUS_ACK | STATUS_DRIVER | STATUS_FEATURES_OK | STATUS_DRIVER_OK,
        );
    }

    pub fn notify(&self, queue: u32) {
        self.write(QUEUE_NOTIFY, queue);
    }

    /// Acknowledges pending interrupts; returns the status bits.
    pub fn ack_interrupt(&self) -> u32 {
        let s = self.read(INTERRUPT_STATUS);
        self.write(INTERRUPT_ACK, s);
        s
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Desc {
    pub addr: u64,
    pub len: u32,
    pub flags: u16,
    pub next: u16,
}

/// A split virtqueue living in two physical pages.
pub struct Queue {
    desc: *mut Desc,
    avail: *mut u16,
    used: *mut u16,
    last_used: u16,
}

// SAFETY: the queue memory is owned by the driver, which serializes access.
unsafe impl Send for Queue {}

impl Queue {
    pub fn new(t: &Transport, index: u32) -> Option<Queue> {
        t.write(QUEUE_SEL, index);
        let max = t.read(QUEUE_NUM_MAX) as usize;
        if max < QUEUE_SIZE {
            return None;
        }
        t.write(QUEUE_NUM, QUEUE_SIZE as u32);
        let p1 = frame::alloc_page()?; // descriptors + available ring
        let p2 = frame::alloc_page()?; // used ring
        let desc = phys_to_virt(p1) as *mut Desc;
        let avail_pa = p1 + 16 * QUEUE_SIZE;
        let avail = phys_to_virt(avail_pa) as *mut u16;
        let used = phys_to_virt(p2) as *mut u16;
        let lo = |a: usize| a as u32;
        t.write(QUEUE_DESC_LOW, lo(p1));
        t.write(QUEUE_DESC_HIGH, 0);
        t.write(QUEUE_DRIVER_LOW, lo(avail_pa));
        t.write(QUEUE_DRIVER_HIGH, 0);
        t.write(QUEUE_DEVICE_LOW, lo(p2));
        t.write(QUEUE_DEVICE_HIGH, 0);
        t.write(QUEUE_READY, 1);
        let _ = PAGE_SIZE;
        Some(Queue {
            desc,
            avail,
            used,
            last_used: 0,
        })
    }

    /// Writes descriptor `i`.
    pub fn set_desc(&mut self, i: usize, buf_va: usize, len: usize, flags: u16, next: u16) {
        // SAFETY: i < QUEUE_SIZE; the descriptor table is ours.
        unsafe {
            write_volatile(
                self.desc.add(i),
                Desc {
                    addr: virt_to_phys(buf_va) as u64,
                    len: len as u32,
                    flags,
                    next,
                },
            );
        }
    }

    /// Makes the chain starting at `head` available to the device.
    pub fn submit(&mut self, head: u16) {
        // SAFETY: avail ring layout: flags, idx, ring[QUEUE_SIZE].
        unsafe {
            let idx = read_volatile(self.avail.add(1));
            write_volatile(self.avail.add(2 + (idx as usize % QUEUE_SIZE)), head);
            fence(Ordering::SeqCst);
            write_volatile(self.avail.add(1), idx.wrapping_add(1));
            fence(Ordering::SeqCst);
        }
    }

    /// Whether the device has completed a new request.
    pub fn has_used(&self) -> bool {
        fence(Ordering::SeqCst);
        // SAFETY: used ring layout: flags, idx, ...
        unsafe { read_volatile(self.used.add(1)) != self.last_used }
    }

    /// Consumes one used entry.
    pub fn pop_used(&mut self) {
        self.last_used = self.last_used.wrapping_add(1);
    }

    /// Takes the next used element: (descriptor head, bytes written).
    pub fn pop_used_elem(&mut self) -> Option<(u16, u32)> {
        if !self.has_used() {
            return None;
        }
        let slot = self.last_used as usize % QUEUE_SIZE;
        // SAFETY: used ring: flags(u16) idx(u16) then {id: u32, len: u32}[].
        let (id, len) = unsafe {
            let base = self.used.add(2) as *const u32;
            (
                read_volatile(base.add(slot * 2)),
                read_volatile(base.add(slot * 2 + 1)),
            )
        };
        self.last_used = self.last_used.wrapping_add(1);
        Some((id as u16, len))
    }
}
