//! Sv32 page tables.

use super::*;
use crate::arch::riscv32::{self as arch, csr};
use crate::sync::SpinLock;
use core::sync::atomic::{AtomicUsize, Ordering};

pub const PTE_V: usize = 1 << 0;
pub const PTE_R: usize = 1 << 1;
pub const PTE_W: usize = 1 << 2;
pub const PTE_X: usize = 1 << 3;
pub const PTE_U: usize = 1 << 4;
pub const PTE_G: usize = 1 << 5;
pub const PTE_A: usize = 1 << 6;
pub const PTE_D: usize = 1 << 7;
/// Software bit (RSW): page is shared copy-on-write.
pub const PTE_COW: usize = 1 << 8;
#[cfg_attr(not(feature = "ktest"), allow(dead_code))]
const FLAGS_MASK: usize = 0x3ff;

/// Root-table index of the first kernel entry (0xC000_0000 >> 22).
const KERNEL_ROOT_INDEX: usize = USER_END >> 22;

static KERNEL_ROOT: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapError {
    NoMemory,
    AlreadyMapped,
}

fn vpn1(va: usize) -> usize {
    (va >> 22) & 0x3ff
}

fn vpn0(va: usize) -> usize {
    (va >> 12) & 0x3ff
}

fn pte_pa(pte: usize) -> usize {
    (pte >> 10) << 12
}

fn make_pte(pa: usize, flags: usize) -> usize {
    ((pa >> 12) << 10) | flags
}

fn is_leaf(pte: usize) -> bool {
    pte & (PTE_R | PTE_W | PTE_X) != 0
}

/// Raw view of the 1024 entries of a table at physical address `pa`.
fn table(pa: usize) -> &'static mut [usize; 1024] {
    // SAFETY: page-table frames are owned by their `PageTable` and reached
    // through the direct map; callers serialize access.
    unsafe { &mut *(phys_to_virt(pa) as *mut [usize; 1024]) }
}

/// A two-level Sv32 address space.
pub struct PageTable {
    root: usize,
}

impl PageTable {
    /// Creates an address space that shares all kernel mappings.
    pub fn new_user() -> Option<PageTable> {
        let root = frame::alloc_page()?;
        let kroot = KERNEL_ROOT.load(Ordering::Relaxed);
        let (dst, src) = (table(root), table(kroot));
        dst[KERNEL_ROOT_INDEX..].copy_from_slice(&src[KERNEL_ROOT_INDEX..]);
        Some(PageTable { root })
    }

    pub fn satp(&self) -> usize {
        (1 << 31) | (self.root >> 12)
    }

    /// Switches this hart to this address space.
    pub fn activate(&self) {
        csr::satp::write(self.satp());
        arch::flush_tlb();
    }

    /// Returns the leaf PTE slot for `va`, creating the second-level table if
    /// `create` is set.
    pub fn pte_slot(&mut self, va: usize, create: bool) -> Option<&'static mut usize> {
        let root = table(self.root);
        let e = root[vpn1(va)];
        let l2 = if e & PTE_V == 0 {
            if !create {
                return None;
            }
            let t = frame::alloc_page()?;
            root[vpn1(va)] = make_pte(t, PTE_V);
            t
        } else if is_leaf(e) {
            return None; // megapage
        } else {
            pte_pa(e)
        };
        Some(&mut table(l2)[vpn0(va)])
    }

    /// Maps one 4 KiB page. `flags` are R/W/X/U/G (V, A and D are added).
    pub fn map(&mut self, va: usize, pa: usize, flags: usize) -> Result<(), MapError> {
        let slot = self.pte_slot(va, true).ok_or(MapError::NoMemory)?;
        if *slot & PTE_V != 0 {
            return Err(MapError::AlreadyMapped);
        }
        *slot = make_pte(pa, flags | PTE_V | PTE_A | PTE_D);
        Ok(())
    }

    /// Removes a 4 KiB mapping; returns the physical page it pointed to.
    pub fn unmap(&mut self, va: usize) -> Option<usize> {
        let slot = self.pte_slot(va, false)?;
        if *slot & PTE_V == 0 {
            return None;
        }
        let pa = pte_pa(*slot);
        *slot = 0;
        arch::flush_tlb_page(va);
        Some(pa)
    }

    /// Translates `va` to (physical address, PTE flags).
    #[cfg_attr(not(feature = "ktest"), allow(dead_code))]
    pub fn translate(&self, va: usize) -> Option<(usize, usize)> {
        let e = table(self.root)[vpn1(va)];
        if e & PTE_V == 0 {
            return None;
        }
        if is_leaf(e) {
            return Some((pte_pa(e) + (va & (MEGAPAGE_SIZE - 1)), e & FLAGS_MASK));
        }
        let l = table(pte_pa(e))[vpn0(va)];
        if l & PTE_V == 0 {
            return None;
        }
        Some((pte_pa(l) + (va & (PAGE_SIZE - 1)), l & FLAGS_MASK))
    }

    /// Calls `f(va, pte_slot)` for every valid user leaf mapping.
    pub fn for_each_user_page(&mut self, mut f: impl FnMut(usize, &mut usize)) {
        let root = table(self.root);
        for (i, &e) in root[..KERNEL_ROOT_INDEX].iter().enumerate() {
            if e & PTE_V == 0 || is_leaf(e) {
                continue;
            }
            for (j, slot) in table(pte_pa(e)).iter_mut().enumerate() {
                if *slot & PTE_V != 0 {
                    f((i << 22) | (j << 12), slot);
                }
            }
        }
    }

    /// Frees the table frames of the user half (not the mapped pages) and
    /// the root. The address space must not be active.
    pub fn destroy(&mut self) {
        if self.root == 0 {
            return;
        }
        let root = table(self.root);
        for e in root[..KERNEL_ROOT_INDEX].iter_mut() {
            if *e & PTE_V != 0 && !is_leaf(*e) {
                frame::free_page(pte_pa(*e));
            }
            *e = 0;
        }
        frame::free_page(self.root);
        self.root = 0;
    }
}

