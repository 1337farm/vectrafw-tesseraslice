//! Perf stage ledger — opt-in per-stage accounting for the slicing pipeline.
//!
//! `stage()` is the only entry point. Without the `perf-profile` feature it is a
//! bare call: no clock read, no atomics, and the wrapper compiles away, so ship
//! builds (`no_std`, firmware, wasm) are unchanged. With the feature (host builds
//! only — it links `std` for `Instant`) every wrapped pass adds its wall time and
//! call count to a fixed-size table that the audit tool reads back:
//!
//! ```text
//! cargo run -p vectra-cli --example audit_perf_algorithms --features perf-profile
//! ```
//!
//! The table answers the performance question the checklist asks for: which pass of
//! `execute_full_layer_with_infill_supports_and_lookahead` actually spends the
//! slice's wall clock, and how much of it is repeated work (call count).
//!
//! # System-level performance log
//!
//! On top of the per-stage table this module is the slicer's durable perf log:
//! a run is delimited by [`begin_run`]/[`finish_run`], each layer contributes one
//! row of per-stage deltas, and `finish_run` renders a **size-capped** JSON
//! artifact. Two guarantees are enforced by construction, not by convention:
//!
//! * **No cost when off.** The whole module is behind `perf-profile`; without it
//!   `stage()` is `f()`, `begin_layer()` is a zero-sized no-op and `finish_run()`
//!   returns `None`, so a ship build carries no clock read, no atomic and no
//!   buffer.
//! * **No unbounded artifact.** [`ARTIFACT_CAP_BYTES`] is a hard ceiling. Rows
//!   are subsampled by a stride (and the `truncated`/`layer_stride` fields say
//!   so) until the rendered text fits, so a 10 000-layer model cannot produce a
//!   multi-megabyte file. The artifact also carries its own measured overhead
//!   ([`overhead_pct`](RunArtifact)), which is what makes "this does not slow the
//!   slicer" a number instead of a claim.

use alloc::string::String;
use alloc::vec::Vec;

/// One accounting bucket per pipeline stage. `ALL` order is the `as usize` index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Nesting,
    Adhesion,
    Walls,
    Infill,
    Bridging,
    /// Previous-layer parity index rebuild inside `collect_bridge_spans`.
    BridgeIndex,
    MedialFill,
    Clip,
    Travel,
    Encode,
    /// Front end: `ActiveSweepPlaneHorizon::advance_and_slice` (mesh plane intersection).
    MeshSlice,
    /// Front end: `stitch_segments_topological_fixed_point` (contour assembly).
    Stitch,
    /// Front end: `precompute_overhang_centroids` (support seeds over the whole mesh).
    SupportSeeds,
    /// Front end: per-layer `.vir` container write.
    Export,
    /// Per-layer overhang support generation (organic tree branches).
    Support,
    /// Per-layer entity scan + Kahn DAG topological order.
    PrintOrder,
    /// Every `spawn_perimeter` world insertion, wherever it is called from.
    Spawn,
    /// `SolidLayersPass` construction per solid branch.
    SolidPassCtor,
    /// `combine_skin_and_sparse_infill` merge of classified + pattern beads.
    SkinMerge,
    /// `SolidLayersPass` classifier build + classified infill generation.
    SkinClassify,
    /// The classifier build alone (`LayerCoverage::new` over the lookahead stacks).
    SolidClassifierBuild,
    /// The classified infill generation alone.
    SolidClassifiedGen,
    /// Solid-skin / sparse infill generation for one island (`infill_beads` chain).
    SkinGen,
    /// `anchor_infill_ends` (infill end anchoring into the innermost wall).
    InfillAnchor,
    /// `expanded_holes` outsetting before solid skin generation.
    HoleExpand,
    /// Anchor-ring generation on top solid layers (`generate_multiwall_perimeters`).
    AnchorRings,
    /// Bead veto/clip helpers (`spawn_bead_if_inside_solid_with_bounds`,
    /// `spawn_wall_bead_clipped_to_solid`), called from every generating pass.
    BeadClip,
    /// Per-island ring loop inside the wall body (`for (ring, poly) in rings`).
    WallRings,
    /// Per-island remainder after the ring loop: skin infill/walls and bead assembly.
    SkinWalls,
    /// Solid-region build (`SolidRegion::with_nesting`) from slice contours.
    Regions,
    /// Post-wall sections: brick stacking, mouse-ear pads, cooling fins, scarf seams.
    PostWall,
    /// Viscoelastic coasting / anti-ooze taper pass.
    Coasting,
    /// Per-layer bead grouping into the 12 print-order phases.
    OrderGroups,
    /// Z-Wave overhang observe (full-mesh scan per layer).
    ZWaveObserve,
    /// Z-Wave per-layer packet validation audit (horizon rasterize).
    ZWaveValidate,
    /// The self-measurement loop in [`finish_run`]: it times `stage()` against a
    /// bare closure to price one span, so it is diagnostic only.
    PerfProbe,
    /// Parent bucket: the whole per-layer pipeline call. Its children are the
    /// pipeline stages above, so it is excluded from instrumented totals (it
    /// would double-count) and only shows how much of the layer is *inside* the
    /// pipeline at all.
    LayerPass,
}

impl Stage {
    /// Every bucket, in table order.
    pub const ALL: [Stage; 37] = [
        Self::Nesting,
        Self::Adhesion,
        Self::Walls,
        Self::Infill,
        Self::Bridging,
        Self::BridgeIndex,
        Self::MedialFill,
        Self::Clip,
        Self::Travel,
        Self::Encode,
        Self::MeshSlice,
        Self::Stitch,
        Self::SupportSeeds,
        Self::Export,
        Self::Support,
        Self::PrintOrder,
        Self::Spawn,
        Self::SolidPassCtor,
        Self::SkinMerge,
        Self::SkinClassify,
        Self::SolidClassifierBuild,
        Self::SolidClassifiedGen,
        Self::SkinGen,
        Self::InfillAnchor,
        Self::HoleExpand,
        Self::AnchorRings,
        Self::BeadClip,
        Self::WallRings,
        Self::SkinWalls,
        Self::Regions,
        Self::PostWall,
        Self::Coasting,
        Self::OrderGroups,
        Self::ZWaveObserve,
        Self::ZWaveValidate,
        Self::PerfProbe,
        Self::LayerPass,
    ];
    pub const COUNT: usize = Self::ALL.len();

