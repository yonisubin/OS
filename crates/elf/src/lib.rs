//! Minimal ELF32 little-endian parser for static RISC-V executables.

#![no_std]

pub const EM_RISCV: u16 = 243;
pub const ET_EXEC: u16 = 2;
pub const ET_DYN: u16 = 3;
pub const PT_LOAD: u32 = 1;
pub const PF_X: u32 = 1;
pub const PF_W: u32 = 2;
pub const PF_R: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    TooShort,
    BadMagic,
    NotElf32,
    NotLittleEndian,
    NotRiscv,
    NotExecutable,
    BadProgramHeaders,
    BadSegment,
}

#[derive(Debug, Clone, Copy)]
pub struct ProgramHeader {
    pub kind: u32,
    pub offset: u32,
    pub vaddr: u32,
    pub filesz: u32,
    pub memsz: u32,
    pub flags: u32,
    pub align: u32,
}

pub struct Elf<'a> {
    data: &'a [u8],
    pub entry: u32,
    pub phoff: u32,
    pub phentsize: u16,
    pub phnum: u16,
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(o..o + 2)?.try_into().ok()?))
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

impl<'a> Elf<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, Error> {
        Self::parse_with_len(data, data.len())
    }

    /// Parses the headers at the start of a file of `file_len` bytes
    /// (`data` must hold the ELF and program headers). Segments are only
    /// checked against `file_len`, so `segment_data` must not be used
    /// unless `data` is the whole file.
    pub fn parse_with_len(data: &'a [u8], file_len: usize) -> Result<Self, Error> {
        if data.len() < 52 {
            return Err(Error::TooShort);
        }
        if &data[0..4] != b"\x7fELF" {
            return Err(Error::BadMagic);
        }
        if data[4] != 1 {
            return Err(Error::NotElf32);
        }
        if data[5] != 1 {
            return Err(Error::NotLittleEndian);
        }
        let e_type = u16_at(data, 16).ok_or(Error::TooShort)?;
        if e_type != ET_EXEC {
            return Err(Error::NotExecutable);
        }
        if u16_at(data, 18) != Some(EM_RISCV) {
            return Err(Error::NotRiscv);
        }
        let elf = Elf {
            data,
            entry: u32_at(data, 24).ok_or(Error::TooShort)?,
            phoff: u32_at(data, 28).ok_or(Error::TooShort)?,
            phentsize: u16_at(data, 42).ok_or(Error::TooShort)?,
            phnum: u16_at(data, 44).ok_or(Error::TooShort)?,
        };
        if elf.phentsize < 32 {
            return Err(Error::BadProgramHeaders);
        }
        let end = elf.phoff as usize + elf.phentsize as usize * elf.phnum as usize;
        if end > data.len() {
            return Err(Error::BadProgramHeaders);
        }
        for ph in elf.program_headers() {
            if ph.kind == PT_LOAD {
                if ph.filesz > ph.memsz {
                    return Err(Error::BadSegment);
                }
                let fend = ph.offset as usize + ph.filesz as usize;
                if fend > file_len || ph.vaddr.checked_add(ph.memsz).is_none() {
                    return Err(Error::BadSegment);
                }
            }
        }
        Ok(elf)
    }

    pub fn program_headers(&self) -> impl Iterator<Item = ProgramHeader> + '_ {
        (0..self.phnum as usize).map(move |i| {
            let o = self.phoff as usize + i * self.phentsize as usize;
            let d = self.data;
            ProgramHeader {
                kind: u32_at(d, o).unwrap(),
                offset: u32_at(d, o + 4).unwrap(),
                vaddr: u32_at(d, o + 8).unwrap(),
                filesz: u32_at(d, o + 16).unwrap(),
                memsz: u32_at(d, o + 20).unwrap(),
                flags: u32_at(d, o + 24).unwrap(),
                align: u32_at(d, o + 28).unwrap(),
            }
        })
    }

    /// File contents of a segment.
    pub fn segment_data(&self, ph: &ProgramHeader) -> &'a [u8] {
        &self.data[ph.offset as usize..(ph.offset + ph.filesz) as usize]
    }

    /// Virtual address of the program headers, if they are loaded.
    pub fn phdr_vaddr(&self) -> Option<u32> {
        self.program_headers()
            .filter(|p| p.kind == PT_LOAD)
            .find(|p| p.offset <= self.phoff && self.phoff < p.offset + p.filesz)
            .map(|p| p.vaddr + (self.phoff - p.offset))
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    fn sample() -> Vec<u8> {
        let mut d = std::vec![0u8; 52 + 32 + 16];
        d[0..4].copy_from_slice(b"\x7fELF");
        d[4] = 1;
        d[5] = 1;
        d[6] = 1;
        d[16..18].copy_from_slice(&ET_EXEC.to_le_bytes());
        d[18..20].copy_from_slice(&EM_RISCV.to_le_bytes());
        d[24..28].copy_from_slice(&0x10000u32.to_le_bytes());
        d[28..32].copy_from_slice(&52u32.to_le_bytes());
        d[42..44].copy_from_slice(&32u16.to_le_bytes());
        d[44..46].copy_from_slice(&1u16.to_le_bytes());
        let ph = 52;
        d[ph..ph + 4].copy_from_slice(&PT_LOAD.to_le_bytes());
        d[ph + 4..ph + 8].copy_from_slice(&84u32.to_le_bytes());
        d[ph + 8..ph + 12].copy_from_slice(&0x10000u32.to_le_bytes());
        d[ph + 16..ph + 20].copy_from_slice(&16u32.to_le_bytes());
        d[ph + 20..ph + 24].copy_from_slice(&64u32.to_le_bytes());
        d[ph + 24..ph + 28].copy_from_slice(&(PF_R | PF_X).to_le_bytes());
        d[84..100].copy_from_slice(&[0xaa; 16]);
        d
    }

    #[test]
    fn parses_minimal_executable() {
        let d = sample();
        let e = Elf::parse(&d).unwrap();
        assert_eq!(e.entry, 0x10000);
        let phs: Vec<_> = e.program_headers().collect();
        assert_eq!(phs.len(), 1);
        assert_eq!(phs[0].memsz, 64);
        assert_eq!(e.segment_data(&phs[0]), &[0xaa; 16]);
    }

    #[test]
    fn rejects_bad_input() {
        let mut d = sample();
        d[18] = 0x3e; // x86-64
        assert_eq!(Elf::parse(&d).err(), Some(Error::NotRiscv));
        let mut d = sample();
        d[52 + 16] = 0xff; // filesz > memsz
        assert_eq!(Elf::parse(&d).err(), Some(Error::BadSegment));
        assert_eq!(Elf::parse(b"hello").err(), Some(Error::TooShort));
        let mut d = sample();
        d[4] = 2;
        assert_eq!(Elf::parse(&d).err(), Some(Error::NotElf32));
    }
}
