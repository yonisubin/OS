//! Architecture-independent trap dispatch.

use crate::arch::riscv32::{
    self as arch,
    trap::{dump, Cause, TrapFrame},
};
use crate::error::Errno;
use crate::mm::aspace::Access;
use crate::proc::{sched, signal};
use abi::signal::*;

pub fn handle(tf: &mut TrapFrame, cause: Cause, stval: usize) {
    let user = tf.is_user();
    let mut restart = None;
    match cause {
        Cause::TimerInterrupt => {
            crate::timer::on_interrupt();
            if let Some(t) = sched::try_current() {
                let mut i = t.inner.lock();
                if user {
                    i.utime += 1;
                    crate::timer::account(crate::timer::CPU_USER);
                } else {
                    i.stime += 1;
                    crate::timer::account(crate::timer::CPU_SYS);
                }
            } else {
                crate::timer::account(crate::timer::CPU_IDLE);
            }
            if sched::on_tick() {
                crate::proc::yield_now();
            }
        }
        Cause::ExternalInterrupt => crate::drivers::plic::handle(),
        Cause::UserEcall => {
            tf.sepc += 4;
            let orig_a0 = tf.a(0);
            arch::enable_interrupts();
            if crate::syscall::dispatch(tf) {
                restart = Some(orig_a0);
            }
        }
        Cause::InstructionPageFault | Cause::LoadPageFault | Cause::StorePageFault if user => {
            let access = match cause {
                Cause::InstructionPageFault => Access::Exec,
                Cause::LoadPageFault => Access::Read,
                _ => Access::Write,
            };
            let task = sched::current();
            let r = match task.mm.lock().as_mut() {
                Some(m) => m.fault_in(stval, access).map(|_| ()),
                None => Err(Errno::EFAULT),
            };
            match r {
                Ok(()) => {}
                // A file page to read first (with interrupts on: it may
                // sleep); the instruction then runs again.
                Err(Errno::EAGAIN) => {
                    arch::enable_interrupts();
                    if crate::fs::pagecache::fill_pending().is_err() {
                        signal::send(&task, SIGBUS);
                    }
                    arch::disable_interrupts();
                }
                // Past the end of a mapped file.
                Err(Errno::ENXIO) => signal::send(&task, SIGBUS),
                Err(_) => signal::send(&task, SIGSEGV),
            }
        }
        Cause::IllegalInstruction if user => signal::send(&sched::current(), SIGILL),
        Cause::Breakpoint if user => signal::send(&sched::current(), SIGTRAP),
        Cause::InstructionMisaligned | Cause::LoadMisaligned | Cause::StoreMisaligned if user => {
            signal::send(&sched::current(), SIGBUS)
        }
        Cause::InstructionAccessFault | Cause::LoadAccessFault | Cause::StoreAccessFault
            if user =>
        {
            signal::send(&sched::current(), SIGSEGV)
        }
        Cause::Breakpoint => {
            // Used by the boot self-test: report and skip the instruction.
            println!("trap: breakpoint at {:#010x} handled", tf.sepc);
            tf.sepc += instruction_len(tf.sepc);
        }
        _ => {
            dump(tf, cause, stval);
            panic!("unhandled trap {:?}", cause);
        }
    }
    if user {
        arch::enable_interrupts();
        signal::deliver(tf, restart);
        arch::disable_interrupts();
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
