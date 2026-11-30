//! Standard streams.

use crate::sys;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write};

pub const STDIN: i32 = 0;
pub const STDOUT: i32 = 1;
pub const STDERR: i32 = 2;

/// Writes all of `buf` to `fd`.
pub fn write_all(fd: i32, mut buf: &[u8]) -> sys::SysResult<()> {
    while !buf.is_empty() {
        match sys::write(fd, buf) {
            Ok(0) => return Err(sys::Errno(abi::errno::EIO)),
            Ok(n) => buf = &buf[n..],
            Err(sys::Errno(abi::errno::EINTR)) => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Reads until EOF.
pub fn read_to_end(fd: i32) -> sys::SysResult<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match sys::read(fd, &mut buf) {
            Ok(0) => return Ok(out),
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(sys::Errno(abi::errno::EINTR)) => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Unbuffered formatted write (one `write` call per formatted piece).
pub fn write_fmt(fd: i32, args: fmt::Arguments) {
    // Format into one buffer so a line goes out in a single write.
    let mut s = String::new();
    let _ = s.write_fmt(args);
    let _ = write_all(fd, s.as_bytes());
}

/// Output is unbuffered; kept for API symmetry.
pub fn flush() {}

/// Buffered line reader over a file descriptor.
pub struct LineReader {
    fd: i32,
    buf: Vec<u8>,
    eof: bool,
}

impl LineReader {
    pub fn new(fd: i32) -> Self {
        LineReader {
            fd,
            buf: Vec::new(),
            eof: false,
        }
    }

    /// Next line without the trailing newline; `None` at end of input.
    pub fn read_line(&mut self) -> sys::SysResult<Option<Vec<u8>>> {
        loop {
            if let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
                let mut line: Vec<u8> = self.buf.drain(..=i).collect();
                line.pop();
                return Ok(Some(line));
            }
            if self.eof {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(core::mem::take(&mut self.buf)));
            }
            let mut tmp = [0u8; 512];
            match sys::read(self.fd, &mut tmp) {
                Ok(0) => self.eof = true,
                Ok(n) => self.buf.extend_from_slice(&tmp[..n]),
                Err(sys::Errno(abi::errno::EINTR)) => return Err(sys::Errno(abi::errno::EINTR)),
                Err(e) => return Err(e),
            }
        }
    }
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => ($crate::io::write_fmt($crate::io::STDOUT, format_args!($($arg)*)));
}

#[macro_export]
macro_rules! println {
    () => ($crate::print!("\n"));
    ($($arg:tt)*) => ($crate::io::write_fmt($crate::io::STDOUT, format_args!("{}\n", format_args!($($arg)*))));
}

#[macro_export]
macro_rules! eprint {
    ($($arg:tt)*) => ($crate::io::write_fmt($crate::io::STDERR, format_args!($($arg)*)));
}

#[macro_export]
macro_rules! eprintln {
    () => ($crate::eprint!("\n"));
    ($($arg:tt)*) => ($crate::io::write_fmt($crate::io::STDERR, format_args!("{}\n", format_args!($($arg)*))));
}
