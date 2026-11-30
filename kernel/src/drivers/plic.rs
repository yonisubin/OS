//! Platform-Level Interrupt Controller (SiFive PLIC).

use crate::sync::SpinLock;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicUsize, Ordering};

const MAX_IRQ: usize = 64;
/// Context for hart 0 supervisor mode.
const CONTEXT: usize = 1;

static BASE: AtomicUsize = AtomicUsize::new(0);
type Handlers = [Option<fn()>; MAX_IRQ];
static HANDLERS: SpinLock<Handlers> = SpinLock::new([None; MAX_IRQ]);

fn reg(off: usize) -> *mut u32 {
    (BASE.load(Ordering::Relaxed) + off) as *mut u32
}

/// # Safety
/// `base` must be the mapped address of the PLIC register block.
pub unsafe fn init(base: usize) {
    BASE.store(base, Ordering::Relaxed);
    // SAFETY: valid PLIC registers (caller contract).
    unsafe { write_volatile(reg(0x20_0000 + CONTEXT * 0x1000), 0) }; // threshold 0
    crate::arch::riscv32::csr::sie::set(crate::arch::riscv32::csr::SIE_SEIE);
}

/// Routes `irq` to this hart and installs its handler.
pub fn enable(irq: u32, handler: fn()) {
    let irq = irq as usize;
    assert!(irq < MAX_IRQ);
    HANDLERS.lock()[irq] = Some(handler);
    // SAFETY: registers of an initialized PLIC.
    unsafe {
        write_volatile(reg(4 * irq), 1); // priority
        let en = reg(0x2000 + CONTEXT * 0x80 + (irq / 32) * 4);
        write_volatile(en, read_volatile(en) | (1 << (irq % 32)));
    }
}

/// Handles all pending external interrupts.
pub fn handle() {
    if BASE.load(Ordering::Relaxed) == 0 {
        return;
    }
    let claim = reg(0x20_0004 + CONTEXT * 0x1000);
    loop {
        // SAFETY: claim/complete register of an initialized PLIC.
        let irq = unsafe { read_volatile(claim) } as usize;
        if irq == 0 {
            break;
        }
        let h = HANDLERS.lock().get(irq).copied().flatten();
        if let Some(h) = h {
            h();
        }
        // SAFETY: as above.
        unsafe { write_volatile(claim, irq as u32) };
    }
}
