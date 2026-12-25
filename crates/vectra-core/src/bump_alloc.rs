//! Audited, overflow-safe `no_std` static arena allocators.
//!
//! Consolidates the 4 previously duplicated allocators (`vectra-host`,
//! `firmware/mainboard`, `firmware/toolhead`, `vectra-emulator-wasm`) into
//! a single TCB module with checked pointer arithmetic:
//! - [`BumpAllocator<N>`]: lock-free CAS bump allocator (IRQ-safe on Cortex-M4
//!   and zero-overhead on single-threaded `wasm32`).
//! - [`FreeListBumpAllocator<N>`]: bounded TTAS-spinlocked bump allocator with
//!   a 64-slot best-fit free list, front-pad + tail-split conservation,
//!   adjacent-block coalescing, and double-free/overlap rejection.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Computes `(offset + align - 1) & !(align - 1)` and `aligned + size` using
/// checked arithmetic so pathological `Layout` sizes can never wrap around.
#[inline]
fn checked_align_and_end(offset: usize, align: usize, size: usize, cap: usize) -> Option<(usize, usize)> {
    let align_mask = align.checked_sub(1)?;
    let aligned = offset.checked_add(align_mask)? & !align_mask;
    let end = aligned.checked_add(size)?;
    if end > cap {
        return None;
    }
    Some((aligned, end))
}

/// Lock-free monotonic bump allocator over a statically sized `N`-byte arena.
/// Safe to use from Cortex-M4 ISRs (never spins) and `wasm32` targets.
#[repr(align(16))]
pub struct BumpAllocator<const N: usize> {
    arena: UnsafeCell<[u8; N]>,
    offset: AtomicUsize,
}

// SAFETY: `offset` is updated exclusively via atomic CAS; each successful CAS
// hands out a strictly disjoint byte slice `[aligned, end)` inside `arena`.
unsafe impl<const N: usize> Sync for BumpAllocator<N> {}

impl<const N: usize> BumpAllocator<N> {
    /// Creates an empty `N`-byte bump allocator.
    pub const fn new() -> Self {
        Self {
            arena: UnsafeCell::new([0u8; N]),
            offset: AtomicUsize::new(0),
        }
    }

    /// Bytes currently allocated from the arena.
    #[inline]
    pub fn used_bytes(&self) -> usize {
        self.offset.load(Ordering::Relaxed)
    }
}

impl<const N: usize> Default for BumpAllocator<N> {
    fn default() -> Self {
        Self::new()
    }
}

// SAFETY: Returns either `null_mut()` on OOM/overflow or a non-overlapping,
// `layout.align()`-aligned slice of `layout.size()` bytes within `self.arena`.
unsafe impl<const N: usize> GlobalAlloc for BumpAllocator<N> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let size = layout.size();
        let align = layout.align().max(1);
        let base = self.arena.get() as *mut u8;
        let base_addr = base as usize;

        loop {
            let cur = self.offset.load(Ordering::Relaxed);
            // Align the actual returned address (base_addr + cur), not just `cur`,
            // so alignments > 16 are also honored.
            let Some(cur_addr) = base_addr.checked_add(cur) else {
                return null_mut();
            };
            let Some(align_mask) = align.checked_sub(1) else {
                return null_mut();
            };
            let Some(aligned_addr) = cur_addr.checked_add(align_mask).map(|v| v & !align_mask)
            else {
                return null_mut();
            };
            let aligned_off = aligned_addr - base_addr;
            let Some(next) = aligned_off.checked_add(size) else {
                return null_mut();
            };
            if next > N {
                return null_mut();
            }
            if self
                .offset
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                // SAFETY: `aligned_off <= next <= N`, so `base.add(aligned_off)`
                // lies strictly within the `N`-byte `arena` allocation.
                return unsafe { base.add(aligned_off) };
            }
        }
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {
        // Monotonic bump allocator: reclamation is a no-op.
    }
}

const FREE_LIST_CAP: usize = 64;
const MIN_SPLIT_BLOCK: usize = 16;

#[derive(Copy, Clone)]
struct FreeBlock {
    offset: usize,
    size: usize,
}

impl FreeBlock {
    const EMPTY: Self = Self { offset: 0, size: 0 };
}

struct AllocLockGuard<'a>(&'a AtomicBool);

