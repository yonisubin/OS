//! The page cache: file pages in memory, shared by `read`, `write` and
//! `mmap`.
//!
//! Each cached file has a `FileCache` (found by file system id and inode
//! number) holding one frame reference per cached page. Mappings take
//! more references to the same frames, so a page stays valid while it is
//! mapped even after it leaves the cache.
//!
//! - ext2 reads always go through the cache; other file systems use it
//!   for files that are mapped (and then keep it coherent with `read` and
//!   `write`).
//! - `write` goes to the file system first (write-through) and updates
//!   cached pages.
//! - Pages written through shared mappings are written back by `msync`,
//!   `fsync`, `sync`, `munmap`, the 5-second flush thread and unmount.
//!   While a page is mapped by a shared writable mapping it is written
//!   back every time (there is no hardware dirty bit to consult); once
//!   unmapped it is marked dirty.
//! - Clean pages that nothing maps are dropped when memory runs low.
//!
//! Filling a page reads the file system, which can sleep, so it never
//! happens with an address space locked: a fault on a missing page asks
//! its caller (with the lock released) to `fill_pending` and retry.

use super::vfs::Inode;
use crate::error::{Errno, KResult};
use crate::mm::{frame, phys_to_virt, PAGE_SIZE};
use crate::sync::SpinLock;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

struct CachedPage {
    pa: usize,
    dirty: bool,
}

pub struct FileCache {
    inode: Arc<dyn Inode>,
    pages: SpinLock<BTreeMap<usize, CachedPage>>,
    /// File size as last seen (faults must not ask the file system);
    /// sizes are at most 4 GiB.
    size: AtomicUsize,
    /// Set once the file has been mapped shared and writable.
    shared_writable: AtomicBool,
}

static CACHES: SpinLock<BTreeMap<(usize, u64), Arc<FileCache>>> = SpinLock::new(BTreeMap::new());
/// Pages held by all caches.
static CACHED: AtomicUsize = AtomicUsize::new(0);

fn clamp(size: u64) -> usize {
    size.min(usize::MAX as u64) as usize
}

fn key(inode: &dyn Inode) -> Option<(usize, u64)> {
    inode.cache_key().map(|ino| (inode.fs_id(), ino))
}

/// The cache of `inode`, created if needed (`None` for objects that are
/// not regular files).
pub fn get(inode: &Arc<dyn Inode>) -> Option<Arc<FileCache>> {
    let k = key(&**inode)?;
    if let Some(c) = CACHES.lock().get(&k) {
        return Some(c.clone());
    }
    let size = inode.stat().size;
    let mut caches = CACHES.lock();
    Some(
        caches
            .entry(k)
            .or_insert_with(|| {
                Arc::new(FileCache {
                    inode: inode.clone(),
                    pages: SpinLock::new(BTreeMap::new()),
                    size: AtomicUsize::new(clamp(size)),
                    shared_writable: AtomicBool::new(false),
                })
            })
            .clone(),
    )
}

/// The cache of `inode` if it has one.
pub fn lookup(inode: &dyn Inode) -> Option<Arc<FileCache>> {
    let k = key(inode)?;
    CACHES.lock().get(&k).cloned()
}

/// `read` of a regular file: through the cache when the file system wants
/// it or the file already has a cache.
pub fn read(inode: &Arc<dyn Inode>, off: u64, buf: &mut [u8], flags: u32) -> KResult<usize> {
    let cache = if inode.cache_reads() {
        get(inode)
    } else {
        lookup(&**inode)
    };
    match cache {
        Some(c) => c.read(off, buf),
        None => inode.read_at(off, buf, flags),
    }
}

/// `write` of a regular file: to the file system, then into cached pages.
pub fn write(inode: &Arc<dyn Inode>, off: u64, data: &[u8], flags: u32) -> KResult<usize> {
    let n = inode.write_at(off, data, flags)?;
    if let Some(c) = lookup(&**inode) {
        c.update(off, &data[..n]);
    }
    Ok(n)
}

/// After a file was truncated to `len`.
pub fn truncated(inode: &dyn Inode, len: u64) {
    if let Some(c) = lookup(inode) {
        c.truncate(len);
    }
}

