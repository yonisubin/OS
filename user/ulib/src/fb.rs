//! The framebuffer (`/dev/fb0`): mapped pixels, flushing and the hardware
//! cursor.

use crate::fs::File;
use crate::sys::{self, SysResult};
use abi::fb::*;
use abi::fcntl::{O_CLOEXEC, O_RDWR};
use abi::mman::*;

pub struct Framebuffer {
    file: File,
    pub info: FbInfo,
    pixels: *mut u32,
}

impl Framebuffer {
    /// Opens and maps `/dev/fb0`.
    pub fn open() -> SysResult<Framebuffer> {
        Self::open_path("/dev/fb0")
    }

    pub fn open_path(path: &str) -> SysResult<Framebuffer> {
        let file = File::open_with(path, O_RDWR | O_CLOEXEC, 0)?;
        let mut info = FbInfo::default();
        sys::ioctl(file.fd(), FBIO_GET_INFO, &mut info as *mut FbInfo as usize)?;
        let addr = sys::mmap(
            0,
            info.size as usize,
            PROT_READ | PROT_WRITE,
            MAP_SHARED,
            file.fd(),
            0,
        )?;
        Ok(Framebuffer {
            file,
            info,
            pixels: addr as *mut u32,
        })
    }

    pub fn width(&self) -> u32 {
        self.info.width
    }

    pub fn height(&self) -> u32 {
        self.info.height
    }

    /// The pixels, row-major (`stride / 4` pixels per row), `0x00RRGGBB`.
    pub fn pixels(&mut self) -> &mut [u32] {
        let n = (self.info.stride / 4 * self.info.height) as usize;
        // SAFETY: the mapping covers `info.size >= stride * height` bytes and
        // lives as long as `self`.
        unsafe { core::slice::from_raw_parts_mut(self.pixels, n) }
    }

    /// Shows a rectangle of the pixels on the screen.
    pub fn flush(&self, x: u32, y: u32, w: u32, h: u32) -> SysResult<()> {
        let r = FbRect { x, y, w, h };
        sys::ioctl(self.file.fd(), FBIO_FLUSH, &r as *const FbRect as usize).map(|_| ())
    }

    pub fn flush_all(&self) -> SysResult<()> {
        self.flush(0, 0, self.info.width, self.info.height)
    }

    /// Sets the hardware cursor (`0xAARRGGBB` pixels, at most 64x64);
    /// an empty image hides it.
    pub fn set_cursor(
        &self,
        pixels: &[u32],
        w: u32,
        h: u32,
        hot_x: u32,
        hot_y: u32,
    ) -> SysResult<()> {
        let c = FbCursorImage {
            width: w,
            height: h,
            hot_x,
            hot_y,
            pixels: pixels.as_ptr() as usize,
        };
        sys::ioctl(self.file.fd(), FBIO_CURSOR_IMAGE, &c as *const _ as usize).map(|_| ())
    }

    pub fn move_cursor(&self, x: u32, y: u32) -> SysResult<()> {
        let p = FbPoint { x, y };
        sys::ioctl(self.file.fd(), FBIO_CURSOR_MOVE, &p as *const _ as usize).map(|_| ())
    }
}

impl Drop for Framebuffer {
    fn drop(&mut self) {
        let _ = sys::munmap(self.pixels as usize, self.info.size as usize);
    }
}
