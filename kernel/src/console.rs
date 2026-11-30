//! Kernel console: the SBI debug console until the UART is set up, then the
//! UART.

use crate::drivers::uart16550::Uart;
use crate::sync::SpinLock;
use core::fmt::{self, Write};

enum Backend {
    Sbi,
    Uart(Uart),
}

impl Backend {
    fn putc(&self, b: u8) {
        match self {
            Backend::Sbi => crate::sbi::console_putchar(b),
            Backend::Uart(u) => u.putc(b),
        }
    }
}

impl Write for Backend {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for b in s.bytes() {
            if b == b'\n' {
                self.putc(b'\r');
            }
            self.putc(b);
        }
        Ok(())
    }
}

static CONSOLE: SpinLock<Backend> = SpinLock::new(Backend::Sbi);

/// Switches console output to the NS16550A UART at `base`.
///
/// # Safety
/// `base` must be the mapped address of an NS16550A register block.
pub unsafe fn use_uart(base: usize) {
    // SAFETY: forwarded from the caller.
    let uart = unsafe { Uart::new(base) };
    uart.init();
    *CONSOLE.lock() = Backend::Uart(uart);
}

/// Writes raw bytes (no newline translation).
pub fn write_bytes(bytes: &[u8]) {
    let c = CONSOLE.lock();
    for &b in bytes {
        c.putc(b);
    }
}

pub fn _print(args: fmt::Arguments) {
    let _ = CONSOLE.lock().write_fmt(args);
    _log(args);
}

// ---- kernel log ring buffer (dmesg) ----

const LOG_SIZE: usize = 16 * 1024;

struct LogRing {
    buf: [u8; LOG_SIZE],
    /// Total bytes ever written; the ring holds the last `LOG_SIZE`.
    written: usize,
    /// Value of `written` when the log was last cleared.
    cleared: usize,
}

static LOG: SpinLock<LogRing> = SpinLock::new(LogRing {
    buf: [0; LOG_SIZE],
    written: 0,
    cleared: 0,
});

impl Write for LogRing {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            self.buf[self.written % LOG_SIZE] = b;
            self.written += 1;
        }
        Ok(())
    }
}

/// Appends a message to the kernel log only (not the console).
pub fn _log(args: fmt::Arguments) {
    let _ = LOG.lock().write_fmt(args);
}

/// Contents of the kernel log since it was last cleared.
pub fn log_contents() -> alloc::vec::Vec<u8> {
    let l = LOG.lock();
    let start = l.cleared.max(l.written.saturating_sub(LOG_SIZE));
    (start..l.written).map(|i| l.buf[i % LOG_SIZE]).collect()
}

pub fn log_clear() {
    let mut l = LOG.lock();
    l.cleared = l.written;
}

/// Breaks the console lock so a panic can always print.
pub fn force_unlock() {
    // SAFETY: only called on the panic path, after which the previous
    // holder never runs again.
    unsafe {
        CONSOLE.force_unlock();
        LOG.force_unlock();
    }
}

/// Set by the `quiet` boot argument: suppresses informational messages.
pub static QUIET: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Informational kernel message (hidden with the `quiet` boot argument).
macro_rules! kinfo {
    ($($arg:tt)*) => {
        if !$crate::console::QUIET.load(core::sync::atomic::Ordering::Relaxed) {
            println!($($arg)*);
        } else {
            $crate::console::_log(format_args!("{}\n", format_args!($($arg)*)));
        }
    };
}

macro_rules! print {
    ($($arg:tt)*) => ($crate::console::_print(format_args!($($arg)*)));
}

macro_rules! println {
    () => (print!("\n"));
    ($($arg:tt)*) => (print!("{}\n", format_args!($($arg)*)));
}

/// Reads one byte from the console input, if available.
pub fn getc() -> Option<u8> {
    match &*CONSOLE.lock() {
        Backend::Sbi => crate::sbi::console_getchar(),
        Backend::Uart(u) => u.getc(),
    }
}

/// Enables the UART receive interrupt (input then arrives via the PLIC).
pub fn enable_rx_interrupt() {
    if let Backend::Uart(u) = &*CONSOLE.lock() {
        u.set_rx_interrupt(true);
    }
}
