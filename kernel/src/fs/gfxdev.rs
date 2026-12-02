//! Graphics device files: `/dev/fb0` (the virtio GPU framebuffer) and
//! `/dev/input/eventN` (virtio input devices).

use super::vfs::{inode_any, Inode};
use crate::drivers::virtio::gpu::Gpu;
use crate::drivers::virtio::input::InputDevice;
use crate::error::{Errno, KResult};
use crate::mm::shared::SharedPages;
use crate::syscall::{copy_in, copy_out, read_user, write_user};
use abi::fb::*;
use abi::input::InputEvent;
use abi::mode::S_IFCHR;
use alloc::sync::Arc;

pub const FB_MAJOR: u32 = 29;
pub const INPUT_MAJOR: u32 = 13;
/// Minor number of event0 (as on Linux).
pub const EVENT_MINOR_BASE: u32 = 64;

fn chr_stat(rdev: u32, size: u64) -> abi::Stat {
    abi::Stat {
        mode: S_IFCHR | 0o666,
        rdev,
        nlink: 1,
        blksize: 4096,
        size,
        ..Default::default()
    }
}

pub struct FbDevice(pub Arc<Gpu>);

impl Inode for FbDevice {
    fn stat(&self) -> abi::Stat {
        chr_stat(super::dev::mkdev(FB_MAJOR, 0), self.0.info.size as u64)
    }

    fn seekable(&self) -> bool {
        true
    }

    fn read_at(&self, off: u64, buf: &mut [u8], _: u32) -> KResult<usize> {
        Ok(self.0.fb.read(off as usize, buf))
    }

    /// Writes pixels and shows the rows they touch.
    fn write_at(&self, off: u64, buf: &[u8], _: u32) -> KResult<usize> {
        let info = self.0.info;
        let end = (info.stride * info.height) as u64;
        if off >= end {
            return Err(Errno::ENOSPC);
        }
        let n = self
            .0
            .fb
            .write(off as usize, &buf[..buf.len().min((end - off) as usize)]);
        if n > 0 {
            let y0 = off as u32 / info.stride;
            let y1 = (off as u32 + n as u32 - 1) / info.stride;
            self.0.flush(FbRect {
                x: 0,
                y: y0,
                w: info.width,
                h: y1 - y0 + 1,
            });
        }
        Ok(n)
    }

    fn ioctl(&self, req: u32, arg: usize) -> KResult<usize> {
        match req {
            FBIO_GET_INFO => write_user(arg, &self.0.info)?,
            FBIO_FLUSH => {
                let r: FbRect = read_user(arg)?;
                self.0.flush(r);
            }
            FBIO_CURSOR_IMAGE => {
                let c: FbCursorImage = read_user(arg)?;
                if c.width > CURSOR_MAX || c.height > CURSOR_MAX {
                    return Err(Errno::EINVAL);
                }
                let n = (c.width * c.height) as usize;
                let bytes = if n > 0 {
                    copy_in(c.pixels, n * 4)?
                } else {
                    alloc::vec::Vec::new()
                };
                let px: alloc::vec::Vec<u32> = bytes
                    .chunks_exact(4)
                    .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .collect();
                self.0
                    .set_cursor(&px, c.width, c.height, (c.hot_x, c.hot_y), (0, 0));
            }
            FBIO_CURSOR_MOVE => {
                let p: FbPoint = read_user(arg)?;
                self.0.move_cursor((p.x, p.y));
            }
            _ => return Err(Errno::ENOTTY),
        }
        Ok(0)
    }

    fn mmap_pages(&self) -> KResult<Arc<SharedPages>> {
        Ok(self.0.fb.clone())
    }

    inode_any!();
}

pub struct EventDevice {
    pub dev: Arc<InputDevice>,
    pub minor: u32,
}

const EVENT_SIZE: usize = core::mem::size_of::<InputEvent>();

impl Inode for EventDevice {
    fn stat(&self) -> abi::Stat {
        chr_stat(super::dev::mkdev(INPUT_MAJOR, self.minor), 0)
    }

    fn read_at(&self, _: u64, buf: &mut [u8], flags: u32) -> KResult<usize> {
        let max = buf.len() / EVENT_SIZE;
        if max == 0 {
            return Err(Errno::EINVAL);
        }
        if !self.dev.has_events() {
            if flags & abi::fcntl::O_NONBLOCK != 0 {
                return Err(Errno::EAGAIN);
            }
            let d = &self.dev;
            if !d
                .readers
                .wait_until_or(|| d.has_events(), crate::proc::signal::has_pending)
            {
                return Err(Errno::EINTR);
            }
        }
        let evs = self.dev.take(max);
        for (i, e) in evs.iter().enumerate() {
            // SAFETY: InputEvent is plain old data.
            let b = unsafe {
                core::slice::from_raw_parts(e as *const InputEvent as *const u8, EVENT_SIZE)
            };
            buf[i * EVENT_SIZE..(i + 1) * EVENT_SIZE].copy_from_slice(b);
        }
        Ok(evs.len() * EVENT_SIZE)
    }

    fn write_at(&self, _: u64, buf: &[u8], _: u32) -> KResult<usize> {
        Ok(buf.len()) // events written to the device (LEDs) are ignored
    }

    fn poll(&self) -> u16 {
        if self.dev.has_events() {
            abi::poll::POLLIN | abi::poll::POLLOUT
        } else {
            abi::poll::POLLOUT
        }
    }

    fn ioctl(&self, req: u32, arg: usize) -> KResult<usize> {
        use abi::input::*;
        if req & 0xc000_ffff == eviocgname(0) {
            let len = ((req >> 16) & 0x3fff) as usize;
            let mut name = alloc::vec::Vec::from(self.dev.name.as_bytes());
            name.push(0);
            name.truncate(len);
            copy_out(arg, &name)?;
            return Ok(name.len());
        }
        for axis in 0..2 {
            if req == eviocgabs(axis) {
                let info = self.dev.abs[axis as usize].ok_or(Errno::EINVAL)?;
                write_user(arg, &info)?;
                return Ok(0);
            }
        }
        Err(Errno::ENOTTY)
    }

    inode_any!();
}