/// A page a fault found missing, to be filled with no locks held.
static PENDING: SpinLock<Option<(usize, Arc<FileCache>, usize)>> = SpinLock::new(None);

fn current_id() -> usize {
    crate::proc::sched::try_current().map_or(0, |t| t.pid as usize)
}

/// Fills the page a fault of the current task found missing. Returns
/// false if there was none.
pub fn fill_pending() -> KResult<bool> {
    let me = current_id();
    let p = {
        let mut g = PENDING.lock();
        match g.as_ref() {
            Some((who, _, _)) if *who == me => g.take(),
            _ => None,
        }
    };
    match p {
        Some((_, cache, idx)) => cache.fill(idx).map(|_| true),
        None => Ok(false),
    }
}

impl FileCache {
    pub fn size(&self) -> u64 {
        self.size.load(Ordering::Relaxed) as u64
    }

    pub fn set_shared_writable(&self) {
        self.shared_writable.store(true, Ordering::Relaxed);
    }

    /// The frame of page `idx` if cached. A miss is recorded for
    /// `fill_pending` (the caller holds locks and must not sleep).
    pub fn page_or_request(self: &Arc<Self>, idx: usize) -> Option<usize> {
        if let Some(p) = self.pages.lock().get(&idx) {
            return Some(p.pa);
        }
        *PENDING.lock() = Some((current_id(), self.clone(), idx));
        None
    }

    /// The frame of page `idx`, reading it from the file if needed.
    pub fn fill(&self, idx: usize) -> KResult<usize> {
        if let Some(p) = self.pages.lock().get(&idx) {
            return Ok(p.pa);
        }
        if frame::free_frames() < 2 * frame::USER_RESERVE_FRAMES {
            shrink(64);
        }
        let pa = frame::alloc_user_page().ok_or(Errno::ENOMEM)?;
        // SAFETY: a fresh frame reachable through the direct map.
        let page =
            unsafe { core::slice::from_raw_parts_mut(phys_to_virt(pa) as *mut u8, PAGE_SIZE) };
        page.fill(0);
        let off = (idx * PAGE_SIZE) as u64;
        if off < self.size() {
            let mut done = 0;
            while done < PAGE_SIZE {
                match self.inode.read_at(off + done as u64, &mut page[done..], 0) {
                    Ok(0) => break,
                    Ok(n) => done += n,
                    Err(e) => {
                        frame::free_page(pa);
                        return Err(e);
                    }
                }
            }
        }
        let mut pages = self.pages.lock();
        if let Some(p) = pages.get(&idx) {
            // Someone else filled it meanwhile.
            let have = p.pa;
            drop(pages);
            frame::free_page(pa);
            return Ok(have);
        }
        pages.insert(idx, CachedPage { pa, dirty: false });
        CACHED.fetch_add(1, Ordering::Relaxed);
        Ok(pa)
    }

