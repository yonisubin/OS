//! RV32IM instruction encoding, labels, and the ELF writer ("assembler and
//! linker" of rxc: the whole program is one unit, so linking is just
//! laying out sections and resolving label references).

use alloc::vec;
use alloc::vec::Vec;

pub const TEXT_BASE: u32 = 0x10000;

pub type Label = u32;

// Register numbers.
pub const ZERO: u32 = 0;
pub const RA: u32 = 1;
pub const SP: u32 = 2;
pub const FP: u32 = 8;
pub const A0: u32 = 10;
pub const A1: u32 = 11;
pub const A2: u32 = 12;
pub const A3: u32 = 13;
pub const A7: u32 = 17;
pub const T0: u32 = 5;
pub const T1: u32 = 6;
pub const T2: u32 = 7;
pub const T3: u32 = 28;
pub const T4: u32 = 29;
pub const T5: u32 = 30;
pub const T6: u32 = 31;

#[derive(Clone, Copy)]
enum Fixup {
    /// JAL at `at` to label.
    Jal(Label),
    /// LUI+ADDI pair at `at` loading the absolute address of a label.
    Abs(Label),
    /// LUI+ADDI pair loading the absolute address of a data offset.
    Data(u32),
}

pub struct Asm {
    pub code: Vec<u32>,
    labels: Vec<Option<u32>>, // byte offset in text
    fixups: Vec<(usize, Fixup)>,
    pub rodata: Vec<u8>,
}

impl Default for Asm {
    fn default() -> Self {
        Self::new()
    }
}

fn r(f7: u32, rs2: u32, rs1: u32, f3: u32, rd: u32, op: u32) -> u32 {
    (f7 << 25) | (rs2 << 20) | (rs1 << 15) | (f3 << 12) | (rd << 7) | op
}

fn i(imm: i32, rs1: u32, f3: u32, rd: u32, op: u32) -> u32 {
    (((imm as u32) & 0xfff) << 20) | (rs1 << 15) | (f3 << 12) | (rd << 7) | op
}

fn s(imm: i32, rs2: u32, rs1: u32, f3: u32, op: u32) -> u32 {
    let imm = imm as u32;
    (((imm >> 5) & 0x7f) << 25) | (rs2 << 20) | (rs1 << 15) | (f3 << 12) | ((imm & 31) << 7) | op
}

fn b_imm(off: i32) -> u32 {
    let o = off as u32;
    (((o >> 12) & 1) << 31)
        | (((o >> 5) & 0x3f) << 25)
        | (((o >> 1) & 0xf) << 8)
        | (((o >> 11) & 1) << 7)
}

fn j_imm(off: i32) -> u32 {
    let o = off as u32;
    (((o >> 20) & 1) << 31)
        | (((o >> 1) & 0x3ff) << 21)
        | (((o >> 11) & 1) << 20)
        | (((o >> 12) & 0xff) << 12)
}

fn fits12(v: i32) -> bool {
    (-2048..2048).contains(&v)
}

impl Asm {
    pub fn new() -> Asm {
        Asm {
            code: Vec::new(),
            labels: Vec::new(),
            fixups: Vec::new(),
            rodata: Vec::new(),
        }
    }

    pub fn here(&self) -> usize {
        self.code.len()
    }

    pub fn emit(&mut self, w: u32) {
        self.code.push(w);
    }

    pub fn new_label(&mut self) -> Label {
        self.labels.push(None);
        (self.labels.len() - 1) as Label
    }

    pub fn bind(&mut self, l: Label) {
        self.labels[l as usize] = Some((self.code.len() * 4) as u32);
    }

    pub fn is_bound(&self, l: Label) -> bool {
        self.labels[l as usize].is_some()
    }

    // ---- instructions ----

