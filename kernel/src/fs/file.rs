//! Open files and file descriptor tables.

use super::vfs::Inode;
use crate::error::{Errno, KResult};
use crate::sync::SpinLock;
use abi::fcntl::*;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

/// An open file description (shared by `dup` and `fork`).
pub struct File {
    pub inode: Arc<dyn Inode>,
    pub offset: SpinLock<u64>,
    pub flags: AtomicU32,
    pub path: String,
}

impl File {
    pub fn new(inode: Arc<dyn Inode>, flags: u32, path: &str) -> Arc<File> {
        Arc::new(File {
            inode,
            offset: SpinLock::new(0),
            flags: AtomicU32::new(flags & !O_CLOEXEC),
            path: String::from(path),
        })
    }

    pub fn flags(&self) -> u32 {
        self.flags.load(Ordering::Relaxed)
    }

    pub fn readable(&self) -> bool {
        self.flags() & O_ACCMODE != O_WRONLY
    }

    pub fn writable(&self) -> bool {
        self.flags() & O_ACCMODE != O_RDONLY
    }

    pub fn read(&self, buf: &mut [u8]) -> KResult<usize> {
        if !self.readable() {
            return Err(Errno::EBADF);
        }
        if self.inode.seekable() {
            let off = *self.offset.lock();
            let n = self.inode.read_at(off, buf, self.flags())?;
            *self.offset.lock() = off + n as u64;
            Ok(n)
        } else {
            self.inode.read_at(0, buf, self.flags())
        }
    }

    pub fn write(&self, buf: &[u8]) -> KResult<usize> {
        if !self.writable() {
            return Err(Errno::EBADF);
        }
        if self.inode.seekable() {
            let off = if self.flags() & O_APPEND != 0 {
                self.inode.stat().size
            } else {
                *self.offset.lock()
            };
            let n = self.inode.write_at(off, buf, self.flags())?;
            *self.offset.lock() = off + n as u64;
            Ok(n)
        } else {
            self.inode.write_at(0, buf, self.flags())
        }
    }
}

pub const MAX_FDS: usize = 256;

#[derive(Clone, Default)]
pub struct FdTable {
    fds: Vec<Option<(Arc<File>, bool)>>,
}

impl FdTable {
    pub fn new() -> Self {
        FdTable { fds: Vec::new() }
    }

    pub fn get(&self, fd: i32) -> KResult<Arc<File>> {
        if fd < 0 {
            return Err(Errno::EBADF);
        }
        self.fds
            .get(fd as usize)
            .and_then(|e| e.as_ref())
            .map(|(f, _)| f.clone())
            .ok_or(Errno::EBADF)
    }

    /// Installs `file` at the lowest free descriptor `>= min`.
    pub fn insert_from(&mut self, min: usize, file: Arc<File>, cloexec: bool) -> KResult<i32> {
        let mut i = min;
        while i < self.fds.len() && self.fds[i].is_some() {
            i += 1;
        }
        if i >= MAX_FDS {
            return Err(Errno::EMFILE);
        }
        if i >= self.fds.len() {
            self.fds.resize(i + 1, None);
        }
        self.fds[i] = Some((file, cloexec));
        Ok(i as i32)
    }

    pub fn insert(&mut self, file: Arc<File>, cloexec: bool) -> KResult<i32> {
        self.insert_from(0, file, cloexec)
    }

    /// Installs `file` exactly at `fd`, closing what was there.
    pub fn insert_at(&mut self, fd: i32, file: Arc<File>, cloexec: bool) -> KResult<()> {
        if fd < 0 || fd as usize >= MAX_FDS {
            return Err(Errno::EBADF);
        }
        let i = fd as usize;
        if i >= self.fds.len() {
            self.fds.resize(i + 1, None);
        }
        self.fds[i] = Some((file, cloexec));
        Ok(())
    }

    pub fn close(&mut self, fd: i32) -> KResult<Arc<File>> {
        if fd < 0 {
            return Err(Errno::EBADF);
        }
        self.fds
            .get_mut(fd as usize)
            .and_then(|e| e.take())
            .map(|(f, _)| f)
            .ok_or(Errno::EBADF)
    }

    pub fn cloexec(&self, fd: i32) -> KResult<bool> {
        self.fds
            .get(fd as usize)
            .and_then(|e| e.as_ref())
            .map(|(_, c)| *c)
            .ok_or(Errno::EBADF)
    }

    pub fn set_cloexec(&mut self, fd: i32, on: bool) -> KResult<()> {
        match self.fds.get_mut(fd as usize).and_then(|e| e.as_mut()) {
            Some(e) => {
                e.1 = on;
                Ok(())
            }
            None => Err(Errno::EBADF),
        }
    }

    /// Closes descriptors marked close-on-exec.
    pub fn close_on_exec(&mut self) {
        for e in self.fds.iter_mut() {
            if e.as_ref().is_some_and(|(_, c)| *c) {
                *e = None;
            }
        }
    }

    pub fn clear(&mut self) {
        self.fds.clear();
    }

    pub fn open_fds(&self) -> impl Iterator<Item = (i32, &Arc<File>)> {
        self.fds
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.as_ref().map(|(f, _)| (i as i32, f)))
    }
}
