//! Inter-Core SPSC Lockless Trajectory Channel (`ipc.rs`).
//!
//! High-frequency communication between Core 0 (Producer: `TesseraSlice` / Ingestion)
//! and Core 1 (Consumer: $4\text{ kHz}$ Kinodynamic Engine) operates through a lockless
//! Single-Producer Single-Consumer (`SharedTrajectoryQueue`) ring buffer located at
//! physical address `0x4044_4000`.
//! Cache line thrashing (false sharing) is eliminated by enforcing 64-byte alignment
//! (`#[repr(C, align(64))]`) matching the ARM Cortex-A7 L1 data cache line size, paired
//! with Release/Acquire atomic ordering and hardware `dmb sy` memory barriers.

use crate::boot::memory_barrier_dmb;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicUsize, Ordering};
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

/// Failure mode when a ring-buffer producer finds no free slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpscPushError {
    /// The queue is full; the producer must retry after the consumer drains a slot.
    Full,
}

/// Issues an ARMv7-A `dmb sy` memory barrier.
#[inline(always)]
pub fn dmb_sy() {
    memory_barrier_dmb();
}

pub const RING_CAPACITY: usize = 256;

/// Zero-initialized default constant for `VectraIrQuinticSplinePacket`.
pub const ZERO_VECTRA_IR_PACKET: VectraIrQuinticSplinePacket = VectraIrQuinticSplinePacket {
    poly_x: [0.0; 6],
    poly_y: [0.0; 6],
    poly_z: [0.0; 6],
    area_poly: [0.0; 4],
    duration_ticks: 0,
    target_extruder_mm: 0.0,
    target_hotend_temp_c: 0.0,
    part_fan_pwm: 0,
    reserved_pad: 0,
    feedforward_flags: FeedforwardEventFlags(0),
    crc32c: 0,
};

/// Cache-line-aligned ($64\text{ B}$) Quintic Polynomial Trajectory Segment passed from Core 0 to Core 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C, align(64))]
pub struct TrajectorySegment {
    pub poly_x: [f32; 6],
    pub poly_y: [f32; 6],
    pub poly_z: [f32; 6],
    pub duration_ticks: u32,
    pub target_extruder_pos: f32,
}

/// Cache-line-aligned ($64\text{ B}$) Atomic Index Wrapper preventing L1 false sharing between Core 0 and Core 1.
#[repr(C, align(64))]
pub struct CacheAlignedAtomicUsize(pub AtomicUsize);

/// Lockless Single-Producer Single-Consumer Ring Buffer mapped at `0x4044_4000`.
#[repr(C, align(64))]
pub struct SharedTrajectoryQueue {
    buffer: [TrajectorySegment; RING_CAPACITY],
    head: CacheAlignedAtomicUsize, // Written by Core 0 (Producer)
    tail: CacheAlignedAtomicUsize, // Written by Core 1 (Consumer)
}

impl Default for SharedTrajectoryQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedTrajectoryQueue {
    pub const fn new() -> Self {
        Self {
            buffer: [TrajectorySegment {
                poly_x: [0.0; 6],
                poly_y: [0.0; 6],
                poly_z: [0.0; 6],
                duration_ticks: 0,
                target_extruder_pos: 0.0,
            }; RING_CAPACITY],
            head: CacheAlignedAtomicUsize(AtomicUsize::new(0)),
            tail: CacheAlignedAtomicUsize(AtomicUsize::new(0)),
        }
    }

    /// Returns the number of segments currently queued in the ring buffer.
    #[inline(always)]
    pub fn len(&self) -> usize {
        let head = self.head.0.load(Ordering::Acquire);
        let tail = self.tail.0.load(Ordering::Acquire);
        head.wrapping_sub(tail)
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Pushes a `TrajectorySegment` from Core 0 into the SPSC ring buffer.
    #[inline(always)]
    pub fn push(&mut self, segment: TrajectorySegment) -> Result<(), SpscPushError> {
        let head = self.head.0.load(Ordering::Relaxed);
        let tail = self.tail.0.load(Ordering::Acquire);
        if head.wrapping_sub(tail) >= RING_CAPACITY {
            return Err(SpscPushError::Full);
        }
        self.buffer[head % RING_CAPACITY] = segment;
        memory_barrier_dmb();
        self.head.0.store(head.wrapping_add(1), Ordering::Release);
        Ok(())
    }

    /// Pops the next `TrajectorySegment` on Core 1 for $4\text{ kHz}$ kinodynamic evaluation.
    #[inline(always)]
    pub fn pop(&mut self) -> Option<TrajectorySegment> {
        let tail = self.tail.0.load(Ordering::Relaxed);
        let head = self.head.0.load(Ordering::Acquire);
        if tail == head {
            return None;
        }
        let segment = self.buffer[tail % RING_CAPACITY];
        memory_barrier_dmb();
        self.tail.0.store(tail.wrapping_add(1), Ordering::Release);
        Some(segment)
    }

    /// Returns ring occupancy in per-mille (`0..=1000`) for dynamic flow control.
    #[inline(always)]
    pub fn utilization_per_mille(&self) -> u16 {
        let length = self.len().min(RING_CAPACITY);
        ((length as u64 * 1000) / (RING_CAPACITY as u64)) as u16
    }
}

/// Lockless Single-Producer Single-Consumer (SPSC) Ring Buffer for `VectraIrQuinticSplinePacket`s.
///
/// Supports bulk zero-copy batch push and pop operations with a single `dmb_sy()` barrier
/// to minimize ARM Cortex-A7 L1 cache-coherency bus stalls.
#[repr(C, align(64))]
pub struct VectraIrRingBuffer<const N: usize> {
    buffer: UnsafeCell<[VectraIrQuinticSplinePacket; N]>,
    head: CacheAlignedAtomicUsize, // Written by Producer (Core 0)
    tail: CacheAlignedAtomicUsize, // Written by Consumer (Core 1)
}

unsafe impl<const N: usize> Sync for VectraIrRingBuffer<N> {}
unsafe impl<const N: usize> Send for VectraIrRingBuffer<N> {}

impl<const N: usize> VectraIrRingBuffer<N> {
    pub const fn new() -> Self {
        Self {
            buffer: UnsafeCell::new([ZERO_VECTRA_IR_PACKET; N]),
            head: CacheAlignedAtomicUsize(AtomicUsize::new(0)),
            tail: CacheAlignedAtomicUsize(AtomicUsize::new(0)),
        }
    }

