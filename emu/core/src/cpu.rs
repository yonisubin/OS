//! RV32IMAC hart with supervisor and user modes and an Sv32 MMU. Machine
//! mode is not modelled: the emulator implements the SBI itself.

use crate::bus::Bus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    User = 0,
    Supervisor = 1,
}

// sstatus bits
const SIE: u32 = 1 << 1;
const SPIE: u32 = 1 << 5;
const SPP: u32 = 1 << 8;
const SUM: u32 = 1 << 18;
const MXR: u32 = 1 << 19;
const SSTATUS_MASK: u32 = SIE | SPIE | SPP | SUM | MXR | (3 << 13) | (3 << 9);

// interrupt bits (sip/sie)
pub const SSIP: u32 = 1 << 1;
pub const STIP: u32 = 1 << 5;
pub const SEIP: u32 = 1 << 9;

// exception causes
const INST_MISALIGNED: u32 = 0;
const INST_ACCESS: u32 = 1;
const ILLEGAL: u32 = 2;
const BREAKPOINT: u32 = 3;
const LOAD_ACCESS: u32 = 5;
const STORE_ACCESS: u32 = 7;
const ECALL_U: u32 = 8;
const INST_PAGE: u32 = 12;
const LOAD_PAGE: u32 = 13;
const STORE_PAGE: u32 = 15;

#[derive(Debug, Clone, Copy)]
pub struct Trap {
    pub cause: u32,
    pub tval: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Fetch,
    Load,
    Store,
}

const TLB_SIZE: usize = 256;

#[derive(Clone, Copy, Default)]
struct TlbEntry {
    /// Virtual page number + 1 (0 = invalid).
    tag: u32,
    /// Physical page base.
    ppage: u32,
    /// PTE flags (R/W/X/U/A/D).
    flags: u32,
}

/// What an `ecall` from S-mode (an SBI call) or a `wfi` asks the machine
/// to do.
pub enum Event {
    None,
    Sbi,
    Wfi,
}

