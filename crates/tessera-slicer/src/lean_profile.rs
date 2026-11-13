//! LEAN stage ledger — opt-in per-stage accounting for the slicing pipeline.
//!
//! `stage()` is the only entry point. Without the `lean-profile` feature it is a
//! bare call: no clock read, no atomics, and the wrapper compiles away, so ship
//! builds (`no_std`, firmware, wasm) are unchanged. With the feature (host builds
//! only — it links `std` for `Instant`) every wrapped pass adds its wall time and
//! call count to a fixed-size table that the audit tool reads back:
//!
//! ```text
//! cargo run -p vectra-cli --example audit_lean_algorithms --features lean-profile
//! ```
//!
//! The table answers the LEAN question the checklist asks for: which pass of
//! `execute_full_layer_with_infill_supports_and_lookahead` actually spends the
//! slice's wall clock, and how much of it is repeated work (call count).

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
    /// Front end: per-layer `PrintEstimator::estimate_beads`.
    Estimate,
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
    /// Parent bucket: the whole per-layer pipeline call. Its children are the
    /// pipeline stages above, so it is excluded from instrumented totals (it
    /// would double-count) and only shows how much of the layer is *inside* the
    /// pipeline at all.
    LayerPass,
}

impl Stage {
    /// Every bucket, in table order.
    pub const ALL: [Stage; 35] = [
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
        Self::Estimate,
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
            Self::Estimate => "print estimate",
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
            Self::LayerPass => "layer pass (parent)",
        }
    }
}

#[cfg(feature = "lean-profile")]
mod ledger {
    extern crate std;
    use core::sync::atomic::{AtomicU64, Ordering};

    pub use std::time::Instant;

    pub static NS: [AtomicU64; super::Stage::COUNT] =
        [const { AtomicU64::new(0) }; super::Stage::COUNT];
    pub static CALLS: [AtomicU64; super::Stage::COUNT] =
        [const { AtomicU64::new(0) }; super::Stage::COUNT];

    #[inline]
    pub fn record(index: usize, ns: u64) {
        NS[index].fetch_add(ns, Ordering::Relaxed);
        CALLS[index].fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn read(index: usize) -> (u64, u64) {
        (
            NS[index].load(Ordering::Relaxed),
            CALLS[index].load(Ordering::Relaxed),
        )
    }

    pub fn clear() {
        for i in 0..super::Stage::COUNT {
            NS[i].store(0, Ordering::Relaxed);
            CALLS[i].store(0, Ordering::Relaxed);
        }
    }
}

/// Times `f` into `st`'s bucket. Compiles to `f()` when `lean-profile` is off.
#[cfg(feature = "lean-profile")]
#[inline]
pub fn stage<T>(st: Stage, f: impl FnOnce() -> T) -> T {
    let start = ledger::Instant::now();
    let out = f();
    ledger::record(st.index(), start.elapsed().as_nanos() as u64);
    out
}

/// Times `f` into `st`'s bucket. Compiles to `f()` when `lean-profile` is off.
#[cfg(not(feature = "lean-profile"))]
#[inline(always)]
pub fn stage<T>(_st: Stage, f: impl FnOnce() -> T) -> T {
    f()
}

/// True when this build actually records stage timings.
pub const fn enabled() -> bool {
    cfg!(feature = "lean-profile")
}

/// Clears every bucket. No-op in ship builds.
pub fn reset() {
    #[cfg(feature = "lean-profile")]
    ledger::clear();
}

/// `(stage, elapsed_ns, calls)` for every bucket. Empty in ship builds.
pub fn snapshot() -> Vec<(Stage, u64, u64)> {
    #[cfg(feature = "lean-profile")]
    {
        Stage::ALL
            .iter()
            .map(|s| {
                let (ns, calls) = ledger::read(s.index());
                (*s, ns, calls)
            })
            .collect()
    }
    #[cfg(not(feature = "lean-profile"))]
    {
        Vec::new()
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
}
