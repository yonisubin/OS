//! Physical address space and devices, laid out like QEMU's `virt` board.

use crate::blk::Blk;
use crate::gpu::Gpu;
use crate::input::Input;
use crate::virtio::Mmio;

pub const RAM_BASE: u32 = 0x8000_0000;
pub const UART_BASE: u32 = 0x1000_0000;
pub const UART_IRQ: u32 = 10;
/// virtio-mmio slots: slot `n` is at `VIRTIO_BASE + n * 0x1000` with IRQ
/// `VIRTIO_IRQ + n`, like QEMU's `virt` board (8 slots).
pub const VIRTIO_BASE: u32 = 0x1000_1000;
pub const VIRTIO_IRQ: u32 = 1;
pub const VIRTIO_SLOTS: u32 = 8;
pub const BLK_SLOT: u32 = 0;
/// The network card keeps slot 1 (see `virtio_net.rs`).
pub const NET_SLOT: u32 = 1;
pub const NET_BASE: u32 = VIRTIO_BASE + NET_SLOT * 0x1000;
pub const NET_IRQ: u32 = VIRTIO_IRQ + NET_SLOT;
pub const GPU_SLOT: u32 = 2;
pub const KEYBOARD_SLOT: u32 = 3;
pub const TABLET_SLOT: u32 = 4;
/// The shared host folder (virtio-9p, see `p9srv.rs`).
pub const SHARE_SLOT: u32 = 5;
pub const PLIC_BASE: u32 = 0x0c00_0000;
pub const PLIC_SIZE: u32 = 0x60_0000;
pub const RTC_BASE: u32 = 0x0010_1000;
pub const RTC_IRQ: u32 = 11;
pub const SYSCON_BASE: u32 = 0x0010_0000;

/// Machine-level requests raised by devices or the SBI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Power {
    Running,
    Off,
    Reboot,
}

// ---------------------------------------------------------------------------
// UART (NS16550A)

#[derive(Default)]
pub struct Uart {
    ier: u8,
    lcr: u8,
    mcr: u8,
    scr: u8,
    dll: u8,
    dlm: u8,
    pub rx: std::collections::VecDeque<u8>,
    pub tx: Vec<u8>,
}

impl Uart {
    fn read(&mut self, off: u32) -> u8 {
        let dlab = self.lcr & 0x80 != 0;
        match off {
            0 if dlab => self.dll,
            1 if dlab => self.dlm,
            0 => self.rx.pop_front().unwrap_or(0),
            1 => self.ier,
            2 => {
                // IIR: FIFOs enabled + highest pending interrupt.
                if self.ier & 1 != 0 && !self.rx.is_empty() {
                    0xc4
                } else if self.ier & 2 != 0 {
                    0xc2
                } else {
                    0xc1
                }
            }
            3 => self.lcr,
            4 => self.mcr,
            5 => 0x60 | (!self.rx.is_empty()) as u8,
            6 => 0xb0,
            7 => self.scr,
            _ => 0,
        }
    }

    fn write(&mut self, off: u32, v: u8) {
        let dlab = self.lcr & 0x80 != 0;
        match off {
            0 if dlab => self.dll = v,
            1 if dlab => self.dlm = v,
            0 => self.tx.push(v),
            1 => self.ier = v & 0x0f,
            3 => self.lcr = v,
            4 => self.mcr = v,
            7 => self.scr = v,
            _ => {}
        }
    }

    pub fn irq(&self) -> bool {
        (self.ier & 1 != 0 && !self.rx.is_empty()) || self.ier & 2 != 0
    }
}

// ---------------------------------------------------------------------------
// PLIC

pub struct Plic {
    priority: [u32; 64],
    pending: u64,
    in_service: u64,
    enable: [u64; 2],
    threshold: [u32; 2],
}

impl Default for Plic {
    fn default() -> Self {
        Plic {
            priority: [0; 64],
            pending: 0,
            in_service: 0,
            enable: [0; 2],
            threshold: [0; 2],
        }
    }
}

impl Plic {
    /// Updates the level of interrupt source `irq`.
    pub fn set_level(&mut self, irq: u32, high: bool) {
        let bit = 1u64 << irq;
        if high && self.in_service & bit == 0 {
            self.pending |= bit;
        } else if !high {
            self.pending &= !bit;
        }
    }

    fn best(&self, ctx: usize) -> u32 {
        let mut best = 0;
        let mut best_prio = self.threshold[ctx];
        for irq in 1..64 {
            let bit = 1u64 << irq;
            if self.pending & self.enable[ctx] & bit != 0 && self.priority[irq] > best_prio {
                best = irq as u32;
                best_prio = self.priority[irq];
            }
        }
        best
    }

    /// Whether the supervisor context (1) has an interrupt to take.
    pub fn seip(&self) -> bool {
        self.best(1) != 0
    }

