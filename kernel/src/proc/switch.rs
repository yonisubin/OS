//! Context switch and task entry trampolines.

use core::arch::global_asm;

/// Callee-saved registers of a suspended kernel context.
#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
pub struct Context {
    pub ra: usize,
    pub sp: usize,
    /// s0..s11
    pub s: [usize; 12],
}

global_asm!(
    r#"
    .section .text
    .globl context_switch
    # a0 = *mut Context (save), a1 = *const Context (load)
context_switch:
    sw      ra, 0(a0)
    sw      sp, 4(a0)
    sw      s0, 8(a0)
    sw      s1, 12(a0)
    sw      s2, 16(a0)
    sw      s3, 20(a0)
    sw      s4, 24(a0)
    sw      s5, 28(a0)
    sw      s6, 32(a0)
    sw      s7, 36(a0)
    sw      s8, 40(a0)
    sw      s9, 44(a0)
    sw      s10, 48(a0)
    sw      s11, 52(a0)
    lw      ra, 0(a1)
    lw      sp, 4(a1)
    lw      s0, 8(a1)
    lw      s1, 12(a1)
    lw      s2, 16(a1)
    lw      s3, 20(a1)
    lw      s4, 24(a1)
    lw      s5, 28(a1)
    lw      s6, 32(a1)
    lw      s7, 36(a1)
    lw      s8, 40(a1)
    lw      s9, 44(a1)
    lw      s10, 48(a1)
    lw      s11, 52(a1)
    ret

    # First code run by a new task: s0 = entry function, s1 = argument.
    .globl task_trampoline
task_trampoline:
    mv      t0, s0
    mv      a0, s1
    mv      fp, zero            # fp is s0: end of the backtrace chain
    jr      t0

    # Leaves the kernel through trap_return using the TrapFrame at a0.
    .globl enter_trap_frame
enter_trap_frame:
    mv      sp, a0
    j       trap_return
    "#
);

extern "C" {
    pub fn context_switch(save: *mut Context, load: *const Context);
    pub fn task_trampoline();
    pub fn enter_trap_frame(tf: *const crate::arch::riscv32::trap::TrapFrame) -> !;
}
