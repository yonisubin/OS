//! virtio-mmio transport (version 2, "modern") and split virtqueues, shared
//! by all emulated virtio devices.
//!
//! A device implements [`Device`]; [`Mmio`] wraps it with the register
//! block, the queues and the interrupt status.

use crate::bus::RAM_BASE;

pub const MAGIC: u32 = 0x7472_6976;
/// Vendor id reported by QEMU ("QEMU" in little-endian ASCII).
pub const VENDOR: u32 = 0x554d_4551;
/// Maximum queue size offered to the driver.
pub const QUEUE_NUM_MAX: u32 = 16;

pub const DESC_F_NEXT: u16 = 1;
pub const DESC_F_WRITE: u16 = 2;

// ---------------------------------------------------------------------------
// Guest memory helpers (guest-physical addresses, RAM only).

fn off(ram: &[u8], a: u64, n: usize) -> Option<usize> {
    let o = a.checked_sub(RAM_BASE as u64)? as usize;
    (o.checked_add(n)? <= ram.len()).then_some(o)
}

pub fn r16(ram: &[u8], a: u64) -> Option<u16> {
    let o = off(ram, a, 2)?;
    Some(u16::from_le_bytes([ram[o], ram[o + 1]]))
}

pub fn r32(ram: &[u8], a: u64) -> Option<u32> {
    let o = off(ram, a, 4)?;
    Some(u32::from_le_bytes(ram[o..o + 4].try_into().unwrap()))
}

pub fn r64(ram: &[u8], a: u64) -> Option<u64> {
    let o = off(ram, a, 8)?;
    Some(u64::from_le_bytes(ram[o..o + 8].try_into().unwrap()))
}