/// Physical address of the kernel root table (the address space used by
/// kernel threads).
pub fn kernel_root() -> usize {
    KERNEL_ROOT.load(Ordering::Relaxed)
}

/// Switches to the kernel-only address space.
pub fn activate_kernel() {
    csr::satp::write((1 << 31) | (kernel_root() >> 12));
    arch::flush_tlb();
}

#[cfg_attr(not(feature = "ktest"), allow(dead_code))]
pub fn kernel_translate(va: usize) -> Option<(usize, usize)> {
    PageTable {
        root: kernel_root(),
    }
    .translate(va)
}

/// Builds the final kernel page table and switches to it:
/// - the RAM direct map with 4 MiB pages (RW, no execute), except
/// - the 4 MiB regions holding the kernel image, mapped with 4 KiB pages:
///   text RX, rodata R, everything else RW, and the boot-stack guard page
///   left unmapped.
pub fn init_kernel(ram_end: usize) {
    let layout = arch::kernel_layout();
    let root_pa = frame::alloc_page().expect("no memory for kernel page table");
    let root = table(root_pa);
    let mut pt = PageTable { root: root_pa };
    let image = (layout.start & !(MEGAPAGE_SIZE - 1), layout.end);
    let direct_end = phys_to_virt(ram_end).min(DIRECT_MAP_END);
    let mut va = KERNEL_VBASE;
    while va < direct_end {
        let in_image = va + MEGAPAGE_SIZE > image.0 && va < image.1;
        if in_image {
            for p in (va..va + MEGAPAGE_SIZE).step_by(PAGE_SIZE) {
                if p >= direct_end || p == layout.stack_guard {
                    continue;
                }
                let flags = if p >= layout.text.0 && p < layout.text.1 {
                    PTE_R | PTE_X
                } else if p >= layout.rodata.0 && p < layout.rodata.1 {
                    PTE_R
                } else {
                    PTE_R | PTE_W
                };
                pt.map(p, virt_to_phys(p), flags | PTE_G)
                    .expect("kernel map");
            }
        } else {
            root[vpn1(va)] = make_pte(
                virt_to_phys(va),
                PTE_V | PTE_R | PTE_W | PTE_G | PTE_A | PTE_D,
            );
        }
        va += MEGAPAGE_SIZE;
    }
    KERNEL_ROOT.store(root_pa, Ordering::Relaxed);
    activate_kernel();
}

struct MmioWindow {
    next: usize,
    /// (physical 4 MiB frame, virtual address) of existing mappings.
    maps: [(usize, usize); 16],
    count: usize,
}

static MMIO: SpinLock<MmioWindow> = SpinLock::new(MmioWindow {
    next: MMIO_VBASE,
    maps: [(0, 0); 16],
    count: 0,
});

/// Maps device registers at physical `pa..pa+size` into the kernel's MMIO
/// window and returns the virtual address of `pa`.
///
/// Must be called before user address spaces are created: they copy the
/// kernel's root entries at creation time.
pub fn map_mmio(pa: usize, size: usize) -> usize {
    let mut w = MMIO.lock();
    let root = table(kernel_root());
    let first = pa & !(MEGAPAGE_SIZE - 1);
    let last = (pa + size.max(1) - 1) & !(MEGAPAGE_SIZE - 1);
    let mut base_va = None;
    let mut mp = first;
    loop {
        let existing = w.maps[..w.count].iter().find(|m| m.0 == mp).map(|m| m.1);
        let va = match existing {
            Some(va) => va,
            None => {
                let va = w.next;
                assert!(va < MMIO_VEND, "MMIO window exhausted");
                root[vpn1(va)] = make_pte(mp, PTE_V | PTE_R | PTE_W | PTE_G | PTE_A | PTE_D);
                let n = w.count;
                w.maps[n] = (mp, va);
                w.count += 1;
                w.next += MEGAPAGE_SIZE;
                va
            }
        };
        if mp == first {
            base_va = Some(va);
        }
        if mp == last {
            break;
        }
        mp += MEGAPAGE_SIZE;
    }
    arch::flush_tlb();
    // Consecutive megapages are only guaranteed contiguous if newly mapped
    // together; device regions here are all well under 4 MiB or aligned.
    base_va.unwrap() + (pa - first)
}