    #[inline(always)]
    pub fn capacity(&self) -> usize {
        N
    }

    /// Returns the number of packets currently queued in the ring buffer.
    #[inline(always)]
    pub fn len(&self) -> usize {
        let head = self.head.0.load(Ordering::Acquire);
        let tail = self.tail.0.load(Ordering::Acquire);
        head.wrapping_sub(tail)
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline(always)]
    pub fn is_full(&self) -> bool {
        self.len() >= N
    }

    /// Returns ring occupancy in per-mille (`0..=1000`) for dynamic flow control and PLL clock pacing.
    #[inline(always)]
    pub fn utilization_per_mille(&self) -> u16 {
        if N == 0 {
            return 0;
        }
        let length = self.len().min(N);
        ((length as u64 * 1000) / (N as u64)) as u16
    }

    /// Pushes as many packets as fit in a single bulk write before issuing a single `dmb_sy()` barrier,
    /// minimizing Cortex-A7 L1 cache-coherency bus stalls.
    pub fn push_batch_slice(&self, packets: &[VectraIrQuinticSplinePacket]) -> usize {
        if N == 0 || packets.is_empty() {
            return 0;
        }
        let head = self.head.0.load(Ordering::Relaxed);
        let tail = self.tail.0.load(Ordering::Acquire);
        let occupied = head.wrapping_sub(tail);
        if occupied >= N {
            return 0;
        }
        let available = N - occupied;
        let to_push = packets.len().min(available);
        if to_push == 0 {
            return 0;
        }

        let buf = unsafe { &mut *self.buffer.get() };
        for (i, &packet) in packets.iter().take(to_push).enumerate() {
            let slot = head.wrapping_add(i) % N;
            buf[slot] = packet;
        }

        dmb_sy();
        self.head
            .0
            .store(head.wrapping_add(to_push), Ordering::Release);
        to_push
    }

    /// Pops up to `out_buf.len()` packets in a single bulk read with one `dmb_sy()` barrier.
    pub fn pop_batch_slice(&self, out_buf: &mut [VectraIrQuinticSplinePacket]) -> usize {
        if N == 0 || out_buf.is_empty() {
            return 0;
        }
        let tail = self.tail.0.load(Ordering::Relaxed);
        let head = self.head.0.load(Ordering::Acquire);
        let available = head.wrapping_sub(tail);
        if available == 0 {
            return 0;
        }
        let to_pop = out_buf.len().min(available);
        if to_pop == 0 {
            return 0;
        }

        let buf = unsafe { &*self.buffer.get() };
        for (i, out) in out_buf.iter_mut().take(to_pop).enumerate() {
            let slot = tail.wrapping_add(i) % N;
            *out = buf[slot];
        }

        dmb_sy();
        self.tail
            .0
            .store(tail.wrapping_add(to_pop), Ordering::Release);
        to_pop
    }

    /// Pushes a single packet into the ring buffer.
    pub fn push(&self, packet: VectraIrQuinticSplinePacket) -> Result<(), SpscPushError> {
        if self.push_batch_slice(&[packet]) == 1 {
            Ok(())
        } else {
            Err(SpscPushError::Full)
        }
    }

    /// Pops a single packet from the ring buffer.
    pub fn pop(&self) -> Option<VectraIrQuinticSplinePacket> {
        let mut out = [ZERO_VECTRA_IR_PACKET; 1];
        if self.pop_batch_slice(&mut out) == 1 {
            Some(out[0])
        } else {
            None
        }
    }
}

impl<const N: usize> Default for VectraIrRingBuffer<N> {
    fn default() -> Self {
        Self::new()
    }
}
