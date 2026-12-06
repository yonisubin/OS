//! First-fit free-list allocator on top of `brk` (classic K&R malloc with
//! address-ordered free list and coalescing).

use crate::sys;
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::null_mut;

const UNIT: usize = 8; // header size and minimum alignment

#[repr(C)]
struct Header {
    next: *mut Header,
    /// Block size in units, including this header.
    units: usize,
}

struct State {
    base: Header,
    freep: *mut Header,
    brk: usize,
}

struct Heap(UnsafeCell<State>);
// SAFETY: every access holds `LOCK`; signal handlers must not allocate
// (as in C).
unsafe impl Sync for Heap {}

/// Serializes the allocator between threads.
static LOCK: crate::sync::SpinLock = crate::sync::SpinLock::new();

#[global_allocator]
static HEAP: Heap = Heap(UnsafeCell::new(State {
    base: Header {
        next: null_mut(),
        units: 0,
    },
    freep: null_mut(),
    brk: 0,
}));

const MIN_GROW: usize = 16 * 1024;

impl State {
    unsafe fn morecore(&mut self, units: usize) -> *mut Header {
        if self.brk == 0 {
            self.brk = sys::brk(0);
        }
        let bytes = (units * UNIT).max(MIN_GROW).next_multiple_of(4096);
        let old = self.brk;
        let new = sys::brk(old + bytes);
        if new < old + bytes {
            return null_mut();
        }
        self.brk = new;
        let h = old as *mut Header;
        // SAFETY: [old, new) is fresh heap memory owned by the allocator.
        unsafe {
            (*h).units = bytes / UNIT;
            self.free(h.add(1) as *mut u8);
        }
        self.freep
    }

    unsafe fn malloc(&mut self, nbytes: usize) -> *mut u8 {
        let nunits = nbytes.div_ceil(UNIT) + 1;
        if self.freep.is_null() {
            let base = &mut self.base as *mut Header;
            self.base.next = base;
            self.base.units = 0;
            self.freep = base;
        }
        // SAFETY: the free list only contains valid headers.
        unsafe {
            let mut prev = self.freep;
            let mut p = (*prev).next;
            loop {
                if (*p).units >= nunits {
                    if (*p).units == nunits {
                        (*prev).next = (*p).next;
                    } else {
                        (*p).units -= nunits;
                        p = p.add((*p).units);
                        (*p).units = nunits;
                    }
                    self.freep = prev;
                    return p.add(1) as *mut u8;
                }
                if p == self.freep {
                    p = self.morecore(nunits);
                    if p.is_null() {
                        return null_mut();
                    }
                }
                prev = p;
                p = (*p).next;
            }
        }
    }

    unsafe fn free(&mut self, ap: *mut u8) {
        // SAFETY: `ap` came from `malloc`, so a header precedes it.
        unsafe {
            let bp = (ap as *mut Header).sub(1);
            let mut p = self.freep;
            while !(bp > p && bp < (*p).next) {
                if p >= (*p).next && (bp > p || bp < (*p).next) {
                    break; // at one end of the arena
                }
                p = (*p).next;
            }
            if bp.add((*bp).units) == (*p).next {
                (*bp).units += (*(*p).next).units;
                (*bp).next = (*(*p).next).next;
            } else {
                (*bp).next = (*p).next;
            }
            if p.add((*p).units) == bp {
                (*p).units += (*bp).units;
                (*p).next = (*bp).next;
            } else {
                (*p).next = bp;
            }
            self.freep = p;
        }
    }
}

// SAFETY: accesses are serialized by `LOCK`; blocks are disjoint.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _g = LOCK.lock();
        // SAFETY: exclusive access under `LOCK`.
        let st = unsafe { &mut *self.0.get() };
        if layout.align() <= UNIT {
            // SAFETY: allocator internals.
            return unsafe { st.malloc(layout.size()) };
        }
        // Over-aligned: allocate extra and stash the original pointer just
        // before the aligned block.
        // SAFETY: allocator internals; the stash slot lies inside the block.
        unsafe {
            let raw = st.malloc(layout.size() + layout.align() + UNIT);
            if raw.is_null() {
                return raw;
            }
            let aligned = (raw as usize + UNIT).next_multiple_of(layout.align());
            ((aligned - core::mem::size_of::<usize>()) as *mut usize).write(raw as usize);
            aligned as *mut u8
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let _g = LOCK.lock();
        // SAFETY: exclusive access; `ptr` came from `alloc` with `layout`.
        unsafe {
            let st = &mut *self.0.get();
            if layout.align() <= UNIT {
                st.free(ptr);
            } else {
                let raw = ((ptr as usize - core::mem::size_of::<usize>()) as *const usize).read();
                st.free(raw as *mut u8);
            }
        }
    }
}