    pub fn add(&mut self, rd: u32, a: u32, b: u32) {
        self.emit(r(0, b, a, 0, rd, 0x33));
    }
    pub fn sub(&mut self, rd: u32, a: u32, b: u32) {
        self.emit(r(0x20, b, a, 0, rd, 0x33));
    }
    pub fn op(&mut self, f7: u32, f3: u32, rd: u32, a: u32, b: u32) {
        self.emit(r(f7, b, a, f3, rd, 0x33));
    }
    pub fn addi(&mut self, rd: u32, a: u32, imm: i32) {
        if fits12(imm) {
            self.emit(i(imm, a, 0, rd, 0x13));
        } else {
            let t = if a == T6 || rd == T6 { T5 } else { T6 };
            self.li(t, imm);
            self.add(rd, a, t);
        }
    }
    pub fn opi(&mut self, f3: u32, rd: u32, a: u32, imm: i32) {
        self.emit(i(imm, a, f3, rd, 0x13));
    }
    pub fn mv(&mut self, rd: u32, a: u32) {
        if rd != a {
            self.addi(rd, a, 0);
        }
    }
    pub fn li(&mut self, rd: u32, v: i32) {
        if fits12(v) {
            self.emit(i(v, ZERO, 0, rd, 0x13));
            return;
        }
        let lo = (v << 20) >> 20;
        let hi = (v.wrapping_sub(lo) as u32) & 0xffff_f000;
        self.emit(hi | (rd << 7) | 0x37);
        if lo != 0 {
            self.emit(i(lo, rd, 0, rd, 0x13));
        }
    }

    /// Load `size` bytes (1, 2, 4) from `base + off` into `rd`.
    pub fn load(&mut self, rd: u32, base: u32, off: i32, size: u32, signed: bool) {
        let f3 = match (size, signed) {
            (1, true) => 0,
            (2, true) => 1,
            (4, _) => 2,
            (1, false) => 4,
            (2, false) => 5,
            _ => 2,
        };
        if fits12(off) {
            self.emit(i(off, base, f3, rd, 0x03));
        } else {
            let t = if base == T6 { T5 } else { T6 };
            self.li(t, off);
            self.add(t, base, t);
            self.emit(i(0, t, f3, rd, 0x03));
        }
    }

    /// Store `size` bytes of `rs` to `base + off`.
    pub fn store(&mut self, rs: u32, base: u32, off: i32, size: u32) {
        let f3 = match size {
            1 => 0,
            2 => 1,
            _ => 2,
        };
        if fits12(off) {
            self.emit(s(off, rs, base, f3, 0x23));
        } else {
            let t = if base == T6 || rs == T6 { T5 } else { T6 };
            self.li(t, off);
            self.add(t, base, t);
            self.emit(s(0, rs, t, f3, 0x23));
        }
    }

    pub fn push(&mut self, rs: u32) {
        self.addi(SP, SP, -4);
        self.store(rs, SP, 0, 4);
    }

    pub fn pop(&mut self, rd: u32) {
        self.load(rd, SP, 0, 4, false);
        self.addi(SP, SP, 4);
    }

    pub fn ecall(&mut self) {
        self.emit(0x73);
    }

    pub fn ret(&mut self) {
        self.emit(i(0, RA, 0, ZERO, 0x67));
    }

    pub fn jalr(&mut self, rd: u32, rs: u32) {
        self.emit(i(0, rs, 0, rd, 0x67));
    }

    /// Branch if `cond(a, b)` to label. `f3`: 0 beq, 1 bne, 4 blt, 5 bge,
    /// 6 bltu, 7 bgeu. Uses an inverted branch over a JAL so the target
    /// may be far away.
    pub fn branch(&mut self, f3: u32, a: u32, b: u32, l: Label) {
        // inverted condition skips the jump
        let inv = f3 ^ 1;
        self.emit(s(0, b, a, inv, 0x63) | b_imm(8));
        self.j(l);
    }

    pub fn beqz(&mut self, a: u32, l: Label) {
        self.branch(0, a, ZERO, l);
    }

    pub fn bnez(&mut self, a: u32, l: Label) {
        self.branch(1, a, ZERO, l);
    }

    pub fn j(&mut self, l: Label) {
        self.fixups.push((self.code.len(), Fixup::Jal(l)));
        self.emit(0x6f); // jal x0
    }

    pub fn call(&mut self, l: Label) {
        self.fixups.push((self.code.len(), Fixup::Jal(l)));
        self.emit((RA << 7) | 0x6f);
    }

    /// Loads the absolute address of a code label.
    pub fn la(&mut self, rd: u32, l: Label) {
        self.fixups.push((self.code.len(), Fixup::Abs(l)));
        self.emit((rd << 7) | 0x37);
        self.emit(i(0, rd, 0, rd, 0x13));
    }

