//! 1 MB low-memory slicing budget: config, heap accounting, pooled buffers.
//!
//! `no_std` compatible. Tracks explicit slicing heaps (triangles, contours,
//! packets, output staging) against a 1 MiB cap. OS process RSS is reported
//! separately for transparency but is NOT the gated metric: a `std` Rust
//! binary plus code pages always exceeds 1 MiB resident.

extern crate alloc;

use alloc::vec::Vec;
use core::sync::atomic::{AtomicUsize, Ordering};

/// Hard 1 MiB slicing-heap budget (bytes).
pub const LOWMEM_MAX_HEAP_BYTES: usize = 1024 * 1024;
/// Streaming output staging per flush (bytes). 4 KiB keeps write syscalls
/// amortized without denting the budget.
pub const LOWMEM_OUT_BUF_BYTES: usize = 4 * 1024;
/// File ingest chunk (bytes). 8 KiB bounds the parse window for ASCII STL.
pub const LOWMEM_INGEST_CHUNK_BYTES: usize = 8 * 1024;
/// Max triangles held resident per chunk when spilling is active.
/// 2048 * 20 B = 40 KiB.
pub const LOWMEM_CHUNK_TRIS: usize = 2048;

/// Pooled per-layer scratch buffers, reused via `clear()` to avoid reallocation.
pub struct PooledLayerBuffers {
    pub segs: Vec<crate::mesh_slicer::SliceSegment2D>,
    pub contours: Vec<crate::mesh_slicer::PolygonContour2D>,
}

impl PooledLayerBuffers {
    pub fn new() -> Self {
        Self {
            segs: Vec::new(),
            contours: Vec::new(),
        }
    }
    pub fn clear(&mut self) {
        self.segs.clear();
        self.contours.clear();
    }
}

impl Default for PooledLayerBuffers {
    fn default() -> Self {
        Self::new()
    }
}

/// Explicit heap budget counter for slicing data structures.
pub struct HeapBudget {
    current: AtomicUsize,
    peak: AtomicUsize,
    limit: usize,
}

impl HeapBudget {
    pub const fn new(limit: usize) -> Self {
        Self {
            current: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            limit,
        }
    }
    pub fn reset(&self) {
        self.current.store(0, Ordering::SeqCst);
        self.peak.store(0, Ordering::SeqCst);
    }
    pub fn account_alloc(&self, bytes: usize) {
        let cur = self.current.fetch_add(bytes, Ordering::SeqCst) + bytes;
        let mut peak = self.peak.load(Ordering::SeqCst);
        while cur > peak {
            match self
                .peak
                .compare_exchange(peak, cur, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => break,
                Err(v) => peak = v,
            }
        }
    }
    pub fn account_free(&self, bytes: usize) {
        self.current.fetch_sub(
            bytes.min(self.current.load(Ordering::SeqCst)),
            Ordering::SeqCst,
        );
    }
    pub fn peak(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }
    pub fn current(&self) -> usize {
        self.current.load(Ordering::SeqCst)
    }
    pub fn check(&self) -> Result<(), &'static str> {
        if self.peak() > self.limit {
            return Err("lowmem heap budget exceeded");
        }
        Ok(())
    }
}

/// Global slicing-heap budget for the 1 MB mode.
pub static LOWMEM_BUDGET: HeapBudget = HeapBudget::new(LOWMEM_MAX_HEAP_BYTES);

/// Estimate resident heap for a slice job without measuring allocator internals.
pub fn estimate_heap_bytes(
    triangle_count: usize,
    window_layers: usize,
    packets_in_flight: usize,
) -> usize {
    let tris = triangle_count * 20;
    let ring = window_layers * 4096;
    let pkts = packets_in_flight * 108;
    // VPB1 streaming encodes one layer block into a reusable scratch buffer
    // (108 B per packet, the same width as the in-flight packet structs) plus
    // the 4 KiB BufWriter staging buffer.
    tris + ring + pkts + packets_in_flight * 108 + LOWMEM_OUT_BUF_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimate_cube_fits_1mb() {
        let est = estimate_heap_bytes(12, 8, 512);
        // 12*20 triangle bytes + 8*4096 ring bytes + 512*108 packet bytes
        // + one 512*108 layer-block scratch + one 4096-byte BufWriter buffer.
        assert_eq!(est, 147_696);
        assert!(
            est < LOWMEM_MAX_HEAP_BYTES,
            "cube estimate {} exceeds 1MB",
            est
        );
    }

    #[test]
    fn estimate_benchy_scale_exceeds_resident_budget() {
        // 214k triangles * 20 B = 4.3 MB resident: must spill to disk + page.
        let est = estimate_heap_bytes(214_000, 8, 512);
        assert!(est > LOWMEM_MAX_HEAP_BYTES);
    }

    #[test]
    fn heap_budget_tracks_peak() {
        let b = HeapBudget::new(LOWMEM_MAX_HEAP_BYTES);
        b.account_alloc(512 * 1024);
        b.account_free(256 * 1024);
        b.account_alloc(256 * 1024);
        assert_eq!(b.peak(), 512 * 1024);
        assert!(b.check().is_ok());
    }
}
