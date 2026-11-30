//! Shared memory objects: pages that several address spaces map at once
//! (`MAP_SHARED` of the framebuffer, memfds and shared anonymous memory).
//!
//! The object holds one reference to each of its frames; every mapping of
//! a page takes another, so pages stay valid while mapped even if the
//! object shrinks or goes away.

use super::{frame, phys_to_virt, PAGE_SIZE};
use crate::error::{Errno, KResult};
use crate::sync::SpinLock;
use alloc::sync::Arc;
use alloc::vec::Vec;

pub struct SharedPages {
    frames: SpinLock<Vec<usize>>,
}

impl core::fmt::Debug for SharedPages {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "SharedPages({} pages)", self.len_pages())
    }
}

impl SharedPages {
    pub fn new() -> Arc<SharedPages> {
        Arc::new(SharedPages {
            frames: SpinLock::new(Vec::new()),
        })
    }

    /// An object of `pages` zeroed pages.
    pub fn with_pages(pages: usize) -> KResult<Arc<SharedPages>> {
        let s = Self::new();
        s.resize(pages)?;
        Ok(s)
    }

    pub fn len_pages(&self) -> usize {
        self.frames.lock().len()
    }

    /// Grows (with zeroed pages) or shrinks the object.
    pub fn resize(&self, pages: usize) -> KResult<()> {
        let have = self.len_pages();
        if pages > have {
            let mut new = Vec::new();
            for _ in have..pages {
                match frame::alloc_user_page() {
                    Some(pa) => new.push(pa),
                    None => {
                        for pa in new {
                            frame::free_page(pa);
                        }
                        return Err(Errno::ENOMEM);
                    }
                }
            }
            self.frames.lock().extend(new);
        } else {
            let gone: Vec<usize> = self.frames.lock().drain(pages..).collect();
            for pa in gone {
                frame::free_page(pa);
            }
        }
        Ok(())
    }

    /// Physical address of page `i`.
    pub fn page(&self, i: usize) -> Option<usize> {
        self.frames.lock().get(i).copied()
    }

    /// Physical addresses of all pages.
    pub fn frames(&self) -> Vec<usize> {
        self.frames.lock().clone()
    }

    /// Copies bytes at `off` into `buf`; returns the count (short at the end).
    pub fn read(&self, off: usize, buf: &mut [u8]) -> usize {
        let size = self.len_pages() * PAGE_SIZE;
        let n = buf.len().min(size.saturating_sub(off));
        let mut done = 0;
        while done < n {
            let o = off + done;
            let chunk = (PAGE_SIZE - o % PAGE_SIZE).min(n - done);
            let Some(pa) = self.page(o / PAGE_SIZE) else {
                break;
            };
            // SAFETY: an owned frame reachable through the direct map.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    (phys_to_virt(pa) + o % PAGE_SIZE) as *const u8,
                    buf[done..].as_mut_ptr(),
                    chunk,
                )
            };
            done += chunk;
        }
        done
    }

    /// Copies `data` to offset `off`; returns the count (short at the end).
    pub fn write(&self, off: usize, data: &[u8]) -> usize {
        let size = self.len_pages() * PAGE_SIZE;
        let n = data.len().min(size.saturating_sub(off));
        let mut done = 0;
        while done < n {
            let o = off + done;
            let chunk = (PAGE_SIZE - o % PAGE_SIZE).min(n - done);
            let Some(pa) = self.page(o / PAGE_SIZE) else {
                break;
            };
            // SAFETY: as in `read`.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    data[done..].as_ptr(),
                    (phys_to_virt(pa) + o % PAGE_SIZE) as *mut u8,
                    chunk,
                )
            };
            done += chunk;
        }
        done
    }
}

impl Drop for SharedPages {
    fn drop(&mut self) {
        let frames: Vec<usize> = self.frames.lock().drain(..).collect();
        for pa in frames {
            frame::free_page(pa);
        }
    }
}
