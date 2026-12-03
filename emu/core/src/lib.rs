//! rux-emu: a small RV32IMAC system emulator able to boot Rux32.
//!
//! The machine follows QEMU's `virt` board (RAM at 0x8000_0000, NS16550A
//! UART, PLIC, virtio-mmio block, GPU and input devices, Goldfish RTC).
//! Instead of running
//! OpenSBI in M-mode, the emulator implements the SBI calls the kernel
//! uses and starts the kernel directly in S-mode with a generated DTB.

pub mod blk;
pub mod bus;
pub mod cpu;
pub mod fdt;
pub mod gpu;
pub mod input;
pub mod keymap;
pub mod netgw;
pub mod p9srv;
pub mod script;
pub mod user;
pub mod virtio;
pub mod virtio_net;

use bus::{Bus, Power, RAM_BASE};
use cpu::{Cpu, Event};
pub use gpu::Rect;
use input::{Input, Kind};
use virtio::Mmio;

/// Frequency of the `time` CSR.
pub const TIMEBASE_HZ: u64 = 10_000_000;

/// Outcome of a `run` slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    /// Still running (instruction budget used up).
    Running,
    /// Waiting for an interrupt; nothing to do before `wake_at_ns`
    /// (monotonic, as passed to `run`) unless input arrives.
    Idle {
        wake_at_ns: u64,
    },
    PowerOff,
    Reboot,
}

pub struct Config {
    pub kernel: Vec<u8>,
    pub disk: Option<Vec<u8>>,
    pub bootargs: String,
    pub ram_mb: u32,
    /// Display size in pixels; `Some` adds a virtio GPU, keyboard and tablet.
    pub display: Option<(u32, u32)>,
    /// Attach a network card, connected to the gateway (`netgw`).
    pub net: bool,
    /// Attach a virtio-9p device (mount tag `host`); its files come from
    /// [`Machine::set_share`] (empty until then).
    pub share: bool,
}

/// The guest's MAC address (the same as QEMU's default).
pub const GUEST_MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];

pub struct Machine {
    pub cpu: Cpu,
    pub bus: Bus,
    /// Monotonic host time (ns) at boot.
    boot_ns: Option<u64>,
    gateway: Option<netgw::Gateway>,
}

#[derive(Debug)]
pub enum LoadError {
    NotElf,
    BadSegment,
}

/// Loads the PT_LOAD segments of an ELF32 kernel at their physical
/// addresses; returns the entry point.
fn load_elf(bus: &mut Bus, elf: &[u8]) -> Result<u32, LoadError> {
    let rd16 = |o: usize| u16::from_le_bytes([elf[o], elf[o + 1]]);
    let rd32 = |o: usize| u32::from_le_bytes(elf[o..o + 4].try_into().unwrap());
    if elf.len() < 52 || &elf[..4] != b"\x7fELF" || elf[4] != 1 || rd16(18) != 243 {
        return Err(LoadError::NotElf);
    }
    let entry = rd32(24);
    let (phoff, phentsize, phnum) = (rd32(28) as usize, rd16(42) as usize, rd16(44) as usize);
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        if ph + 32 > elf.len() || rd32(ph) != 1 {
            continue;
        }
        let (off, paddr, filesz, memsz) = (
            rd32(ph + 4) as usize,
            rd32(ph + 12),
            rd32(ph + 16) as usize,
            rd32(ph + 20) as usize,
        );
        let dst = paddr.wrapping_sub(RAM_BASE) as usize;
        if paddr < RAM_BASE || dst + memsz > bus.ram.len() || off + filesz > elf.len() {
            return Err(LoadError::BadSegment);
        }
        bus.ram[dst..dst + filesz].copy_from_slice(&elf[off..off + filesz]);
        bus.ram[dst + filesz..dst + memsz].fill(0);
    }
    Ok(entry)
}

