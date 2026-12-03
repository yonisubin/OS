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

/// The kernel's random generator: a ChaCha20 key with fast key erasure
/// (each request re-keys from the first output block), with timer
/// readings mixed into the key on every call. The initial key hashes a
/// burst of timer readings, whose low bits jitter with interrupts and
/// emulator scheduling. Writes to /dev/random are mixed in as well.
struct Rng {
    key: [u8; 32],
    seeded: bool,
}

static RNG: SpinLock<Rng> = SpinLock::new(Rng {
    key: [0; 32],
    seeded: false,
});

fn mix(rng: &mut Rng, data: &[u8]) {
    let mut h = crypto::sha2::Sha256::new();
    h.update(&rng.key);
    h.update(&crate::arch::riscv32::csr::time().to_le_bytes());
    h.update(data);
    rng.key = h.finish();
}

fn seed(rng: &mut Rng) {
    let mut h = crypto::sha2::Sha256::new();
    let mut last = 0u64;
    for i in 0..256u32 {
        let t = crate::arch::riscv32::csr::time();
        h.update(&t.wrapping_sub(last).to_le_bytes());
        h.update(&i.to_le_bytes());
        last = t;
        core::hint::spin_loop();
    }
    rng.key = h.finish();
    rng.seeded = true;
}

pub fn fill_random(buf: &mut [u8]) {
    let mut rng = RNG.lock();
    if !rng.seeded {
        seed(&mut rng);
    }
    mix(&mut rng, &[]);
    let nonce = [0u8; 12];
    let first = crypto::chacha20::block(&rng.key, 0, &nonce);
    let key = rng.key;
    rng.key.copy_from_slice(&first[..32]);
    drop(rng);
    buf.fill(0);
    crypto::chacha20::xor(&key, 1, &nonce, buf);
}

/// Mixes caller-supplied bytes into the generator (writes to /dev/random).
pub fn add_entropy(data: &[u8]) {
    let mut rng = RNG.lock();
    if !rng.seeded {
        seed(&mut rng);
    }
    mix(&mut rng, data);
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
        add_entropy(buf);
        Ok(buf.len())
    }
    inode_any!();
}
