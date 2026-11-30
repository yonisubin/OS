//! virtio block device.

use crate::virtio::{self, Device, Queue};
use std::collections::BTreeSet;

#[derive(Default)]
pub struct Blk {
    pub disk: Vec<u8>,
    /// 512-byte sectors written since the last `take_dirty`.
    pub dirty: BTreeSet<u64>,
}

impl Blk {
    fn capacity(&self) -> u64 {
        self.disk.len() as u64 / 512
    }
}

impl Device for Blk {
    fn device_id(&self) -> u32 {
        if self.disk.is_empty() {
            0
        } else {
            2
        }
    }

    fn num_queues(&self) -> usize {
        1
    }

    fn config_read(&self, off: u32, size: u32) -> u32 {
        let mut cfg = [0u8; 24];
        cfg[0..8].copy_from_slice(&self.capacity().to_le_bytes());
        cfg[20..24].copy_from_slice(&512u32.to_le_bytes());
        virtio::config_bytes(&cfg, off, size)
    }

    fn notify(&mut self, q: usize, queues: &mut [Queue], ram: &mut [u8]) -> bool {
        let q = &mut queues[q];
        let mut used = false;
        while let Some(chain) = q.pop(ram) {
            let mut written = 0u32;
            let mut status = 0u8;
            let descs = &chain.descs;
            if descs.len() >= 2 {
                let haddr = descs[0].addr;
                let kind = virtio::r32(ram, haddr).unwrap_or(99);
                let sector = virtio::r64(ram, haddr + 8).unwrap_or(0);
                let mut pos = sector * 512;
                for d in &descs[1..descs.len() - 1] {
                    let l = d.len as usize;
                    let p = pos as usize;
                    if p + l > self.disk.len() {
                        status = 1;
                        break;
                    }
                    match kind {
                        0 => {
                            let Some(b) = virtio::bytes_mut(ram, d.addr, l) else {
                                status = 1;
                                break;
                            };
                            b.copy_from_slice(&self.disk[p..p + l]);
                            written += d.len;
                        }
                        1 => {
                            let Some(b) = virtio::bytes(ram, d.addr, l) else {
                                status = 1;
                                break;
                            };
                            self.disk[p..p + l].copy_from_slice(b);
                            for s in pos / 512..(pos + l as u64).div_ceil(512) {
                                self.dirty.insert(s);
                            }
                        }
                        4 => {}          // flush
                        _ => status = 2, // unsupported
                    }
                    pos += l as u64;
                }
                if let Some(b) = virtio::bytes_mut(ram, descs[descs.len() - 1].addr, 1) {
                    b[0] = status;
                }
                written += 1;
            }
            q.push_used(ram, chain.head, written);
            used = true;
        }
        used
    }
}