impl Machine {
    pub fn new(cfg: &Config) -> Result<Machine, LoadError> {
        let ram = (cfg.ram_mb as usize) << 20;
        let mut bus = Bus::new(ram);
        let entry = load_elf(&mut bus, &cfg.kernel)?;
        if let Some(d) = &cfg.disk {
            bus.blk.dev.disk = d.clone();
        }
        if let Some((w, h)) = cfg.display {
            bus.gpu = Some(Mmio::new(gpu::Gpu::new(w, h)));
            bus.keyboard = Some(Mmio::new(Input::new(Kind::Keyboard)));
            bus.tablet = Some(Mmio::new(Input::new(Kind::Tablet)));
        }
        let dtb = fdt::machine_dtb(
            ram as u32,
            &cfg.bootargs,
            cfg.disk.is_some(),
            cfg.net,
            cfg.display.is_some(),
            cfg.share,
        );
        if cfg.share {
            bus.share = Some(Mmio::new(p9srv::P9Device::new(
                "host",
                Box::new(p9srv::MemFs::new()),
            )));
        }
        if cfg.net {
            bus.net = Some(virtio_net::VirtioNet::new(GUEST_MAC));
        }
        // Like QEMU, put the DTB near the end of RAM (2 MiB below the top).
        let dtb_addr = RAM_BASE + ram as u32 - 0x20_0000;
        let o = (dtb_addr - RAM_BASE) as usize;
        bus.ram[o..o + dtb.len()].copy_from_slice(&dtb);
        let mut cpu = Cpu::new();
        cpu.pc = entry;
        cpu.x[10] = 0; // hart id
        cpu.x[11] = dtb_addr;
        Ok(Machine {
            cpu,
            bus,
            boot_ns: None,
            gateway: cfg
                .net
                .then(|| netgw::Gateway::new(Box::new(netgw::NoBackend))),
        })
    }

    /// Connects the network card to the outside world through `backend`
    /// (the default reaches only the gateway's own services).
    pub fn set_net_backend(&mut self, backend: Box<dyn netgw::Backend>) {
        if self.gateway.is_some() {
            self.gateway = Some(netgw::Gateway::new(backend));
        }
    }

    /// Serves the shared folder (tag `host`) from `fs`.
    pub fn set_share(&mut self, fs: Box<dyn p9srv::HostFs>) {
        if let Some(d) = &mut self.bus.share {
            d.dev.server = p9srv::Server::new(fs);
        }
    }

    /// Takes the backend back (to reuse it after a reboot).
    pub fn take_net_backend(&mut self) -> Option<Box<dyn netgw::Backend>> {
        self.gateway.take().map(|g| g.into_backend())
    }

    /// Moves frames between the network card and the gateway, and runs
    /// the gateway.
    fn pump_net(&mut self, now_ms: u64) {
        let (Some(gw), Some(dev)) = (self.gateway.as_mut(), self.bus.net.as_mut()) else {
            return;
        };
        if dev.tx_kick {
            dev.process_tx(&mut self.bus.ram);
        }
        while let Some(f) = dev.tx.pop_front() {
            gw.input(&f);
        }
        gw.poll(now_ms);
        dev.rx.extend(gw.take_frames());
        if dev.ready() {
            dev.process_rx(&mut self.bus.ram);
        }
    }

    /// Whether the network needs attention soon.
    fn net_busy(&self) -> bool {
        self.gateway.as_ref().is_some_and(|g| g.busy())
            || self.bus.net.as_ref().is_some_and(|n| !n.rx.is_empty())
    }

    /// Feeds keyboard input to the UART.
    pub fn push_input(&mut self, bytes: &[u8]) {
        self.bus.uart.rx.extend(bytes);
        self.cpu.wfi = false;
    }

