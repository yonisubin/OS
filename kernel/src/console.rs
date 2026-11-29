//! Kernel console (M0: backed by the SBI debug console).

use core::fmt::{self, Write};

struct SbiConsole;

impl Write for SbiConsole {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for b in s.bytes() {
            if b == b'\n' {
                crate::sbi::console_putchar(b'\r');
            }
            crate::sbi::console_putchar(b);
        }
        Ok(())
    }
}

pub fn _print(args: fmt::Arguments) {
    // Single hart, no interrupts yet: no locking needed in M0.
    let _ = SbiConsole.write_fmt(args);
}

macro_rules! print {
    ($($arg:tt)*) => ($crate::console::_print(format_args!($($arg)*)));
}

macro_rules! println {
    () => (print!("\n"));
    ($($arg:tt)*) => (print!("{}\n", format_args!($($arg)*)));
}