    /// True for buckets that contain (or are nested inside) other buckets: their
    /// time is reported but excluded from the stage total, so it is never double
    /// counted. `Spawn` is called from inside several passes, which makes it
    /// nested by construction.
    pub const fn is_parent(self) -> bool {
        matches!(
            self,
            Self::LayerPass
                | Self::Spawn
                | Self::BeadClip
                | Self::WallRings
                | Self::SkinWalls
                | Self::InfillAnchor
                | Self::SkinGen
                | Self::SkinClassify
                | Self::SolidClassifierBuild
                | Self::SolidClassifiedGen
                | Self::PerfProbe
        )
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Nesting => "contour nesting",
            Self::Adhesion => "adhesion skirt/brim",
            Self::Walls => "multi-wall offsetting",
            Self::Infill => "infill + solid skin",
            Self::Bridging => "bridge spans",
            Self::BridgeIndex => "bridge parity index",
            Self::MedialFill => "medial-axis walls",
            Self::Clip => "solid-region clip",
            Self::Travel => "travel NN + 2-opt",
            Self::Encode => "spline encoding",
            Self::MeshSlice => "mesh plane slice",
            Self::Stitch => "contour stitching",
            Self::SupportSeeds => "support seeds",
            Self::Export => "vir layer write",
            Self::Support => "support generation",
            Self::PrintOrder => "entity scan + DAG order",
            Self::Spawn => "entity spawn (diagnostic)",
            Self::SolidPassCtor => "solid pass ctor",
            Self::SkinMerge => "skin + sparse merge",
            Self::SkinClassify => "solid classifier + classified infill",
            Self::SolidClassifierBuild => "classifier build",
            Self::SolidClassifiedGen => "classified infill gen",
            Self::SkinGen => "skin infill generation",
            Self::InfillAnchor => "infill end anchoring",
            Self::HoleExpand => "hole outsetting",
            Self::AnchorRings => "roof anchor rings",
            Self::BeadClip => "bead clip + veto (diagnostic)",
            Self::WallRings => "wall ring loop",
            Self::SkinWalls => "skin + bead assembly",
            Self::Regions => "solid-region build",
            Self::PostWall => "brick/fins/scarf",
            Self::Coasting => "coasting + anti-ooze",
            Self::OrderGroups => "print-order grouping",
            Self::ZWaveObserve => "zwave observe",
            Self::ZWaveValidate => "zwave validate",
            Self::PerfProbe => "perf probe (self-measure)",
            Self::LayerPass => "layer pass (parent)",
        }
    }
}

/// Hard ceiling for one rendered artifact. Rows are subsampled with a stride
/// until the text fits, so the file size is a function of the cap, not of the
/// model. 256 KiB holds every benchy-sized run with room to spare.
pub const ARTIFACT_CAP_BYTES: usize = 256 * 1024;

/// Per-layer rows retained. Past this the run is reported as truncated: RAM and
/// artifact size stay bounded even for a 10 000-layer print.
pub const MAX_LAYER_ROWS: usize = 8192;

/// Instrumented-run overhead budget as a percent of slice wall time. The audit
/// gate fails above it, so a regression in the metering path is caught by the
/// same command that reads the numbers.
pub const OVERHEAD_BUDGET_PCT: f64 = 1.0;

/// Absolute overhead allowance in milliseconds. A span costs a fixed ~70 ns, so a
/// 20 ms cube slice would otherwise "fail" a percentage budget at 1.7% while the
/// absolute cost is 0.34 ms. The budget is whichever is larger: this floor or
/// [`OVERHEAD_BUDGET_PCT`] of the measured wall time.
pub const OVERHEAD_FLOOR_MS: f64 = 5.0;

/// Spans timed when pricing one `stage()` call (2048 spans ~0.2 ms per run).
#[cfg(feature = "perf-profile")]
const PROBE_SPANS: u32 = 2048;

/// One stage's totals for a run.
#[derive(Clone, Copy, Debug)]
pub struct StageRow {
    pub stage: Stage,
    pub ns: u64,
    pub calls: u64,
    pub max_ns: u64,
    /// Inclusive heap allocation count across this stage (includes nested stages).
    pub alloc_ops: u64,
    /// Inclusive gross requested heap bytes across this stage (includes nested stages).
    pub alloc_bytes: u64,
    /// Exclusive heap allocation count (subtracts nested `stage()` calls on this thread).
    pub alloc_excl_ops: u64,
    /// Exclusive gross requested heap bytes (subtracts nested `stage()` calls on this thread).
    pub alloc_excl_bytes: u64,
}

/// One layer's per-stage time deltas and gross heap allocation deltas.
#[derive(Clone, Copy, Debug)]
pub struct LayerRow {
    pub layer: u32,
    pub ns: [u64; Stage::COUNT],
    pub alloc_ops: u64,
    pub alloc_bytes: u64,
}

#[cfg(feature = "perf-profile")]
impl LayerRow {
    #[inline]
    fn total_ns(&self) -> u64 {
        self.ns.iter().sum()
    }
}


