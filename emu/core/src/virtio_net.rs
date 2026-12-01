//! virtio-mmio network device (modern interface): queue 0 receives,
//! queue 1 transmits. Frames carry a 12-byte `virtio_net_hdr` in front.

use crate::bus::RAM_BASE;
use std::collections::VecDeque;

const HDR: usize = 12;
/// VIRTIO_NET_F_MAC.
const F_MAC: u32 = 1 << 5;
const QUEUE_MAX: u32 = 256;
/// Frames waiting for receive buffers before old ones are dropped.
const RX_BACKLOG: usize = 512;

/// A descriptor chain: (address, length, device-writable) segments.
type Chain = Vec<(u64, u32, bool)>;

#[derive(Default, Clone, Copy)]
struct Queue {
    num: u32,
    ready: u32,
    desc: u64,
    avail: u64,
    used: u64,
    last_avail: u16,
}

pub struct VirtioNet {
    pub mac: [u8; 6],
    status: u32,
    features_sel: u32,
    queue_sel: u32,
    queues: [Queue; 2],
    pub int_status: u32,
    /// The driver notified the transmit queue.
    pub tx_kick: bool,
    /// Frames sent by the guest.
    pub tx: VecDeque<Vec<u8>>,
    /// Frames waiting to be delivered to the guest.
    pub rx: VecDeque<Vec<u8>>,
}

fn off(a: u64, len: usize, ram: &[u8]) -> Option<usize> {
    let o = a.checked_sub(RAM_BASE as u64)? as usize;
    (o + len <= ram.len()).then_some(o)
}

fn r16(ram: &[u8], a: u64) -> Option<u16> {
    let o = off(a, 2, ram)?;
    Some(u16::from_le_bytes([ram[o], ram[o + 1]]))
}

fn r32(ram: &[u8], a: u64) -> Option<u32> {
    let o = off(a, 4, ram)?;
    Some(u32::from_le_bytes(ram[o..o + 4].try_into().ok()?))
}

fn r64(ram: &[u8], a: u64) -> Option<u64> {
    let o = off(a, 8, ram)?;
    Some(u64::from_le_bytes(ram[o..o + 8].try_into().ok()?))
}

