//! Rux32 kernel.
//!
//! M0: boot on QEMU `virt` under OpenSBI, print a banner over the SBI
//! console and power off. Later milestones grow from here (see docs/PLAN.md).

#![no_std]
#![no_main]

mod arch;
#[macro_use]
mod console;
mod panic;
mod sbi;

/// Marker the boot test (`cargo xtask test`) looks for on the serial output.
pub const BOOT_OK_MARKER: &str = "[rux32] boot ok";

/// Rust entry point, called from `arch::riscv32::entry` with `.bss` zeroed
/// and a valid stack.
#[no_mangle]
pub extern "C" fn kmain(hart_id: usize, dtb: usize) -> ! {
    println!();
    println!("Rux32 booting");
    println!("  version : {}", env!("CARGO_PKG_VERSION"));
    println!("  hart    : {hart_id}");
    println!("  dtb     : {dtb:#010x}");
    let (start, end) = arch::riscv32::kernel_range();
    println!(
        "  kernel  : {start:#010x}..{end:#010x} ({} KiB)",
        (end - start) / 1024
    );
    match sbi::spec_version() {
        Some((major, minor)) => println!("  sbi     : v{major}.{minor}"),
        None => println!("  sbi     : legacy (v0.1)"),
    }
    println!("{BOOT_OK_MARKER}");
    println!("Nothing else to do yet (M0). Powering off.");
    sbi::shutdown(false)
}
