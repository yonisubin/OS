use core::panic::PanicInfo;

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    println!("\n[rux32] KERNEL PANIC: {info}");
    crate::sbi::shutdown(true)
}
