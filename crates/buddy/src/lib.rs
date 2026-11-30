//! Buddy allocator over page frame numbers.
//!
//! All bookkeeping lives in caller-provided side arrays (one entry per
//! frame), so the allocator never touches the memory it manages. This keeps
//! it usable before paging is set up and testable on the host.

#![no_std]

/// Largest block: 2^MAX_ORDER frames (4 MiB with 4 KiB pages).
pub const MAX_ORDER: usize = 10;
const NIL: u32 = u32::MAX;
const FREE: u8 = 0x80;

/// Bytes of side storage needed per frame (see [`Storage`]).
pub const BYTES_PER_FRAME: usize = 9;

/// Side arrays, one element per managed frame.
pub struct Storage<'a> {
    pub next: &'a mut [u32],
    pub prev: &'a mut [u32],
    /// Bit 7: frame is the head of a free block; bits 0..6: block order.
    pub info: &'a mut [u8],
}

pub struct Buddy<'a> {
    base: u32,
    len: u32,
    s: Storage<'a>,
    heads: [u32; MAX_ORDER + 1],
    free_frames: usize,
}

impl<'a> Buddy<'a> {
    /// Manages frames `base..base+len`, all initially allocated.
    pub fn new(base: u32, len: u32, s: Storage<'a>) -> Self {
        assert!(s.next.len() >= len as usize);
        assert!(s.prev.len() >= len as usize);
        assert!(s.info.len() >= len as usize);
        for i in 0..len as usize {
            s.info[i] = 0;
        }
        Buddy {
            base,
            len,
            s,
            heads: [NIL; MAX_ORDER + 1],
            free_frames: 0,
        }
    }

    pub fn free_frames(&self) -> usize {
        self.free_frames
    }

    pub fn total_frames(&self) -> usize {
        self.len as usize
    }

    pub fn contains(&self, pfn: u32) -> bool {
        pfn >= self.base && pfn < self.base + self.len
    }

    /// Releases a range of frames into the allocator, using the largest
    /// naturally aligned blocks.
    pub fn add_range(&mut self, start: u32, end: u32) {
        let start = start.max(self.base);
        let end = end.min(self.base + self.len);
        let mut pfn = start;
        while pfn < end {
            let mut order = 0;
            while order < MAX_ORDER {
                let size = 1u32 << (order + 1);
                if !(pfn - self.base).is_multiple_of(size) || pfn + size > end {
                    break;
                }
                order += 1;
            }
            self.free(pfn, order);
            pfn += 1 << order;
        }
    }

    fn idx(&self, pfn: u32) -> usize {
        (pfn - self.base) as usize
    }

    fn push(&mut self, pfn: u32, order: usize) {
        let i = self.idx(pfn);
        let head = self.heads[order];
        self.s.next[i] = head;
        self.s.prev[i] = NIL;
        if head != NIL {
            let h = self.idx(head);
            self.s.prev[h] = pfn;
        }
        self.heads[order] = pfn;
        self.s.info[i] = FREE | order as u8;
    }

    fn remove(&mut self, pfn: u32, order: usize) {
        let i = self.idx(pfn);
        let (n, p) = (self.s.next[i], self.s.prev[i]);
        if p == NIL {
            self.heads[order] = n;
        } else {
            let pi = self.idx(p);
            self.s.next[pi] = n;
        }
        if n != NIL {
            let ni = self.idx(n);
            self.s.prev[ni] = p;
        }
        self.s.info[i] = 0;
    }

    /// Allocates 2^order contiguous frames, aligned to their size.
    pub fn alloc(&mut self, order: usize) -> Option<u32> {
        if order > MAX_ORDER {
            return None;
        }
        let mut o = order;
        while o <= MAX_ORDER && self.heads[o] == NIL {
            o += 1;
        }
        if o > MAX_ORDER {
            return None;
        }
        let pfn = self.heads[o];
        self.remove(pfn, o);
        while o > order {
            o -= 1;
            self.push(pfn + (1 << o), o);
        }
        self.free_frames -= 1 << order;
        Some(pfn)
    }

