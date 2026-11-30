//! Architecture-independent trap dispatch.

use crate::arch::riscv32::trap::{dump, Cause, TrapFrame};

pub fn handle(tf: &mut TrapFrame, cause: Cause, stval: usize) {
    match cause {
        Cause::TimerInterrupt => {
            crate::timer::on_interrupt();
            if crate::proc::sched::on_tick() {
                crate::proc::yield_now();
            }
        }
        Cause::Breakpoint if !tf.is_user() => {
            // Used by the boot self-test: report and skip the instruction.
            println!("trap: breakpoint at {:#010x} handled", tf.sepc);
            tf.sepc += instruction_len(tf.sepc);
        }
        _ => {
            dump(tf, cause, stval);
            panic!("unhandled trap {:?}", cause);
        }
    }
}

/// Length of the instruction at `pc` (2 for compressed, else 4).
fn instruction_len(pc: usize) -> usize {
    // SAFETY: `pc` is the address of a kernel instruction that just trapped.
    let half = unsafe { core::ptr::read_volatile(pc as *const u16) };
    if half & 0b11 == 0b11 {
        4
    } else {
        2
    }
}
