//! Anonymous pipes.

use super::vfs::{inode_any, Inode};
use crate::error::{Errno, KResult};
use crate::sync::{SpinLock, WaitQueue};
use abi::mode::S_IFIFO;
use alloc::collections::VecDeque;
use alloc::sync::Arc;

const CAPACITY: usize = 16 * 4096;

struct Shared {
    buf: SpinLock<PipeBuf>,
    readable: WaitQueue,
    writable: WaitQueue,
    ino: u32,
}

struct PipeBuf {
    data: VecDeque<u8>,
    readers: usize,
    writers: usize,
}

pub struct ReadEnd(Arc<Shared>);
pub struct WriteEnd(Arc<Shared>);

static NEXT_INO: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(1);

/// Creates a pipe and returns its (read, write) ends.
pub fn new() -> (Arc<ReadEnd>, Arc<WriteEnd>) {
    let s = Arc::new(Shared {
        buf: SpinLock::new(PipeBuf {
            data: VecDeque::new(),
            readers: 1,
            writers: 1,
        }),
        readable: WaitQueue::new(),
        writable: WaitQueue::new(),
        ino: NEXT_INO.fetch_add(1, core::sync::atomic::Ordering::Relaxed),
    });
    (Arc::new(ReadEnd(s.clone())), Arc::new(WriteEnd(s)))
}

fn stat(s: &Shared) -> abi::Stat {
    abi::Stat {
        mode: S_IFIFO | 0o600,
        ino: s.ino,
        nlink: 1,
        size: s.buf.lock().data.len() as u64,
        blksize: 4096,
        ..Default::default()
    }
}

impl Inode for ReadEnd {
    fn stat(&self) -> abi::Stat {
        stat(&self.0)
    }

    fn poll(&self) -> u16 {
        use abi::poll::*;
        let b = self.0.buf.lock();
        let mut r = 0;
        if !b.data.is_empty() {
            r |= POLLIN;
        }
        if b.writers == 0 {
            r |= POLLIN | POLLHUP;
        }
        r
    }

    fn read_at(&self, _: u64, buf: &mut [u8], flags: u32) -> KResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let s = &self.0;
        let mut result = Ok(0);
        let ok = s.readable.wait_until_or(
            || {
                let mut b = s.buf.lock();
                if !b.data.is_empty() {
                    let n = buf.len().min(b.data.len());
                    for (i, x) in b.data.drain(..n).enumerate() {
                        buf[i] = x;
                    }
                    result = Ok(n);
                    return true;
                }
                if b.writers == 0 {
                    result = Ok(0);
                    return true;
                }
                if flags & abi::fcntl::O_NONBLOCK != 0 {
                    result = Err(Errno::EAGAIN);
                    return true;
                }
                false
            },
            crate::proc::signal::has_pending,
        );
        if !ok {
            return Err(Errno::EINTR);
        }
        s.writable.wake_all();
        super::poll::notify();
        result
    }

    inode_any!();
}

impl Inode for WriteEnd {
    fn stat(&self) -> abi::Stat {
        stat(&self.0)
    }

    fn poll(&self) -> u16 {
        use abi::poll::*;
        let b = self.0.buf.lock();
        if b.readers == 0 {
            POLLOUT | POLLERR
        } else if b.data.len() < CAPACITY {
            POLLOUT
        } else {
            0
        }
    }

    fn write_at(&self, _: u64, buf: &[u8], flags: u32) -> KResult<usize> {
        let s = &self.0;
        let mut written = 0;
        while written < buf.len() {
            let mut err = None;
            let ok = s.writable.wait_until_or(
                || {
                    let mut b = s.buf.lock();
                    if b.readers == 0 {
                        err = Some(Errno::EPIPE);
                        return true;
                    }
                    let space = CAPACITY - b.data.len();
                    if space > 0 {
                        let n = space.min(buf.len() - written);
                        b.data.extend(&buf[written..written + n]);
                        written += n;
                        return true;
                    }
                    if flags & abi::fcntl::O_NONBLOCK != 0 {
                        err = Some(Errno::EAGAIN);
                        return true;
                    }
                    false
                },
                crate::proc::signal::has_pending,
            );
            s.readable.wake_all();
            super::poll::notify();
            if !ok {
                return if written > 0 {
                    Ok(written)
                } else {
                    Err(Errno::EINTR)
                };
            }
            if let Some(e) = err {
                if e == Errno::EPIPE {
                    let me = crate::proc::current();
                    crate::proc::signal::send(&me, abi::signal::SIGPIPE);
                }
                return if written > 0 { Ok(written) } else { Err(e) };
            }
        }
        Ok(written)
    }

    inode_any!();
}

impl Drop for ReadEnd {
    fn drop(&mut self) {
        self.0.buf.lock().readers -= 1;
        self.0.writable.wake_all();
        super::poll::notify();
    }
}

impl Drop for WriteEnd {
    fn drop(&mut self) {
        self.0.buf.lock().writers -= 1;
        self.0.readable.wake_all();
        super::poll::notify();
    }
}
