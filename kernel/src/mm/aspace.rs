//! User address spaces: VMAs, demand paging, copy-on-write, user copies.

use super::paging::*;
use super::shared::SharedPages;
use super::{frame, page_round_down, page_round_up, phys_to_virt, PAGE_SIZE, USER_END};
use crate::error::{Errno, KResult};
use crate::fs::pagecache::FileCache;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Top of the user stack (one unmapped page above it).
pub const USER_STACK_TOP: usize = 0xBFFF_0000;
/// Maximum stack size (pages are allocated on demand).
pub const USER_STACK_MAX: usize = 8 << 20;
/// Lowest address handed out by `mmap` (grows downward below the stack).
pub const MMAP_TOP: usize = USER_STACK_TOP - USER_STACK_MAX - PAGE_SIZE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmaKind {
    /// ELF segment (pre-loaded) or anonymous mapping.
    Anon,
    Heap,
    Stack,
    /// Pages of a shared object (see `Vma::shared`).
    Shared,
}

#[derive(Debug, Clone)]
pub struct Vma {
    pub start: usize,
    pub end: usize,
    /// PTE_R / PTE_W / PTE_X.
    pub perm: usize,
    pub kind: VmaKind,
    /// For `Shared` VMAs: the object and the page index of `start` in it.
    pub shared: Option<(Arc<SharedPages>, usize)>,
    /// For file mappings: the file's pages.
    pub file: Option<FileMap>,
}

/// A mapping of a file through the page cache. A shared mapping (kind
/// `Shared`) maps the cached pages themselves; a private one maps them
/// copy-on-write.
#[derive(Clone)]
pub struct FileMap {
    pub cache: Arc<FileCache>,
    /// File page index of the VMA's start.
    pub pgoff: usize,
    pub shared: bool,
}

impl core::fmt::Debug for FileMap {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "FileMap({}, shared={})", self.pgoff, self.shared)
    }
}

impl Vma {
    /// The part of this VMA from `at` on (`at` inside it, page aligned).
    fn tail(&self, at: usize) -> Vma {
        let mut v = self.clone();
        v.start = at;
        if let Some((_, pgoff)) = &mut v.shared {
            *pgoff += (at - self.start) / PAGE_SIZE;
        }
        if let Some(f) = &mut v.file {
            f.pgoff += (at - self.start) / PAGE_SIZE;
        }
        v
    }

    /// Whether pages written through this VMA belong to a file.
    fn writes_file(&self) -> bool {
        self.perm & PTE_W != 0 && self.file.as_ref().is_some_and(|f| f.shared)
    }
}

fn vma_at(vmas: &BTreeMap<usize, Vma>, va: usize) -> Option<&Vma> {
    let (_, v) = vmas.range(..=va).next_back()?;
    (va < v.end).then_some(v)
}

pub struct AddressSpace {
    pub pt: PageTable,
    pub vmas: BTreeMap<usize, Vma>,
    pub brk_start: usize,
    pub brk: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
    Exec,
}

impl AddressSpace {
    pub fn new() -> KResult<Self> {
        Ok(AddressSpace {
            pt: PageTable::new_user().ok_or(Errno::ENOMEM)?,
            vmas: BTreeMap::new(),
            brk_start: 0,
            brk: 0,
        })
    }

    pub fn find_vma(&self, va: usize) -> Option<&Vma> {
        vma_at(&self.vmas, va)
    }

    fn overlaps(&self, start: usize, end: usize) -> bool {
        self.vmas
            .range(..end)
            .next_back()
            .is_some_and(|(_, v)| v.end > start)
    }

    pub fn add_vma(&mut self, start: usize, end: usize, perm: usize, kind: VmaKind) -> KResult<()> {
        self.add_vma_with(start, end, perm, kind, None, None)
    }

