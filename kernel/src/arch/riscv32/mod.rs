//! RISC-V 32-bit architecture support.

pub mod csr;
pub mod trap;

use core::arch::{asm, global_asm};

// Boot entry. OpenSBI enters here in S-mode, MMU off, with:
//   a0 = hart id, a1 = physical address of the device tree blob.
// The code is linked at its virtual (higher-half) address but runs at the
// physical one until paging is on, so only PC-relative addressing is used.
// Steps: enable the boot page table (identity + higher half, 4 MiB pages),
// jump to the virtual address, set up gp/sp, zero .bss, call kmain.
global_asm!(
    r#"
    .section .text.entry
    .globl _start
_start:
    la      t0, boot_page_table
    srli    t0, t0, 12
    li      t1, 0x80000000          # satp.MODE = Sv32
    or      t0, t0, t1
    sfence.vma
    csrw    satp, t0
    sfence.vma

    li      t0, 0x40000000          # PV_OFFSET
    la      t1, 1f
    add     t1, t1, t0
    jr      t1
1:
    .option push
    .option norelax
    la      gp, __global_pointer$
    .option pop
    la      sp, __stack_top
    mv      fp, zero

    la      t0, __bss_start
    la      t1, __bss_end
2:
    bgeu    t0, t1, 3f
    sw      zero, 0(t0)
    addi    t0, t0, 4
    j       2b
3:
    call    kmain
4:
    wfi
    j       4b

    # Boot page table: 1024 Sv32 root entries.
    #   0x80000000..0xBFFFFFFF -> identity (needed until we jump high)
    #   0xC0000000..0xEFFFFFFF -> 0x80000000.. (RAM direct map)
    # Flags 0xCF = V|R|W|X|A|D.
    .section .data
    .align 12
    .globl boot_page_table
boot_page_table:
    .rept 512
    .word 0
    .endr
    .set i, 0
    .rept 256
    .word ((0x80000 + i * 0x400) << 10) | 0xCF
    .set i, i + 1
    .endr
    .set i, 0
    .rept 192
    .word ((0x80000 + i * 0x400) << 10) | 0xCF
    .set i, i + 1
    .endr
    .rept 64
    .word 0
    .endr
    "#
);

extern "C" {
    static __kernel_start: u8;
    static __kernel_end: u8;
    static __text_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __stack_guard: u8;
    static __stack_bottom: u8;
    static __stack_top: u8;
}

/// Kernel image section boundaries (virtual addresses).
pub struct KernelLayout {
    pub start: usize,
    pub text: (usize, usize),
    pub rodata: (usize, usize),
    pub stack_guard: usize,
    pub end: usize,
}

pub fn kernel_layout() -> KernelLayout {
    KernelLayout {
        start: &raw const __kernel_start as usize,
        text: (
            &raw const __text_start as usize,
            &raw const __text_end as usize,
        ),
        rodata: (
            &raw const __rodata_start as usize,
            &raw const __rodata_end as usize,
        ),
        stack_guard: &raw const __stack_guard as usize,
        end: &raw const __kernel_end as usize,
    }
}

/// Virtual address range occupied by the kernel image (including stack).
pub fn kernel_range() -> (usize, usize) {
    // Only the addresses of the linker-defined symbols are used.
    (
        &raw const __kernel_start as usize,
        &raw const __kernel_end as usize,
    )
}

/// Address range of the boot stack.
pub fn boot_stack() -> (usize, usize) {
    (
        &raw const __stack_bottom as usize,
        &raw const __stack_top as usize,
    )
}

/// Enables supervisor interrupts on this hart.
pub fn enable_interrupts() {
    csr::sstatus::set(csr::SSTATUS_SIE);
}

/// Disables supervisor interrupts and returns whether they were enabled.
pub fn disable_interrupts() -> bool {
    let old: usize;
    // SAFETY: atomically clears SIE and reads the old sstatus.
    unsafe { asm!("csrrci {0}, sstatus, 2", out(reg) old) };
    old & csr::SSTATUS_SIE != 0
}

/// Restores the interrupt-enable state returned by `disable_interrupts`.
pub fn restore_interrupts(enabled: bool) {
    if enabled {
        enable_interrupts();
    }
}

pub fn interrupts_enabled() -> bool {
    csr::sstatus::read() & csr::SSTATUS_SIE != 0
}

/// Waits for an interrupt.
pub fn wait_for_interrupt() {
    // SAFETY: `wfi` has no memory effects.
    unsafe { asm!("wfi") };
}

/// Current frame pointer (s0).
#[inline(always)]
pub fn frame_pointer() -> usize {
    let fp: usize;
    // SAFETY: reads a register.
    unsafe { asm!("mv {0}, s0", out(reg) fp) };
    fp
}

/// Flushes the whole TLB of this hart.
#[inline]
pub fn flush_tlb() {
    // SAFETY: `sfence.vma` only affects address-translation caches.
    unsafe { asm!("sfence.vma") };
}

/// Flushes the TLB entry for one virtual address.
#[inline]
pub fn flush_tlb_page(va: usize) {
    // SAFETY: as above.
    unsafe { asm!("sfence.vma {0}, zero", in(reg) va) };
}
