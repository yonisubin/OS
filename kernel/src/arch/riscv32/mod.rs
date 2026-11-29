//! RISC-V 32-bit architecture support.

use core::arch::global_asm;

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
}

/// Physical address range occupied by the kernel image (including stack).
pub fn kernel_range() -> (usize, usize) {
    // Only the addresses of the linker-defined symbols are used.
    (
        &raw const __kernel_start as usize,
        &raw const __kernel_end as usize,
    )
}