    /// Maps file pages from the page cache, starting at file page `pgoff`
    /// (demand paged; `shared` writes go to the file).
    pub fn add_file_vma(
        &mut self,
        start: usize,
        end: usize,
        perm: usize,
        cache: Arc<FileCache>,
        pgoff: usize,
        shared: bool,
    ) -> KResult<()> {
        if shared && perm & PTE_W != 0 {
            cache.set_shared_writable();
        }
        let kind = if shared {
            VmaKind::Shared
        } else {
            VmaKind::Anon
        };
        let f = FileMap {
            cache,
            pgoff,
            shared,
        };
        self.add_vma_with(start, end, perm, kind, None, Some(f))
    }

    /// Maps pages of `obj` starting at page `pgoff` (demand paged).
    pub fn add_shared_vma(
        &mut self,
        start: usize,
        end: usize,
        perm: usize,
        obj: Arc<SharedPages>,
        pgoff: usize,
    ) -> KResult<()> {
        self.add_vma_with(start, end, perm, VmaKind::Shared, Some((obj, pgoff)), None)
    }

    fn add_vma_with(
        &mut self,
        start: usize,
        end: usize,
        perm: usize,
        kind: VmaKind,
        shared: Option<(Arc<SharedPages>, usize)>,
        file: Option<FileMap>,
    ) -> KResult<()> {
        if start >= end
            || end > USER_END
            || !start.is_multiple_of(PAGE_SIZE)
            || !end.is_multiple_of(PAGE_SIZE)
        {
            return Err(Errno::EINVAL);
        }
        if self.overlaps(start, end) {
            return Err(Errno::EEXIST);
        }
        self.vmas.insert(
            start,
            Vma {
                start,
                end,
                perm,
                kind,
                shared,
                file,
            },
        );
        Ok(())
    }

    /// Frees pages in `[start, end)` (page aligned).
    fn free_pages(&mut self, start: usize, end: usize) {
        for va in (start..end).step_by(PAGE_SIZE) {
            if let Some(pa) = self.pt.unmap(va) {
                frame::free_page(pa);
            }
        }
    }

    /// Notes the pages of `v` in `[start, end)` that were written through a
    /// shared file mapping, before they are unmapped.
    fn mark_file_pages(&mut self, v: &Vma, start: usize, end: usize) {
        if !v.writes_file() {
            return;
        }
        let f = v.file.as_ref().unwrap();
        for va in (start..end).step_by(PAGE_SIZE) {
            if self.pt.translate(va).is_some() {
                f.cache.mark_dirty(f.pgoff + (va - v.start) / PAGE_SIZE);
            }
        }
    }

    /// Writes back the files mapped shared and writable in
    /// `[start, end)` (`msync`).
    pub fn file_caches(&self, start: usize, end: usize) -> Vec<Arc<FileCache>> {
        self.vmas
            .range(..end)
            .filter(|(_, v)| v.end > start)
            .filter_map(|(_, v)| v.file.as_ref().filter(|f| f.shared))
            .map(|f| f.cache.clone())
            .collect()
    }

    /// Discards the private pages of `[start, end)` (`madvise(DONTNEED)`):
    /// the next touch reads zeros (anonymous memory) or the file again.
    pub fn discard(&mut self, start: usize, end: usize) -> KResult<()> {
        let affected: Vec<Vma> = self
            .vmas
            .range(..end)
            .filter(|(_, v)| v.end > start)
            .map(|(_, v)| v.clone())
            .collect();
        for v in affected {
            if v.kind == VmaKind::Shared {
                continue;
            }
            self.free_pages(v.start.max(start), v.end.min(end));
        }
        crate::arch::riscv32::flush_tlb();
        Ok(())
    }

    /// Removes mappings in `[start, end)`, splitting VMAs as needed.
    pub fn unmap_range(&mut self, start: usize, end: usize) {
        let affected: Vec<Vma> = self
            .vmas
            .range(..end)
            .filter(|(_, v)| v.end > start)
            .map(|(_, v)| v.clone())
            .collect();
        for v in affected {
            self.vmas.remove(&v.start);
            if v.start < start {
                let mut left = v.clone();
                left.end = start;
                self.vmas.insert(left.start, left);
            }
            if v.end > end {
                let right = v.tail(end);
                self.vmas.insert(right.start, right);
            }
            self.mark_file_pages(&v, v.start.max(start), v.end.min(end));
            self.free_pages(v.start.max(start), v.end.min(end));
        }
    }

