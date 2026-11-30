//! Rux32 kernel.

#![no_std]
#![no_main]
// Many interfaces are introduced ahead of their first user; revisit at M10.
#![allow(dead_code)]

extern crate alloc;

#[macro_use]
mod console;
mod arch;
mod drivers;
#[cfg(feature = "ktest")]
mod ktest;
mod mm;
mod panic;
mod proc;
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

    // SAFETY: OpenSBI passes the physical address of a valid DTB in a1; it
    // lies in RAM, which the boot page table maps at the direct-map address.
    let dtb_va = mm::phys_to_virt(dtb);
    let fdt = match unsafe { fdt::Fdt::from_ptr(dtb_va as *const u8) } {
        Ok(f) => f,
        Err(e) => panic!("invalid device tree at {dtb:#x}: {e:?}"),
    };
    let (ram_base, ram_size) = fdt.memory().expect("no memory node in DTB");
    let (ram_base, ram_end) = (ram_base as usize, (ram_base + ram_size) as usize);
    assert_eq!(
        ram_base,
        mm::RAM_PBASE,
        "RAM must start at {:#x}",
        mm::RAM_PBASE
    );
    mm::init((ram_base, ram_end), &[(dtb, dtb + fdt.total_size())]);
    println!(
        "memory : {} MiB, {} KiB free after kernel",
        (ram_end - ram_base) >> 20,
        mm::frame::free_frames() * 4
    );

    if let Some(uart) = fdt.find_compatible("ns16550a") {
        if let Some((base, size)) = uart.reg().next() {
            let va = mm::paging::map_mmio(base as usize, size as usize);
            // SAFETY: the DTB describes an NS16550A at `base`, now mapped.
            unsafe { console::use_uart(va) };
            println!("console: ns16550a at {base:#x} (mapped at {va:#x})");
        }
    }

    let (kstart, kend) = rv::kernel_range();
    println!("kernel : {kstart:#010x}..{kend:#010x}");
    println!("dtb    : {dtb:#010x} ({} bytes)", fdt.total_size());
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

    proc::spawn_kernel_thread("kinit", kinit);
    // This boot stack now becomes hart 0's scheduler stack.
    proc::sched::run()
}

/// First kernel thread: finishes bring-up once scheduling works.
fn kinit() {
    timer::sleep_ticks(5);
    println!(
        "timer  : {} ticks at {} Hz, uptime {} ms, {} context switches",
        timer::ticks(),
        timer::HZ,
        timer::uptime_ns() / 1_000_000,
        proc::sched::context_switches()
    );

    #[cfg(feature = "ktest")]
    ktest::run_all();

    #[cfg(not(feature = "ktest"))]
    {
        println!("{BOOT_OK_MARKER}");
        sbi::shutdown(false);
    }
}
