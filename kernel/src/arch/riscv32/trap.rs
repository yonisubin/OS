//! Trap entry/exit and dispatch.
//!
//! Convention: while a hart runs user code, `sscratch` holds the top of the
//! current task's kernel stack; while it runs kernel code, `sscratch` is 0.
//! The entry code uses this to tell user traps from kernel traps.

use super::csr;
use core::arch::global_asm;

/// Registers saved on trap entry. Layout is shared with the assembly below.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct TrapFrame {
    /// x0..x31; `regs[2]` is the interrupted `sp`, `regs[0]` is unused.
    pub regs: [usize; 32],
    pub sepc: usize,
    pub sstatus: usize,
    pub _pad: [usize; 2],
}

pub const TRAP_FRAME_SIZE: usize = core::mem::size_of::<TrapFrame>();
const _: () = assert!(TRAP_FRAME_SIZE == 144);

impl TrapFrame {
    pub fn is_user(&self) -> bool {
        self.sstatus & csr::SSTATUS_SPP == 0
    }
    pub fn sp(&self) -> usize {
        self.regs[2]
    }
    pub fn a(&self, i: usize) -> usize {
        self.regs[10 + i]
    }
    pub fn set_a(&mut self, i: usize, v: usize) {
        self.regs[10 + i] = v;
    }
}

global_asm!(
    r#"
    .section .text
    .globl trap_entry
    .globl trap_return
    .align 4
trap_entry:
    csrrw   sp, sscratch, sp
    bnez    sp, 1f
    # Trap from the kernel: undo the swap (sp = kernel sp, sscratch = 0).
    csrrw   sp, sscratch, sp
1:
    addi    sp, sp, -144
    sw      x1, 4(sp)
    sw      x3, 12(sp)
    sw      x4, 16(sp)
    sw      x5, 20(sp)
    sw      x6, 24(sp)
    sw      x7, 28(sp)
    sw      x8, 32(sp)
    sw      x9, 36(sp)
    sw      x10, 40(sp)
    sw      x11, 44(sp)
    sw      x12, 48(sp)
    sw      x13, 52(sp)
    sw      x14, 56(sp)
    sw      x15, 60(sp)
    sw      x16, 64(sp)
    sw      x17, 68(sp)
    sw      x18, 72(sp)
    sw      x19, 76(sp)
    sw      x20, 80(sp)
    sw      x21, 84(sp)
    sw      x22, 88(sp)
    sw      x23, 92(sp)
    sw      x24, 96(sp)
    sw      x25, 100(sp)
    sw      x26, 104(sp)
    sw      x27, 108(sp)
    sw      x28, 112(sp)
    sw      x29, 116(sp)
    sw      x30, 120(sp)
    sw      x31, 124(sp)
    # Interrupted sp: user sp is in sscratch; for kernel traps it is sp+144.
    csrrw   t0, sscratch, zero
    bnez    t0, 2f
    addi    t0, sp, 144
2:
    sw      t0, 8(sp)
    csrr    t0, sepc
    sw      t0, 128(sp)
    csrr    t0, sstatus
    sw      t0, 132(sp)
    # Kernel code relies on gp; reload it in case user code changed it.
    .option push
    .option norelax
    la      gp, __global_pointer$
    .option pop
    mv      a0, sp
    call    trap_handler

trap_return:
    # sp points at a TrapFrame.
    lw      t0, 132(sp)
    csrw    sstatus, t0
    lw      t1, 128(sp)
    csrw    sepc, t1
    andi    t0, t0, 0x100        # SPP
    bnez    t0, 3f
    # Returning to user mode: remember the kernel stack top.
    addi    t1, sp, 144
    csrw    sscratch, t1
3:
    lw      x1, 4(sp)
    lw      x3, 12(sp)
    lw      x4, 16(sp)
    lw      x5, 20(sp)
    lw      x6, 24(sp)
    lw      x7, 28(sp)
    lw      x8, 32(sp)
    lw      x9, 36(sp)
    lw      x10, 40(sp)
    lw      x11, 44(sp)
    lw      x12, 48(sp)
    lw      x13, 52(sp)
    lw      x14, 56(sp)
    lw      x15, 60(sp)
    lw      x16, 64(sp)
    lw      x17, 68(sp)
    lw      x18, 72(sp)
    lw      x19, 76(sp)
    lw      x20, 80(sp)
    lw      x21, 84(sp)
    lw      x22, 88(sp)
    lw      x23, 92(sp)
    lw      x24, 96(sp)
    lw      x25, 100(sp)
    lw      x26, 104(sp)
    lw      x27, 108(sp)
    lw      x28, 112(sp)
    lw      x29, 116(sp)
    lw      x30, 120(sp)
    lw      x31, 124(sp)
    lw      sp, 8(sp)
    sret
    "#
);

