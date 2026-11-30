//! RISC-V 32-bit architecture support.

pub mod csr;
pub mod trap;

use core::arch::{asm, global_asm};

// Boot entry. OpenSBI enters here in S-mode with:
//   a0 = hart id, a1 = physical address of the device tree blob.
// We set up the stack, zero .bss and call `kmain(a0, a1)`.
// Interrupts are still disabled (sstatus.SIE = 0) at this point.
global_asm!(
    r#"
    .section .text.entry
    .globl _start
_start:
    .option push
    .option norelax
    la      gp, __global_pointer$
    .option pop
    la      sp, __stack_top
    mv      fp, zero

    la      t0, __bss_start
    la      t1, __bss_end
1:
    bgeu    t0, t1, 2f
    sw      zero, 0(t0)
    addi    t0, t0, 4
    j       1b
2:
    call    kmain
3:
    wfi
    j       3b
    "#
);

extern "C" {
    static __kernel_start: u8;
    static __kernel_end: u8;
    static __stack_bottom: u8;
    static __stack_top: u8;
}

/// Physical address range occupied by the kernel image (including stack).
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
