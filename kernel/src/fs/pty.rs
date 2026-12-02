//! Pseudo-terminals: opening `/dev/ptmx` creates a master and a slave
//! `/dev/pts/N`. The slave is a full terminal (line discipline, job
//! control, window size); bytes written to the master are its keyboard
//! input, and what programs write to the slave is read from the master.

use super::vfs::{self, inode_any, Inode};
use crate::error::{Errno, KResult};
use crate::sync::{SpinLock, WaitQueue};
use crate::tty::{new_pty_slave, PtyOutput, Tty};
use abi::mode::S_IFCHR;
use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;

pub const PTS_MAJOR: u32 = 136;
const MAX_PTYS: usize = 64;

/// Open slaves by number.
static SLAVES: SpinLock<Vec<Option<Arc<Tty>>>> = SpinLock::new(Vec::new());

/// The slave terminal `/dev/pts/<n>`.
pub fn slave(n: u32) -> KResult<Arc<dyn Inode>> {
    SLAVES
        .lock()
        .get(n as usize)
        .and_then(|s| s.clone())
        .map(|t| t as Arc<dyn Inode>)
        .ok_or(Errno::ENXIO)
}

pub struct PtyMaster {
    n: u32,
    out: Arc<PtyOutput>,
    slave: Arc<Tty>,
}

/// Opens `/dev/ptmx`: a new master with its slave.
pub fn open_master() -> KResult<Arc<dyn Inode>> {
    let n = {
        let mut s = SLAVES.lock();
        let n = match s.iter().position(|x| x.is_none()) {
            Some(i) => i,
            None if s.len() < MAX_PTYS => {
                s.push(None);
                s.len() - 1
            }
            None => return Err(Errno::ENOSPC),
        };
        n as u32
    };
    let out = Arc::new(PtyOutput {
        buf: SpinLock::new(VecDeque::new()),
        readers: WaitQueue::new(),
    });
    let rdev = super::dev::mkdev(PTS_MAJOR, n);
    let slave = new_pty_slave(out.clone(), rdev);
    SLAVES.lock()[n as usize] = Some(slave.clone());
    // The node is created by the opener; /dev is a RAM file system.
    let (uid, gid) = {
        let t = crate::proc::sched::current();
        let i = t.inner.lock();
        (i.euid, i.egid)
    };
    if let Ok((dir, _)) = vfs::resolve("/dev/pts", true) {
        let _ = dir.unlink(&alloc::format!("{n}"));
        let _ = dir.create(&alloc::format!("{n}"), S_IFCHR | 0o620, rdev, uid, gid);
    }
    Ok(Arc::new(PtyMaster { n, out, slave }))
}

impl Inode for PtyMaster {
    fn stat(&self) -> abi::Stat {
        abi::Stat {
            mode: S_IFCHR | 0o666,
            rdev: super::dev::DEV_PTMX,
            nlink: 1,
            blksize: 1024,
            ..Default::default()
        }
    }

    /// Output of the programs on the slave.
    fn read_at(&self, _: u64, buf: &mut [u8], flags: u32) -> KResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut result = Ok(0);
        let ok = self.out.readers.wait_until_or(
            || {
                let mut b = self.out.buf.lock();
                if !b.is_empty() {
                    let n = buf.len().min(b.len());
                    for (i, x) in b.drain(..n).enumerate() {
                        buf[i] = x;
                    }
                    result = Ok(n);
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
        result
    }

    /// Keyboard input for the slave.
    fn write_at(&self, _: u64, buf: &[u8], _: u32) -> KResult<usize> {
        for &b in buf {
            self.slave.input(b);
        }
        Ok(buf.len())
    }

    fn poll(&self) -> u16 {
        use abi::poll::*;
        if self.out.buf.lock().is_empty() {
            POLLOUT
        } else {
            POLLIN | POLLOUT
        }
    }

    fn ioctl(&self, req: u32, arg: usize) -> KResult<usize> {
        use abi::ioctl::*;
        match req {
            TIOCGPTN => {
                crate::syscall::write_user(arg, &self.n)?;
                Ok(0)
            }
            TIOCSPTLCK => Ok(0),
            _ => self.slave.ioctl(req, arg),
        }
    }

    inode_any!();
}

impl Drop for PtyMaster {
    fn drop(&mut self) {
        if let Some(s) = SLAVES.lock().get_mut(self.n as usize) {
            *s = None;
        }
        if let Ok((dir, _)) = vfs::resolve("/dev/pts", true) {
            let _ = dir.unlink(&alloc::format!("{}", self.n));
        }
        self.slave.hangup();
    }
}