    /// Reads file bytes at `off` from cached pages.
    pub fn read(&self, off: u64, buf: &mut [u8]) -> KResult<usize> {
        let size = self.inode.stat().size;
        self.size.store(clamp(size), Ordering::Relaxed);
        if off >= size {
            return Ok(0);
        }
        let n = (buf.len() as u64).min(size - off) as usize;
        let mut done = 0;
        while done < n {
            let o = off as usize + done;
            let chunk = (PAGE_SIZE - o % PAGE_SIZE).min(n - done);
            let pa = self.fill(o / PAGE_SIZE)?;
            // SAFETY: a cached frame; `chunk` bytes stay inside the page.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    (phys_to_virt(pa) + o % PAGE_SIZE) as *const u8,
                    buf[done..].as_mut_ptr(),
                    chunk,
                )
            };
            done += chunk;
        }
        Ok(n)
    }

    /// Copies bytes just written to the file into the pages that are
    /// cached.
    fn update(&self, off: u64, data: &[u8]) {
        let end = off + data.len() as u64;
        if end > self.size() {
            self.size.store(clamp(end), Ordering::Relaxed);
        }
        let pages = self.pages.lock();
        let mut done = 0;
        while done < data.len() {
            let o = off as usize + done;
            let chunk = (PAGE_SIZE - o % PAGE_SIZE).min(data.len() - done);
            if let Some(p) = pages.get(&(o / PAGE_SIZE)) {
                // SAFETY: as in `read`.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        data[done..].as_ptr(),
                        (phys_to_virt(p.pa) + o % PAGE_SIZE) as *mut u8,
                        chunk,
                    )
                };
            }
            done += chunk;
        }
    }

    /// Drops pages past `len` and zeroes the tail of the last one.
    fn truncate(&self, len: u64) {
        self.size.store(clamp(len), Ordering::Relaxed);
        let first_gone = (len as usize).div_ceil(PAGE_SIZE);
        let gone: Vec<CachedPage> = {
            let mut pages = self.pages.lock();
            let keys: Vec<usize> = pages.range(first_gone..).map(|(k, _)| *k).collect();
            keys.iter().filter_map(|k| pages.remove(k)).collect()
        };
        CACHED.fetch_sub(gone.len(), Ordering::Relaxed);
        for p in gone {
            frame::free_page(p.pa);
        }
        let tail = len as usize % PAGE_SIZE;
        if tail != 0 {
            if let Some(p) = self.pages.lock().get(&(len as usize / PAGE_SIZE)) {
                // SAFETY: as in `read`.
                unsafe {
                    core::ptr::write_bytes(
                        (phys_to_virt(p.pa) + tail) as *mut u8,
                        0,
                        PAGE_SIZE - tail,
                    )
                };
            }
        }
    }

    /// Marks page `idx` as changed (a shared writable mapping of it went
    /// away).
    pub fn mark_dirty(&self, idx: usize) {
        if let Some(p) = self.pages.lock().get_mut(&idx) {
            p.dirty = true;
        }
    }

    /// Writes changed pages back to the file.
    pub fn writeback(&self) -> KResult<()> {
        let shared = self.shared_writable.load(Ordering::Relaxed);
        let todo: Vec<(usize, usize)> = {
            let mut pages = self.pages.lock();
            pages
                .iter_mut()
                .filter(|(_, p)| p.dirty || (shared && frame::refcount(p.pa) > 1))
                .map(|(i, p)| {
                    p.dirty = false;
                    // Hold the frame while writing it.
                    frame::page_ref(p.pa);
                    (*i, p.pa)
                })
                .collect()
        };
        if todo.is_empty() {
            return Ok(());
        }
        let size = self.inode.stat().size;
        let mut result = Ok(());
        for (idx, pa) in todo {
            let off = (idx * PAGE_SIZE) as u64;
            if off < size && result.is_ok() {
                let n = (size - off).min(PAGE_SIZE as u64) as usize;
                // SAFETY: we hold a reference to the frame.
                let bytes =
                    unsafe { core::slice::from_raw_parts(phys_to_virt(pa) as *const u8, n) };
                if let Err(e) = self.inode.write_at(off, bytes, 0) {
                    self.mark_dirty(idx);
                    result = Err(e);
                }
            }
            frame::free_page(pa);
        }
        result
    }

    /// Pages cached and pages waiting to be written back.
    fn counts(&self) -> (usize, usize) {
        let shared = self.shared_writable.load(Ordering::Relaxed);
        let pages = self.pages.lock();
        let dirty = pages
            .values()
            .filter(|p| p.dirty || (shared && frame::refcount(p.pa) > 1))
            .count();
        (pages.len(), dirty)
    }
}

impl Drop for FileCache {
    fn drop(&mut self) {
        let pages = core::mem::take(&mut *self.pages.lock());
        CACHED.fetch_sub(pages.len(), Ordering::Relaxed);
        for p in pages.into_values() {
            frame::free_page(p.pa);
        }
    }
}

fn all() -> Vec<Arc<FileCache>> {
    CACHES.lock().values().cloned().collect()
}

/// Writes back every cache (sync, the flush thread, unmount).
pub fn writeback_all() -> KResult<()> {
    let mut r = Ok(());
    for c in all() {
        if let Err(e) = c.writeback() {
            r = Err(e);
        }
    }
    r
}