    /// Takes the console output produced so far.
    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.bus.uart.tx)
    }

    /// The disk contents (if a disk is attached).
    pub fn disk(&self) -> &[u8] {
        &self.bus.blk.dev.disk
    }

    /// Sectors written since the last call (for incremental persistence).
    pub fn take_dirty_sectors(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.bus.blk.dev.dirty)
            .into_iter()
            .collect()
    }

    /// The GPU, if the machine has a display.
    pub fn gpu(&self) -> Option<&gpu::Gpu> {
        self.bus.gpu.as_ref().map(|g| &g.dev)
    }

    /// Display size in pixels, if the machine has a display.
    pub fn display_size(&self) -> Option<(u32, u32)> {
        self.gpu().map(|g| (g.width, g.height))
    }

    /// Screen areas changed since the last call (display coordinates).
    pub fn take_damage(&mut self) -> Vec<Rect> {
        self.bus
            .gpu
            .as_mut()
            .map_or(Vec::new(), |g| g.dev.take_damage())
    }

    /// The screen (display plus cursor) as a PPM image.
    pub fn screenshot_ppm(&self) -> Option<Vec<u8>> {
        self.gpu().map(|g| g.screenshot_ppm())
    }

    /// Sends one evdev event to the keyboard or tablet, followed by nothing:
    /// callers end a group of events with `SYN_REPORT` (the helpers below
    /// do). Ignored until the guest driver is ready.
    pub fn input_event(&mut self, tablet: bool, ty: u16, code: u16, value: u32) {
        let dev = if tablet {
            &mut self.bus.tablet
        } else {
            &mut self.bus.keyboard
        };
        let Some(d) = dev.as_mut() else { return };
        if !d.driver_ok() {
            return;
        }
        d.dev.push(ty, code, value);
        if d.dev.deliver(&mut d.queues[0], &mut self.bus.ram) {
            d.int_status |= 1;
            self.cpu.wfi = false;
        }
    }

    /// Presses or releases a key (Linux key code, e.g. 30 = A).
    pub fn key(&mut self, code: u16, down: bool) {
        self.input_event(false, input::EV_KEY, code, down as u32);
        self.input_event(false, input::EV_SYN, input::SYN_REPORT, 0);
    }

    /// Types `text` on the keyboard (US layout); unknown characters are
    /// skipped.
    pub fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            let Some((code, shift)) = keymap::char_to_key(c) else {
                continue;
            };
            if shift {
                self.key(keymap::KEY_LEFTSHIFT, true);
            }
            self.key(code, true);
            self.key(code, false);
            if shift {
                self.key(keymap::KEY_LEFTSHIFT, false);
            }
        }
    }

    /// Moves the pointer to pixel (x, y).
    pub fn pointer_move(&mut self, x: u32, y: u32) {
        let Some((w, h)) = self.display_size() else {
            return;
        };
        let scale =
            |v: u32, n: u32| (v.min(n - 1) as u64 * input::ABS_MAX as u64 / (n - 1) as u64) as u32;
        self.input_event(true, input::EV_ABS, input::ABS_X, scale(x, w));
        self.input_event(true, input::EV_ABS, input::ABS_Y, scale(y, h));
        self.input_event(true, input::EV_SYN, input::SYN_REPORT, 0);
    }

    /// Presses or releases a pointer button (`input::BTN_LEFT`, ...).
    pub fn pointer_button(&mut self, button: u16, down: bool) {
        self.input_event(true, input::EV_KEY, button, down as u32);
        self.input_event(true, input::EV_SYN, input::SYN_REPORT, 0);
    }

    /// Scrolls the wheel (positive = away from the user).
    pub fn wheel(&mut self, delta: i32) {
        self.input_event(true, input::EV_REL, input::REL_WHEEL, delta as u32);
        self.input_event(true, input::EV_SYN, input::SYN_REPORT, 0);
    }

    /// Runs up to `budget` instructions. `mono_ns` is a monotonic clock and
    /// `real_ns` the wall clock (ns since the epoch), both from the host.
    pub fn run(&mut self, budget: u64, mono_ns: u64, real_ns: u64) -> RunState {
        let boot = *self.boot_ns.get_or_insert(mono_ns);
        let elapsed = mono_ns.saturating_sub(boot);
        self.cpu.time = elapsed / (1_000_000_000 / TIMEBASE_HZ);
        self.bus.realtime_ns = real_ns;
        let now_ms = elapsed / 1_000_000;
        self.pump_net(now_ms);
        let mut n = 0;
        while n < budget {
            if n % 64 == 0 {
                if n % 16384 == 0
                    || self
                        .bus
                        .net
                        .as_ref()
                        .is_some_and(|d| d.tx_kick || !d.tx.is_empty())
                {
                    self.pump_net(now_ms);
                }
                self.cpu.seip = self.bus.update_interrupts();
            }
            match self.cpu.step(&mut self.bus) {
                Event::None => {}
                Event::Sbi => {
                    self.sbi();
                    self.cpu.seip = self.bus.update_interrupts();
                }
                Event::Wfi => {
                    self.pump_net(now_ms);
                    self.cpu.seip = self.bus.update_interrupts();
                    if !self.cpu.wake_pending() {
                        let wake_ticks = self.cpu.stimecmp;
                        let mut wake_ns = if wake_ticks == u64::MAX {
                            mono_ns + 1_000_000_000
                        } else {
                            boot + wake_ticks.saturating_mul(1_000_000_000 / TIMEBASE_HZ)
                        };
                        // Network traffic in flight: look again soon.
                        if self.net_busy() {
                            wake_ns = wake_ns.min(mono_ns + 2_000_000);
                        }
                        return RunState::Idle {
                            wake_at_ns: wake_ns,
                        };
                    }
                    self.cpu.wfi = false;
                }
            }
            match self.bus.power {
                Power::Running => {}
                Power::Off => return RunState::PowerOff,
                Power::Reboot => return RunState::Reboot,
            }
            n += 1;
        }
        RunState::Running
    }

    /// Handles an `ecall` from S-mode as an SBI call.
    fn sbi(&mut self) {
        let x = &mut self.cpu.x;
        let (eid, fid) = (x[17], x[16]);
        let (a0, a1) = (x[10], x[11]);
        let mut ret: (i32, u32) = (0, 0);
        const NOT_SUPPORTED: i32 = -2;
        match eid {
            0x00 => self.cpu.stimecmp = a0 as u64 | (a1 as u64) << 32, // legacy set_timer
            0x01 => self.bus.uart.tx.push(a0 as u8),                   // legacy putchar
            0x02 => {
                // legacy getchar
                let c = self.bus.uart.rx.pop_front();
                self.cpu.x[10] = c.map_or(u32::MAX, |c| c as u32);
                return;
            }
            0x08 => self.bus.power = Power::Off, // legacy shutdown
            0x10 => {
                ret = match fid {
                    0 => (0, 2 << 24),     // spec version 2.0
                    1 => (0, 0x5275_7833), // implementation id
                    2 => (0, 1),
                    3 => (
                        0,
                        matches!(a0, 0x10 | 0x5449_4d45 | 0x5352_5354 | 0x4442_434e | 0..=8) as u32,
                    ),
                    4..=6 => (0, 0),
                    _ => (NOT_SUPPORTED, 0),
                }
            }
            0x5449_4d45 => self.cpu.stimecmp = a0 as u64 | (a1 as u64) << 32, // TIME
            0x4442_434e => {
                // DBCN
                match fid {
                    0 => {
                        let len = a0 as usize;
                        let base = x[11];
                        for i in 0..len {
                            if let Some(b) = self.bus.read(base.wrapping_add(i as u32), 1) {
                                self.bus.uart.tx.push(b as u8);
                            }
                        }
                        ret = (0, len as u32);
                    }
                    2 => self.bus.uart.tx.push(a0 as u8),
                    _ => ret = (NOT_SUPPORTED, 0),
                }
            }
            0x5352_5354 => {
                // SRST
                self.bus.power = if a0 == 0 { Power::Off } else { Power::Reboot };
            }
            _ => ret = (NOT_SUPPORTED, 0),
        }
        self.cpu.x[10] = ret.0 as u32;
        self.cpu.x[11] = ret.1;
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod virtio_tests;