fn w16(ram: &mut [u8], a: u64, v: u16) {
    if let Some(o) = off(a, 2, ram) {
        ram[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }
}

fn w32(ram: &mut [u8], a: u64, v: u32) {
    if let Some(o) = off(a, 4, ram) {
        ram[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
}

impl Queue {
    /// The next available descriptor chain: (head, [(addr, len, writable)]).
    fn pop(&mut self, ram: &[u8]) -> Option<(u16, Chain)> {
        if self.ready == 0 || self.num == 0 {
            return None;
        }
        let idx = r16(ram, self.avail + 2)?;
        if self.last_avail == idx {
            return None;
        }
        let n = self.num as u64;
        let head = r16(ram, self.avail + 4 + 2 * (self.last_avail as u64 % n))?;
        self.last_avail = self.last_avail.wrapping_add(1);
        let mut chain = Vec::new();
        let mut d = head as u64;
        for _ in 0..n {
            let base = self.desc + 16 * (d % n);
            let (addr, len, flags, next) = (
                r64(ram, base)?,
                r32(ram, base + 8)?,
                r16(ram, base + 12)?,
                r16(ram, base + 14)?,
            );
            chain.push((addr, len, flags & 2 != 0));
            if flags & 1 == 0 {
                break;
            }
            d = next as u64;
        }
        Some((head, chain))
    }

    fn push_used(&self, ram: &mut [u8], head: u16, len: u32) {
        let n = self.num as u64;
        let idx = r16(ram, self.used + 2).unwrap_or(0);
        let slot = self.used + 4 + 8 * (idx as u64 % n);
        w32(ram, slot, head as u32);
        w32(ram, slot + 4, len);
        w16(ram, self.used + 2, idx.wrapping_add(1));
    }
}

impl VirtioNet {
    pub fn new(mac: [u8; 6]) -> VirtioNet {
        VirtioNet {
            mac,
            status: 0,
            features_sel: 0,
            queue_sel: 0,
            queues: [Queue::default(); 2],
            int_status: 0,
            tx_kick: false,
            tx: VecDeque::new(),
            rx: VecDeque::new(),
        }
    }

    fn q(&mut self) -> &mut Queue {
        let i = (self.queue_sel as usize).min(1);
        &mut self.queues[i]
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x000 => 0x7472_6976,
            0x004 => 2,
            0x008 => 1, // network card
            0x00c => 0x554d_4551,
            0x010 => match self.features_sel {
                0 => F_MAC,
                1 => 1, // VIRTIO_F_VERSION_1
                _ => 0,
            },
            0x034 => {
                if self.queue_sel < 2 {
                    QUEUE_MAX
                } else {
                    0
                }
            }
            0x038 => self.q().num,
            0x044 => self.q().ready,
            0x060 => self.int_status,
            0x070 => self.status,
            0x0fc => 0,
            0x100..=0x107 => {
                // Configuration space: the MAC address, then status (link up).
                let mut cfg = [0u8; 12];
                cfg[..6].copy_from_slice(&self.mac);
                cfg[6] = 1;
                let o = (off - 0x100) as usize;
                u32::from_le_bytes([cfg[o], cfg[o + 1], cfg[o + 2], cfg[o + 3]])
            }
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, v: u32) {
        let set_lo = |x: &mut u64, v: u32| *x = (*x & !0xffff_ffff) | v as u64;
        let set_hi = |x: &mut u64, v: u32| *x = (*x & 0xffff_ffff) | (v as u64) << 32;
        match off {
            0x014 => self.features_sel = v,
            0x030 => self.queue_sel = v,
            0x038 => self.q().num = v.min(QUEUE_MAX),
            0x044 => self.q().ready = v,
            0x050 => {
                if v == 1 {
                    self.tx_kick = true;
                }
            }
            0x064 => self.int_status &= !v,
            0x070 => {
                self.status = v;
                if v == 0 {
                    self.queues = [Queue::default(); 2];
                    self.int_status = 0;
                    self.rx.clear();
                    self.tx.clear();
                }
            }
            0x080 => set_lo(&mut self.q().desc, v),
            0x084 => set_hi(&mut self.q().desc, v),
            0x090 => set_lo(&mut self.q().avail, v),
            0x094 => set_hi(&mut self.q().avail, v),
            0x0a0 => set_lo(&mut self.q().used, v),
            0x0a4 => set_hi(&mut self.q().used, v),
            _ => {}
        }
    }

    /// Whether the driver has set the device up.
    pub fn ready(&self) -> bool {
        self.status & 4 != 0 && self.queues[0].ready != 0
    }

    /// Collects frames the guest queued for transmission.
    pub fn process_tx(&mut self, ram: &mut [u8]) {
        self.tx_kick = false;
        let mut any = false;
        while let Some((head, chain)) = self.queues[1].pop(ram) {
            let mut frame = Vec::new();
            for (addr, len, _) in &chain {
                if let Some(o) = off(*addr, *len as usize, ram) {
                    frame.extend_from_slice(&ram[o..o + *len as usize]);
                }
            }
            if frame.len() > HDR {
                self.tx.push_back(frame.split_off(HDR));
            }
            self.queues[1].push_used(ram, head, 0);
            any = true;
        }
        if any {
            self.int_status |= 1;
        }
    }

    /// Delivers waiting frames into the guest's receive buffers.
    pub fn process_rx(&mut self, ram: &mut [u8]) {
        while self.rx.len() > RX_BACKLOG {
            self.rx.pop_front();
        }
        let mut any = false;
        while !self.rx.is_empty() {
            let Some((head, chain)) = self.queues[0].pop(ram) else {
                break;
            };
            let frame = self.rx.pop_front().unwrap();
            let mut data = vec![0u8; HDR];
            data.extend_from_slice(&frame);
            let mut pos = 0;
            for (addr, len, writable) in &chain {
                if !writable || pos >= data.len() {
                    continue;
                }
                let n = (*len as usize).min(data.len() - pos);
                if let Some(o) = off(*addr, n, ram) {
                    ram[o..o + n].copy_from_slice(&data[pos..pos + n]);
                    pos += n;
                }
            }
            self.queues[0].push_used(ram, head, pos as u32);
            any = true;
        }
        if any {
            self.int_status |= 1;
        }
    }
}