    /// Frees a block previously returned by `alloc(order)` (or a range
    /// handed over by `add_range`).
    pub fn free(&mut self, pfn: u32, order: usize) {
        debug_assert!(self.contains(pfn));
        debug_assert!(self.s.info[self.idx(pfn)] & FREE == 0, "double free");
        self.free_frames += 1 << order;
        let mut pfn = pfn;
        let mut order = order;
        while order < MAX_ORDER {
            let rel = pfn - self.base;
            let buddy_rel = rel ^ (1 << order);
            if buddy_rel + (1 << order) > self.len {
                break;
            }
            let buddy = self.base + buddy_rel;
            let bi = self.idx(buddy);
            if self.s.info[bi] != FREE | order as u8 {
                break;
            }
            self.remove(buddy, order);
            pfn = pfn.min(buddy);
            order += 1;
        }
        self.push(pfn, order);
    }

    /// Smallest order whose block holds `frames` frames.
    pub fn order_for(frames: usize) -> usize {
        let mut o = 0;
        while (1usize << o) < frames {
            o += 1;
        }
        o
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec;
    use std::vec::Vec;

    fn with_buddy(base: u32, len: u32, f: impl FnOnce(&mut Buddy)) {
        let mut next = vec![0u32; len as usize];
        let mut prev = vec![0u32; len as usize];
        let mut info = vec![0u8; len as usize];
        let mut b = Buddy::new(
            base,
            len,
            Storage {
                next: &mut next,
                prev: &mut prev,
                info: &mut info,
            },
        );
        f(&mut b);
    }

    #[test]
    fn alloc_free_merges_back() {
        with_buddy(0x80000, 4096, |b| {
            b.add_range(0x80000, 0x80000 + 4096);
            assert_eq!(b.free_frames(), 4096);
            let mut got = Vec::new();
            for _ in 0..4096 {
                got.push(b.alloc(0).unwrap());
            }
            assert_eq!(b.alloc(0), None);
            got.sort();
            got.dedup();
            assert_eq!(got.len(), 4096);
            for p in got {
                b.free(p, 0);
            }
            assert_eq!(b.free_frames(), 4096);
            // Fully merged: four 4 MiB blocks are available again.
            for _ in 0..4 {
                assert!(b.alloc(MAX_ORDER).is_some());
            }
            assert_eq!(b.alloc(0), None);
        });
    }

    #[test]
    fn alignment_and_orders() {
        with_buddy(0, 1024, |b| {
            b.add_range(3, 1000);
            for order in 0..=6 {
                let p = b.alloc(order).unwrap();
                assert_eq!(p % (1 << order), 0, "order {order}");
                assert!(p >= 3 && p + (1 << order) <= 1000);
            }
        });
    }

    #[test]
    fn partial_ranges_and_holes() {
        with_buddy(100, 300, |b| {
            b.add_range(100, 150);
            b.add_range(200, 400);
            assert_eq!(b.free_frames(), 250);
            let mut n = 0;
            while let Some(p) = b.alloc(0) {
                assert!((100..150).contains(&p) || (200..400).contains(&p));
                n += 1;
            }
            assert_eq!(n, 250);
        });
    }

    #[test]
    fn pseudo_random_stress() {
        with_buddy(0, 2048, |b| {
            b.add_range(0, 2048);
            let mut live: Vec<(u32, usize)> = Vec::new();
            let mut seed = 12345u32;
            for _ in 0..20000 {
                seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
                let r = seed >> 16;
                if !r.is_multiple_of(3) || live.is_empty() {
                    let order = (r % 5) as usize;
                    if let Some(p) = b.alloc(order) {
                        for &(q, o) in &live {
                            let (a0, a1) = (p, p + (1 << order));
                            let (b0, b1) = (q, q + (1 << o));
                            assert!(a1 <= b0 || b1 <= a0, "overlap");
                        }
                        live.push((p, order));
                    }
                } else {
                    let i = (r as usize) % live.len();
                    let (p, o) = live.swap_remove(i);
                    b.free(p, o);
                }
            }
            for (p, o) in live {
                b.free(p, o);
            }
            assert_eq!(b.free_frames(), 2048);
            assert!(b.alloc(MAX_ORDER).is_some());
        });
    }
}