    /// Changes permissions of `[start, end)`; all of it must be mapped.
    pub fn protect(&mut self, start: usize, end: usize, perm: usize) -> KResult<()> {
        let mut va = start;
        while va < end {
            let v = self.find_vma(va).ok_or(Errno::ENOMEM)?;
            va = v.end;
        }
        let affected: Vec<Vma> = self
            .vmas
            .range(..end)
            .filter(|(_, v)| v.end > start)
            .map(|(_, v)| v.clone())
            .collect();
        for v in affected {
            self.vmas.remove(&v.start);
            let (s, e) = (v.start.max(start), v.end.min(end));
            if v.start < s {
                let mut l = v.clone();
                l.end = s;
                self.vmas.insert(l.start, l);
            }
            if v.end > e {
                let r = v.tail(e);
                self.vmas.insert(r.start, r);
            }
            let mut m = v.tail(s);
            m.end = e;
            m.perm = perm;
            self.vmas.insert(s, m);
            for p in (s..e).step_by(PAGE_SIZE) {
                if let Some(slot) = self.pt.pte_slot(p, false) {
                    if *slot & PTE_V != 0 {
                        let cow = *slot & PTE_COW != 0;
                        let mut flags = perm | PTE_U | PTE_V | PTE_A | PTE_D;
                        if cow {
                            flags = (flags & !PTE_W) | PTE_COW;
                        }
                        *slot = (*slot & !0x3ff) | flags;
                    }
                }
            }
        }
        crate::arch::riscv32::flush_tlb();
        Ok(())
    }

    /// Finds a free range of `len` bytes for `mmap`, searching downward.
    pub fn find_free_range(&self, len: usize) -> Option<usize> {
        let mut top = MMAP_TOP;
        for (_, v) in self.vmas.range(..MMAP_TOP).rev() {
            if v.end <= top && top - v.end >= len {
                return Some(top - len);
            }
            top = top.min(v.start);
        }
        let floor = page_round_up(self.brk.max(self.brk_start)) + (64 << 20);
        (top >= floor + len).then(|| top - len)
    }