impl<'a> AllocLockGuard<'a> {
    #[inline]
    fn acquire(flag: &'a AtomicBool) -> Self {
        loop {
            while flag.load(Ordering::Relaxed) {
                core::hint::spin_loop();
            }
            if flag
                .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                return Self(flag);
            }
        }
    }
}

impl Drop for AllocLockGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Bounded bump allocator with a 64-slot best-fit free list, front/tail split
/// conservation, adjacent-block coalescing, and overlap/double-free rejection.
#[repr(align(16))]
pub struct FreeListBumpAllocator<const N: usize> {
    arena: UnsafeCell<[u8; N]>,
    offset: AtomicUsize,
    lock: AtomicBool,
    free_list: UnsafeCell<[FreeBlock; FREE_LIST_CAP]>,
    free_count: AtomicUsize,
}

// SAFETY: All accesses to `free_list`, `offset`, and `arena` allocations are
// serialized by `self.lock` (`AllocLockGuard`, Acquire/Release).
unsafe impl<const N: usize> Sync for FreeListBumpAllocator<N> {}

impl<const N: usize> FreeListBumpAllocator<N> {
    /// Creates an empty `N`-byte free-list bump allocator.
    pub const fn new() -> Self {
        Self {
            arena: UnsafeCell::new([0u8; N]),
            offset: AtomicUsize::new(0),
            lock: AtomicBool::new(false),
            free_list: UnsafeCell::new([FreeBlock::EMPTY; FREE_LIST_CAP]),
            free_count: AtomicUsize::new(0),
        }
    }

    /// High-water mark of arena bytes consumed.
    pub fn used_bytes(&self) -> usize {
        self.offset.load(Ordering::Relaxed)
    }

    /// Number of recycled blocks currently tracked in the free list.
    pub fn free_block_count(&self) -> usize {
        self.free_count.load(Ordering::Relaxed)
    }

    /// Inserts `[offset, offset + size)` into `list[0..*count]`, rejecting
    /// overlapping/double-free intervals and coalescing adjacent blocks.
    fn insert_and_coalesce(list: &mut [FreeBlock; FREE_LIST_CAP], count: &mut usize, mut offset: usize, mut size: usize) {
        let Some(mut end) = offset.checked_add(size) else {
            return;
        };

        // Reject any double-free or partially overlapping interval before mutating.
        for blk in list.iter().take(*count) {
            let blk_end = blk.offset.saturating_add(blk.size);
            if offset < blk_end && blk.offset < end {
                return;
            }
        }

        // Iteratively absorb any adjacent predecessor or successor blocks.
        let mut i = 0usize;
        while i < *count {
            let blk = list[i];
            let blk_end = blk.offset.saturating_add(blk.size);
            if blk_end == offset {
                offset = blk.offset;
                size = end - offset;
                *count -= 1;
                list[i] = list[*count];
                list[*count] = FreeBlock::EMPTY;
                // Restart scan so chained merges (left + new + right) always complete.
                i = 0;
            } else if end == blk.offset {
                end = blk_end;
                size = end - offset;
                *count -= 1;
                list[i] = list[*count];
                list[*count] = FreeBlock::EMPTY;
                i = 0;
            } else {
                i += 1;
            }
        }

        if *count < FREE_LIST_CAP {
            list[*count] = FreeBlock { offset, size };
            *count += 1;
        }
    }
}

impl<const N: usize> Default for FreeListBumpAllocator<N> {
    fn default() -> Self {
        Self::new()
    }
}

