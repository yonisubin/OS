//! Physical address space and devices, laid out like QEMU's `virt` board.

pub const RAM_BASE: u32 = 0x8000_0000;
pub const UART_BASE: u32 = 0x1000_0000;
pub const UART_IRQ: u32 = 10;
pub const VIRTIO_BASE: u32 = 0x1000_1000;
pub const VIRTIO_IRQ: u32 = 1;
pub const NET_BASE: u32 = 0x1000_2000;
pub const NET_IRQ: u32 = 2;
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
// virtio-mmio block device (modern interface)

#[derive(Default)]
pub struct VirtioBlk {
    pub disk: Vec<u8>,
    /// 512-byte sectors written since the last `take_dirty`.
    pub dirty: std::collections::BTreeSet<u64>,
    status: u32,
    features_sel: u32,
    queue_sel: u32,
    queue_num: u32,
    queue_ready: u32,
    desc: u64,
    avail: u64,
    used: u64,
    last_avail: u16,
    pub int_status: u32,
    notified: bool,
}

impl VirtioBlk {
    fn capacity(&self) -> u64 {
        self.disk.len() as u64 / 512
    }

    fn read(&self, off: u32) -> u32 {
        match off {
            0x000 => 0x7472_6976,
            0x004 => 2,
            0x008 => {
                if self.disk.is_empty() {
                    0
                } else {
                    2
                }
            }
            0x00c => 0x554d_4551,
            0x010 => {
                if self.features_sel == 1 {
                    1 // VIRTIO_F_VERSION_1
                } else {
                    0
                }
            }
            0x034 => 16,
            0x038 => self.queue_num,
            0x044 => self.queue_ready,
            0x060 => self.int_status,
            0x070 => self.status,
            0x0fc => 0,
            0x100 => self.capacity() as u32,
            0x104 => (self.capacity() >> 32) as u32,
            0x114 => 512 << 16, // blk_size (unused)
            _ => 0,
        }
    }

    fn write(&mut self, off: u32, v: u32) {
        match off {
            0x014 => self.features_sel = v,
            0x030 => self.queue_sel = v,
            0x038 => self.queue_num = v,
            0x044 => self.queue_ready = v,
            0x050 => self.notified = true,
            0x064 => self.int_status &= !v,
            0x070 => {
                self.status = v;
                if v == 0 {
                    self.queue_ready = 0;
                    self.last_avail = 0;
                    self.int_status = 0;
                }
            }
            0x080 => self.desc = (self.desc & !0xffff_ffff) | v as u64,
            0x084 => self.desc = (self.desc & 0xffff_ffff) | (v as u64) << 32,
            0x090 => self.avail = (self.avail & !0xffff_ffff) | v as u64,
            0x094 => self.avail = (self.avail & 0xffff_ffff) | (v as u64) << 32,
            0x0a0 => self.used = (self.used & !0xffff_ffff) | v as u64,
            0x0a4 => self.used = (self.used & 0xffff_ffff) | (v as u64) << 32,
            _ => {}
        }
    }