    /// Loads the absolute address of read-only data at `off`.
    pub fn la_data(&mut self, rd: u32, off: u32) {
        self.fixups.push((self.code.len(), Fixup::Data(off)));
        self.emit((rd << 7) | 0x37);
        self.emit(i(0, rd, 0, rd, 0x13));
    }

    /// Adds bytes to the data section (aligned); returns their offset.
    pub fn data(&mut self, bytes: &[u8], align: usize) -> u32 {
        while !self.rodata.len().is_multiple_of(align.max(1)) {
            self.rodata.push(0);
        }
        let off = self.rodata.len() as u32;
        self.rodata.extend_from_slice(bytes);
        off
    }

    fn data_base(&self) -> u32 {
        (TEXT_BASE + (self.code.len() as u32) * 4 + 0xfff) & !0xfff
    }

    /// Resolves all references and produces a static ELF executable.
    /// `entry` is the label of `_start`. The data section is writable
    /// (it holds statics as well as constants).
    pub fn finish(mut self, entry: Label) -> Result<Vec<u8>, &'static str> {
        let data_base = self.data_base();
        for (at, f) in core::mem::take(&mut self.fixups) {
            let pc = TEXT_BASE + (at as u32) * 4;
            match f {
                Fixup::Jal(l) => {
                    let target = TEXT_BASE + self.labels[l as usize].ok_or("unbound label")?;
                    let off = target.wrapping_sub(pc) as i32;
                    if !(-(1 << 20)..(1 << 20)).contains(&off) {
                        return Err("jump out of range");
                    }
                    self.code[at] |= j_imm(off);
                }
                Fixup::Abs(l) => {
                    let target = TEXT_BASE + self.labels[l as usize].ok_or("unbound label")?;
                    self.patch_abs(at, target);
                }
                Fixup::Data(off) => {
                    let target = data_base + off;
                    self.patch_abs(at, target);
                }
            }
        }
        let entry = TEXT_BASE + self.labels[entry as usize].ok_or("no entry")?;
        Ok(write_elf(&self.code, &self.rodata, entry, data_base))
    }

    fn patch_abs(&mut self, at: usize, v: u32) {
        let lo = ((v as i32) << 20) >> 20;
        let hi = v.wrapping_sub(lo as u32) & 0xffff_f000;
        self.code[at] |= hi;
        self.code[at + 1] |= ((lo as u32) & 0xfff) << 20;
    }
}

fn push16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn push32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

/// Two PT_LOAD segments: text (R+X) at TEXT_BASE and data (R+W) at
/// `data_base`; file offsets are congruent to addresses modulo 4 KiB.
fn write_elf(code: &[u32], data: &[u8], entry: u32, data_base: u32) -> Vec<u8> {
    let text: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let text_off = 0x1000u32;
    let data_off = (text_off + text.len() as u32 + 0xfff) & !0xfff;
    let mut out = Vec::new();
    // ELF header
    out.extend_from_slice(b"\x7fELF");
    out.extend_from_slice(&[1, 1, 1, 0]);
    out.extend_from_slice(&[0; 8]);
    push16(&mut out, 2); // ET_EXEC
    push16(&mut out, 243); // EM_RISCV
    push32(&mut out, 1);
    push32(&mut out, entry);
    push32(&mut out, 52); // phoff
    push32(&mut out, 0); // shoff
    push32(&mut out, 0); // flags
    push16(&mut out, 52);
    push16(&mut out, 32);
    push16(&mut out, 2); // phnum
    push16(&mut out, 40);
    push16(&mut out, 0);
    push16(&mut out, 0);
    // program headers
    let seg = |out: &mut Vec<u8>, off: u32, vaddr: u32, filesz: u32, memsz: u32, flags: u32| {
        push32(out, 1);
        push32(out, off);
        push32(out, vaddr);
        push32(out, vaddr);
        push32(out, filesz);
        push32(out, memsz);
        push32(out, flags);
        push32(out, 0x1000);
    };
    seg(
        &mut out,
        text_off,
        TEXT_BASE,
        text.len() as u32,
        text.len() as u32,
        5,
    );
    let dlen = (data.len() as u32).max(4);
    seg(&mut out, data_off, data_base, dlen, dlen, 6);
    out.resize(text_off as usize, 0);
    out.extend_from_slice(&text);
    out.resize(data_off as usize, 0);
    out.extend_from_slice(data);
    out.resize(data_off as usize + dlen as usize, 0);
    let _ = vec![0u8; 0];
    out
}