    fn read(&mut self, off: u32) -> u32 {
        match off {
            0..=0xfc => self.priority[(off / 4) as usize],
            0x1000 => self.pending as u32,
            0x1004 => (self.pending >> 32) as u32,
            0x2000 => self.enable[0] as u32,
            0x2004 => (self.enable[0] >> 32) as u32,
            0x2080 => self.enable[1] as u32,
            0x2084 => (self.enable[1] >> 32) as u32,
            0x20_0000 => self.threshold[0],
            0x20_1000 => self.threshold[1],
            0x20_0004 | 0x20_1004 => {
                let ctx = if off == 0x20_0004 { 0 } else { 1 };
                let irq = self.best(ctx);
                if irq != 0 {
                    self.pending &= !(1 << irq);
                    self.in_service |= 1 << irq;
                }
                irq
            }
            _ => 0,
        }
    }

    fn write(&mut self, off: u32, v: u32) {
        match off {
            0..=0xfc => self.priority[(off / 4) as usize] = v & 7,
            0x2000 => self.enable[0] = (self.enable[0] & !0xffff_ffff) | v as u64,
            0x2004 => self.enable[0] = (self.enable[0] & 0xffff_ffff) | (v as u64) << 32,
            0x2080 => self.enable[1] = (self.enable[1] & !0xffff_ffff) | v as u64,
            0x2084 => self.enable[1] = (self.enable[1] & 0xffff_ffff) | (v as u64) << 32,
            0x20_0000 => self.threshold[0] = v & 7,
            0x20_1000 => self.threshold[1] = v & 7,
            0x20_0004 | 0x20_1004 => self.in_service &= !(1u64 << (v & 63)),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// Bus

/// Flat user memory for the user-mode runner (see `user.rs`).
pub struct UserMem {
    pub low: Vec<u8>,
    pub stack: Vec<u8>,
    pub stack_base: u32,
}

impl UserMem {
    pub fn slice(&mut self, a: u32, n: u32) -> Option<&mut [u8]> {
        let end = a.checked_add(n)?;
        if (end as usize) <= self.low.len() {
            return self.low.get_mut(a as usize..end as usize);
        }
        if a >= self.stack_base {
            let o = (a - self.stack_base) as usize;
            return self.stack.get_mut(o..o + n as usize);
        }
        None
    }
}

pub struct Bus {
    pub ram: Vec<u8>,
    pub user: Option<UserMem>,
    pub uart: Uart,
    pub plic: Plic,
    pub blk: Mmio<Blk>,
    pub gpu: Option<Mmio<Gpu>>,
    pub keyboard: Option<Mmio<Input>>,
    pub tablet: Option<Mmio<Input>>,
    pub share: Option<Mmio<crate::p9srv::P9Device>>,
    pub net: Option<crate::virtio_net::VirtioNet>,
    /// Wall-clock time in ns since the epoch (for the RTC).
    pub realtime_ns: u64,
    pub power: Power,
}

impl Bus {
    pub fn new(ram_size: usize) -> Bus {
        Bus {
            ram: vec![0; ram_size],
            user: None,
            uart: Uart::default(),
            plic: Plic::default(),
            blk: Mmio::new(Blk::default()),
            gpu: None,
            keyboard: None,
            tablet: None,
            share: None,
            net: None,
            realtime_ns: 0,
            power: Power::Running,
        }
    }

    #[inline]
    fn ram_off(&self, pa: u32, size: u32) -> Option<usize> {
        let o = pa.wrapping_sub(RAM_BASE) as usize;
        (pa >= RAM_BASE && o + size as usize <= self.ram.len()).then_some(o)
    }

    pub fn read_phys32(&mut self, pa: u32) -> Option<u32> {
        let o = self.ram_off(pa, 4)?;
        Some(u32::from_le_bytes(self.ram[o..o + 4].try_into().unwrap()))
    }

    pub fn read(&mut self, pa: u32, size: u32) -> Option<u32> {
        if let Some(u) = self.user.as_mut() {
            let b = u.slice(pa, size)?;
            let mut v = [0u8; 4];
            v[..size as usize].copy_from_slice(b);
            return Some(u32::from_le_bytes(v));
        }
        if let Some(o) = self.ram_off(pa, size) {
            let r = &self.ram;
            return Some(match size {
                1 => r[o] as u32,
                2 => u16::from_le_bytes([r[o], r[o + 1]]) as u32,
                _ => u32::from_le_bytes([r[o], r[o + 1], r[o + 2], r[o + 3]]),
            });
        }
        self.mmio_read(pa, size)
    }

    pub fn write(&mut self, pa: u32, size: u32, v: u32) -> bool {
        if let Some(u) = self.user.as_mut() {
            return match u.slice(pa, size) {
                Some(b) => {
                    b.copy_from_slice(&v.to_le_bytes()[..size as usize]);
                    true
                }
                None => false,
            };
        }
        if let Some(o) = self.ram_off(pa, size) {
            let b = v.to_le_bytes();
            self.ram[o..o + size as usize].copy_from_slice(&b[..size as usize]);
            return true;
        }
        self.mmio_write(pa, size, v)
    }

    fn mmio_read(&mut self, pa: u32, size: u32) -> Option<u32> {
        match pa {
            UART_BASE..=0x1000_00ff => Some(self.uart.read(pa - UART_BASE) as u32),
            VIRTIO_BASE..=0x1000_8fff => {
                let (slot, off) = ((pa - VIRTIO_BASE) >> 12, pa & 0xfff);
                Some(match slot {
                    BLK_SLOT => self.blk.read(off, size),
                    NET_SLOT if self.net.is_some() => self.net.as_mut().unwrap().read(off),
                    GPU_SLOT if self.gpu.is_some() => self.gpu.as_mut().unwrap().read(off, size),
                    KEYBOARD_SLOT if self.keyboard.is_some() => {
                        self.keyboard.as_mut().unwrap().read(off, size)
                    }
                    TABLET_SLOT if self.tablet.is_some() => {
                        self.tablet.as_mut().unwrap().read(off, size)
                    }
                    SHARE_SLOT if self.share.is_some() => {
                        self.share.as_mut().unwrap().read(off, size)
                    }
                    // Empty slot: magic value, device id 0 ("no device").
                    _ => (off == 0) as u32 * crate::virtio::MAGIC,
                })
            }
            PLIC_BASE..=0x0c5f_ffff => Some(self.plic.read(pa - PLIC_BASE)),
            RTC_BASE..=0x0010_1fff => {
                let t = self.realtime_ns;
                Some(match pa - RTC_BASE {
                    0 => t as u32,
                    4 => (t >> 32) as u32,
                    _ => 0,
                })
            }
            SYSCON_BASE..=0x0010_0fff => Some(0),
            _ => None,
        }
    }

    fn mmio_write(&mut self, pa: u32, size: u32, v: u32) -> bool {
        match pa {
            UART_BASE..=0x1000_00ff => self.uart.write(pa - UART_BASE, v as u8),
            VIRTIO_BASE..=0x1000_8fff => {
                let (slot, off) = ((pa - VIRTIO_BASE) >> 12, pa & 0xfff);
                let ram = &mut self.ram;
                match slot {
                    BLK_SLOT => self.blk.write(off, size, v, ram),
                    NET_SLOT => {
                        if let Some(n) = &mut self.net {
                            n.write(off, v);
                            if n.tx_kick {
                                n.process_tx(ram);
                            }
                        }
                    }
                    GPU_SLOT => {
                        if let Some(d) = &mut self.gpu {
                            d.write(off, size, v, ram)
                        }
                    }
                    KEYBOARD_SLOT => {
                        if let Some(d) = &mut self.keyboard {
                            d.write(off, size, v, ram)
                        }
                    }
                    TABLET_SLOT => {
                        if let Some(d) = &mut self.tablet {
                            d.write(off, size, v, ram)
                        }
                    }
                    SHARE_SLOT => {
                        if let Some(d) = &mut self.share {
                            d.write(off, size, v, ram)
                        }
                    }
                    _ => {}
                }
            }
            PLIC_BASE..=0x0c5f_ffff => self.plic.write(pa - PLIC_BASE, v),
            RTC_BASE..=0x0010_1fff => {}
            SYSCON_BASE..=0x0010_0fff => {
                // sifive,test: 0x5555 = pass/poweroff, 0x7777 = reset.
                match v & 0xffff {
                    0x5555 | 0x3333 => self.power = Power::Off,
                    0x7777 => self.power = Power::Reboot,
                    _ => {}
                }
            }
            _ => return false,
        }
        true
    }

    /// Recomputes interrupt levels; returns the PLIC's supervisor line.
    pub fn update_interrupts(&mut self) -> bool {
        let u = self.uart.irq();
        self.plic.set_level(UART_IRQ, u);
        let b = self.blk.irq();
        self.plic.set_level(VIRTIO_IRQ + BLK_SLOT, b);
        let g = self.gpu.as_ref().is_some_and(|d| d.irq());
        self.plic.set_level(VIRTIO_IRQ + GPU_SLOT, g);
        let k = self.keyboard.as_ref().is_some_and(|d| d.irq());
        self.plic.set_level(VIRTIO_IRQ + KEYBOARD_SLOT, k);
        let t = self.tablet.as_ref().is_some_and(|d| d.irq());
        self.plic.set_level(VIRTIO_IRQ + TABLET_SLOT, t);
        let sh = self.share.as_ref().is_some_and(|d| d.irq());
        self.plic.set_level(VIRTIO_IRQ + SHARE_SLOT, sh);
        let n = self.net.as_ref().is_some_and(|n| n.int_status != 0);
        self.plic.set_level(NET_IRQ, n);
        self.plic.seip()
    }
}
