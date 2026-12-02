//! Input devices (`/dev/input/event*`): keyboards and pointers.

use crate::fs::File;
use crate::sys::{self, SysResult};
use abi::fcntl::{O_CLOEXEC, O_NONBLOCK, O_RDONLY};
use abi::input::*;
use alloc::string::String;
use alloc::vec::Vec;

pub struct InputDevice {
    pub file: File,
    pub name: String,
    /// Range of the X and Y axes for absolute pointers (tablets, touch).
    pub abs: Option<(AbsInfo, AbsInfo)>,
}

impl InputDevice {
    pub fn open(path: &str) -> SysResult<InputDevice> {
        let file = File::open_with(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC, 0)?;
        let mut name = [0u8; 64];
        let n = sys::ioctl(file.fd(), eviocgname(64), name.as_mut_ptr() as usize).unwrap_or(0);
        let name = String::from_utf8_lossy(&name[..n])
            .trim_end_matches('\0')
            .into();
        let mut x = AbsInfo::default();
        let mut y = AbsInfo::default();
        let abs = (sys::ioctl(
            file.fd(),
            eviocgabs(ABS_X as u32),
            &mut x as *mut _ as usize,
        )
        .is_ok()
            && sys::ioctl(
                file.fd(),
                eviocgabs(ABS_Y as u32),
                &mut y as *mut _ as usize,
            )
            .is_ok())
        .then_some((x, y));
        Ok(InputDevice { file, name, abs })
    }

    /// Opens every `/dev/input/event*` device.
    pub fn open_all() -> Vec<InputDevice> {
        let mut v = Vec::new();
        for i in 0..16 {
            match InputDevice::open(&alloc::format!("/dev/input/event{i}")) {
                Ok(d) => v.push(d),
                Err(_) => break,
            }
        }
        v
    }

    /// Reads the events available now (never blocks).
    pub fn read_events(&self) -> SysResult<Vec<InputEvent>> {
        let mut buf = [InputEvent::default(); 32];
        let mut out = Vec::new();
        loop {
            // SAFETY: viewing an array of plain-old-data events as bytes.
            let bytes = unsafe {
                core::slice::from_raw_parts_mut(
                    buf.as_mut_ptr() as *mut u8,
                    core::mem::size_of_val(&buf),
                )
            };
            match sys::read(self.file.fd(), bytes) {
                Ok(n) => {
                    let k = n / core::mem::size_of::<InputEvent>();
                    out.extend_from_slice(&buf[..k]);
                    if k < buf.len() {
                        return Ok(out);
                    }
                }
                Err(e) if e.0 == abi::errno::EAGAIN => return Ok(out),
                Err(e) => return Err(e),
            }
        }
    }
}
