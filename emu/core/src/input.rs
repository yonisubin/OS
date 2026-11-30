//! virtio-input: a keyboard and an absolute pointer ("tablet"), reporting
//! Linux evdev events like QEMU's virtio-keyboard and virtio-tablet.

use crate::virtio::{self, Device, Queue};
use std::collections::VecDeque;

pub const DEVICE_ID: u32 = 18;

// Event types and codes (linux/input-event-codes.h).
pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_REL: u16 = 0x02;
pub const EV_ABS: u16 = 0x03;
pub const SYN_REPORT: u16 = 0;
pub const ABS_X: u16 = 0;
pub const ABS_Y: u16 = 1;
pub const REL_WHEEL: u16 = 8;
pub const BTN_LEFT: u16 = 0x110;
pub const BTN_RIGHT: u16 = 0x111;
pub const BTN_MIDDLE: u16 = 0x112;
/// Absolute axes report 0..=ABS_MAX across the screen, like QEMU.
pub const ABS_MAX: u32 = 0x7fff;

// Configuration selectors.
const CFG_ID_NAME: u8 = 0x01;
const CFG_ID_SERIAL: u8 = 0x02;
const CFG_ID_DEVIDS: u8 = 0x03;
const CFG_EV_BITS: u8 = 0x11;
const CFG_ABS_INFO: u8 = 0x12;

/// Events queued while the driver has no buffers.
const MAX_PENDING: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Keyboard,
    Tablet,
}

pub struct Input {
    pub kind: Kind,
    select: u8,
    subsel: u8,
    /// Events not yet delivered, as (type, code, value).
    pending: VecDeque<(u16, u16, u32)>,
}

impl Input {
    pub fn new(kind: Kind) -> Input {
        Input {
            kind,
            select: 0,
            subsel: 0,
            pending: VecDeque::new(),
        }
    }

    /// Queues an event; call [`Input::deliver`] afterwards.
    pub fn push(&mut self, ty: u16, code: u16, value: u32) {
        if self.pending.len() < MAX_PENDING {
            self.pending.push_back((ty, code, value));
        }
    }

    /// Moves pending events into driver buffers of the event queue; returns
    /// true if any buffer was used.
    pub fn deliver(&mut self, q: &mut Queue, ram: &mut [u8]) -> bool {
        let mut used = false;
        while !self.pending.is_empty() && q.has_avail(ram) {
            let Some(chain) = q.pop(ram) else { break };
            let (ty, code, value) = self.pending.pop_front().unwrap();
            let mut ev = [0u8; 8];
            ev[0..2].copy_from_slice(&ty.to_le_bytes());
            ev[2..4].copy_from_slice(&code.to_le_bytes());
            ev[4..8].copy_from_slice(&value.to_le_bytes());
            let n = chain.write_all(ram, &ev);
            q.push_used(ram, chain.head, n);
            used = true;
        }
        used
    }

    fn name(&self) -> &'static str {
        match self.kind {
            Kind::Keyboard => "rux-emu keyboard",
            Kind::Tablet => "rux-emu tablet",
        }
    }

    /// Payload of the selected configuration item.
    fn payload(&self) -> Vec<u8> {
        let bitmap = |bits: &[u16]| {
            let mut v = vec![0u8; 128];
            for &b in bits {
                v[b as usize / 8] |= 1 << (b % 8);
            }
            while v.last() == Some(&0) {
                v.pop();
            }
            v
        };
        match (self.select, self.kind) {
            (CFG_ID_NAME, _) => self.name().as_bytes().to_vec(),
            (CFG_ID_SERIAL, _) => b"0".to_vec(),
            (CFG_ID_DEVIDS, k) => {
                // bustype BUS_VIRTUAL, vendor, product, version
                let product: u16 = if k == Kind::Keyboard { 1 } else { 3 };
                [0x06u16, 0x0627, product, 1]
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect()
            }
            (CFG_EV_BITS, Kind::Keyboard) => match self.subsel as u16 {
                EV_KEY => bitmap(&(1..=248).collect::<Vec<u16>>()),
                _ => Vec::new(),
            },
            (CFG_EV_BITS, Kind::Tablet) => match self.subsel as u16 {
                EV_KEY => bitmap(&[BTN_LEFT, BTN_RIGHT, BTN_MIDDLE]),
                EV_REL => bitmap(&[REL_WHEEL]),
                EV_ABS => bitmap(&[ABS_X, ABS_Y]),
                _ => Vec::new(),
            },
            (CFG_ABS_INFO, Kind::Tablet) if matches!(self.subsel as u16, ABS_X | ABS_Y) => {
                // min, max, fuzz, flat, res
                [0u32, ABS_MAX, 0, 0, 0]
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect()
            }
            _ => Vec::new(),
        }
    }
}

impl Device for Input {
    fn device_id(&self) -> u32 {
        DEVICE_ID
    }

    fn num_queues(&self) -> usize {
        2 // eventq, statusq
    }

    fn config_read(&self, off: u32, size: u32) -> u32 {
        // select, subsel, size, reserved[5], union u[128]
        let p = self.payload();
        let mut cfg = [0u8; 136];
        cfg[0] = self.select;
        cfg[1] = self.subsel;
        cfg[2] = p.len().min(128) as u8;
        let n = p.len().min(128);
        cfg[8..8 + n].copy_from_slice(&p[..n]);
        virtio::config_bytes(&cfg, off, size)
    }

    fn config_write(&mut self, off: u32, size: u32, v: u32) {
        for i in 0..size.min(4) {
            let b = (v >> (8 * i)) as u8;
            match off + i {
                0 => self.select = b,
                1 => self.subsel = b,
                _ => {}
            }
        }
    }

    fn notify(&mut self, q: usize, queues: &mut [Queue], ram: &mut [u8]) -> bool {
        if q == 0 {
            // New empty buffers: deliver what is waiting.
            return self.deliver(&mut queues[0], ram);
        }
        // Status queue (LED updates and the like): consume and ignore.
        let mut used = false;
        while let Some(chain) = queues[1].pop(ram) {
            queues[1].push_used(ram, chain.head, 0);
            used = true;
        }
        used
    }

    fn reset(&mut self) {
        self.select = 0;
        self.subsel = 0;
        self.pending.clear();
    }
}