    /// Processes requests made available by the driver (after a notify).
    fn process(&mut self, ram: &mut [u8]) {
        if !std::mem::take(&mut self.notified) || self.queue_ready == 0 || self.queue_num == 0 {
            return;
        }
        let r16 = |ram: &[u8], a: u64| -> Option<u16> {
            let o = a.checked_sub(RAM_BASE as u64)? as usize;
            Some(u16::from_le_bytes(ram.get(o..o + 2)?.try_into().ok()?))
        };
        let r32 = |ram: &[u8], a: u64| -> Option<u32> {
            let o = a.checked_sub(RAM_BASE as u64)? as usize;
            Some(u32::from_le_bytes(ram.get(o..o + 4)?.try_into().ok()?))
        };
        let r64 = |ram: &[u8], a: u64| -> Option<u64> {
            let o = a.checked_sub(RAM_BASE as u64)? as usize;
            Some(u64::from_le_bytes(ram.get(o..o + 8)?.try_into().ok()?))
        };
        let w16 = |ram: &mut [u8], a: u64, v: u16| {
            if let Some(o) = a.checked_sub(RAM_BASE as u64) {
                if let Some(s) = ram.get_mut(o as usize..o as usize + 2) {
                    s.copy_from_slice(&v.to_le_bytes());
                }
            }
        };
        let w32 = |ram: &mut [u8], a: u64, v: u32| {
            if let Some(o) = a.checked_sub(RAM_BASE as u64) {
                if let Some(s) = ram.get_mut(o as usize..o as usize + 4) {
                    s.copy_from_slice(&v.to_le_bytes());
                }
            }
        };
        let n = self.queue_num as u64;
        let Some(avail_idx) = r16(ram, self.avail + 2) else {
            return;
        };
        while self.last_avail != avail_idx {
            let Some(head) = r16(ram, self.avail + 4 + 2 * (self.last_avail as u64 % n)) else {
                return;
            };
            // Walk the descriptor chain.
            let mut chain = Vec::new();
            let mut d = head as u64;
            for _ in 0..n {
                let base = self.desc + 16 * d;
                let (Some(addr), Some(len), Some(flags), Some(next)) = (
                    r64(ram, base),
                    r32(ram, base + 8),
                    r16(ram, base + 12),
                    r16(ram, base + 14),
                ) else {
                    return;
                };
                chain.push((addr, len, flags));
                if flags & 1 == 0 {
                    break;
                }
                d = next as u64;
            }
            let mut written = 0u32;
            let mut status = 0u8;
            if chain.len() >= 2 {
                let (haddr, _, _) = chain[0];
                let kind = r32(ram, haddr).unwrap_or(99);
                let sector = r64(ram, haddr + 8).unwrap_or(0);
                let mut pos = sector * 512;
                for &(addr, len, _) in &chain[1..chain.len() - 1] {
                    let Some(o) = addr.checked_sub(RAM_BASE as u64) else {
                        status = 1;
                        break;
                    };
                    let (o, l) = (o as usize, len as usize);
                    if o + l > ram.len() || pos as usize + l > self.disk.len() {
                        status = 1;
                        break;
                    }
                    match kind {
                        0 => {
                            ram[o..o + l]
                                .copy_from_slice(&self.disk[pos as usize..pos as usize + l]);
                            written += len;
                        }
                        1 => {
                            self.disk[pos as usize..pos as usize + l]
                                .copy_from_slice(&ram[o..o + l]);
                            for s in pos / 512..(pos + len as u64).div_ceil(512) {
                                self.dirty.insert(s);
                            }
                        }
                        4 => {}          // flush
                        _ => status = 2, // unsupported
                    }
                    pos += len as u64;
                }
                let (saddr, _, _) = chain[chain.len() - 1];
                if let Some(o) = saddr.checked_sub(RAM_BASE as u64) {
                    if let Some(b) = ram.get_mut(o as usize) {
                        *b = status;
                    }
                }
                written += 1;
            }
            let used_idx = r16(ram, self.used + 2).unwrap_or(0);
            let slot = self.used + 4 + 8 * (used_idx as u64 % n);
            w32(ram, slot, head as u32);
            w32(ram, slot + 4, written);
            w16(ram, self.used + 2, used_idx.wrapping_add(1));
            self.last_avail = self.last_avail.wrapping_add(1);
            self.int_status |= 1;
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
    pub blk: VirtioBlk,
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
            blk: VirtioBlk::default(),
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

    fn mmio_read(&mut self, pa: u32, _size: u32) -> Option<u32> {
        match pa {
            UART_BASE..=0x1000_00ff => Some(self.uart.read(pa - UART_BASE) as u32),
            VIRTIO_BASE..=0x1000_1fff => Some(self.blk.read(pa - VIRTIO_BASE)),
            NET_BASE..=0x1000_2fff if self.net.is_some() => {
                Some(self.net.as_mut().unwrap().read(pa - NET_BASE))
            }
            // Other virtio slots QEMU would have: report "no device".
            0x1000_2000..=0x1000_8fff => Some(if pa & 0xfff == 0 { 0x7472_6976 } else { 0 }),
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

    fn mmio_write(&mut self, pa: u32, _size: u32, v: u32) -> bool {
        match pa {
            UART_BASE..=0x1000_00ff => self.uart.write(pa - UART_BASE, v as u8),
            VIRTIO_BASE..=0x1000_1fff => {
                self.blk.write(pa - VIRTIO_BASE, v);
                self.blk.process(&mut self.ram);
            }
            NET_BASE..=0x1000_2fff if self.net.is_some() => {
                let n = self.net.as_mut().unwrap();
                n.write(pa - NET_BASE, v);
                if n.tx_kick {
                    n.process_tx(&mut self.ram);
                }
            }
            0x1000_2000..=0x1000_8fff => {}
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
        let b = self.blk.int_status != 0;
        self.plic.set_level(VIRTIO_IRQ, b);
        let n = self.net.as_ref().is_some_and(|n| n.int_status != 0);
        self.plic.set_level(NET_IRQ, n);
        self.plic.seip()
    }
}
