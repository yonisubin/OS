//! NS16550A UART driver.

use core::ptr::{read_volatile, write_volatile};

const RBR: usize = 0; // receive buffer (read)
const THR: usize = 0; // transmit holding (write)
const IER: usize = 1; // interrupt enable
const FCR: usize = 2; // FIFO control (write)
const LCR: usize = 3; // line control
const MCR: usize = 4; // modem control
const LSR: usize = 5; // line status

const LSR_DATA_READY: u8 = 1 << 0;
const LSR_THR_EMPTY: u8 = 1 << 5;

pub struct Uart {
    base: usize,
}

impl Uart {
    /// # Safety
    /// `base` must be the (mapped) address of an NS16550A register block.
    pub const unsafe fn new(base: usize) -> Self {
        Uart { base }
    }

    fn read(&self, reg: usize) -> u8 {
        // SAFETY: `base` is a valid MMIO block (constructor contract).
        unsafe { read_volatile((self.base + reg) as *const u8) }
    }

    fn write(&self, reg: usize, v: u8) {
        // SAFETY: as above.
        unsafe { write_volatile((self.base + reg) as *mut u8, v) }
    }

    /// 8N1, FIFOs on, interrupts off.
    pub fn init(&self) {
        self.write(IER, 0x00);
        self.write(LCR, 0x80); // DLAB: set baud divisor
        self.write(0, 0x01); // divisor low (115200 at 1.8432 MHz)
        self.write(1, 0x00); // divisor high
        self.write(LCR, 0x03); // 8 bits, no parity, 1 stop bit, DLAB off
        self.write(FCR, 0x07); // enable + clear FIFOs
        self.write(MCR, 0x03); // DTR, RTS
    }

    /// Enables or disables the "received data available" interrupt.
    pub fn set_rx_interrupt(&self, on: bool) {
        self.write(IER, if on { 0x01 } else { 0x00 });
    }

    pub fn putc(&self, b: u8) {
        while self.read(LSR) & LSR_THR_EMPTY == 0 {
            core::hint::spin_loop();
        }
        self.write(THR, b);
    }

    pub fn getc(&self) -> Option<u8> {
        if self.read(LSR) & LSR_DATA_READY != 0 {
            Some(self.read(RBR))
        } else {
            None
        }
    }
}
