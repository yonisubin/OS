//! Physical frame allocator (buddy system) with per-frame reference counts.

use super::{phys_to_virt, PAGE_SHIFT, PAGE_SIZE};
use crate::sync::SpinLock;
use buddy::{Buddy, Storage};

struct Frames {
    buddy: Buddy<'static>,
    refcnt: &'static mut [u16],
    base_pfn: usize,
}

static FRAMES: SpinLock<Option<Frames>> = SpinLock::new(None);

/// Takes over RAM `[ram_start, ram_end)`. Bookkeeping arrays are placed right
/// after the kernel image (`kernel_end`); `reserved` ranges are never handed
/// out.
pub fn init(ram_start: usize, ram_end: usize, kernel_end: usize, reserved: &[(usize, usize)]) {
    let nframes = (ram_end - ram_start) >> PAGE_SHIFT;
    let meta_start = kernel_end;
    let mut cursor = phys_to_virt(meta_start);
    // SAFETY: the memory after the kernel image is unused RAM covered by
    // the direct map; each slice is carved from a disjoint sub-range.
    let (next, prev, info, refcnt) = unsafe {
        let next = core::slice::from_raw_parts_mut(cursor as *mut u32, nframes);
        cursor += nframes * 4;
        let prev = core::slice::from_raw_parts_mut(cursor as *mut u32, nframes);
        cursor += nframes * 4;
        let refcnt = core::slice::from_raw_parts_mut(cursor as *mut u16, nframes);
        cursor += nframes * 2;
        let info = core::slice::from_raw_parts_mut(cursor as *mut u8, nframes);
        cursor += nframes;
        (next, prev, info, refcnt)
    };
    refcnt.fill(0);
    let meta_end = super::page_round_up(super::virt_to_phys(cursor));

    let base_pfn = ram_start >> PAGE_SHIFT;
    let mut buddy = Buddy::new(
        base_pfn as u32,
        nframes as u32,
        Storage { next, prev, info },
    );

    // Free [meta_end, ram_end) minus the reserved ranges.
    let mut holes: [(usize, usize); 8] = [(0, 0); 8];
    let n = reserved.len().min(holes.len());
    holes[..n].copy_from_slice(&reserved[..n]);
    holes[..n].sort_unstable();
    let mut start = meta_end;
    for &(rs, re) in &holes[..n] {
        let rs = rs & !(PAGE_SIZE - 1);
        let re = super::page_round_up(re);
        if rs > start {
            buddy.add_range(
                (start >> PAGE_SHIFT) as u32,
                (rs.min(ram_end) >> PAGE_SHIFT) as u32,
            );
        }
        start = start.max(re);
    }
    if start < ram_end {
        buddy.add_range((start >> PAGE_SHIFT) as u32, (ram_end >> PAGE_SHIFT) as u32);
    }
    *FRAMES.lock() = Some(Frames {
        buddy,
        refcnt,
        base_pfn,
    });
}

fn with<R>(f: impl FnOnce(&mut Frames) -> R) -> R {
    let mut g = FRAMES.lock();
    f(g.as_mut().expect("frame allocator not initialized"))
}

/// Allocates 2^order contiguous zeroed frames; returns the physical address.
pub fn alloc(order: usize) -> Option<usize> {
    let pa = with(|f| {
        let pfn = f.buddy.alloc(order)? as usize;
        f.refcnt[pfn - f.base_pfn] = 1;
        Some(pfn << PAGE_SHIFT)
    })?;
    // SAFETY: freshly allocated frames, reachable through the direct map.
    unsafe {
        core::ptr::write_bytes(phys_to_virt(pa) as *mut u8, 0, PAGE_SIZE << order);
    }
    Some(pa)
}

/// Frees a block from `alloc(order)` (ignores reference counts).
pub fn free(pa: usize, order: usize) {
    with(|f| {
        let pfn = pa >> PAGE_SHIFT;
        f.refcnt[pfn - f.base_pfn] = 0;
        f.buddy.free(pfn as u32, order);
    })
}

pub fn alloc_page() -> Option<usize> {
    alloc(0)
}

/// Frames kept back from user allocations so the kernel can always make
/// progress (and kill the offending process) when memory runs out.
pub const USER_RESERVE_FRAMES: usize = 1024;

/// Allocates a page for user memory, failing early when only the kernel
/// reserve is left.
pub fn alloc_user_page() -> Option<usize> {
    if free_frames() < USER_RESERVE_FRAMES {
        return None;
    }
    alloc(0)
}

/// Drops one reference to a single page; frees it when the count reaches
/// zero. Returns whether the page was freed.
pub fn free_page(pa: usize) -> bool {
    with(|f| {
        let pfn = pa >> PAGE_SHIFT;
        let rc = &mut f.refcnt[pfn - f.base_pfn];
        assert!(*rc > 0, "free of unreferenced page {pa:#x}");
        *rc -= 1;
        if *rc == 0 {
            f.buddy.free(pfn as u32, 0);
            true
        } else {
            false
        }
    })
}

/// Adds a reference to a single page (used for copy-on-write sharing).
pub fn page_ref(pa: usize) {
    with(|f| {
        let pfn = pa >> PAGE_SHIFT;
        f.refcnt[pfn - f.base_pfn] += 1;
    })
}

pub fn refcount(pa: usize) -> u16 {
    with(|f| f.refcnt[(pa >> PAGE_SHIFT) - f.base_pfn])
}

pub fn free_frames() -> usize {
    with(|f| f.buddy.free_frames())
}

pub fn total_frames() -> usize {
    with(|f| f.buddy.total_frames())
}