pub struct Cpu {
    pub x: [u32; 32],
    pub pc: u32,
    pub mode: Mode,
    pub sstatus: u32,
    pub sie: u32,
    /// Software-writable pending bits (SSIP); STIP/SEIP come from devices.
    pub sip_sw: u32,
    pub stvec: u32,
    pub sscratch: u32,
    pub sepc: u32,
    pub scause: u32,
    pub stval: u32,
    pub satp: u32,
    pub scounteren: u32,
    pub instret: u64,
    /// Value of the `time` CSR (10 MHz ticks).
    pub time: u64,
    /// Supervisor timer compare (programmed through the SBI).
    pub stimecmp: u64,
    /// External interrupt line from the PLIC.
    pub seip: bool,
    pub wfi: bool,
    reservation: Option<u32>,
    tlb: [TlbEntry; TLB_SIZE],
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Cpu {
    pub fn new() -> Cpu {
        Cpu {
            x: [0; 32],
            pc: 0,
            mode: Mode::Supervisor,
            sstatus: 0,
            sie: 0,
            sip_sw: 0,
            stvec: 0,
            sscratch: 0,
            sepc: 0,
            scause: 0,
            stval: 0,
            satp: 0,
            scounteren: 7,
            instret: 0,
            time: 0,
            stimecmp: u64::MAX,
            seip: false,
            wfi: false,
            reservation: None,
            tlb: [TlbEntry::default(); TLB_SIZE],
        }
    }

    pub fn sip(&self) -> u32 {
        let mut p = self.sip_sw & SSIP;
        if self.time >= self.stimecmp {
            p |= STIP;
        }
        if self.seip {
            p |= SEIP;
        }
        p
    }

    /// An interrupt that is pending and enabled for the current mode.
    pub fn pending_interrupt(&self) -> Option<u32> {
        let pending = self.sip() & self.sie;
        if pending == 0 {
            return None;
        }
        let enabled = self.mode == Mode::User || self.sstatus & SIE != 0;
        if !enabled {
            return None;
        }
        for (bit, code) in [(SEIP, 9), (SSIP, 1), (STIP, 5)] {
            if pending & bit != 0 {
                return Some(code);
            }
        }
        None
    }

    /// Whether an interrupt would wake a `wfi` (ignores the global enable).
    pub fn wake_pending(&self) -> bool {
        self.sip() & self.sie != 0
    }

    pub fn flush_tlb(&mut self) {
        self.tlb = [TlbEntry::default(); TLB_SIZE];
    }

    pub fn take_trap(&mut self, cause: u32, tval: u32, interrupt: bool) {
        self.sepc = self.pc;
        self.scause = cause | if interrupt { 1 << 31 } else { 0 };
        self.stval = tval;
        let spie = if self.sstatus & SIE != 0 { SPIE } else { 0 };
        let spp = if self.mode == Mode::Supervisor {
            SPP
        } else {
            0
        };
        self.sstatus = (self.sstatus & !(SIE | SPIE | SPP)) | spie | spp;
        self.mode = Mode::Supervisor;
        self.reservation = None;
        let base = self.stvec & !3;
        self.pc = if interrupt && self.stvec & 3 == 1 {
            base + 4 * cause
        } else {
            base
        };
        self.wfi = false;
    }

    // ---- address translation ----

    fn translate(&mut self, bus: &mut Bus, va: u32, acc: Access) -> Result<u32, Trap> {
        if self.satp >> 31 == 0 {
            return Ok(va);
        }
        let fault = |va| Trap {
            cause: match acc {
                Access::Fetch => INST_PAGE,
                Access::Load => LOAD_PAGE,
                Access::Store => STORE_PAGE,
            },
            tval: va,
        };
        let vpn = va >> 12;
        let slot = (vpn as usize) & (TLB_SIZE - 1);
        let e = self.tlb[slot];
        let (ppage, flags) = if e.tag == vpn + 1 {
            (e.ppage, e.flags)
        } else {
            let (ppage, flags) = self.walk(bus, va).ok_or(fault(va))?;
            self.tlb[slot] = TlbEntry {
                tag: vpn + 1,
                ppage,
                flags,
            };
            (ppage, flags)
        };
        // Permission checks.
        let (r, w, x, u, d) = (
            flags & 2 != 0,
            flags & 4 != 0,
            flags & 8 != 0,
            flags & 16 != 0,
            flags & 128 != 0,
        );
        let ok = match acc {
            Access::Fetch => x,
            Access::Load => r || (self.sstatus & MXR != 0 && x),
            Access::Store => w && d,
        };
        let mode_ok = match self.mode {
            Mode::User => u,
            Mode::Supervisor => !u || (acc != Access::Fetch && self.sstatus & SUM != 0),
        };
        if !ok || !mode_ok {
            return Err(fault(va));
        }
        Ok(ppage | (va & 0xfff))
    }

    /// Walks the page table. Returns (physical page base, PTE flags).
    fn walk(&mut self, bus: &mut Bus, va: u32) -> Option<(u32, u32)> {
        let root = (self.satp & 0x3f_ffff) << 12;
        let pte1 = bus.read_phys32(root.wrapping_add((va >> 22) * 4))?;
        if pte1 & 1 == 0 || (pte1 & 2 == 0 && pte1 & 4 != 0) {
            return None;
        }
        let (pte, page) = if pte1 & 0xa != 0 {
            // 4 MiB superpage: ppn0 must be zero.
            if (pte1 >> 10) & 0x3ff != 0 {
                return None;
            }
            (pte1, ((pte1 >> 20) << 22) | (va & 0x003f_f000))
        } else {
            let table = (pte1 >> 10) << 12;
            let pte0 = bus.read_phys32(table.wrapping_add(((va >> 12) & 0x3ff) * 4))?;
            if pte0 & 1 == 0 || (pte0 & 2 == 0 && pte0 & 4 != 0) || pte0 & 0xa == 0 {
                return None;
            }
            (pte0, (pte0 >> 10) << 12)
        };
        // Accessed must be set (the kernel sets A and D when mapping).
        if pte & 64 == 0 {
            return None;
        }
        Some((page, pte & 0xff))
    }

    // ---- memory access ----

    fn load(&mut self, bus: &mut Bus, va: u32, size: u32) -> Result<u32, Trap> {
        if va & 0xfff > 0x1000 - size {
            // Crosses a page: byte by byte.
            let mut v = 0;
            for i in 0..size {
                v |= self.load(bus, va.wrapping_add(i), 1)? << (8 * i);
            }
            return Ok(v);
        }
        let pa = self.translate(bus, va, Access::Load)?;
        bus.read(pa, size).ok_or(Trap {
            cause: LOAD_ACCESS,
            tval: va,
        })
    }

    fn store(&mut self, bus: &mut Bus, va: u32, size: u32, v: u32) -> Result<(), Trap> {
        if va & 0xfff > 0x1000 - size {
            for i in 0..size {
                self.store(bus, va.wrapping_add(i), 1, v >> (8 * i))?;
            }
            return Ok(());
        }
        let pa = self.translate(bus, va, Access::Store)?;
        if let Some(r) = self.reservation {
            if r & !3 == pa & !3 {
                self.reservation = None;
            }
        }
        if bus.write(pa, size, v) {
            Ok(())
        } else {
            Err(Trap {
                cause: STORE_ACCESS,
                tval: va,
            })
        }
    }

    fn fetch(&mut self, bus: &mut Bus) -> Result<(u32, u32), Trap> {
        let pc = self.pc;
        if pc & 1 != 0 {
            return Err(Trap {
                cause: INST_MISALIGNED,
                tval: pc,
            });
        }
        let fetch16 = |cpu: &mut Cpu, bus: &mut Bus, va: u32| -> Result<u32, Trap> {
            let pa = cpu.translate(bus, va, Access::Fetch)?;
            bus.read(pa, 2).ok_or(Trap {
                cause: INST_ACCESS,
                tval: va,
            })
        };
        let lo = fetch16(self, bus, pc)?;
        if lo & 3 != 3 {
            return Ok((lo, 2));
        }
        let hi = fetch16(self, bus, pc.wrapping_add(2))?;
        Ok((lo | (hi << 16), 4))
    }

    // ---- CSRs ----

    fn csr_read(&self, csr: u32) -> Option<u32> {
        Some(match csr {
            0x100 => self.sstatus,
            0x104 => self.sie,
            0x105 => self.stvec,
            0x106 => self.scounteren,
            0x140 => self.sscratch,
            0x141 => self.sepc,
            0x142 => self.scause,
            0x143 => self.stval,
            0x144 => self.sip(),
            0x180 => self.satp,
            0xc00 | 0xc02 => self.instret as u32,
            0xc80 | 0xc82 => (self.instret >> 32) as u32,
            0xc01 => self.time as u32,
            0xc81 => (self.time >> 32) as u32,
            0x14d => self.stimecmp as u32, // stimecmp (Sstc)
            0x15d => (self.stimecmp >> 32) as u32,
            _ => return None,
        })
    }

    fn csr_write(&mut self, csr: u32, v: u32) -> bool {
        match csr {
            0x100 => self.sstatus = (self.sstatus & !SSTATUS_MASK) | (v & SSTATUS_MASK),
            0x104 => self.sie = v & (SSIP | STIP | SEIP),
            0x105 => self.stvec = v,
            0x106 => self.scounteren = v,
            0x140 => self.sscratch = v,
            0x141 => self.sepc = v & !1,
            0x142 => self.scause = v,
            0x143 => self.stval = v,
            0x144 => self.sip_sw = v & SSIP,
            0x180 => {
                self.satp = v;
                self.flush_tlb();
            }
            0x14d => self.stimecmp = (self.stimecmp & !0xffff_ffff) | v as u64,
            0x15d => self.stimecmp = (self.stimecmp & 0xffff_ffff) | (v as u64) << 32,
            _ => return false,
        }
        true
    }

    // ---- execution ----

    /// Executes one instruction (or takes one pending interrupt).
    pub fn step(&mut self, bus: &mut Bus) -> Event {
        if let Some(code) = self.pending_interrupt() {
            self.take_trap(code, 0, true);
            return Event::None;
        }
        if self.wfi {
            return Event::Wfi;
        }
        let (inst, len) = match self.fetch(bus) {
            Ok(v) => v,
            Err(t) => {
                self.take_trap(t.cause, t.tval, false);
                return Event::None;
            }
        };
        let inst32 = if len == 2 {
            match expand_compressed(inst) {
                Some(i) => i,
                None => {
                    self.take_trap(ILLEGAL, inst, false);
                    return Event::None;
                }
            }
        } else {
            inst
        };
        match self.exec(bus, inst32, len) {
            Ok(ev) => {
                self.instret += 1;
                ev
            }
            Err(t) => {
                let tval = if t.cause == ILLEGAL { inst } else { t.tval };
                self.take_trap(t.cause, tval, false);
                Event::None
            }
        }
    }

    fn exec(&mut self, bus: &mut Bus, i: u32, len: u32) -> Result<Event, Trap> {
        let illegal = Trap {
            cause: ILLEGAL,
            tval: i,
        };
        let opcode = i & 0x7f;
        let rd = ((i >> 7) & 31) as usize;
        let rs1 = ((i >> 15) & 31) as usize;
        let rs2 = ((i >> 20) & 31) as usize;
        let f3 = (i >> 12) & 7;
        let f7 = i >> 25;
        let a = self.x[rs1];
        let b = self.x[rs2];
        let imm_i = (i as i32 >> 20) as u32;
        let imm_s = (((i as i32) >> 25) << 5) as u32 | ((i >> 7) & 31);
        let mut next = self.pc.wrapping_add(len);
        let mut result: Option<u32> = None;
        let mut event = Event::None;
        match opcode {
            0x37 => result = Some(i & 0xffff_f000), // LUI
            0x17 => result = Some(self.pc.wrapping_add(i & 0xffff_f000)), // AUIPC
            0x6f => {
                // JAL
                let imm = ((((i as i32) >> 31) as u32) << 20)
                    | (i & 0x000f_f000)
                    | ((i >> 9) & 0x800)
                    | ((i >> 20) & 0x7fe);
                result = Some(next);
                next = self.pc.wrapping_add(imm);
            }
            0x67 => {
                // JALR
                result = Some(next);
                next = a.wrapping_add(imm_i) & !1;
            }
            0x63 => {
                let imm = ((((i as i32) >> 31) as u32) << 12)
                    | ((i << 4) & 0x800)
                    | ((i >> 20) & 0x7e0)
                    | ((i >> 7) & 0x1e);
                let taken = match f3 {
                    0 => a == b,
                    1 => a != b,
                    4 => (a as i32) < (b as i32),
                    5 => (a as i32) >= (b as i32),
                    6 => a < b,
                    7 => a >= b,
                    _ => return Err(illegal),
                };
                if taken {
                    next = self.pc.wrapping_add(imm);
                }
            }
            0x03 => {
                let addr = a.wrapping_add(imm_i);
                result = Some(match f3 {
                    0 => self.load(bus, addr, 1)? as i8 as i32 as u32,
                    1 => self.load(bus, addr, 2)? as i16 as i32 as u32,
                    2 => self.load(bus, addr, 4)?,
                    4 => self.load(bus, addr, 1)?,
                    5 => self.load(bus, addr, 2)?,
                    _ => return Err(illegal),
                });
            }
            0x23 => {
                let addr = a.wrapping_add(imm_s);
                match f3 {
                    0 => self.store(bus, addr, 1, b)?,
                    1 => self.store(bus, addr, 2, b)?,
                    2 => self.store(bus, addr, 4, b)?,
                    _ => return Err(illegal),
                }
            }
            0x13 => {
                let shamt = (i >> 20) & 31;
                result = Some(match f3 {
                    0 => a.wrapping_add(imm_i),
                    2 => ((a as i32) < (imm_i as i32)) as u32,
                    3 => (a < imm_i) as u32,
                    4 => a ^ imm_i,
                    6 => a | imm_i,
                    7 => a & imm_i,
                    1 if f7 == 0 => a << shamt,
                    5 if f7 == 0 => a >> shamt,
                    5 if f7 == 0x20 => ((a as i32) >> shamt) as u32,
                    _ => return Err(illegal),
                });
            }
            0x33 => {
                result = Some(match (f7, f3) {
                    (0, 0) => a.wrapping_add(b),
                    (0x20, 0) => a.wrapping_sub(b),
                    (0, 1) => a << (b & 31),
                    (0, 2) => ((a as i32) < (b as i32)) as u32,
                    (0, 3) => (a < b) as u32,
                    (0, 4) => a ^ b,
                    (0, 5) => a >> (b & 31),
                    (0x20, 5) => ((a as i32) >> (b & 31)) as u32,
                    (0, 6) => a | b,
                    (0, 7) => a & b,
                    (1, 0) => a.wrapping_mul(b),
                    (1, 1) => ((a as i32 as i64 * b as i32 as i64) >> 32) as u32,
                    (1, 2) => ((a as i32 as i64 * b as u64 as i64) >> 32) as u32,
                    (1, 3) => ((a as u64 * b as u64) >> 32) as u32,
                    (1, 4) => {
                        let (a, b) = (a as i32, b as i32);
                        if b == 0 {
                            u32::MAX
                        } else if a == i32::MIN && b == -1 {
                            a as u32
                        } else {
                            (a / b) as u32
                        }
                    }
                    (1, 5) => a.checked_div(b).unwrap_or(u32::MAX),
                    (1, 6) => {
                        let (a, b) = (a as i32, b as i32);
                        if b == 0 {
                            a as u32
                        } else if a == i32::MIN && b == -1 {
                            0
                        } else {
                            (a % b) as u32
                        }
                    }
                    (1, 7) => {
                        if b == 0 {
                            a
                        } else {
                            a % b
                        }
                    }
                    _ => return Err(illegal),
                });
            }
            0x0f => {} // FENCE, FENCE.I
            0x2f => {
                // AMO (word)
                if f3 != 2 {
                    return Err(illegal);
                }
                let f5 = i >> 27;
                match f5 {
                    0x02 => {
                        // LR.W
                        let v = self.load(bus, a, 4)?;
                        let pa = self.translate(bus, a, Access::Load)?;
                        self.reservation = Some(pa);
                        result = Some(v);
                    }
                    0x03 => {
                        // SC.W
                        let pa = self.translate(bus, a, Access::Store)?;
                        if self.reservation == Some(pa) {
                            self.store(bus, a, 4, b)?;
                            result = Some(0);
                        } else {
                            result = Some(1);
                        }
                        self.reservation = None;
                    }
                    _ => {
                        let old = self.load(bus, a, 4)?;
                        let new = match f5 {
                            0x01 => b,
                            0x00 => old.wrapping_add(b),
                            0x04 => old ^ b,
                            0x0c => old & b,
                            0x08 => old | b,
                            0x10 => (old as i32).min(b as i32) as u32,
                            0x14 => (old as i32).max(b as i32) as u32,
                            0x18 => old.min(b),
                            0x1c => old.max(b),
                            _ => return Err(illegal),
                        };
                        self.store(bus, a, 4, new)?;
                        result = Some(old);
                    }
                }
            }
            0x73 => {
                if f3 == 0 {
                    match i {
                        0x0000_0073 => {
                            // ECALL
                            if self.mode == Mode::User {
                                return Err(Trap {
                                    cause: ECALL_U,
                                    tval: 0,
                                });
                            }
                            event = Event::Sbi;
                        }
                        0x0010_0073 => {
                            return Err(Trap {
                                cause: BREAKPOINT,
                                tval: self.pc,
                            })
                        }
                        0x1020_0073 => {
                            // SRET
                            if self.mode != Mode::Supervisor {
                                return Err(illegal);
                            }
                            let spp = self.sstatus & SPP != 0;
                            let spie = self.sstatus & SPIE != 0;
                            self.sstatus =
                                (self.sstatus & !(SIE | SPP)) | SPIE | if spie { SIE } else { 0 };
                            self.mode = if spp { Mode::Supervisor } else { Mode::User };
                            self.reservation = None;
                            self.pc = self.sepc;
                            return Ok(Event::None);
                        }
                        0x1050_0073 => {
                            // WFI
                            if !self.wake_pending() {
                                self.wfi = true;
                                event = Event::Wfi;
                            }
                        }
                        _ if f7 == 0x09 => {
                            // SFENCE.VMA
                            if self.mode != Mode::Supervisor {
                                return Err(illegal);
                            }
                            self.flush_tlb();
                        }
                        _ => return Err(illegal),
                    }
                } else {
                    let csr = i >> 20;
                    let src = if f3 & 4 != 0 { rs1 as u32 } else { a };
                    let writes = !(matches!(f3 & 3, 2 | 3) && rs1 == 0);
                    // Privilege: S may access S and user CSRs; U only counters.
                    let level = (csr >> 8) & 3;
                    if level > self.mode as u32 {
                        return Err(illegal);
                    }
                    let old = self.csr_read(csr).ok_or(illegal)?;
                    if writes {
                        if csr >> 10 == 3 {
                            return Err(illegal); // read-only
                        }
                        let new = match f3 & 3 {
                            1 => src,
                            2 => old | src,
                            _ => old & !src,
                        };
                        if !self.csr_write(csr, new) {
                            return Err(illegal);
                        }
                    }
                    result = Some(old);
                }
            }
            _ => return Err(illegal),
        }
        if let Some(v) = result {
            if rd != 0 {
                self.x[rd] = v;
            }
        }
        self.pc = next;
        Ok(event)
    }
}

/// Expands a 16-bit compressed instruction to its 32-bit equivalent
/// (RV32C, integer subset).
pub fn expand_compressed(c: u32) -> Option<u32> {
    let c = c & 0xffff;
    let op = c & 3;
    let f3 = (c >> 13) & 7;
    let rd = (c >> 7) & 31;
    let rs2 = (c >> 2) & 31;
    let rdp = ((c >> 2) & 7) + 8; // rd' / rs2'
    let rs1p = ((c >> 7) & 7) + 8;
    let i_type = |imm: u32, rs1: u32, f3: u32, rd: u32, opc: u32| {
        (imm << 20) | (rs1 << 15) | (f3 << 12) | (rd << 7) | opc
    };
    let s_type = |imm: u32, rs2: u32, rs1: u32, f3: u32, opc: u32| {
        ((imm >> 5) << 25) | (rs2 << 20) | (rs1 << 15) | (f3 << 12) | ((imm & 31) << 7) | opc
    };
    let r_type = |f7: u32, rs2: u32, rs1: u32, f3: u32, rd: u32, opc: u32| {
        (f7 << 25) | (rs2 << 20) | (rs1 << 15) | (f3 << 12) | (rd << 7) | opc
    };
    let sext = |v: u32, bits: u32| (((v << (32 - bits)) as i32) >> (32 - bits)) as u32;
    let j_type = |imm: u32, rd: u32| {
        let imm = imm & 0x1f_ffff;
        (((imm >> 20) & 1) << 31)
            | (((imm >> 1) & 0x3ff) << 21)
            | (((imm >> 11) & 1) << 20)
            | (((imm >> 12) & 0xff) << 12)
            | (rd << 7)
            | 0x6f
    };
    let b_type = |imm: u32, rs2: u32, rs1: u32, f3: u32| {
        let imm = imm & 0x1fff;
        (((imm >> 12) & 1) << 31)
            | (((imm >> 5) & 0x3f) << 25)
            | (rs2 << 20)
            | (rs1 << 15)
            | (f3 << 12)
            | (((imm >> 1) & 0xf) << 8)
            | (((imm >> 11) & 1) << 7)
            | 0x63
    };
    match (op, f3) {
        (0, 0) => {
            // C.ADDI4SPN
            let imm = ((c >> 7) & 0x30) | ((c >> 1) & 0x3c0) | ((c >> 4) & 4) | ((c >> 2) & 8);
            if imm == 0 {
                return None;
            }
            Some(i_type(imm, 2, 0, rdp, 0x13))
        }
        (0, 2) => {
            // C.LW
            let imm = ((c >> 7) & 0x38) | ((c >> 4) & 4) | ((c << 1) & 0x40);
            Some(i_type(imm, rs1p, 2, rdp, 0x03))
        }
        (0, 6) => {
            // C.SW
            let imm = ((c >> 7) & 0x38) | ((c >> 4) & 4) | ((c << 1) & 0x40);
            Some(s_type(imm, rdp, rs1p, 2, 0x23))
        }
        (1, 0) => {
            // C.ADDI / C.NOP
            let imm = sext(((c >> 7) & 0x20) | ((c >> 2) & 0x1f), 6);
            Some(i_type(imm & 0xfff, rd, 0, rd, 0x13))
        }
        (1, 1) => {
            // C.JAL (RV32)
            let imm = cj_imm(c);
            Some(j_type(imm, 1))
        }
        (1, 2) => {
            // C.LI
            let imm = sext(((c >> 7) & 0x20) | ((c >> 2) & 0x1f), 6);
            Some(i_type(imm & 0xfff, 0, 0, rd, 0x13))
        }
        (1, 3) => {
            if rd == 2 {
                // C.ADDI16SP
                let imm = ((c >> 3) & 0x200)
                    | ((c >> 2) & 0x10)
                    | ((c << 1) & 0x40)
                    | ((c << 4) & 0x180)
                    | ((c << 3) & 0x20);
                let imm = sext(imm, 10);
                if imm == 0 {
                    return None;
                }
                Some(i_type(imm & 0xfff, 2, 0, 2, 0x13))
            } else {
                // C.LUI
                let imm = sext(((c << 5) & 0x20000) | ((c << 10) & 0x1f000), 18);
                if imm == 0 {
                    return None;
                }
                Some((imm & 0xffff_f000) | (rd << 7) | 0x37)
            }
        }
        (1, 4) => {
            let f2 = (c >> 10) & 3;
            let shamt = ((c >> 7) & 0x20) | ((c >> 2) & 0x1f);
            match f2 {
                0 => Some(i_type(shamt, rs1p, 5, rs1p, 0x13)), // C.SRLI
                1 => Some(i_type(shamt | 0x400, rs1p, 5, rs1p, 0x13)), // C.SRAI
                2 => {
                    let imm = sext(((c >> 7) & 0x20) | ((c >> 2) & 0x1f), 6);
                    Some(i_type(imm & 0xfff, rs1p, 7, rs1p, 0x13)) // C.ANDI
                }
                _ => {
                    let (f7, f3) = match ((c >> 12) & 1, (c >> 5) & 3) {
                        (0, 0) => (0x20, 0), // C.SUB
                        (0, 1) => (0, 4),    // C.XOR
                        (0, 2) => (0, 6),    // C.OR
                        (0, 3) => (0, 7),    // C.AND
                        _ => return None,
                    };
                    Some(r_type(f7, rdp, rs1p, f3, rs1p, 0x33))
                }
            }
        }
        (1, 5) => Some(j_type(cj_imm(c), 0)), // C.J
        (1, 6) | (1, 7) => {
            // C.BEQZ / C.BNEZ
            let imm = ((c >> 4) & 0x100)
                | ((c << 1) & 0xc0)
                | ((c << 3) & 0x20)
                | ((c >> 7) & 0x18)
                | ((c >> 2) & 6);
            let imm = sext(imm, 9);
            Some(b_type(imm, 0, rs1p, if f3 == 6 { 0 } else { 1 }))
        }
        (2, 0) => {
            // C.SLLI
            let shamt = ((c >> 7) & 0x20) | ((c >> 2) & 0x1f);
            Some(i_type(shamt, rd, 1, rd, 0x13))
        }
        (2, 2) => {
            // C.LWSP
            if rd == 0 {
                return None;
            }
            let imm = ((c >> 7) & 0x20) | ((c >> 2) & 0x1c) | ((c << 4) & 0xc0);
            Some(i_type(imm, 2, 2, rd, 0x03))
        }
        (2, 4) => {
            let bit12 = (c >> 12) & 1;
            match (bit12, rd, rs2) {
                (0, 0, _) => None,
                (0, _, 0) => Some(i_type(0, rd, 0, 0, 0x67)), // C.JR
                (0, _, _) => Some(r_type(0, rs2, 0, 0, rd, 0x33)), // C.MV
                (1, 0, 0) => Some(0x0010_0073),               // C.EBREAK
                (1, _, 0) => Some(i_type(0, rd, 0, 1, 0x67)), // C.JALR
                (1, _, _) => Some(r_type(0, rs2, rd, 0, rd, 0x33)), // C.ADD
                _ => None,
            }
        }
        (2, 6) => {
            // C.SWSP
            let imm = ((c >> 7) & 0x3c) | ((c >> 1) & 0xc0);
            Some(s_type(imm, rs2, 2, 2, 0x23))
        }
        _ => None,
    }
}

fn cj_imm(c: u32) -> u32 {
    let imm = ((c >> 1) & 0x800)
        | ((c >> 7) & 0x10)
        | ((c >> 1) & 0x300)
        | ((c << 2) & 0x400)
        | ((c >> 1) & 0x40)
        | ((c << 1) & 0x80)
        | ((c >> 2) & 0xe)
        | ((c << 3) & 0x20);
    (((imm << 20) as i32) >> 20) as u32
}
