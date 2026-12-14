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
const SYS_FILES: &[&str] = &[
    "cmdline", "kmsg", "loadavg", "meminfo", "mounts", "stat", "uptime", "version",
];

fn sys_file(name: &str) -> Option<String> {
    Some(match name {
        "cmdline" => format!("{}\n", crate::bootargs()),
        "meminfo" => {
            let total = crate::mm::frame::total_frames() * 4;
            let free = crate::mm::frame::free_frames() * 4;
            let (cached, dirty) = crate::fs::pagecache::stats();
            let (cached, dirty) = (cached * 4, dirty * 4);
            let avail = free + cached.saturating_sub(dirty);
            format!(
                "MemTotal:     {total:>8} kB\nMemFree:      {free:>8} kB\n\
                 MemAvailable: {avail:>8} kB\nBuffers:      {:>8} kB\n\
                 Cached:       {cached:>8} kB\nDirty:        {dirty:>8} kB\n\
                 SwapTotal:    {:>8} kB\nSwapFree:     {:>8} kB\n",
                0, 0, 0
            )
        }
        "kmsg" => String::from_utf8_lossy(&crate::console::log_contents()).into_owned(),
        "loadavg" => {
            let l = crate::timer::loadavg();
            let all = task::all();
            let running = crate::proc::sched::nr_running();
            let last = all.iter().map(|t| t.pid).max().unwrap_or(0);
            format!(
                "{}.{:02} {}.{:02} {}.{:02} {running}/{} {last}\n",
                l[0] / 100,
                l[0] % 100,
                l[1] / 100,
                l[1] % 100,
                l[2] / 100,
                l[2] % 100,
                all.len()
            )
        }
        "stat" => {
            let [u, s, i] = crate::timer::cpu_times();
            let boot = (crate::time::realtime_ns() - crate::timer::uptime_ns()) / 1_000_000_000;
            format!(
                "cpu  {u} 0 {s} {i} 0 0 0 0 0 0\ncpu0 {u} 0 {s} {i} 0 0 0 0 0 0\n\
                 ctxt {}\nbtime {boot}\nprocesses {}\nprocs_running {}\n",
                crate::proc::sched::context_switches(),
                crate::proc::task::created(),
                crate::proc::sched::nr_running()
            )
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
        if name == "net" {
            return Ok(Arc::new(NetDir));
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
        v.push(DirEntry {
            name: String::from("net"),
            ino: 10,
            kind: abi::dt::DIR,
        });
        let mut pids: Vec<Pid> = task::processes().iter().map(|t| t.pid).collect();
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

/// /proc/net: network state.
struct NetDir;

impl Inode for NetDir {
    fn stat(&self) -> abi::Stat {
        dir_stat(10)
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        if !crate::net::inet::PROC_FILES.contains(&name) {
            return Err(Errno::ENOENT);
        }
        Ok(Arc::new(ProcFile {
            kind: FileKind::Net(String::from(name)),
        }))
    }

    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        Ok(crate::net::inet::PROC_FILES
            .iter()
            .enumerate()
            .map(|(i, n)| DirEntry {
                name: String::from(*n),
                ino: 0x40 + i as u32,
                kind: abi::dt::REG,
            })
            .collect())
    }

    fn fs_id(&self) -> usize {
        FS_ID
    }

    inode_any!();
}

struct PidDir(Pid);

const PID_FILES: &[&str] = &["cmdline", "cwd", "fd", "stat", "status", "cwd_path", "task"];

impl Inode for PidDir {
    fn stat(&self) -> abi::Stat {
        dir_stat(0x10000 + self.0)
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        if !PID_FILES.contains(&name) {
            return Err(Errno::ENOENT);
        }
        match name {
            "fd" => return Ok(Arc::new(FdDir(self.0))),
            "task" => return Ok(Arc::new(TaskDir(self.0))),
            "cwd" => {
                let t = task::find(self.0).ok_or(Errno::ENOENT)?;
                let cwd = t.fs.lock().cwd.clone();
                return Ok(Arc::new(Link(0x30000 + self.0, cwd)));
            }
            _ => {}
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
                kind: match *n {
                    "fd" | "task" => abi::dt::DIR,
                    "cwd" => abi::dt::LNK,
                    _ => abi::dt::REG,
                },
            })
            .collect())
    }

    fn fs_id(&self) -> usize {
        FS_ID
    }

    inode_any!();
}

/// `/proc/PID/task`: one directory per thread.
struct TaskDir(Pid);

impl Inode for TaskDir {
    fn stat(&self) -> abi::Stat {
        dir_stat(0x40000 + self.0)
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        let tid: Pid = name.parse().map_err(|_| Errno::ENOENT)?;
        let t = task::find(tid).ok_or(Errno::ENOENT)?;
        if t.tgid != self.0 {
            return Err(Errno::ENOENT);
        }
        Ok(Arc::new(PidDir(tid)))
    }

    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        let t = task::find(self.0).ok_or(Errno::ENOENT)?;
        let mut tids: Vec<Pid> = t.group.live().iter().map(|t| t.pid).collect();
        tids.sort_unstable();
        Ok(tids
            .into_iter()
            .map(|tid| DirEntry {
                name: format!("{tid}"),
                ino: 0x10000 + tid,
                kind: abi::dt::DIR,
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
    Net(String),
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
        State::Dead => 'X',
    }
}

impl ProcFile {
    fn content(&self) -> KResult<String> {
        match &self.kind {
            FileKind::Sys(n) => sys_file(n).ok_or(Errno::ENOENT),
            FileKind::Net(n) => crate::net::inet::proc_file(n).ok_or(Errno::ENOENT),
            FileKind::Pid(pid, n) => {
                let t = task::find(*pid).ok_or(Errno::ENOENT)?;
                let name = t.name();
                let ppid = t.ppid();
                let i = t.inner.lock();
                let (mut st, pgid, sid, mut ut, mut stt, uid, nice) =
                    (i.state, i.pgid, i.sid, i.utime, i.stime, i.uid, i.nice);
                let (gid, euid, egid) = (i.gid, i.euid, i.egid);
                drop(i);
                // A process: the times of all its threads, and the state of
                // a running one when the leader thread has exited.
                let threads = t.nr_threads().max(1);
                if t.is_leader() {
                    for th in t.group.live().iter().filter(|th| th.pid != t.pid) {
                        let ti = th.inner.lock();
                        ut += ti.utime;
                        stt += ti.stime;
                        if st == State::Dead {
                            st = ti.state;
                        }
                    }
                }
                let rss = t.mm.lock().as_mut().map_or(0, |m| m.resident_pages());
                Ok(match n.as_str() {
                    // Rux32 layout: pid (comm) state ppid pgid sid utime stime
                    // nice start_tick rss_pages uid threads
                    "stat" => format!(
                        "{pid} ({name}) {} {ppid} {pgid} {sid} {ut} {stt} {nice} {} {rss} {uid} {threads}\n",
                        state_char(st),
                        t.start_tick
                    ),
                    "cmdline" => {
                        let mut c = t.cmdline.lock().clone();
                        if !c.is_empty() {
                            c.push('\0');
                        }
                        c
                    }
                    "status" => {
                        let mem = t.mm.lock().as_mut().map_or(0, |m| m.resident_pages() * 4);
                        let groups: Vec<String> = t
                            .inner
                            .lock()
                            .groups
                            .iter()
                            .map(|g| format!("{g}"))
                            .collect();
                        format!(
                            "Name:\t{name}\nState:\t{}\nPid:\t{pid}\nPPid:\t{ppid}\n\
                             Uid:\t{uid}\t{euid}\nGid:\t{gid}\t{egid}\nGroups:\t{}\n\
                             VmRSS:\t{mem} kB\nThreads:\t{threads}\n",
                            state_char(st),
                            groups.join(" ")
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

/// A symbolic link with fixed content.
struct Link(u32, String);

impl Inode for Link {
    fn stat(&self) -> abi::Stat {
        abi::Stat {
            dev: FS_ID as u32,
            ino: self.0,
            mode: S_IFLNK | 0o777,
            nlink: 1,
            size: self.1.len() as u64,
            ..Default::default()
        }
    }
    fn readlink(&self) -> KResult<String> {
        Ok(self.1.clone())
    }
    fn fs_id(&self) -> usize {
        FS_ID
    }
    inode_any!();
}

/// /proc/PID/fd: one link per open descriptor, pointing at its path.
struct FdDir(Pid);

impl FdDir {
    fn fds(&self) -> KResult<Vec<(i32, String)>> {
        let t = task::find(self.0).ok_or(Errno::ENOENT)?;
        let files = t.files.lock();
        Ok((0..crate::fs::file::MAX_FDS as i32)
            .filter_map(|fd| {
                files.get(fd).ok().map(|f| {
                    let p = if f.path.is_empty() {
                        let st = f.inode.stat();
                        match st.mode & S_IFMT {
                            S_IFIFO => format!("pipe:[{}]", st.ino),
                            S_IFSOCK => format!("socket:[{}]", st.ino),
                            _ => String::from("anon_inode"),
                        }
                    } else {
                        f.path.clone()
                    };
                    (fd, p)
                })
            })
            .collect())
    }
}

impl Inode for FdDir {
    fn stat(&self) -> abi::Stat {
        let mut s = dir_stat(0x40000 + self.0);
        s.mode = S_IFDIR | 0o500;
        // Owned by the process's user, so it can read its own links.
        if let Some(t) = task::find(self.0) {
            let i = t.inner.lock();
            s.uid = i.euid;
            s.gid = i.egid;
        }
        s
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        let fd: i32 = name.parse().map_err(|_| Errno::ENOENT)?;
        let (_, p) = self
            .fds()?
            .into_iter()
            .find(|(f, _)| *f == fd)
            .ok_or(Errno::ENOENT)?;
        Ok(Arc::new(Link(0x50000 + self.0 * 256 + fd as u32, p)))
    }

    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        Ok(self
            .fds()?
            .into_iter()
            .map(|(fd, _)| DirEntry {
                name: format!("{fd}"),
                ino: 0x50000 + self.0 * 256 + fd as u32,
                kind: abi::dt::LNK,
            })
            .collect())
    }

    fn fs_id(&self) -> usize {
        FS_ID
    }

    inode_any!();
}