// Copyright (c) 2026 Daniel White (1337farm)
// SPDX-License-Identifier: LicenseRef-DanielWhite-Mandatory-Attribution-1.0
/// Clock-free, deterministic work ledger shared across native, no_std, and WASM
/// (`rattle_wasm_opt`). 128 bytes total (2 cache lines), `#[repr(C)]`, zero allocations, zero strings.
/// `alloc_ops` / `alloc_bytes` measure **gross successful** allocation calls and
/// requested bytes (including `realloc`'s `new_size`; `dealloc` is uncounted).
/// On native `tessera-slicer`, `branches`, `mem_ops`, `int_divs`, `fp_ops`, and
/// `calls` are intentionally uninstrumented (always `0`; use `perf stat` on
/// native or IR instrumentation in `rattle_wasm_opt`). `fp_trans` counts the
/// ray-cast divisions in `ParityIndex::any_contains` (`pipeline.rs`) and
/// `EdgeIndex::contains` (`solid_layers.rs`), plus each 5-iteration
/// Newton-Raphson sqrt in `optimize_corexy_segment_speed` (`tessera_vfa_and_brick.rs`).
/// Domain slots: `[ParityEdgeTests, DistEdgeTests, SegIntersectTests, ClipBeadUnchanged, WallRingEdgeOps, SplineChordOps, BridgeEdgeOps, ScanlineEdgeOps]`,
/// where `ParityEdgeTests` covers both `ParityIndex::any_contains` and `EdgeIndex::contains`.
/// `domain[2]` (`SegIntersectTests`) is `0` on `Dragon_High_Poly.stl` when proper-
/// intersection collision repair does not trigger.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct WorkOp {
    // 8 shared machine-level buckets (64 B — one cache line)
    pub branches: u64,
    pub mem_ops: u64,
    pub int_divs: u64,
    pub fp_ops: u64,
    pub fp_trans: u64,
    pub calls: u64,
    pub alloc_ops: u64,
    pub alloc_bytes: u64,
    // 8 caller-defined domain slots (64 B — second cache line)
    pub domain: [u64; 8],
}

impl WorkOp {
    pub const SLOT_COUNT: usize = 16;
    pub const BYTE_SIZE: usize = 128;
    pub const NATIVE_INSTRUMENTED: &'static [&'static str] = &[
        "fp_trans",
        "alloc_ops",
        "alloc_bytes",
        "domain0",
        "domain1",
        "domain2",
        "domain3",
        "domain4",
        "domain5",
        "domain6",
        "domain7",
    ];

    /// Componentwise cost-dominance check: true when every bucket of `self` is `<= other`.
    #[inline]
    pub const fn dominates(&self, other: &Self) -> bool {
        self.branches <= other.branches
            && self.mem_ops <= other.mem_ops
            && self.int_divs <= other.int_divs
            && self.fp_ops <= other.fp_ops
            && self.fp_trans <= other.fp_trans
            && self.calls <= other.calls
            && self.alloc_ops <= other.alloc_ops
            && self.alloc_bytes <= other.alloc_bytes
            && self.domain[0] <= other.domain[0]
            && self.domain[1] <= other.domain[1]
            && self.domain[2] <= other.domain[2]
            && self.domain[3] <= other.domain[3]
            && self.domain[4] <= other.domain[4]
            && self.domain[5] <= other.domain[5]
            && self.domain[6] <= other.domain[6]
            && self.domain[7] <= other.domain[7]
    }
}

const _: () = {
    assert!(core::mem::size_of::<WorkOp>() == WorkOp::BYTE_SIZE);
    assert!(core::mem::align_of::<WorkOp>() == core::mem::align_of::<u64>());
};

/// Slot index into the 16-word [`WorkOp`] atomic table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum WorkSlot {
    Branches = 0,
    MemOps = 1,
    IntDivs = 2,
    FpOps = 3,
    FpTrans = 4,
    Calls = 5,
    AllocOps = 6,
    AllocBytes = 7,
    Domain0 = 8,
    Domain1 = 9,
    Domain2 = 10,
    Domain3 = 11,
    Domain4 = 12,
    Domain5 = 13,
    Domain6 = 14,
    Domain7 = 15,
}

/// A finished run: the per-stage table, the per-layer split, the rendered
/// artifact text and the measured overhead of having recorded it.
#[derive(Clone, Debug)]
pub struct RunArtifact {
    pub label: String,
    pub layers: u32,
    pub wall_s: f64,
    pub span_count: u64,
    /// Measured cost of one `stage()` call in this process (instrumented minus bare).
    pub ns_per_span: f64,
    pub overhead_ms: f64,
    pub overhead_pct: f64,
    pub artifact_bytes: usize,
    pub truncated: bool,
    /// 1 = every retained layer present; 2, 4, ... = every nth layer.
    pub layer_stride: u32,
    pub stages: Vec<StageRow>,
    pub work_op: WorkOp,
    pub layer_rows: Vec<LayerRow>,
    /// The exact text the size gate measured and the CLI writes.
    pub text: String,
}

#[cfg(feature = "perf-profile")]
mod ledger {
    extern crate std;
    use core::cell::Cell;
    use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
    use std::sync::Mutex;

    pub use std::time::Instant;

    #[repr(align(64))]
    pub struct WorkTable(pub [AtomicU64; super::WorkOp::SLOT_COUNT]);

    pub static NS: [AtomicU64; super::Stage::COUNT] =
        [const { AtomicU64::new(0) }; super::Stage::COUNT];
    pub static CALLS: [AtomicU64; super::Stage::COUNT] =
        [const { AtomicU64::new(0) }; super::Stage::COUNT];
    pub static MAX_NS: [AtomicU64; super::Stage::COUNT] =
        [const { AtomicU64::new(0) }; super::Stage::COUNT];
    pub static STAGE_ALLOC_OPS: [AtomicU64; super::Stage::COUNT] =
        [const { AtomicU64::new(0) }; super::Stage::COUNT];
    pub static STAGE_ALLOC_BYTES: [AtomicU64; super::Stage::COUNT] =
        [const { AtomicU64::new(0) }; super::Stage::COUNT];
    pub static STAGE_ALLOC_EXCL_OPS: [AtomicU64; super::Stage::COUNT] =
        [const { AtomicU64::new(0) }; super::Stage::COUNT];
    pub static STAGE_ALLOC_EXCL_BYTES: [AtomicU64; super::Stage::COUNT] =
        [const { AtomicU64::new(0) }; super::Stage::COUNT];
    pub static WORK: WorkTable = WorkTable([const { AtomicU64::new(0) }; super::WorkOp::SLOT_COUNT]);
    /// Re-entrancy guard: nonzero while profiler housekeeping allocates so
    /// `GlobalAlloc` does not bill profiler overhead into `WorkOp`.
    pub static PROFILER_DEPTH: AtomicU32 = AtomicU32::new(0);

    std::thread_local! {
        static CHILD_ALLOC_OPS: Cell<u64> = const { Cell::new(0) };
        static CHILD_ALLOC_BYTES: Cell<u64> = const { Cell::new(0) };
    }