    /// Makes the page containing `va` present with the requested access,
    /// allocating (demand paging) or copying (COW) as needed. Returns the
    /// physical address of `va`.
    pub fn fault_in(&mut self, va: usize, access: Access) -> KResult<usize> {
        let vma = self.find_vma(va).ok_or(Errno::EFAULT)?;
        let needed = match access {
            Access::Read => PTE_R,
            Access::Write => PTE_W,
            Access::Exec => PTE_X,
        };
        if vma.perm & needed == 0 {
            return Err(Errno::EFAULT);
        }
        let perm = vma.perm;
        let page = page_round_down(va);
        let shared = vma
            .shared
            .as_ref()
            .map(|(obj, pgoff)| (obj.clone(), pgoff + (page - vma.start) / PAGE_SIZE));
        let file = vma.file.as_ref().map(|f| {
            (
                f.cache.clone(),
                f.pgoff + (page - vma.start) / PAGE_SIZE,
                f.shared,
            )
        });
        let slot = self.pt.pte_slot(page, true).ok_or(Errno::ENOMEM)?;
        if *slot & PTE_V == 0 {
            if let Some((cache, idx, shared)) = file {
                // Beyond the end of the file: SIGBUS.
                if (idx * PAGE_SIZE) as u64 >= cache.size() {
                    return Err(Errno::ENXIO);
                }
                // A miss is filled by the caller with no locks held.
                let pa = cache.page_or_request(idx).ok_or(Errno::EAGAIN)?;
                frame::page_ref(pa);
                let flags = if shared {
                    perm
                } else {
                    (perm & !PTE_W) | PTE_COW
                };
                *slot = ((pa >> 12) << 10) | flags | PTE_U | PTE_V | PTE_A | PTE_D;
                if access == Access::Write && !shared {
                    // Take the private copy now.
                    return self.fault_in(va, access);
                }
                return Ok(pa + (va - page));
            }
            if let Some((obj, idx)) = shared {
                // Beyond the end of the object: like SIGBUS on Linux.
                let pa = obj.page(idx).ok_or(Errno::EFAULT)?;
                frame::page_ref(pa);
                *slot = ((pa >> 12) << 10) | perm | PTE_U | PTE_V | PTE_A | PTE_D;
                return Ok(pa + (va - page));
            }
            let pa = frame::alloc_user_page().ok_or(Errno::ENOMEM)?;
            *slot = ((pa >> 12) << 10) | perm | PTE_U | PTE_V | PTE_A | PTE_D;
            return Ok(pa + (va - page));
        }
        let pa = ((*slot >> 10) << 12) & !(PAGE_SIZE - 1);
        if access == Access::Write && *slot & PTE_COW != 0 {
            let new_pa = if frame::refcount(pa) == 1 {
                pa
            } else {
                let n = frame::alloc_user_page().ok_or(Errno::ENOMEM)?;
                // SAFETY: both frames are reachable through the direct map.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        phys_to_virt(pa) as *const u8,
                        phys_to_virt(n) as *mut u8,
                        PAGE_SIZE,
                    );
                }
                frame::free_page(pa);
                n
            };
            *slot = ((new_pa >> 12) << 10) | perm | PTE_U | PTE_V | PTE_A | PTE_D;
            crate::arch::riscv32::flush_tlb_page(page);
            return Ok(new_pa + (va - page));
        }
        Ok(pa + (va - page))
    }

    /// Calls `f(kernel_ptr, len)` for each page-sized chunk of the user
    /// range `[va, va+len)`.
    fn for_each_chunk(
        &mut self,
        va: usize,
        len: usize,
        access: Access,
        mut f: impl FnMut(*mut u8, usize, usize),
    ) -> KResult<()> {
        if va.checked_add(len).is_none_or(|e| e > USER_END) {
            return Err(Errno::EFAULT);
        }
        let mut done = 0;
        while done < len {
            let cur = va + done;
            let n = (PAGE_SIZE - cur % PAGE_SIZE).min(len - done);
            let pa = self.fault_in(cur, access)?;
            f(phys_to_virt(pa) as *mut u8, n, done);
            done += n;
        }
        Ok(())
    }

    pub fn copy_out(&mut self, va: usize, data: &[u8]) -> KResult<()> {
        self.for_each_chunk(va, data.len(), Access::Write, |p, n, off| {
            // SAFETY: `p` points to `n` bytes of a user page we own.
            unsafe { core::ptr::copy_nonoverlapping(data[off..].as_ptr(), p, n) };
        })
    }

    pub fn copy_in(&mut self, va: usize, buf: &mut [u8]) -> KResult<()> {
        let len = buf.len();
        self.for_each_chunk(va, len, Access::Read, |p, n, off| {
            // SAFETY: as above.
            unsafe { core::ptr::copy_nonoverlapping(p, buf[off..].as_mut_ptr(), n) };
        })
    }

    /// Writes `data` at `va` ignoring the VMA's write permission (used when
    /// loading program segments).
    pub fn load_bytes(&mut self, va: usize, data: &[u8]) -> KResult<()> {
        let mut done = 0;
        while done < data.len() {
            let cur = va + done;
            let n = (PAGE_SIZE - cur % PAGE_SIZE).min(data.len() - done);
            let pa = self.fault_in(cur, Access::Read)?;
            // SAFETY: freshly allocated user page reachable via direct map.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    data[done..].as_ptr(),
                    phys_to_virt(pa) as *mut u8,
                    n,
                )
            };
            done += n;
        }
        Ok(())
    }

    /// Reads a NUL-terminated string of at most `max` bytes.
    pub fn read_cstr(&mut self, va: usize, max: usize) -> KResult<String> {
        let mut out = Vec::new();
        let mut cur = va;
        loop {
            let pa = self.fault_in(cur, Access::Read)?;
            let n = PAGE_SIZE - cur % PAGE_SIZE;
            // SAFETY: `n` readable bytes in a present user page.
            let chunk = unsafe { core::slice::from_raw_parts(phys_to_virt(pa) as *const u8, n) };
            if let Some(i) = chunk.iter().position(|&b| b == 0) {
                out.extend_from_slice(&chunk[..i]);
                break;
            }
            out.extend_from_slice(chunk);
            if out.len() > max {
                return Err(Errno::ENAMETOOLONG);
            }
            cur += n;
        }
        if out.len() > max {
            return Err(Errno::ENAMETOOLONG);
        }
        String::from_utf8(out).map_err(|_| Errno::EINVAL)
    }

    /// Duplicates this address space for `fork`, sharing pages
    /// copy-on-write.
    pub fn fork(&mut self) -> KResult<AddressSpace> {
        let mut child = AddressSpace::new()?;
        child.vmas = self.vmas.clone();
        child.brk_start = self.brk_start;
        child.brk = self.brk;
        let mut err = None;
        let cpt = &mut child.pt;
        let vmas = &self.vmas;
        self.pt.for_each_user_page(|va, slot| {
            if err.is_some() {
                return;
            }
            let pa = ((*slot >> 10) << 12) & !(PAGE_SIZE - 1);
            let shared = vma_at(vmas, va).is_some_and(|v| v.kind == VmaKind::Shared);
            if !shared && *slot & (PTE_W | PTE_COW) != 0 {
                *slot = (*slot & !PTE_W) | PTE_COW;
            }
            let flags = *slot & (PTE_R | PTE_W | PTE_X | PTE_U | PTE_COW);
            frame::page_ref(pa);
            if cpt.map(va, pa, flags).is_err() {
                frame::free_page(pa);
                err = Some(Errno::ENOMEM);
            }
        });
        crate::arch::riscv32::flush_tlb();
        match err {
            Some(e) => Err(e),
            None => Ok(child),
        }
    }

    /// Sets the program break; returns the new (or unchanged) break.
    pub fn set_brk(&mut self, new: usize) -> usize {
        if new < self.brk_start || new >= MMAP_TOP {
            return self.brk;
        }
        let old_end = page_round_up(self.brk);
        let new_end = page_round_up(new);
        if new_end > old_end {
            if self.overlaps(old_end, new_end) {
                return self.brk;
            }
            // Extend (or create) the heap VMA.
            match self.vmas.get_mut(&self.brk_start) {
                Some(v) if v.kind == VmaKind::Heap => v.end = new_end,
                _ => {
                    if self
                        .add_vma(self.brk_start, new_end, PTE_R | PTE_W, VmaKind::Heap)
                        .is_err()
                    {
                        return self.brk;
                    }
                }
            }
        } else if new_end < old_end {
            self.free_pages(new_end, old_end);
            if new_end == self.brk_start {
                self.vmas.remove(&self.brk_start);
            } else if let Some(v) = self.vmas.get_mut(&self.brk_start) {
                v.end = new_end;
            }
        }
        self.brk = new;
        new
    }

    /// Number of resident user pages.
    pub fn resident_pages(&mut self) -> usize {
        let mut n = 0;
        self.pt.for_each_user_page(|_, _| n += 1);
        n
    }
}

impl Drop for AddressSpace {
    fn drop(&mut self) {
        let vmas: Vec<Vma> = self
            .vmas
            .values()
            .filter(|v| v.writes_file())
            .cloned()
            .collect();
        for v in vmas {
            self.mark_file_pages(&v, v.start, v.end);
        }
        let mut pages = Vec::new();
        self.pt.for_each_user_page(|_, slot| {
            pages.push(((*slot >> 10) << 12) & !(PAGE_SIZE - 1));
            *slot = 0;
        });
        for pa in pages {
            frame::free_page(pa);
        }
        self.pt.destroy();
    }
}