// SAFETY: Serialized by `AllocLockGuard`; every returned pointer is aligned to
// `layout.align()`, lies within `[arena, arena + N)`, and does not overlap any
// live allocation.
unsafe impl<const N: usize> GlobalAlloc for FreeListBumpAllocator<N> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let size = layout.size().max(1);
        let align = layout.align().max(1);
        let _guard = AllocLockGuard::acquire(&self.lock);

        let base = self.arena.get() as *mut u8;
        let base_addr = base as usize;
        // SAFETY: Exclusive access guaranteed by `_guard`.
        let list = unsafe { &mut *self.free_list.get() };
        let mut count = self.free_count.load(Ordering::Relaxed);

        let mut best_idx: Option<usize> = None;
        let mut best_waste = usize::MAX;
        let mut best_aligned_off = 0usize;

        for (i, blk) in list.iter().enumerate().take(count) {
            let Some(blk_end) = blk.offset.checked_add(blk.size) else {
                continue;
            };
            let Some(blk_addr) = base_addr.checked_add(blk.offset) else {
                continue;
            };
            let Some(align_mask) = align.checked_sub(1) else {
                continue;
            };
            let Some(aligned_addr) = blk_addr.checked_add(align_mask).map(|v| v & !align_mask)
            else {
                continue;
            };
            let aligned_off = aligned_addr - base_addr;
            let Some(need_end) = aligned_off.checked_add(size) else {
                continue;
            };
            if need_end <= blk_end {
                let front_pad = aligned_off - blk.offset;
                let tail_pad = blk_end - need_end;
                // Count total unallocated remainder (front_pad + tail_pad) so
                // aligned blocks beat misaligned blocks of equal size.
                let waste = front_pad + tail_pad;
                if waste < best_waste {
                    best_waste = waste;
                    best_idx = Some(i);
                    best_aligned_off = aligned_off;
                }
            }
        }

        if let Some(idx) = best_idx {
            let blk = list[idx];
            let blk_end = blk.offset + blk.size;
            let need_end = best_aligned_off + size;
            let front_pad = best_aligned_off - blk.offset;
            let tail = blk_end - need_end;

            // Remove chosen block first, then re-insert any preserved front/tail slices.
            count -= 1;
            list[idx] = list[count];
            list[count] = FreeBlock::EMPTY;

            if front_pad >= MIN_SPLIT_BLOCK {
                Self::insert_and_coalesce(list, &mut count, blk.offset, front_pad);
            }
            if tail >= MIN_SPLIT_BLOCK {
                Self::insert_and_coalesce(list, &mut count, need_end, tail);
            }
            self.free_count.store(count, Ordering::Relaxed);
            // SAFETY: `best_aligned_off + size <= blk_end <= N`.
            return unsafe { base.add(best_aligned_off) };
        }

        // Fall back to monotonic bump with checked alignment against `base_addr`.
        let cur = self.offset.load(Ordering::Relaxed);
        let Some(cur_addr) = base_addr.checked_add(cur) else {
            return null_mut();
        };
        let Some((aligned_addr, _)) =
            checked_align_and_end(cur_addr, align, size, usize::MAX)
        else {
            return null_mut();
        };
        let aligned_off = aligned_addr - base_addr;
        let Some(next) = aligned_off.checked_add(size) else {
            return null_mut();
        };
        if next > N {
            return null_mut();
        }
        self.offset.store(next, Ordering::Relaxed);
        // SAFETY: `aligned_off + size == next <= N`.
        unsafe { base.add(aligned_off) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let size = layout.size().max(1);
        let _guard = AllocLockGuard::acquire(&self.lock);
        let base = self.arena.get() as usize;
        let p = ptr as usize;
        if p < base {
            return;
        }
        let offset = p - base;
        if offset.checked_add(size).is_none_or(|end| end > N) {
            return;
        }
        let mut count = self.free_count.load(Ordering::Relaxed);
        // SAFETY: Exclusive access guaranteed by `_guard`.
        let list = unsafe { &mut *self.free_list.get() };
        Self::insert_and_coalesce(list, &mut count, offset, size);
        self.free_count.store(count, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::{BumpAllocator, FreeListBumpAllocator, FREE_LIST_CAP};
    use core::alloc::{GlobalAlloc, Layout};

    #[test]
    fn contract_bump_allocator_alignment_disjoint_and_oom() {
        let a: BumpAllocator<2048> = BumpAllocator::new();
        let aligns = [1usize, 8, 16, 32, 64];
        let mut intervals: std::vec::Vec<(usize, usize)> = std::vec::Vec::new();

        for &align in &aligns {
            let layout = Layout::from_size_align(align, align).ok();
            let Some(layout) = layout else {
                panic!("valid power-of-two layout");
            };
            // SAFETY: testing allocator contract with valid layout.
            let p = unsafe { a.alloc(layout) };
            assert!(!p.is_null(), "alloc must succeed for align={align}");
            let addr = p as usize;
            assert_eq!(addr % align, 0, "pointer must satisfy align={align}");
            intervals.push((addr, addr + align));
        }

        // Verify strict pairwise disjointness of all live allocations.
        for i in 0..intervals.len() {
            for j in (i + 1)..intervals.len() {
                let (s1, e1) = intervals[i];
                let (s2, e2) = intervals[j];
                assert!(e1 <= s2 || e2 <= s1, "allocations overlapped");
            }
        }

        // OOM must return null without advancing offset.
        let used_before = a.used_bytes();
        let too_big = Layout::from_size_align(4096, 8).ok();
        let Some(too_big) = too_big else {
            panic!("valid layout");
        };
        // SAFETY: testing OOM contract.
        assert!(unsafe { a.alloc(too_big) }.is_null());
        assert_eq!(a.used_bytes(), used_before);
    }

    #[test]
    fn contract_bump_allocator_rejects_huge_alignment_overflow() {
        let a: BumpAllocator<1024> = BumpAllocator::new();
        let huge = Layout::from_size_align(1, 1 << 28).ok();
        let Some(huge) = huge else {
            panic!("valid layout");
        };
        // SAFETY: adversarial alignment overflow test.
        assert!(unsafe { a.alloc(huge) }.is_null());
        assert_eq!(a.used_bytes(), 0);
    }

    #[test]
    fn contract_freelist_coalesces_adjacent_blocks_past_cap() {
        let a: FreeListBumpAllocator<8192> = FreeListBumpAllocator::new();
        let small = Layout::from_size_align(16, 16).ok();
        let Some(small) = small else {
            panic!("valid layout");
        };
        let mut ptrs = std::vec::Vec::new();
        for _ in 0..(FREE_LIST_CAP + 32) {
            // SAFETY: valid layout.
            let p = unsafe { a.alloc(small) };
            assert!(!p.is_null());
            ptrs.push(p);
        }
        // Freeing all adjacent blocks must coalesce them into 1 single block instead of leaking past 64.
        for p in ptrs {
            // SAFETY: `p` came from `a.alloc(small)`.
            unsafe { a.dealloc(p, small) };
        }
        assert_eq!(a.free_block_count(), 1, "adjacent frees must coalesce into 1 block");

        // Re-allocating the entire coalesced span must reuse without advancing high-water mark.
        let used_before = a.used_bytes();
        let big = Layout::from_size_align(16 * (FREE_LIST_CAP + 32), 16).ok();
        let Some(big) = big else {
            panic!("valid layout");
        };
        // SAFETY: valid layout.
        let reused = unsafe { a.alloc(big) };
        assert!(!reused.is_null());
        assert_eq!(a.used_bytes(), used_before);
    }

    #[test]
    fn contract_freelist_rejects_double_free_and_oob() {
        let a: FreeListBumpAllocator<1024> = FreeListBumpAllocator::new();
        let l = Layout::from_size_align(32, 16).ok();
        let Some(l) = l else {
            panic!("valid layout");
        };
        // SAFETY: valid layout.
        let p = unsafe { a.alloc(l) };
        assert!(!p.is_null());
        // SAFETY: first free is valid; second is adversarial double-free test.
        unsafe { a.dealloc(p, l) };
        assert_eq!(a.free_block_count(), 1);
        unsafe { a.dealloc(p, l) };
        assert_eq!(a.free_block_count(), 1, "double-free must not duplicate free-list entries");
        // SAFETY: adversarial OOB null pointer test.
        unsafe { a.dealloc(core::ptr::null_mut(), l) };
        assert_eq!(a.free_block_count(), 1);
    }

    #[test]
    fn contract_freelist_preserves_front_alignment_hole() {
        let a: FreeListBumpAllocator<4096> = FreeListBumpAllocator::new();
        // Allocate 256-byte block, free it, then allocate 64-byte 64-aligned inside it
        // after an initial 16-byte shift so front_pad >= 16 when base is 16-aligned.
        let l16 = Layout::from_size_align(16, 16).ok();
        let l256 = Layout::from_size_align(256, 16).ok();
        let l64 = Layout::from_size_align(64, 64).ok();
        let (Some(l16), Some(l256), Some(l64)) = (l16, l256, l64) else {
            panic!("valid layouts");
        };
        // SAFETY: valid layouts.
        let _shift = unsafe { a.alloc(l16) };
        let big = unsafe { a.alloc(l256) };
        assert!(!big.is_null());
        unsafe { a.dealloc(big, l256) };
        assert_eq!(a.free_block_count(), 1);
        let mid = unsafe { a.alloc(l64) };
        assert!(!mid.is_null());
        assert_eq!((mid as usize) % 64, 0);
        // At least the tail slice (and front slice if misaligned) must remain tracked.
        assert!(a.free_block_count() >= 1);
    }
}