    pub struct PauseGuard;

    impl PauseGuard {
        #[inline(always)]
        pub fn enter() -> Self {
            PROFILER_DEPTH.fetch_add(1, Ordering::Relaxed);
            Self
        }
    }

    impl Drop for PauseGuard {
        #[inline(always)]
        fn drop(&mut self) {
            PROFILER_DEPTH.fetch_sub(1, Ordering::Relaxed);
        }
    }

    #[inline]
    pub fn child_alloc_take() -> (u64, u64) {
        CHILD_ALLOC_OPS.with(|o| CHILD_ALLOC_BYTES.with(|b| (o.replace(0), b.replace(0))))
    }

    #[inline]
    pub fn child_alloc_restore_and_add(prev: (u64, u64), self_ops: u64, self_bytes: u64) {
        CHILD_ALLOC_OPS.with(|o| o.set(prev.0.saturating_add(self_ops)));
        CHILD_ALLOC_BYTES.with(|b| b.set(prev.1.saturating_add(self_bytes)));
    }

    #[inline]
    pub fn add_work(slot: usize, delta: u64) {
        WORK.0[slot].fetch_add(delta, Ordering::Relaxed);
    }

    #[inline]
    pub fn work_snapshot() -> super::WorkOp {
        super::WorkOp {
            branches: WORK.0[0].load(Ordering::Relaxed),
            mem_ops: WORK.0[1].load(Ordering::Relaxed),
            int_divs: WORK.0[2].load(Ordering::Relaxed),
            fp_ops: WORK.0[3].load(Ordering::Relaxed),
            fp_trans: WORK.0[4].load(Ordering::Relaxed),
            calls: WORK.0[5].load(Ordering::Relaxed),
            alloc_ops: WORK.0[6].load(Ordering::Relaxed),
            alloc_bytes: WORK.0[7].load(Ordering::Relaxed),
            domain: [
                WORK.0[8].load(Ordering::Relaxed),
                WORK.0[9].load(Ordering::Relaxed),
                WORK.0[10].load(Ordering::Relaxed),
                WORK.0[11].load(Ordering::Relaxed),
                WORK.0[12].load(Ordering::Relaxed),
                WORK.0[13].load(Ordering::Relaxed),
                WORK.0[14].load(Ordering::Relaxed),
                WORK.0[15].load(Ordering::Relaxed),
            ],
        }
    }
    pub static LAYERS: Mutex<alloc::vec::Vec<super::LayerRow>> = Mutex::new(alloc::vec::Vec::new());
    pub static LABEL: Mutex<Option<alloc::string::String>> = Mutex::new(None);

    /// Adds one span. Three relaxed atomics: the max is a load plus (rarely) a CAS,
    /// so a span costs two clock reads and one uncontended atomic each.
    #[inline]
    pub fn record(index: usize, ns: u64) {
        NS[index].fetch_add(ns, Ordering::Relaxed);
        CALLS[index].fetch_add(1, Ordering::Relaxed);
        let mut best = MAX_NS[index].load(Ordering::Relaxed);
        while ns > best {
            match MAX_NS[index].compare_exchange_weak(
                best,
                ns,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(current) => best = current,
            }
        }
    }

    #[inline]
    pub fn read(index: usize) -> (u64, u64) {
        (
            NS[index].load(Ordering::Relaxed),
            CALLS[index].load(Ordering::Relaxed),
        )
    }

    #[inline]
    pub fn read_max(index: usize) -> u64 {
        MAX_NS[index].load(Ordering::Relaxed)
    }

    #[inline]
    pub fn alloc_now() -> (u64, u64) {
        (
            WORK.0[super::WorkSlot::AllocOps as usize].load(Ordering::Relaxed),
            WORK.0[super::WorkSlot::AllocBytes as usize].load(Ordering::Relaxed),
        )
    }

    #[inline]
    pub fn record_alloc_delta(
        index: usize,
        d_ops: u64,
        d_bytes: u64,
        excl_ops: u64,
        excl_bytes: u64,
    ) {
        if d_ops != 0 {
            STAGE_ALLOC_OPS[index].fetch_add(d_ops, Ordering::Relaxed);
            STAGE_ALLOC_BYTES[index].fetch_add(d_bytes, Ordering::Relaxed);
        }
        if excl_ops != 0 {
            STAGE_ALLOC_EXCL_OPS[index].fetch_add(excl_ops, Ordering::Relaxed);
            STAGE_ALLOC_EXCL_BYTES[index].fetch_add(excl_bytes, Ordering::Relaxed);
        }
    }

    #[inline]
    pub fn read_allocs(index: usize) -> (u64, u64, u64, u64) {
        (
            STAGE_ALLOC_OPS[index].load(Ordering::Relaxed),
            STAGE_ALLOC_BYTES[index].load(Ordering::Relaxed),
            STAGE_ALLOC_EXCL_OPS[index].load(Ordering::Relaxed),
            STAGE_ALLOC_EXCL_BYTES[index].load(Ordering::Relaxed),
        )
    }

    #[inline]
    pub fn base_snapshot() -> [u64; super::Stage::COUNT] {
        core::array::from_fn(|i| NS[i].load(Ordering::Relaxed))
    }

