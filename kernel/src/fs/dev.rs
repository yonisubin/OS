//! Character and block device drivers reachable through device nodes.

use super::vfs::{inode_any, Inode};
use crate::error::{Errno, KResult};
use crate::sync::SpinLock;
use abi::mode::*;
use alloc::sync::Arc;
use alloc::vec::Vec;

pub const fn mkdev(major: u32, minor: u32) -> u32 {
    (major << 8) | minor
}

pub const DEV_NULL: u32 = mkdev(1, 3);
pub const DEV_ZERO: u32 = mkdev(1, 5);
pub const DEV_RANDOM: u32 = mkdev(1, 8);
pub const DEV_URANDOM: u32 = mkdev(1, 9);
pub const DEV_FULL: u32 = mkdev(1, 7);
pub const DEV_TTY: u32 = mkdev(5, 0);
pub const DEV_CONSOLE: u32 = mkdev(5, 1);
pub const DEV_TTY0: u32 = mkdev(4, 0);
pub const DEV_PTMX: u32 = mkdev(5, 2);

static BLOCK_DEVICES: SpinLock<Vec<(u32, Arc<dyn Inode>)>> = SpinLock::new(Vec::new());

static CHAR_DEVICES: SpinLock<Vec<(u32, Arc<dyn Inode>)>> = SpinLock::new(Vec::new());
/// Device nodes added by drivers: (path below /dev, rdev).
static EXTRA_NODES: SpinLock<Vec<(alloc::string::String, u32)>> = SpinLock::new(Vec::new());

/// Registers a character device (e.g. the framebuffer) as `/dev/<path>`.
pub fn register_char(path: &str, rdev: u32, dev: Arc<dyn Inode>) {
    CHAR_DEVICES.lock().push((rdev, dev));
    EXTRA_NODES
        .lock()
        .push((alloc::string::String::from(path), rdev));
}

/// Driver-registered nodes (see `register_char`).
pub fn extra_nodes() -> Vec<(alloc::string::String, u32)> {
    EXTRA_NODES.lock().clone()
}

/// Registers a block device (e.g. a virtio disk) under `rdev`.
pub fn register_block(rdev: u32, dev: Arc<dyn Inode>) {
    BLOCK_DEVICES.lock().push((rdev, dev));
}

/// Driver object for the device number `rdev`.
pub fn open_device(rdev: u32) -> KResult<Arc<dyn Inode>> {
    Ok(match rdev {
        DEV_NULL => Arc::new(Null),
        DEV_ZERO => Arc::new(Zero),
        DEV_RANDOM | DEV_URANDOM => Arc::new(Random),
        DEV_FULL => Arc::new(Full),
        DEV_TTY | DEV_CONSOLE | DEV_TTY0 => crate::tty::console_tty(),
        DEV_PTMX => return super::pty::open_master(),
        _ if rdev >> 8 == super::pty::PTS_MAJOR => return super::pty::slave(rdev & 0xff),
        _ => {
            let found = BLOCK_DEVICES
                .lock()
                .iter()
                .find(|(r, _)| *r == rdev)
                .map(|(_, d)| d.clone());
            return found
                .or_else(|| {
                    CHAR_DEVICES
                        .lock()
                        .iter()
                        .find(|(r, _)| *r == rdev)
                        .map(|(_, d)| d.clone())
                })
                .ok_or(Errno::ENXIO);
        }
    })
}

/// Standard device nodes for /dev: (name, type, rdev, mode).
pub const NODES: &[(&str, u32, u32, u32)] = &[
    ("null", S_IFCHR, DEV_NULL, 0o666),
    ("zero", S_IFCHR, DEV_ZERO, 0o666),
    ("full", S_IFCHR, DEV_FULL, 0o666),
    ("random", S_IFCHR, DEV_RANDOM, 0o666),
    ("urandom", S_IFCHR, DEV_URANDOM, 0o666),
    ("tty", S_IFCHR, DEV_TTY, 0o666),
    ("console", S_IFCHR, DEV_CONSOLE, 0o620),
    ("tty0", S_IFCHR, DEV_TTY0, 0o620),
    ("ptmx", S_IFCHR, DEV_PTMX, 0o666),
];

fn chr_stat(rdev: u32, mode: u32) -> abi::Stat {
    abi::Stat {
        mode: S_IFCHR | mode,
        rdev,
        nlink: 1,
        blksize: 4096,
        ..Default::default()
    }
}

struct Null;

impl Inode for Null {
    fn stat(&self) -> abi::Stat {
        chr_stat(DEV_NULL, 0o666)
    }
    fn read_at(&self, _: u64, _: &mut [u8], _: u32) -> KResult<usize> {
        Ok(0)
    }
    fn write_at(&self, _: u64, buf: &[u8], _: u32) -> KResult<usize> {
        Ok(buf.len())
    }
    inode_any!();
}

struct Zero;

impl Inode for Zero {
    fn stat(&self) -> abi::Stat {
        chr_stat(DEV_ZERO, 0o666)
    }
    fn read_at(&self, _: u64, buf: &mut [u8], _: u32) -> KResult<usize> {
        buf.fill(0);
        Ok(buf.len())
    }
    fn write_at(&self, _: u64, buf: &[u8], _: u32) -> KResult<usize> {
        Ok(buf.len())
    }
    inode_any!();
}

struct Full;

impl Inode for Full {
    fn stat(&self) -> abi::Stat {
        chr_stat(DEV_FULL, 0o666)
    }
    fn read_at(&self, _: u64, buf: &mut [u8], _: u32) -> KResult<usize> {
        buf.fill(0);
        Ok(buf.len())
    }
    fn write_at(&self, _: u64, _: &[u8], _: u32) -> KResult<usize> {
        Err(Errno::ENOSPC)
    }
    inode_any!();
}

struct Random;

static RNG: SpinLock<u64> = SpinLock::new(0);

/// xorshift64*, reseeded with timer jitter on every call (not
/// cryptographically secure).
pub fn random_u64() -> u64 {
    let mut s = RNG.lock();
    let t = crate::arch::riscv32::csr::time();
    if *s == 0 {
        *s = t | 1;
    }
    let mut x = *s ^ t.rotate_left(29);
    if x == 0 {
        x = 0x9e37_79b9_7f4a_7c15;
    }
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *s = x;
    x.wrapping_mul(0x2545_f491_4f6c_dd1d)
}

pub fn fill_random(buf: &mut [u8]) {
    for chunk in buf.chunks_mut(8) {
        let r = random_u64().to_le_bytes();
        chunk.copy_from_slice(&r[..chunk.len()]);
    }
}

impl Inode for Random {
    fn stat(&self) -> abi::Stat {
        chr_stat(DEV_URANDOM, 0o666)
    }
    fn read_at(&self, _: u64, buf: &mut [u8], _: u32) -> KResult<usize> {
        fill_random(buf);
        Ok(buf.len())
    }
    fn write_at(&self, _: u64, buf: &[u8], _: u32) -> KResult<usize> {
        Ok(buf.len())
    }
    inode_any!();
}
