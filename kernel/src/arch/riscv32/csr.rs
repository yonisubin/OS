//! Control and status register access.

macro_rules! csr_rw {
    ($name:ident, $csr:literal) => {
        #[allow(dead_code)]
        pub mod $name {
            #[inline(always)]
            pub fn read() -> usize {
                let v: usize;
                // SAFETY: reading this CSR has no side effects.
                unsafe { core::arch::asm!(concat!("csrr {0}, ", $csr), out(reg) v) };
                v
            }
            #[inline(always)]
            pub fn write(v: usize) {
                // SAFETY: callers in the arch layer uphold the CSR's contract.
                unsafe { core::arch::asm!(concat!("csrw ", $csr, ", {0}"), in(reg) v) };
            }
            #[inline(always)]
            pub fn set(bits: usize) {
                // SAFETY: as for `write`.
                unsafe { core::arch::asm!(concat!("csrs ", $csr, ", {0}"), in(reg) bits) };
            }
            #[inline(always)]
            pub fn clear(bits: usize) {
                // SAFETY: as for `write`.
                unsafe { core::arch::asm!(concat!("csrc ", $csr, ", {0}"), in(reg) bits) };
            }
        }
    };
}

csr_rw!(sstatus, "sstatus");
csr_rw!(sie, "sie");
csr_rw!(sip, "sip");
csr_rw!(stvec, "stvec");
csr_rw!(sscratch, "sscratch");
csr_rw!(sepc, "sepc");
csr_rw!(scause, "scause");
csr_rw!(stval, "stval");
csr_rw!(satp, "satp");

pub const SSTATUS_SIE: usize = 1 << 1;
pub const SSTATUS_SPIE: usize = 1 << 5;
pub const SSTATUS_SPP: usize = 1 << 8;
#[allow(dead_code)]
pub const SSTATUS_SUM: usize = 1 << 18;

#[allow(dead_code)]
pub const SIE_SSIE: usize = 1 << 1;
pub const SIE_STIE: usize = 1 << 5;
pub const SIE_SEIE: usize = 1 << 9;

/// Reads the 64-bit `time` counter.
#[inline]
pub fn time() -> u64 {
    loop {
        let (hi, lo, hi2): (u32, u32, u32);
        // SAFETY: reading the time counters has no side effects.
        unsafe {
            core::arch::asm!("rdtimeh {0}", "rdtime {1}", "rdtimeh {2}",
                out(reg) hi, out(reg) lo, out(reg) hi2);
        }
        if hi == hi2 {
            return ((hi as u64) << 32) | lo as u64;
        }
    }
}