extern "C" {
    fn trap_entry();
}

/// Installs the trap vector (direct mode) and marks the hart as running
/// kernel code.
pub fn init() {
    csr::sscratch::write(0);
    csr::stvec::write(trap_entry as *const () as usize);
}

/// Decoded `scause`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    SoftwareInterrupt,
    TimerInterrupt,
    ExternalInterrupt,
    InstructionMisaligned,
    InstructionAccessFault,
    IllegalInstruction,
    Breakpoint,
    LoadMisaligned,
    LoadAccessFault,
    StoreMisaligned,
    StoreAccessFault,
    UserEcall,
    SupervisorEcall,
    InstructionPageFault,
    LoadPageFault,
    StorePageFault,
    Unknown(usize),
}

impl Cause {
    pub fn from_scause(scause: usize) -> Cause {
        let interrupt = scause >> 31 != 0;
        let code = scause & 0x7fff_ffff;
        match (interrupt, code) {
            (true, 1) => Cause::SoftwareInterrupt,
            (true, 5) => Cause::TimerInterrupt,
            (true, 9) => Cause::ExternalInterrupt,
            (false, 0) => Cause::InstructionMisaligned,
            (false, 1) => Cause::InstructionAccessFault,
            (false, 2) => Cause::IllegalInstruction,
            (false, 3) => Cause::Breakpoint,
            (false, 4) => Cause::LoadMisaligned,
            (false, 5) => Cause::LoadAccessFault,
            (false, 6) => Cause::StoreMisaligned,
            (false, 7) => Cause::StoreAccessFault,
            (false, 8) => Cause::UserEcall,
            (false, 9) => Cause::SupervisorEcall,
            (false, 12) => Cause::InstructionPageFault,
            (false, 13) => Cause::LoadPageFault,
            (false, 15) => Cause::StorePageFault,
            _ => Cause::Unknown(scause),
        }
    }
}

/// Prints a register dump of a trap frame.
pub fn dump(tf: &TrapFrame, cause: Cause, stval: usize) {
    const NAMES: [&str; 32] = [
        "zero", "ra", "sp", "gp", "tp", "t0", "t1", "t2", "s0", "s1", "a0", "a1", "a2", "a3", "a4",
        "a5", "a6", "a7", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "t3", "t4",
        "t5", "t6",
    ];
    println!(
        "trap: {:?} at sepc={:#010x} stval={:#010x} ({} mode)",
        cause,
        tf.sepc,
        stval,
        if tf.is_user() { "user" } else { "kernel" }
    );
    for (i, name) in NAMES.iter().enumerate().skip(1) {
        print!("{:>4}={:#010x}", name, tf.regs[i]);
        if i % 4 == 3 {
            println!();
        } else {
            print!(" ");
        }
    }
    println!();
}

#[no_mangle]
extern "C" fn trap_handler(tf: &mut TrapFrame) {
    let scause = csr::scause::read();
    let stval = csr::stval::read();
    let cause = Cause::from_scause(scause);
    crate::trap::handle(tf, cause, stval);
}