/// Writes back the caches of one file system (before unmounting it).
pub fn writeback_fs(fs_id: usize) -> KResult<()> {
    let caches: Vec<Arc<FileCache>> = CACHES
        .lock()
        .iter()
        .filter(|((id, _), _)| *id == fs_id)
        .map(|(_, c)| c.clone())
        .collect();
    for c in caches {
        c.writeback()?;
    }
    Ok(())
}

/// Forgets the cache of one file (its inode number is being reused).
pub fn forget(fs_id: usize, ino: u64) {
    let gone = CACHES.lock().remove(&(fs_id, ino));
    drop(gone);
}

/// Drops the caches of a file system that is going away.
pub fn forget_fs(fs_id: usize) {
    let gone: Vec<Arc<FileCache>> = {
        let mut caches = CACHES.lock();
        let keys: Vec<(usize, u64)> = caches
            .keys()
            .filter(|(id, _)| *id == fs_id)
            .copied()
            .collect();
        keys.iter().filter_map(|k| caches.remove(k)).collect()
    };
    drop(gone);
}

/// Frees up to `want` clean, unmapped pages (and empty, unused caches).
/// Returns how many pages were freed.
pub fn shrink(want: usize) -> usize {
    let mut freed = 0;
    for c in all() {
        let gone: Vec<CachedPage> = {
            let mut pages = c.pages.lock();
            let keys: Vec<usize> = pages
                .iter()
                .filter(|(_, p)| !p.dirty && frame::refcount(p.pa) == 1)
                .map(|(k, _)| *k)
                .take(want - freed)
                .collect();
            keys.iter().filter_map(|k| pages.remove(k)).collect()
        };
        freed += gone.len();
        CACHED.fetch_sub(gone.len(), Ordering::Relaxed);
        for p in gone {
            frame::free_page(p.pa);
        }
        if freed >= want {
            break;
        }
    }
    // Forget caches that are empty and used by nobody but the table.
    CACHES
        .lock()
        .retain(|_, c| Arc::strong_count(c) > 1 || !c.pages.lock().is_empty());
    freed
}

/// (cached pages, pages to write back), for /proc/meminfo.
pub fn stats() -> (usize, usize) {
    let dirty = all().iter().map(|c| c.counts().1).sum();
    (CACHED.load(Ordering::Relaxed), dirty)
}

/// Starts the thread that writes back changed pages every 5 seconds and
/// gives memory back when it runs low.
pub fn start_flusher() {
    crate::proc::spawn_kernel_thread("flushd", || loop {
        crate::timer::sleep_ticks(crate::timer::ns_to_ticks(5_000_000_000));
        let _ = writeback_all();
        if frame::free_frames() < 4 * frame::USER_RESERVE_FRAMES {
            shrink(256);
        }
    });
}

#[cfg(feature = "ktest")]
pub mod tests {
    use super::*;

    pub fn cache_fill_update_truncate_shrink() {
        let root = crate::fs::tmpfs::TmpFs::new_root();
        let data: Vec<u8> = (0..3 * PAGE_SIZE + 100).map(|i| (i % 251) as u8).collect();
        let f: Arc<dyn Inode> = root.add_file("pc", 0o644, &data).unwrap();
        let c = get(&f).unwrap();
        let before = CACHED.load(Ordering::Relaxed);
        let mut buf = alloc::vec![0u8; data.len() + 50];
        assert_eq!(c.read(10, &mut buf).unwrap(), data.len() - 10);
        assert_eq!(&buf[..data.len() - 10], &data[10..]);
        assert_eq!(CACHED.load(Ordering::Relaxed), before + 4);
        // A write reaches the cached page.
        write(&f, 5, b"XYZ", 0).unwrap();
        let mut b3 = [0u8; 3];
        c.read(5, &mut b3).unwrap();
        assert_eq!(&b3, b"XYZ");
        // Truncation drops pages past the end.
        f.truncate(PAGE_SIZE as u64 + 1).unwrap();
        truncated(&*f, PAGE_SIZE as u64 + 1);
        assert_eq!(c.pages.lock().len(), 2);
        // Unmapped clean pages can be reclaimed.
        drop(c);
        assert!(shrink(usize::MAX) >= 2);
        assert!(lookup(&*f).is_none());
    }
}
