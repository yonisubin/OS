use crate::arch::riscv32 as arch;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, Ordering};

static PANICKING: AtomicBool = AtomicBool::new(false);

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    arch::disable_interrupts();
    crate::console::force_unlock();
    if PANICKING.swap(true, Ordering::SeqCst) {
        println!("\n[rux32] nested panic: {info}");
        crate::sbi::shutdown(true);
    }
    println!("\n[rux32] KERNEL PANIC: {info}");
    backtrace();
    crate::sbi::shutdown(true)
}

/// Walks the frame-pointer chain. With frame pointers enabled, the return
/// address is at fp-4 and the caller's fp at fp-8.
fn backtrace() {
    // Kernel stacks live in the image (boot stack) or the RAM direct map.
    let (lo, hi) = (crate::mm::KERNEL_VBASE, crate::mm::DIRECT_MAP_END);
    let mut fp = arch::frame_pointer();
    println!("backtrace (use `cargo xtask addr2line <addr>...`):");
    for depth in 0..32 {
        if fp < lo + 8 || fp > hi || !fp.is_multiple_of(4) {
            break;
        }
        // SAFETY: fp lies within the kernel image/stack range checked above.
        let (ra, prev) = unsafe {
            (
                core::ptr::read_volatile((fp - 4) as *const usize),
                core::ptr::read_volatile((fp - 8) as *const usize),
            )
        };
        if ra == 0 {
            break;
        }
        println!("  #{depth:<2} {ra:#010x}");
        if prev <= fp {
            break;
        }
        fp = prev;
    }
}