    pub fn clear() {
        for i in 0..super::Stage::COUNT {
            NS[i].store(0, Ordering::Relaxed);
            CALLS[i].store(0, Ordering::Relaxed);
            MAX_NS[i].store(0, Ordering::Relaxed);
            STAGE_ALLOC_OPS[i].store(0, Ordering::Relaxed);
            STAGE_ALLOC_BYTES[i].store(0, Ordering::Relaxed);
            STAGE_ALLOC_EXCL_OPS[i].store(0, Ordering::Relaxed);
            STAGE_ALLOC_EXCL_BYTES[i].store(0, Ordering::Relaxed);
        }
        for i in 0..super::WorkOp::SLOT_COUNT {
            WORK.0[i].store(0, Ordering::Relaxed);
        }
        LAYERS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

/// Times `f` into `st`'s bucket. Compiles to `f()` when `perf-profile` is off.
#[cfg(feature = "perf-profile")]
#[inline]
pub fn stage<T>(st: Stage, f: impl FnOnce() -> T) -> T {
    let prev_children = ledger::child_alloc_take();
    let (a0, b0) = ledger::alloc_now();
    let start = ledger::Instant::now();
    let out = f();
    let ns = start.elapsed().as_nanos() as u64;
    let (a1, b1) = ledger::alloc_now();
    let (child_ops, child_bytes) = ledger::child_alloc_take();
    let d_ops = a1.saturating_sub(a0);
    let d_bytes = b1.saturating_sub(b0);
    let excl_ops = d_ops.saturating_sub(child_ops);
    let excl_bytes = d_bytes.saturating_sub(child_bytes);
    ledger::child_alloc_restore_and_add(prev_children, d_ops, d_bytes);
    ledger::record(st.index(), ns);
    ledger::record_alloc_delta(st.index(), d_ops, d_bytes, excl_ops, excl_bytes);
    out
}

/// Times `f` into `st`'s bucket. Compiles to `f()` when `perf-profile` is off.
#[cfg(not(feature = "perf-profile"))]
#[inline(always)]
pub fn stage<T>(_st: Stage, f: impl FnOnce() -> T) -> T {
    f()
}

/// Adds `delta` to a deterministic [`WorkOp`] counter. Compiles away when `perf-profile` is off.
#[cfg(feature = "perf-profile")]
#[inline(always)]
pub fn count_work(slot: WorkSlot, delta: u64) {
    ledger::add_work(slot as usize, delta);
}

#[cfg(not(feature = "perf-profile"))]
#[inline(always)]
pub fn count_work(_slot: WorkSlot, _delta: u64) {}

/// Records one heap allocation in `WorkOp::{alloc_ops, alloc_bytes}`. Compiles away when off.
#[cfg(feature = "perf-profile")]
#[inline(always)]
pub fn record_alloc(bytes: u64) {
    ledger::add_work(WorkSlot::AllocOps as usize, 1);
    ledger::add_work(WorkSlot::AllocBytes as usize, bytes);
}

#[cfg(not(feature = "perf-profile"))]
#[inline(always)]
pub fn record_alloc(_bytes: u64) {}

/// True while profiler housekeeping is running so `GlobalAlloc` skips self-allocations.
#[cfg(feature = "perf-profile")]
#[inline(always)]
pub fn is_profiler_active() -> bool {
    ledger::PROFILER_DEPTH.load(core::sync::atomic::Ordering::Relaxed) != 0
}

#[cfg(not(feature = "perf-profile"))]
#[inline(always)]
pub fn is_profiler_active() -> bool {
    false
}

/// Returns the current deterministic [`WorkOp`] snapshot (`WorkOp::default()` when off).
pub fn work_snapshot() -> WorkOp {
    #[cfg(feature = "perf-profile")]
    {
        ledger::work_snapshot()
    }
    #[cfg(not(feature = "perf-profile"))]
    {
        WorkOp::default()
    }
}

/// True when this build actually records stage timings.
pub const fn enabled() -> bool {
    cfg!(feature = "perf-profile")
}

/// Clears every bucket, the layer rows and the run label. No-op in ship builds.
pub fn reset() {
    #[cfg(feature = "perf-profile")]
    {
        ledger::clear();
        *ledger::LABEL.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// `(stage, elapsed_ns, calls)` for every bucket. Empty in ship builds.
pub fn snapshot() -> Vec<(Stage, u64, u64)> {
    #[cfg(feature = "perf-profile")]
    {
        Stage::ALL
            .iter()
            .map(|s| {
                let (ns, calls) = ledger::read(s.index());
                (*s, ns, calls)
            })
            .collect()
    }
    #[cfg(not(feature = "perf-profile"))]
    {
        Vec::new()
    }
}

/// `(stage, elapsed_ns, calls, max_ns)` for every bucket. Empty in ship builds.
pub fn stage_rows() -> Vec<StageRow> {
    #[cfg(feature = "perf-profile")]
    {
        Stage::ALL
            .iter()
            .map(|s| {
                let (ns, calls) = ledger::read(s.index());
                let (alloc_ops, alloc_bytes, alloc_excl_ops, alloc_excl_bytes) =
                    ledger::read_allocs(s.index());
                StageRow {
                    stage: *s,
                    ns,
                    calls,
                    max_ns: ledger::read_max(s.index()),
                    alloc_ops,
                    alloc_bytes,
                    alloc_excl_ops,
                    alloc_excl_bytes,
                }
            })
            .collect()
    }
    #[cfg(not(feature = "perf-profile"))]
    {
        Vec::new()
    }
}

/// Opens a run: clears the table and remembers the label for the artifact.
pub fn begin_run(label: &str) {
    reset();
    #[cfg(feature = "perf-profile")]
    {
        let _pause = ledger::PauseGuard::enter();
        // Sanitized at the boundary so `RunArtifact::label` is exactly what the
        // JSON says: one value, no second escaping step that could disagree.
        let clean: String = label
            .chars()
            .map(|c| {
                if c == '"' || c == '\\' || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        *ledger::LABEL.lock().unwrap_or_else(|e| e.into_inner()) = Some(clean);
    }
    #[cfg(not(feature = "perf-profile"))]
    {
        let _ = label;
    }
}

/// Start-of-layer marker. Zero-sized when the feature is off.
#[cfg(feature = "perf-profile")]
pub struct LayerCursor {
    layer: u32,
    base: [u64; Stage::COUNT],
    base_alloc: (u64, u64),
}

/// Start-of-layer marker. Zero-sized when the feature is off.
#[cfg(not(feature = "perf-profile"))]
pub struct LayerCursor;

/// Snapshots the stage table so [`end_layer`] can attribute this layer's delta.
/// 72 relaxed loads per layer — the whole per-layer split costs under a
/// microsecond per layer, which is why it is always on in an instrumented build.
#[cfg(feature = "perf-profile")]
#[inline]
pub fn begin_layer(layer_index: u32) -> LayerCursor {
    LayerCursor {
        layer: layer_index,
        base: ledger::base_snapshot(),
        base_alloc: ledger::alloc_now(),
    }
}

/// Snapshots the stage table so [`end_layer`] can attribute this layer's delta.
#[cfg(not(feature = "perf-profile"))]
#[inline(always)]
pub fn begin_layer(_layer_index: u32) -> LayerCursor {
    LayerCursor
}

/// Records one layer row from the delta since its [`begin_layer`].
#[cfg(feature = "perf-profile")]
pub fn end_layer(cursor: LayerCursor) {
    let _pause = ledger::PauseGuard::enter();
    let (a1, b1) = ledger::alloc_now();
    let mut rows = ledger::LAYERS.lock().unwrap_or_else(|e| e.into_inner());
    if rows.len() >= MAX_LAYER_ROWS {
        return;
    }
    let mut ns = [0u64; Stage::COUNT];
    for (i, slot) in ns.iter_mut().enumerate() {
        *slot = ledger::NS[i]
            .load(core::sync::atomic::Ordering::Relaxed)
            .saturating_sub(cursor.base[i]);
    }
    rows.push(LayerRow {
        layer: cursor.layer,
        ns,
        alloc_ops: a1.saturating_sub(cursor.base_alloc.0),
        alloc_bytes: b1.saturating_sub(cursor.base_alloc.1),
    });
}

/// Records one layer row from the delta since its [`begin_layer`].
#[cfg(not(feature = "perf-profile"))]
#[inline(always)]
pub fn end_layer(_cursor: LayerCursor) {}

/// Prices one `stage()` call in this process: the instrumented loop minus the
/// identical bare loop, per span. Used to turn a span count into milliseconds.
#[cfg(feature = "perf-profile")]
fn price_one_span() -> f64 {
    extern crate std;
    use std::hint::black_box;
    let mut acc = 0u64;
    let started = ledger::Instant::now();
    for i in 0..PROBE_SPANS {
        acc = acc.wrapping_add(stage(Stage::PerfProbe, || black_box(i as u64)));
    }
    let instrumented_ns = started.elapsed().as_nanos() as u64;
    let bare_started = ledger::Instant::now();
    let mut bare = 0u64;
    for i in 0..PROBE_SPANS {
        bare = bare.wrapping_add(black_box(i as u64));
    }
    let bare_ns = bare_started.elapsed().as_nanos() as u64;
    black_box((acc, bare));
    instrumented_ns.saturating_sub(bare_ns) as f64 / PROBE_SPANS as f64
}

/// Closes the run and renders the size-capped artifact. `None` in ship builds,
/// so no caller can accidentally produce a profile file from a release binary.
pub fn finish_run(layers: u32, wall_s: f64) -> Option<RunArtifact> {
    #[cfg(feature = "perf-profile")]
    {
        let _pause = ledger::PauseGuard::enter();
        // Snapshot WorkOp FIRST so profiler housekeeping allocations never leak in.
        let work_op = ledger::work_snapshot();
        let stages = stage_rows();
        let span_count: u64 = stages.iter().map(|r| r.calls).sum();
        let ns_per_span = price_one_span();
        let overhead_ms = span_count as f64 * ns_per_span / 1e6;
        let overhead_pct = if wall_s > 0.0 {
            overhead_ms / (wall_s * 1e3) * 100.0
        } else {
            0.0
        };
        let label = ledger::LABEL
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_default();
        let rows = ledger::LAYERS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let (text, layer_stride, truncated) = render_capped(
            &label,
            layers,
            wall_s,
            span_count,
            ns_per_span,
            &stages,
            &rows,
            work_op,
        );
        Some(RunArtifact {
            label,
            layers,
            wall_s,
            span_count,
            ns_per_span,
            overhead_ms,
            overhead_pct,
            artifact_bytes: text.len(),
            truncated,
            layer_stride,
            stages,
            work_op,
            layer_rows: rows,
            text,
        })
    }
    #[cfg(not(feature = "perf-profile"))]
    {
        let _ = (layers, wall_s);
        None
    }
}

/// Renders the artifact, doubling the layer stride until the text fits
/// [`ARTIFACT_CAP_BYTES`]. Returns `(text, stride, truncated)`.
#[cfg(feature = "perf-profile")]
fn render_capped(
    label: &str,
    layers: u32,
    wall_s: f64,
    span_count: u64,
    ns_per_span: f64,
    stages: &[StageRow],
    rows: &[LayerRow],
    work_op: WorkOp,
) -> (String, u32, bool) {
    let mut stride = 1u32;
    loop {
        let text = render(
            label,
            layers,
            wall_s,
            span_count,
            ns_per_span,
            stages,
            rows,
            work_op,
            stride,
        );
        let kept = rows.len().div_ceil(stride as usize);
        if text.len() <= ARTIFACT_CAP_BYTES || kept <= 4 {
            let truncated = stride > 1 || rows.len() >= MAX_LAYER_ROWS;
            return (text, stride, truncated);
        }
        // Guard the halving loop: 2^20 rows still collapses in 18 steps.
        if stride >= 1 << 20 {
            let truncated = true;
            return (text, stride, truncated);
        }
        stride *= 2;
    }
}

/// Hand-rolled JSON: no serde dependency, and the exact bytes are what the size
/// gate measures, so the cap cannot drift from what is written.
#[cfg(feature = "perf-profile")]
fn render(
    label: &str,
    layers: u32,
    wall_s: f64,
    span_count: u64,
    ns_per_span: f64,
    stages: &[StageRow],
    rows: &[LayerRow],
    work_op: WorkOp,
    stride: u32,
) -> String {
    use alloc::fmt::Write as _;
    let mut out = String::with_capacity(32 * 1024);
    let safe_label: String = label
        .chars()
        .map(|c| {
            if c == '"' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let overhead_ms = span_count as f64 * ns_per_span / 1e6;
    let overhead_pct = if wall_s > 0.0 {
        overhead_ms / (wall_s * 1e3) * 100.0
    } else {
        0.0
    };
    let _ = write!(
        out,
        "{{\"schema\":1,\"label\":\"{}\",\"layers\":{},\"wall_ms\":{:.1},\"spans\":{},\"ns_per_span\":{:.1},\"overhead_ms\":{:.3},\"overhead_pct\":{:.3},\"overhead_floor_ms\":{},\"cap_bytes\":{},\"layer_stride\":{},\"layer_rows\":{},\"work_op\":{{\"branches\":{},\"mem_ops\":{},\"int_divs\":{},\"fp_ops\":{},\"fp_trans\":{},\"calls\":{},\"alloc_ops\":{},\"alloc_bytes\":{},\"domain\":[{},{},{},{},{},{},{},{}]}},\"work_op_instrumented\":[\"fp_trans\",\"alloc_ops\",\"alloc_bytes\",\"domain0\",\"domain1\",\"domain2\",\"domain3\",\"domain4\",\"domain5\",\"domain6\",\"domain7\"],\"alloc_scope\":\"inclusive\",\"stages\":[",
        safe_label,
        layers,
        wall_s * 1e3,
        span_count,
        ns_per_span,
        overhead_ms,
        overhead_pct,
        OVERHEAD_FLOOR_MS,
        ARTIFACT_CAP_BYTES,
        stride,
        rows.len().div_ceil(stride as usize),
        work_op.branches,
        work_op.mem_ops,
        work_op.int_divs,
        work_op.fp_ops,
        work_op.fp_trans,
        work_op.calls,
        work_op.alloc_ops,
        work_op.alloc_bytes,
        work_op.domain[0],
        work_op.domain[1],
        work_op.domain[2],
        work_op.domain[3],
        work_op.domain[4],
        work_op.domain[5],
        work_op.domain[6],
        work_op.domain[7],
    );
    let mut first = true;
    for row in stages.iter().filter(|r| r.calls > 0) {
        if !first {
            out.push(',');
        }
        first = false;
        let _ = write!(
            out,
            "{{\"stage\":\"{}\",\"ns\":{},\"calls\":{},\"max_ns\":{},\"alloc_ops\":{},\"alloc_bytes\":{},\"alloc_excl_ops\":{},\"alloc_excl_bytes\":{}}}",
            row.stage.name(),
            row.ns,
            row.calls,
            row.max_ns,
            row.alloc_ops,
            row.alloc_bytes,
            row.alloc_excl_ops,
            row.alloc_excl_bytes
        );
    }
    out.push_str("],\"layer_data\":[");
    let mut first_row = true;
    for row in rows.iter().step_by(stride as usize) {
        if !first_row {
            out.push(',');
        }
        first_row = false;
        let _ = write!(out, "[{},{},", row.layer, row.total_ns());
        // Cells are a JSON object keyed by the stage index: sparse (only stages
        // that ran on this layer) and still valid JSON.
        out.push('{');
        let mut first_cell = true;
        for (i, ns) in row.ns.iter().enumerate() {
            if *ns == 0 {
                continue;
            }
            if !first_cell {
                out.push(',');
            }
            first_cell = false;
            let _ = write!(out, "\"{}\":{}", i, ns);
        }
        out.push_str("}]");
    }
    out.push_str("]}\n");
    out
}

/// Allowed metering overhead for a run of `wall_s` seconds, in milliseconds.
#[inline]
pub fn overhead_budget_ms(wall_s: f64) -> f64 {
    (wall_s * 1e3 * OVERHEAD_BUDGET_PCT / 100.0).max(OVERHEAD_FLOOR_MS)
}

impl RunArtifact {
    /// `true` when recording this run cost less than [`overhead_budget_ms`].
    #[inline]
    pub fn within_overhead_budget(&self) -> bool {
        self.overhead_ms <= overhead_budget_ms(self.wall_s)
    }
}

/// Artifact destination from `VECTRA_PERF_LOG`. `None` (no file written, ever)
/// unless it is set, so an instrumented build is silent by default.
pub fn artifact_target() -> Option<String> {
    #[cfg(feature = "perf-profile")]
    {
        extern crate std;
        use alloc::format;
        let raw = std::env::var("VECTRA_PERF_LOG").ok()?;
        if raw.is_empty() {
            return None;
        }
        if raw.ends_with('/') || std::path::Path::new(&raw).is_dir() {
            return Some(format!("{raw}perf-{}.json", std::process::id()));
        }
        Some(raw)
    }
    #[cfg(not(feature = "perf-profile"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_indices_are_dense_and_ordered() {
        for (i, s) in Stage::ALL.iter().enumerate() {
            assert_eq!(s.index(), i, "{} must sit at index {}", s.name(), i);
        }
        assert_eq!(Stage::COUNT, Stage::ALL.len());
    }

    #[test]
    fn stage_forwards_the_closure_result_and_runs_it_once() {
        let mut hits = 0;
        let out = stage(Stage::Walls, || {
            hits += 1;
            41 + 1
        });
        assert_eq!(out, 42);
        assert_eq!(hits, 1);
    }

    #[test]
    fn finish_run_is_none_without_the_feature() {
        if enabled() {
            return;
        }
        assert!(finish_run(210, 0.9).is_none());
        assert!(stage_rows().is_empty());
        assert!(artifact_target().is_none());
    }

    #[cfg(feature = "perf-profile")]
    #[test]
    fn layer_rows_attribute_exactly_the_stage_deltas() {
        begin_run("unit");
        for layer in 0..3u32 {
            let cursor = begin_layer(layer);
            let _ = stage(Stage::Walls, || 7u64);
            let _ = stage(Stage::Clip, || 3u64);
            end_layer(cursor);
        }
        let artifact = finish_run(3, 0.001).expect("feature on");
        assert_eq!(artifact.layer_rows.len(), 3);
        assert_eq!(artifact.label, "unit");
        let walls = Stage::Walls.index();
        let clip = Stage::Clip.index();
        for (i, row) in artifact.layer_rows.iter().enumerate() {
            assert_eq!(row.layer, i as u32);
            assert!(row.ns[walls] > 0, "layer {i} walls delta must be recorded");
            assert!(row.ns[clip] > 0, "layer {i} clip delta must be recorded");
        }
        let rows_walls: u64 = artifact.layer_rows.iter().map(|r| r.ns[walls]).sum();
        let table_walls = artifact
            .stages
            .iter()
            .find(|r| r.stage == Stage::Walls)
            .expect("walls row")
            .ns;
        assert_eq!(rows_walls, table_walls, "rows must sum to the stage table");
        // The probe is diagnostic and must never leak into the reported totals.
        let probe = artifact
            .stages
            .iter()
            .find(|r| r.stage == Stage::PerfProbe)
            .expect("probe row");
        assert!(probe.stage.is_parent());
        assert!(artifact.ns_per_span.is_finite() && artifact.ns_per_span > 0.0);
    }

    #[cfg(feature = "perf-profile")]
    #[test]
    fn artifact_is_capped_and_sub_sampled_for_huge_prints() {
        // 40k layers x 36 stages would be ~13 MB of rows; the cap must hold.
        let rows: Vec<LayerRow> = (0..40_000u32)
            .map(|layer| {
                let mut ns = [0u64; Stage::COUNT];
                for (i, slot) in ns.iter_mut().enumerate() {
                    *slot = 1_000 + i as u64;
                }
                LayerRow { layer, ns, alloc_ops: 0, alloc_bytes: 0 }
            })
            .collect();
        let stages = stage_rows();
        let (text, stride, truncated) =
            render_capped("huge", 40_000, 60.0, 0, 40.0, &stages, &rows, WorkOp::default());
        assert!(
            text.len() <= ARTIFACT_CAP_BYTES,
            "artifact {} bytes exceeds cap {}",
            text.len(),
            ARTIFACT_CAP_BYTES
        );
        assert!(
            stride > 1,
            "40k rows must be sub-sampled, got stride {stride}"
        );
        assert!(
            truncated,
            "sub-sampled artifact must self-report truncation"
        );
        let kept = rows.len().div_ceil(stride as usize);
        assert_eq!(
            text.matches("],[").count() + 1,
            kept,
            "one row per strided layer, got {} for stride {stride}",
            text.matches("],[").count() + 1
        );
        // Row separator hygiene: one `}]` per row plus the object's own `]}`.
        assert_eq!(text.matches("}]").count(), kept + 1);
        assert!(text.starts_with('{') && text.trim_end().ends_with("]}"));
    }

    #[cfg(feature = "perf-profile")]
    fn bare_black_box<T>(value: T) -> T {
        extern crate std;
        std::hint::black_box(value)
    }

    #[cfg(feature = "perf-profile")]
    #[test]
    fn max_span_is_the_single_slowest_span() {
        begin_run("max");
        let before = snapshot()[Stage::Clip.index()].1;
        let heavy = stage(Stage::Clip, || {
            let mut acc = 0u64;
            for i in 0..50_000u64 {
                acc = acc.wrapping_add(i);
            }
            acc
        });
        bare_black_box(heavy);
        let rows = stage_rows();
        let clip = rows.iter().find(|r| r.stage == Stage::Clip).expect("clip");
        let (_, ns, _calls) = snapshot()[Stage::Clip.index()];
        assert!(ns > 0);
        let _ = before;
        assert_eq!(clip.max_ns, ns, "one span: max must equal the total");
        assert_eq!(clip.calls, 1);
    }

    #[test]
    fn overhead_budget_is_a_floor_on_small_slices() {
        // 20 ms cube: 1% is 0.2 ms, but a fixed span cost must not fail the gate.
        assert_eq!(overhead_budget_ms(0.020), OVERHEAD_FLOOR_MS);
        // 2 s slice: the percentage dominates.
        assert!((overhead_budget_ms(2.0) - 20.0).abs() < 1e-9);
        assert_eq!(OVERHEAD_BUDGET_PCT, 1.0);
    }

    #[cfg(feature = "perf-profile")]
    #[test]
    fn labels_are_sanitized_in_the_artifact() {
        begin_run("a\"b\nc");
        let artifact = finish_run(1, 0.001).expect("feature on");
        assert_eq!(artifact.label, "a_b_c");
        assert!(artifact.text.contains("\"label\":\"a_b_c\""));
    }

    #[test]
    fn stage_table_is_consistent_with_the_feature() {
        reset();
        let _ = stage(Stage::Clip, || ());
        let snap = snapshot();
        if enabled() {
            assert_eq!(snap.len(), Stage::COUNT);
            let (_, ns, calls) = snap[Stage::Clip.index()];
            assert_eq!(calls, 1);
            // A single empty closure cannot plausibly take a second.
            assert!(ns < 1_000_000_000, "clip bucket ns={ns}");
        } else {
            assert!(snap.is_empty());
        }
    }

    #[test]
    fn work_op_layout_and_dominates() {
        assert_eq!(core::mem::size_of::<WorkOp>(), 128);
        assert_eq!(core::mem::align_of::<WorkOp>(), 8);
        assert_eq!(WorkOp::BYTE_SIZE, 128);
        let a = WorkOp {
            alloc_ops: 10,
            alloc_bytes: 100,
            fp_trans: 5,
            domain: [1, 2, 0, 4, 0, 0, 0, 0],
            ..WorkOp::default()
        };
        let b = WorkOp {
            alloc_ops: 10,
            alloc_bytes: 120,
            fp_trans: 5,
            domain: [1, 2, 0, 5, 0, 0, 0, 0],
            ..WorkOp::default()
        };
        assert!(a.dominates(&b));
        assert!(!b.dominates(&a));
    }

    #[cfg(feature = "perf-profile")]
    #[test]
    fn nested_stage_tracks_exclusive_allocs_without_double_count() {
        begin_run("excl");
        let _ = stage(Stage::LayerPass, || {
            record_alloc(10);
            let _ = stage(Stage::Clip, || {
                record_alloc(20);
                record_alloc(30);
            });
            record_alloc(40);
        });
        let rows = stage_rows();
        let parent = rows.iter().find(|r| r.stage == Stage::LayerPass).unwrap();
        let child = rows.iter().find(|r| r.stage == Stage::Clip).unwrap();
        assert_eq!(parent.alloc_ops, 4);
        assert_eq!(parent.alloc_bytes, 100);
        assert_eq!(parent.alloc_excl_ops, 2);
        assert_eq!(parent.alloc_excl_bytes, 50);
        assert_eq!(child.alloc_ops, 2);
        assert_eq!(child.alloc_bytes, 50);
        assert_eq!(child.alloc_excl_ops, 2);
        assert_eq!(child.alloc_excl_bytes, 50);
        assert!(!is_profiler_active());
    }
}
