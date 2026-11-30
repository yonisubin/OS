//! Rux32 kernel.

#![no_std]
#![no_main]
// Many interfaces are introduced ahead of their first user; revisit at M10.
#![allow(dead_code)]

#[macro_use]
mod console;
mod arch;
mod drivers;
mod panic;
mod sbi;
mod sync;
mod timer;
mod trap;

use arch::riscv32 as rv;

/// Marker the boot test (`cargo xtask test`) looks for on the serial output.
pub const BOOT_OK_MARKER: &str = "[rux32] boot ok";

/// Rust entry point, called from `_start` with `.bss` zeroed and a stack.
#[no_mangle]
pub extern "C" fn kmain(hart_id: usize, dtb: usize) -> ! {
    rv::trap::init();
    println!();
    println!(
        "Rux32 {} booting on hart {hart_id}",
        env!("CARGO_PKG_VERSION")
    );

    // SAFETY: OpenSBI passes the address of a valid DTB in a1.
    let fdt = match unsafe { fdt::Fdt::from_ptr(dtb as *const u8) } {
        Ok(f) => f,
        Err(e) => panic!("invalid device tree at {dtb:#x}: {e:?}"),
    };

    if let Some(uart) = fdt.find_compatible("ns16550a") {
        if let Some((base, _)) = uart.reg().next() {
            // SAFETY: the DTB describes an NS16550A at `base`; the MMU is off.
            unsafe { console::use_uart(base as usize) };
            println!("console: ns16550a at {base:#x}");
        }
    }

    let (kstart, kend) = rv::kernel_range();
    println!("kernel : {kstart:#010x}..{kend:#010x}");
    println!("dtb    : {dtb:#010x} ({} bytes)", fdt.total_size());
    if let Some((base, size)) = fdt.memory() {
        println!(
            "memory : {base:#010x}..{:#010x} ({} MiB)",
            base + size,
            size >> 20
        );
    }
    println!("cmdline: {}", fdt.bootargs().unwrap_or(""));
    match sbi::spec_version() {
        Some((major, minor)) => println!("sbi    : v{major}.{minor}"),
        None => println!("sbi    : legacy"),
    }
    for node in fdt.nodes() {
        let Some(compat) = node.prop_str("compatible") else {
            continue;
        };
        if let (Some((addr, size)), 2) = (node.reg().next(), node.depth()) {
            print!("device : {:<28} {addr:#010x} +{size:#x}", compat);
            if let Some(irq) = node.interrupt() {
                print!(" irq {irq}");
            }
            println!();
        }
    }

    // Trap self-test: a breakpoint must come back through the trap handler.
    // SAFETY: `ebreak` traps into our handler, which skips it.
    unsafe { core::arch::asm!("ebreak") };

    let timebase = fdt.timebase_frequency().unwrap_or(10_000_000) as u64;
    timer::init(timebase);
    rv::enable_interrupts();
    while timer::ticks() < 5 {
        rv::wait_for_interrupt();
    }
    println!(
        "timer  : {} ticks at {} Hz, uptime {} ms",
        timer::ticks(),
        timer::HZ,
        timer::uptime_ns() / 1_000_000
    );

    println!("{BOOT_OK_MARKER}");
    rv::disable_interrupts();
    sbi::shutdown(false)
}
