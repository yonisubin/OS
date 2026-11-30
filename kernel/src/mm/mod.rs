//! Memory management: physical frames, kernel heap, page tables.
//!
//! Virtual layout (Sv32):
//!   0x0000_0000..0xC000_0000  user space (per process)
//!   0xC000_0000..0xF000_0000  direct map of physical RAM (pa 0x8000_0000..)
//!   0xF000_0000..0xFFC0_0000  MMIO window (4 MiB mappings, on demand)

pub mod aspace;
pub mod frame;
pub mod heap;
pub mod paging;
pub mod shared;

pub const PAGE_SIZE: usize = 4096;
pub const PAGE_SHIFT: usize = 12;
pub const MEGAPAGE_SIZE: usize = 4 << 20;
pub const KERNEL_VBASE: usize = 0xC000_0000;
pub const RAM_PBASE: usize = 0x8000_0000;
pub const DIRECT_MAP_END: usize = 0xF000_0000;
pub const MMIO_VBASE: usize = 0xF000_0000;
pub const MMIO_VEND: usize = 0xFFC0_0000;
/// Exclusive upper bound of user virtual addresses.
pub const USER_END: usize = 0xC000_0000;

#[inline]
pub const fn phys_to_virt(pa: usize) -> usize {
    pa - RAM_PBASE + KERNEL_VBASE
}

#[inline]
pub const fn virt_to_phys(va: usize) -> usize {
    va - KERNEL_VBASE + RAM_PBASE
}

#[inline]
pub const fn page_round_down(a: usize) -> usize {
    a & !(PAGE_SIZE - 1)
}

#[inline]
pub const fn page_round_up(a: usize) -> usize {
    (a + PAGE_SIZE - 1) & !(PAGE_SIZE - 1)
}

/// Sets up frames, the heap and the final kernel page table.
/// `reserved` lists physical ranges (e.g. the DTB) that must stay untouched.
pub fn init(ram: (usize, usize), reserved: &[(usize, usize)]) {
    let layout = crate::arch::riscv32::kernel_layout();
    let kernel_end_pa = virt_to_phys(layout.end);
    frame::init(ram.0, ram.1, kernel_end_pa, reserved);
    paging::init_kernel(ram.1);
}

#[cfg(feature = "ktest")]
pub mod tests {
    use super::*;
    use alloc::collections::BTreeMap;
    use alloc::vec::Vec;

    pub fn frames_alloc_free() {
        let before = frame::free_frames();
        let a = frame::alloc_page().unwrap();
        let b = frame::alloc_page().unwrap();
        assert_ne!(a, b);
        assert_eq!(a % PAGE_SIZE, 0);
        // Pages come back zeroed and are writable through the direct map.
        let p = phys_to_virt(a) as *mut u32;
        // SAFETY: `a` is a frame we own, mapped in the direct map.
        unsafe {
            assert_eq!(p.read(), 0);
            p.write(0xdead_beef);
            assert_eq!(p.read(), 0xdead_beef);
        }
        frame::free_page(a);
        frame::free_page(b);
        assert_eq!(frame::free_frames(), before);
    }

    pub fn frame_refcounts() {
        let before = frame::free_frames();
        let a = frame::alloc_page().unwrap();
        frame::page_ref(a);
        assert_eq!(frame::refcount(a), 2);
        assert!(!frame::free_page(a));
        assert!(frame::free_page(a));
        assert_eq!(frame::free_frames(), before);
    }

    pub fn heap_collections() {
        let mut v: Vec<u32> = Vec::new();
        for i in 0..10_000 {
            v.push(i);
        }
        assert_eq!(v.iter().map(|&x| x as u64).sum::<u64>(), 49_995_000);
        let mut m = BTreeMap::new();
        for i in 0..1000u32 {
            m.insert(i.wrapping_mul(2654435761), i);
        }
        assert_eq!(m.len(), 1000);
        let big = alloc::vec![7u8; 64 * 1024];
        assert!(big.iter().all(|&b| b == 7));
        drop(big);
        let s = alloc::format!("{}-{}", "rux", 32);
        assert_eq!(s, "rux-32");
    }

    pub fn heap_no_leak() {
        // Large allocations go straight to the frame allocator and must be
        // returned to it.
        let before = frame::free_frames();
        for _ in 0..100 {
            let v = alloc::vec![0u8; 3 * PAGE_SIZE];
            drop(v);
        }
        assert_eq!(frame::free_frames(), before);
    }

    pub fn paging_map_translate_unmap() {
        let mut pt = paging::PageTable::new_user().unwrap();
        let frame = frame::alloc_page().unwrap();
        let va = 0x1234_5000;
        pt.map(va, frame, paging::PTE_R | paging::PTE_W | paging::PTE_U)
            .unwrap();
        let (pa, flags) = pt.translate(va + 0x10).unwrap();
        assert_eq!(pa, frame + 0x10);
        assert!(flags & paging::PTE_U != 0);
        // Kernel mappings are shared by every address space.
        let kva = phys_to_virt(frame);
        assert_eq!(pt.translate(kva).map(|t| t.0), Some(frame));
        assert_eq!(pt.unmap(va), Some(frame));
        assert!(pt.translate(va).is_none());
        frame::free_page(frame);
        pt.destroy();
    }

    pub fn paging_switch_address_space() {
        // Map a page into a fresh address space, switch to it and access the
        // mapping through user-space addresses (with SUM set).
        use crate::arch::riscv32::csr;
        let mut pt = paging::PageTable::new_user().unwrap();
        let frame = frame::alloc_page().unwrap();
        let va = 0x4000_0000;
        pt.map(va, frame, paging::PTE_R | paging::PTE_W | paging::PTE_U)
            .unwrap();
        let old = csr::satp::read();
        pt.activate();
        csr::sstatus::set(csr::SSTATUS_SUM);
        // SAFETY: `va` is mapped to `frame` in the active address space.
        unsafe { (va as *mut u32).write_volatile(0x5a5a_5a5a) };
        csr::sstatus::clear(csr::SSTATUS_SUM);
        csr::satp::write(old);
        crate::arch::riscv32::flush_tlb();
        // SAFETY: direct-map access to our own frame.
        let v = unsafe { (phys_to_virt(frame) as *const u32).read_volatile() };
        assert_eq!(v, 0x5a5a_5a5a);
        pt.unmap(va);
        frame::free_page(frame);
        pt.destroy();
    }

    pub fn kernel_text_is_read_only() {
        let layout = crate::arch::riscv32::kernel_layout();
        let (_, flags) = paging::kernel_translate(layout.text.0).unwrap();
        assert!(flags & paging::PTE_X != 0);
        assert!(flags & paging::PTE_W == 0);
        assert!(paging::kernel_translate(layout.stack_guard).is_none());
        let (_, flags) = paging::kernel_translate(layout.rodata.0).unwrap();
        assert!(flags & (paging::PTE_W | paging::PTE_X) == 0);
    }
}
