//! Kernel heap: power-of-two size classes (16 B..2 KiB) carved from pages,
//! larger requests served directly by the frame allocator.

use super::{frame, phys_to_virt, virt_to_phys, PAGE_SIZE};
use crate::sync::SpinLock;
use core::alloc::{GlobalAlloc, Layout};
use core::ptr::null_mut;

const MIN_CLASS_SHIFT: usize = 4;
const CLASSES: usize = 8; // 16, 32, ..., 2048

struct Slabs {
    free: [usize; CLASSES], // heads of intrusive free lists (0 = empty)
}

pub struct KernelHeap {
    slabs: SpinLock<Slabs>,
}

#[global_allocator]
static HEAP: KernelHeap = KernelHeap {
    slabs: SpinLock::new(Slabs { free: [0; CLASSES] }),
};

fn class_of(layout: &Layout) -> Option<usize> {
    let size = layout.size().max(layout.align()).max(1 << MIN_CLASS_SHIFT);
    let shift = usize::BITS as usize - (size - 1).leading_zeros() as usize;
    let class = shift - MIN_CLASS_SHIFT;
    (class < CLASSES).then_some(class)
}

fn order_of(layout: &Layout) -> usize {
    buddy::Buddy::order_for(layout.size().div_ceil(PAGE_SIZE))
}

// SAFETY: blocks handed out are disjoint and correctly sized/aligned.
unsafe impl GlobalAlloc for KernelHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some(class) = class_of(&layout) else {
            return match frame::alloc(order_of(&layout)) {
                Some(pa) => phys_to_virt(pa) as *mut u8,
                None => null_mut(),
            };
        };
        let mut slabs = self.slabs.lock();
        if slabs.free[class] == 0 {
            let Some(pa) = frame::alloc_page() else {
                return null_mut();
            };
            let size = 1usize << (class + MIN_CLASS_SHIFT);
            let page = phys_to_virt(pa);
            // Thread every object of the new page onto the free list.
            let mut off = PAGE_SIZE;
            while off >= size {
                off -= size;
                let obj = page + off;
                // SAFETY: `obj` lies inside the page we just allocated.
                unsafe { (obj as *mut usize).write(slabs.free[class]) };
                slabs.free[class] = obj;
            }
        }
        let obj = slabs.free[class];
        // SAFETY: `obj` is a free object; its first word is the next link.
        slabs.free[class] = unsafe { (obj as *const usize).read() };
        obj as *mut u8
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        match class_of(&layout) {
            Some(class) => {
                let mut slabs = self.slabs.lock();
                // SAFETY: `ptr` was allocated from this class and is now free.
                unsafe { (ptr as *mut usize).write(slabs.free[class]) };
                slabs.free[class] = ptr as usize;
            }
            None => frame::free(virt_to_phys(ptr as usize), order_of(&layout)),
        }
    }
}