pub fn w16(ram: &mut [u8], a: u64, v: u16) {
    if let Some(o) = off(ram, a, 2) {
        ram[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }
}

pub fn w32(ram: &mut [u8], a: u64, v: u32) {
    if let Some(o) = off(ram, a, 4) {
        ram[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
}

/// The `n` guest bytes at `a`, if they are all in RAM.
pub fn bytes(ram: &[u8], a: u64, n: usize) -> Option<&[u8]> {
    let o = off(ram, a, n)?;
    Some(&ram[o..o + n])
}

pub fn bytes_mut(ram: &mut [u8], a: u64, n: usize) -> Option<&mut [u8]> {
    let o = off(ram, a, n)?;
    Some(&mut ram[o..o + n])
}

// ---------------------------------------------------------------------------
// Descriptor chains

#[derive(Debug, Clone, Copy)]
pub struct Desc {
    pub addr: u64,
    pub len: u32,
    pub flags: u16,
}

impl Desc {
    pub fn writable(&self) -> bool {
        self.flags & DESC_F_WRITE != 0
    }
}

/// A descriptor chain taken from the available ring.
pub struct Chain {
    pub head: u16,
    pub descs: Vec<Desc>,
}

impl Chain {
    /// Concatenation of the device-readable buffers.
    pub fn read_all(&self, ram: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        for d in self.descs.iter().filter(|d| !d.writable()) {
            if let Some(b) = bytes(ram, d.addr, d.len as usize) {
                v.extend_from_slice(b);
            }
        }
        v
    }

    /// Writes `data` across the device-writable buffers; returns the number
    /// of bytes written.
    pub fn write_all(&self, ram: &mut [u8], data: &[u8]) -> u32 {
        let mut pos = 0;
        for d in self.descs.iter().filter(|d| d.writable()) {
            if pos >= data.len() {
                break;
            }
            let n = (d.len as usize).min(data.len() - pos);
            if let Some(b) = bytes_mut(ram, d.addr, n) {
                b.copy_from_slice(&data[pos..pos + n]);
            }
            pos += n;
        }
        pos as u32
    }

    /// Total size of the device-writable buffers.
    pub fn writable_len(&self) -> usize {
        self.descs
            .iter()
            .filter(|d| d.writable())
            .map(|d| d.len as usize)
            .sum()
    }
}

// ---------------------------------------------------------------------------
// Split virtqueue

#[derive(Default, Clone)]
pub struct Queue {
    pub num: u32,
    pub ready: u32,
    pub desc: u64,
    pub avail: u64,
    pub used: u64,
    pub last_avail: u16,
}

impl Queue {
    fn usable(&self) -> bool {
        self.ready != 0 && self.num != 0
    }

    /// Whether the driver has made buffers available that were not taken yet.
    pub fn has_avail(&self, ram: &[u8]) -> bool {
        self.usable() && r16(ram, self.avail + 2).is_some_and(|i| i != self.last_avail)
    }

    /// Takes the next available descriptor chain.
    pub fn pop(&mut self, ram: &[u8]) -> Option<Chain> {
        if !self.has_avail(ram) {
            return None;
        }
        let n = self.num as u64;
        let head = r16(ram, self.avail + 4 + 2 * (self.last_avail as u64 % n))?;
        self.last_avail = self.last_avail.wrapping_add(1);
        let mut descs = Vec::new();
        let mut d = head as u64 % n;
        for _ in 0..n {
            let base = self.desc + 16 * d;
            let addr = r64(ram, base)?;
            let len = r32(ram, base + 8)?;
            let flags = r16(ram, base + 12)?;
            let next = r16(ram, base + 14)?;
            descs.push(Desc { addr, len, flags });
            if flags & DESC_F_NEXT == 0 {
                break;
            }
            d = next as u64 % n;
        }
        Some(Chain { head, descs })
    }

    /// Returns a chain to the driver through the used ring.
    pub fn push_used(&mut self, ram: &mut [u8], head: u16, written: u32) {
        let n = self.num as u64;
        let idx = r16(ram, self.used + 2).unwrap_or(0);
        let slot = self.used + 4 + 8 * (idx as u64 % n);
        w32(ram, slot, head as u32);
        w32(ram, slot + 4, written);
        w16(ram, self.used + 2, idx.wrapping_add(1));
    }
}

// ---------------------------------------------------------------------------
// Device interface

pub trait Device {
    /// virtio device id (0 = no device in this slot).
    fn device_id(&self) -> u32;
    fn num_queues(&self) -> usize;
    /// Device feature bits `32 * sel .. 32 * sel + 31`, without
    /// VIRTIO_F_VERSION_1 (added by the transport).
    fn features(&self, _sel: u32) -> u32 {
        0
    }
    /// Reads `size` bytes of configuration space at `off`.
    fn config_read(&self, _off: u32, _size: u32) -> u32 {
        0
    }
    fn config_write(&mut self, _off: u32, _size: u32, _v: u32) {}
    /// The driver notified queue `q`; returns true if buffers were used.
    fn notify(&mut self, q: usize, queues: &mut [Queue], ram: &mut [u8]) -> bool;
    /// Device reset (status written as 0).
    fn reset(&mut self) {}
}

/// Reads `size` bytes at `off` from a little-endian configuration blob.
pub fn config_bytes(cfg: &[u8], off: u32, size: u32) -> u32 {
    let mut v = [0u8; 4];
    for (i, b) in v.iter_mut().enumerate().take(size.min(4) as usize) {
        *b = cfg.get(off as usize + i).copied().unwrap_or(0);
    }
    u32::from_le_bytes(v)
}

/// A virtio-mmio register block around a device.
pub struct Mmio<D: Device> {
    pub dev: D,
    pub queues: Vec<Queue>,
    status: u32,
    features_sel: u32,
    queue_sel: u32,
    pub int_status: u32,
}

impl<D: Device> Mmio<D> {
    pub fn new(dev: D) -> Self {
        let n = dev.num_queues();
        Mmio {
            dev,
            queues: vec![Queue::default(); n],
            status: 0,
            features_sel: 0,
            queue_sel: 0,
            int_status: 0,
        }
    }

    /// Whether the driver has finished initialization (DRIVER_OK).
    pub fn driver_ok(&self) -> bool {
        self.status & 4 != 0
    }

    fn queue(&mut self) -> Option<&mut Queue> {
        self.queues.get_mut(self.queue_sel as usize)
    }

    pub fn read(&mut self, off: u32, size: u32) -> u32 {
        if self.dev.device_id() == 0 {
            return if off == 0 { MAGIC } else { 0 };
        }
        if off >= 0x100 {
            return self.dev.config_read(off - 0x100, size);
        }
        match off {
            0x000 => MAGIC,
            0x004 => 2,
            0x008 => self.dev.device_id(),
            0x00c => VENDOR,
            0x010 => {
                let f = self.dev.features(self.features_sel);
                if self.features_sel == 1 {
                    f | 1 // VIRTIO_F_VERSION_1
                } else {
                    f
                }
            }
            0x034 => {
                if (self.queue_sel as usize) < self.queues.len() {
                    QUEUE_NUM_MAX
                } else {
                    0
                }
            }
            0x038 => self.queue().map_or(0, |q| q.num),
            0x044 => self.queue().map_or(0, |q| q.ready),
            0x060 => self.int_status,
            0x070 => self.status,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, size: u32, v: u32, ram: &mut [u8]) {
        if self.dev.device_id() == 0 {
            return;
        }
        if off >= 0x100 {
            self.dev.config_write(off - 0x100, size, v);
            return;
        }
        let lo = |x: &mut u64| *x = (*x & !0xffff_ffff) | v as u64;
        let hi = |x: &mut u64| *x = (*x & 0xffff_ffff) | (v as u64) << 32;
        match off {
            0x014 => self.features_sel = v,
            0x030 => self.queue_sel = v,
            0x038 => {
                if let Some(q) = self.queue() {
                    q.num = v.min(QUEUE_NUM_MAX);
                }
            }
            0x044 => {
                if let Some(q) = self.queue() {
                    q.ready = v & 1;
                }
            }
            0x050 => {
                let q = v as usize;
                if q < self.queues.len() && self.dev.notify(q, &mut self.queues, ram) {
                    self.int_status |= 1;
                }
            }
            0x064 => self.int_status &= !v,
            0x070 => {
                self.status = v;
                if v == 0 {
                    for q in &mut self.queues {
                        *q = Queue::default();
                    }
                    self.int_status = 0;
                    self.dev.reset();
                }
            }
            0x080 => self.queue().map_or((), |q| lo(&mut q.desc)),
            0x084 => self.queue().map_or((), |q| hi(&mut q.desc)),
            0x090 => self.queue().map_or((), |q| lo(&mut q.avail)),
            0x094 => self.queue().map_or((), |q| hi(&mut q.avail)),
            0x0a0 => self.queue().map_or((), |q| lo(&mut q.used)),
            0x0a4 => self.queue().map_or((), |q| hi(&mut q.used)),
            _ => {}
        }
    }

    pub fn irq(&self) -> bool {
        self.int_status != 0
    }
}
