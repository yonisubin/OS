//! /proc: process and system information generated on demand.

use super::vfs::{inode_any, DirEntry, Inode};
use crate::error::{Errno, KResult};
use crate::proc::task::{self, Pid, State};
use abi::mode::*;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

const FS_ID: usize = 0x2000;

pub struct ProcRoot;

pub fn new_root() -> Arc<ProcRoot> {
    Arc::new(ProcRoot)
}

fn dir_stat(ino: u32) -> abi::Stat {
    abi::Stat {
        dev: FS_ID as u32,
        ino,
        mode: S_IFDIR | 0o555,
        nlink: 2,
        blksize: 1024,
        ..Default::default()
    }
}

/// System-wide files.
const SYS_FILES: &[&str] = &["cmdline", "meminfo", "mounts", "uptime", "version"];

fn sys_file(name: &str) -> Option<String> {
    Some(match name {
        "cmdline" => format!("{}\n", crate::bootargs()),
        "meminfo" => {
            let total = crate::mm::frame::total_frames() * 4;
            let free = crate::mm::frame::free_frames() * 4;
            format!("MemTotal: {total:>8} kB\nMemFree:  {free:>8} kB\n")
        }
        "mounts" => {
            let mut s = String::new();
            for (src, path, ty) in super::vfs::mounts() {
                s.push_str(&format!("{src} {path} {ty} rw 0 0\n"));
            }
            s
        }
        "uptime" => {
            let ns = crate::timer::uptime_ns();
            format!("{}.{:02}\n", ns / 1_000_000_000, ns / 10_000_000 % 100)
        }
        "version" => format!("Rux32 version {} (riscv32)\n", env!("CARGO_PKG_VERSION")),
        _ => return None,
    })
}

impl Inode for ProcRoot {
    fn stat(&self) -> abi::Stat {
        dir_stat(1)
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        if name == "self" {
            let pid = crate::proc::current().pid;
            return Ok(Arc::new(SelfLink(pid)));
        }
        if SYS_FILES.contains(&name) {
            return Ok(Arc::new(ProcFile {
                kind: FileKind::Sys(String::from(name)),
            }));
        }
        let pid: Pid = name.parse().map_err(|_| Errno::ENOENT)?;
        task::find(pid).ok_or(Errno::ENOENT)?;
        Ok(Arc::new(PidDir(pid)))
    }

    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        let mut v: Vec<DirEntry> = SYS_FILES
            .iter()
            .enumerate()
            .map(|(i, n)| DirEntry {
                name: String::from(*n),
                ino: 2 + i as u32,
                kind: abi::dt::REG,
            })
            .collect();
        v.push(DirEntry {
            name: String::from("self"),
            ino: 9,
            kind: abi::dt::LNK,
        });
        let mut pids: Vec<Pid> = task::all().iter().map(|t| t.pid).collect();
        pids.sort_unstable();
        for p in pids {
            v.push(DirEntry {
                name: format!("{p}"),
                ino: 0x10000 + p,
                kind: abi::dt::DIR,
            });
        }
        Ok(v)
    }

    fn fs_id(&self) -> usize {
        FS_ID
    }

    inode_any!();
}

struct SelfLink(Pid);

impl Inode for SelfLink {
    fn stat(&self) -> abi::Stat {
        abi::Stat {
            dev: FS_ID as u32,
            ino: 9,
            mode: S_IFLNK | 0o777,
            nlink: 1,
            ..Default::default()
        }
    }
    fn readlink(&self) -> KResult<String> {
        Ok(format!("{}", self.0))
    }
    fn fs_id(&self) -> usize {
        FS_ID
    }
    inode_any!();
}

struct PidDir(Pid);

const PID_FILES: &[&str] = &["stat", "status", "cwd_path"];

impl Inode for PidDir {
    fn stat(&self) -> abi::Stat {
        dir_stat(0x10000 + self.0)
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        if !PID_FILES.contains(&name) {
            return Err(Errno::ENOENT);
        }
        Ok(Arc::new(ProcFile {
            kind: FileKind::Pid(self.0, String::from(name)),
        }))
    }

    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        Ok(PID_FILES
            .iter()
            .enumerate()
            .map(|(i, n)| DirEntry {
                name: String::from(*n),
                ino: 0x20000 + self.0 * 8 + i as u32,
                kind: abi::dt::REG,
            })
            .collect())
    }

    fn fs_id(&self) -> usize {
        FS_ID
    }

    inode_any!();
}

enum FileKind {
    Sys(String),
    Pid(Pid, String),
}

struct ProcFile {
    kind: FileKind,
}

fn state_char(s: State) -> char {
    match s {
        State::Runnable => 'R',
        State::Sleeping => 'S',
        State::Stopped => 'T',
        State::Zombie => 'Z',
    }
}

impl ProcFile {
    fn content(&self) -> KResult<String> {
        match &self.kind {
            FileKind::Sys(n) => sys_file(n).ok_or(Errno::ENOENT),
            FileKind::Pid(pid, n) => {
                let t = task::find(*pid).ok_or(Errno::ENOENT)?;
                let name = t.name();
                let ppid = t.ppid();
                let i = t.inner.lock();
                let (st, pgid, sid, ut, stt, uid) =
                    (i.state, i.pgid, i.sid, i.utime, i.stime, i.uid);
                drop(i);
                Ok(match n.as_str() {
                    "stat" => format!(
                        "{pid} ({name}) {} {ppid} {pgid} {sid} {ut} {stt}\n",
                        state_char(st)
                    ),
                    "status" => {
                        let mem = t.mm.lock().as_mut().map_or(0, |m| m.resident_pages() * 4);
                        format!(
                            "Name:\t{name}\nState:\t{}\nPid:\t{pid}\nPPid:\t{ppid}\nUid:\t{uid}\nVmRSS:\t{mem} kB\n",
                            state_char(st)
                        )
                    }
                    "cwd_path" => format!("{}\n", t.fs.lock().cwd),
                    _ => return Err(Errno::ENOENT),
                })
            }
        }
    }
}

impl Inode for ProcFile {
    fn stat(&self) -> abi::Stat {
        abi::Stat {
            dev: FS_ID as u32,
            mode: S_IFREG | 0o444,
            nlink: 1,
            size: self.content().map_or(0, |c| c.len() as u64),
            blksize: 1024,
            ..Default::default()
        }
    }

    fn read_at(&self, off: u64, buf: &mut [u8], _: u32) -> KResult<usize> {
        let c = self.content()?;
        let b = c.as_bytes();
        let off = off as usize;
        if off >= b.len() {
            return Ok(0);
        }
        let n = buf.len().min(b.len() - off);
        buf[..n].copy_from_slice(&b[off..off + n]);
        Ok(n)
    }

    fn fs_id(&self) -> usize {
        FS_ID
    }

    inode_any!();
}
