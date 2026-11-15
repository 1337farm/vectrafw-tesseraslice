//! Bounded bump + free-list static allocator for the bare-metal host runtime
//! (`firmware/host`). FW-09 fix: the old pure bump allocator never freed, so a
//! long uptime session grew monotonically to arena exhaustion (alloc -> null ->
//! abort). This allocator keeps a bounded best-fit free list (64 slots) guarded
//! by a spinlock: `dealloc` returns blocks to the list, `alloc` reuses a fitting
//! block (split when the remainder is ≥ 16 B) before bumping. Free list full →
//! dealloc is a no-op (bounded, never corrupts). Arena exhausted → alloc returns
//! null, same deterministic fallback as before.
// (`no_std` is declared at the crate root; inner attributes are only valid there.)

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// One freed block in the bounded free list.
#[derive(Clone, Copy)]
struct FreeBlock {
    ptr: usize,
    size: usize,
}

pub const FREE_LIST_CAP: usize = 64;

/// Fixed-size static heap allocator: bump region + bounded best-fit free list.
pub struct BumpAllocator<const N: usize> {
    arena: UnsafeCell<[u8; N]>,
    offset: AtomicUsize,
    lock: AtomicBool,
    free_count: AtomicUsize,
    free_list: UnsafeCell<[FreeBlock; FREE_LIST_CAP]>,
}

unsafe impl<const N: usize> Sync for BumpAllocator<N> {}

impl<const N: usize> Default for BumpAllocator<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> BumpAllocator<N> {
    pub const fn new() -> Self {
        Self {
            arena: UnsafeCell::new([0u8; N]),
            offset: AtomicUsize::new(0),
            lock: AtomicBool::new(false),
            free_count: AtomicUsize::new(0),
            free_list: UnsafeCell::new([FreeBlock { ptr: 0, size: 0 }; FREE_LIST_CAP]),
        }
    }

    fn lock(&self) {
        while self
            .lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
    }

    fn unlock(&self) {
        self.lock.store(false, Ordering::Release);
    }
}

unsafe impl<const N: usize> GlobalAlloc for BumpAllocator<N> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let align = layout.align();
        let size = layout.size();
        self.lock();
        // Best-fit search over the free list.
        let list = unsafe { &mut *self.free_list.get() };
        let count = self.free_count.load(Ordering::Relaxed).min(FREE_LIST_CAP);
        let mut best: Option<usize> = None;
        for i in 0..count {
            let b = list[i];
            let aligned = (b.ptr + align - 1) & !(align - 1);
            let pad = aligned - b.ptr;
            if pad + size <= b.size && (best.is_none() || b.size < list[best.unwrap()].size) {
                best = Some(i);
            }
        }
        if let Some(i) = best {
            let b = list[i];
            let aligned = (b.ptr + align - 1) & !(align - 1);
            let pad = aligned - b.ptr;
            let remaining = b.size - pad - size;
            if remaining >= 16 {
                list[i] = FreeBlock {
                    ptr: aligned + size,
                    size: remaining,
                };
            } else {
                list.swap(i, count - 1);
                self.free_count.store(count - 1, Ordering::Relaxed);
            }
            self.unlock();
            return aligned as *mut u8;
        }
        // Bump path (unchanged semantics).
        let cur = self.offset.load(Ordering::Relaxed);
        let aligned = (cur + align - 1) & !(align - 1);
        let next = aligned + size;
        if next > N {
            self.unlock();
            return core::ptr::null_mut();
        }
        self.offset.store(next, Ordering::Relaxed);
        self.unlock();
        let base = self.arena.get() as *mut u8;
        unsafe { base.add(aligned) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let size = layout.size();
        if size == 0 || ptr.is_null() {
            return;
        }
        self.lock();
        let count = self.free_count.load(Ordering::Relaxed);
        if count < FREE_LIST_CAP {
            let list = unsafe { &mut *self.free_list.get() };
            list[count] = FreeBlock {
                ptr: ptr as usize,
                size,
            };
            self.free_count.store(count + 1, Ordering::Relaxed);
        }
        self.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freed_block_is_reused() {
        let a: BumpAllocator<4096> = BumpAllocator::new();
        let l = Layout::from_size_align(128, 8).unwrap();
        let p1 = unsafe { a.alloc(l) };
        assert!(!p1.is_null());
        unsafe { a.dealloc(p1, l) };
        let p2 = unsafe { a.alloc(l) };
        assert_eq!(p1, p2, "freed block must be reused (best-fit)");
    }

    #[test]
    fn exhaustion_returns_null_not_abort() {
        let a: BumpAllocator<256> = BumpAllocator::new();
        let l = Layout::from_size_align(128, 8).unwrap();
        let p1 = unsafe { a.alloc(l) };
        let p2 = unsafe { a.alloc(l) };
        let p3 = unsafe { a.alloc(l) };
        assert!(!p1.is_null() && !p2.is_null());
        assert!(
            p3.is_null(),
            "arena exhausted -> null (deterministic fallback)"
        );
        unsafe { a.dealloc(p1, l) };
        let p4 = unsafe { a.alloc(l) };
        assert_eq!(p1, p4, "after free, the block is reusable again");
    }

    #[test]
    fn split_keeps_tail_for_smaller_alloc() {
        let a: BumpAllocator<4096> = BumpAllocator::new();
        let big = Layout::from_size_align(1024, 8).unwrap();
        let p = unsafe { a.alloc(big) };
        unsafe { a.dealloc(p, big) };
        let small = Layout::from_size_align(64, 8).unwrap();
        let q = unsafe { a.alloc(small) };
        assert_eq!(p, q, "small alloc takes the front of the freed block");
        let q2 = unsafe { a.alloc(small) };
        assert_eq!(
            q2 as usize,
            p as usize + 64,
            "split tail serves the next alloc"
        );
    }

    #[test]
    fn free_list_full_drops_safely() {
        let a: BumpAllocator<{ 1 << 16 }> = BumpAllocator::new();
        let l = Layout::from_size_align(16, 8).unwrap();
        let mut ptrs = [0usize; FREE_LIST_CAP + 8];
        for slot in ptrs.iter_mut() {
            let p = unsafe { a.alloc(l) };
            assert!(!p.is_null());
            *slot = p as usize;
        }
        for &p in &ptrs {
            unsafe { a.dealloc(p as *mut u8, l) };
        }
        assert_eq!(a.free_count.load(Ordering::Relaxed), FREE_LIST_CAP);
        // still functional: one reuse works
        let q = unsafe { a.alloc(l) };
        assert!(ptrs.contains(&(q as usize)));
    }
}
