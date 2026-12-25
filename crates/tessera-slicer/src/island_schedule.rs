//! Island-major layer scheduling with a conservation guarantee (`island_schedule.rs`).
//!
//! The emission order for one layer is a list of `(island_key, phase)` groups:
//!
//! * **Stage 0** — every key × phases `0..=PRE_WALL_LAST_PHASE` (purge, skirt, raft,
//!   brim, pads). Drains globally across the bed before any part extrusion (BROKEN-001).
//! * **Stage 1** — every key × phases `PRE_WALL_LAST_PHASE+1..phases`, island-major: each
//!   island finishes walls → bridges → infill → skin → top → ironing → support before the
//!   nozzle leaves it.
//!
//! Both stages iterate **every** key, so the schedule covers every non-empty
//! `(key, phase)` group by construction. An earlier version filtered stage 1 by key
//! range, and support/infill whose synthetic IDs overflowed into the adhesion range
//! were never emitted. Mechanized in `lean/TesseraSliceSpec.lean` §19 (`schedule_complete`,
//! `layer0_global_prewall_drain`, `island_major_changes_le_islands`).
//!
//! Island keys come from geometry, not ID decoding: a bead belongs to the smallest outer
//! contour containing its first vertex (so hole walls group with their enclosing island).
//! The lookup is prefiltered by micron fixed-point AABBs ([`QuantizedAabb`],
//! `bit_packed_disjoint_x_implies_no_containment` in §18).

extern crate alloc;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::gyroid_infill::point_in_polygon;
use crate::mesh_slicer::PolygonContour2D;

/// Last phase drained globally in stage 0 (Fin/Aero pads = 4).
pub const PRE_WALL_LAST_PHASE: usize = 4;
/// Phase of `Support::*` beads (see `pipeline::print_order_rank`).
pub const SUPPORT_PHASE: usize = 11;
/// Schedule key for all support beads on a layer (they live outside every part contour).
pub const SUPPORT_KEY: u32 = 85_000;
/// Keys at or above this value are bed-level "pre" groups (purge, adhesion). They are
/// placed first in stage 0 and last in stage 1.
pub const PRE_KEY_MIN: u32 = 10_000;

/// Fixed-point scale: 1 unit = 1 µm.
const Q_SCALE: f64 = 1_000.0;

#[inline]
fn floor_q(v: f64) -> i32 {
    let s = v * Q_SCALE;
    let t = s as i32; // saturating, truncates toward zero
    if (t as f64) > s {
        t - 1
    } else {
        t
    }
}

#[inline]
fn ceil_q(v: f64) -> i32 {
    let s = v * Q_SCALE;
    let t = s as i32;
    if (t as f64) < s {
        t + 1
    } else {
        t
    }
}

/// Axis-aligned box in micron fixed point. `min_*` are floored and `max_*` ceiled, so
/// the box conservatively contains every real point of the source polygon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuantizedAabb {
    pub min_x: i32,
    pub max_x: i32,
    pub min_y: i32,
    pub max_y: i32,
}

impl QuantizedAabb {
    pub const EMPTY: Self = Self {
        min_x: i32::MAX,
        max_x: i32::MIN,
        min_y: i32::MAX,
        max_y: i32::MIN,
    };

    pub fn from_vertices(vertices: &[[f64; 2]]) -> Self {
        let mut b = Self::EMPTY;
        for v in vertices {
            b.min_x = b.min_x.min(floor_q(v[0]));
            b.max_x = b.max_x.max(ceil_q(v[0]));
            b.min_y = b.min_y.min(floor_q(v[1]));
            b.max_y = b.max_y.max(ceil_q(v[1]));
        }
        b
    }

    /// Conservative containment: `false` only when the point is provably outside the
    /// real-valued box (the point is bracketed by its own floor/ceil quantization).
    #[inline]
    pub fn may_contain(&self, p: [f64; 2]) -> bool {
        !(ceil_q(p[0]) < self.min_x
            || floor_q(p[0]) > self.max_x
            || ceil_q(p[1]) < self.min_y
            || floor_q(p[1]) > self.max_y)
    }
}

/// Spatial index over a layer's outer (positive-area) contours.
pub struct IslandLocator<'a> {
    contours: &'a [PolygonContour2D],
    /// `(contour index, box, |area|)` for outer contours, sorted by ascending area so
    /// the first hit is the innermost containing island.
    outers: Vec<(u32, QuantizedAabb, f64)>,
}

#[derive(Default)]
pub struct OrderGroupsScratch {
    pub locator_outers: Vec<(u32, QuantizedAabb, f64)>,
    pub nn_items: Vec<(u32, [f64; 2])>,
    pub nn_tour: Vec<u32>,
    pub seen: Vec<bool>,
    pub part_order: Vec<usize>,
    pub pre: Vec<usize>,
    pub schedule: Vec<(usize, usize)>,
}

impl<'a> IslandLocator<'a> {
    pub fn new(contours: &'a [PolygonContour2D]) -> Self {
        let outers = Vec::new();
        Self::new_with_buf(contours, outers)
    }

    pub fn new_with_buf(
        contours: &'a [PolygonContour2D],
        mut outers: Vec<(u32, QuantizedAabb, f64)>,
    ) -> Self {
        outers.clear();
        outers.extend(
            contours
                .iter()
                .enumerate()
                .filter(|(_, c)| c.signed_area_mm2 > 0.0 && c.vertices.len() >= 3)
                .map(|(i, c)| {
                    (
                        i as u32,
                        QuantizedAabb::from_vertices(&c.vertices),
                        c.signed_area_mm2,
                    )
                }),
        );
        outers.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(core::cmp::Ordering::Equal));
        Self { contours, outers }
    }

    pub(crate) fn new_with_boxes_buf(
        contours: &'a [PolygonContour2D],
        boxes: &[QuantizedAabb],
        mut outers: Vec<(u32, QuantizedAabb, f64)>,
    ) -> Self {
        outers.clear();
        outers.extend(
            contours
                .iter()
                .enumerate()
                .filter(|(_, c)| c.signed_area_mm2 > 0.0 && c.vertices.len() >= 3)
                .map(|(i, c)| (i as u32, boxes[i], c.signed_area_mm2)),
        );
        outers.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(core::cmp::Ordering::Equal));
        Self { contours, outers }
    }

    pub fn into_buf(self) -> Vec<(u32, QuantizedAabb, f64)> {
        self.outers
    }

    /// Index of the smallest outer contour containing `p`, if any.
    pub fn locate(&self, p: [f64; 2]) -> Option<u32> {
        self.outers
            .iter()
            .find(|(idx, bb, _)| {
                bb.may_contain(p) && point_in_polygon(p, &self.contours[*idx as usize])
            })
            .map(|(idx, _, _)| *idx)
    }

    /// Index of the smallest outer contour containing `p`, using a prebuilt
    /// [`ScanParityIndex`] over the same `contours` slice. Bit-identical to
    /// [`Self::locate`].
    #[cfg(test)]
    pub(crate) fn locate_with(
        &self,
        p: [f64; 2],
        parity: &crate::infill_patterns::ScanParityIndex,
    ) -> Option<u32> {
        self.outers
            .iter()
            .find(|(idx, bb, _)| bb.may_contain(p) && parity.parity_odd(*idx as usize, p[0], p[1]))
            .map(|(idx, _, _)| *idx)
    }

    /// Index of the smallest outer contour containing `p`, using a caller-supplied
    /// odd-parity closure over the same `contours` slice. Bit-identical to [`Self::locate`].
    #[inline]
    pub(crate) fn locate_with_fn<F>(&self, p: [f64; 2], mut parity_odd: F) -> Option<u32>
    where
        F: FnMut(usize, f64, f64) -> bool,
    {
        self.outers
            .iter()
            .find(|(idx, bb, _)| bb.may_contain(p) && parity_odd(*idx as usize, p[0], p[1]))
            .map(|(idx, _, _)| *idx)
    }
}

/// Schedule key for one bead.
///
/// * Pre-wall phases keep the decoded ID (`fallback`). Stage 0 drains them globally, so
///   grouping only affects order inside that stage.
/// * Support goes under [`SUPPORT_KEY`].
/// * Part phases use the containing outer contour, else `fallback` (beads clipped onto
///   the boundary).
#[inline]
fn schedule_key_phase_override(phase: usize, fallback: u32) -> Option<u32> {
    if phase <= PRE_WALL_LAST_PHASE {
        return Some(fallback);
    }
    if phase == SUPPORT_PHASE {
        return Some(SUPPORT_KEY);
    }
    // Perimeters and thermal bridge spans have deterministic contour-anchored island IDs.
    // Preserving their assigned island ID guarantees topological DAG sort order across
    // concentric rings (e.g. brick-stacked courses preceding inner/outer walls) is never
    // fractured across disjoint island schedule keys.
    if phase == 5 || phase == 6 {
        return Some(fallback);
    }
    None
}

#[inline]
pub fn schedule_key(
    phase: usize,
    first_pt: Option<[f64; 2]>,
    fallback: u32,
    locator: &IslandLocator<'_>,
) -> u32 {
    if let Some(k) = schedule_key_phase_override(phase, fallback) {
        return k;
    }
    first_pt.and_then(|p| locator.locate(p)).unwrap_or(fallback)
}

/// Indexed variant of [`schedule_key`] using a prebuilt [`ScanParityIndex`].
#[inline]
#[cfg(test)]
pub(crate) fn schedule_key_indexed(
    phase: usize,
    first_pt: Option<[f64; 2]>,
    fallback: u32,
    locator: &IslandLocator<'_>,
    parity: &crate::infill_patterns::ScanParityIndex,
) -> u32 {
    if let Some(k) = schedule_key_phase_override(phase, fallback) {
        return k;
    }
    first_pt
        .and_then(|p| locator.locate_with(p, parity))
        .unwrap_or(fallback)
}

/// Closure-backed variant of [`schedule_key_indexed`] so callers can reuse an
/// existing layer `ParityIndex` without rebuilding `ScanParityIndex`.
#[inline]
pub(crate) fn schedule_key_with_fn<F>(
    phase: usize,
    first_pt: Option<[f64; 2]>,
    fallback: u32,
    locator: &IslandLocator<'_>,
    parity_odd: F,
) -> u32
where
    F: FnMut(usize, f64, f64) -> bool,
{
    if let Some(k) = schedule_key_phase_override(phase, fallback) {
        return k;
    }
    first_pt
        .and_then(|p| locator.locate_with_fn(p, parity_odd))
        .unwrap_or(fallback)
}

/// True for bed-level groups (purge / adhesion) that are not part islands or support.
#[inline]
pub fn is_pre_key(key: u32) -> bool {
    key >= PRE_KEY_MIN && key != SUPPORT_KEY
}

/// Greedy nearest-neighbour tour over `(key, centroid)` starting at `start`.
/// Each key's centroid is computed once by the caller, so the tour costs `O(K²)`.
pub fn nearest_neighbour_order(mut items: Vec<(u32, [f64; 2])>, start: [f64; 2]) -> Vec<u32> {
    let mut out = Vec::with_capacity(items.len());
    nearest_neighbour_order_into(&mut items, start, &mut out);
    out
}

pub fn nearest_neighbour_order_into(
    items: &mut Vec<(u32, [f64; 2])>,
    start: [f64; 2],
    out: &mut Vec<u32>,
) {
    out.clear();
    out.reserve(items.len());
    let mut cur = start;
    while !items.is_empty() {
        let mut best = 0usize;
        let mut best_d = f64::MAX;
        for (i, (_, c)) in items.iter().enumerate() {
            let dx = c[0] - cur[0];
            let dy = c[1] - cur[1];
            let d = dx * dx + dy * dy;
            if d < best_d {
                best_d = d;
                best = i;
            }
        }
        let (k, c) = items.swap_remove(best);
        cur = c;
        out.push(k);
    }
}

/// Builds the two-stage schedule over `groups` (key → per-phase item lists).
///
/// `tour` is the island-major visiting order for non-pre keys. Keys missing from `tour`
/// are appended in key order, so a caller bug can't drop a group. Stage 0 visits pre
/// keys first, then the tour. Stage 1 visits the tour, then pre keys. Only non-empty
/// groups are emitted, each exactly once.
/// Backwards-compatible entry point: non-bottom layers keep pure island-major order.
pub fn build_island_schedule<T>(
    groups: &BTreeMap<u32, Vec<Vec<T>>>,
    tour: &[u32],
    phases: usize,
) -> Vec<(u32, usize)> {
    build_island_schedule_for_layer(groups, tour, phases, false)
}

/// Layer-aware schedule. On **bottom layers** (`bottom_layer = true`, i.e.
/// `layer_index < solid_layers_bottom`), ALL wall loops (phase 5, every island —
/// including small text/fine-detail wall islands) are emitted before ANY fill
/// phase (6 bridge, 7 infill, 8 bottom solid skin, …) anywhere on the layer.
/// Rule: walls before bottom solid fill. Non-bottom layers are unchanged.
pub fn build_island_schedule_for_layer<T>(
    groups: &BTreeMap<u32, Vec<Vec<T>>>,
    tour: &[u32],
    phases: usize,
    bottom_layer: bool,
) -> Vec<(u32, usize)> {
    let mut part_order: Vec<u32> = Vec::with_capacity(groups.len());
    for &k in tour {
        if groups.contains_key(&k) && !is_pre_key(k) && !part_order.contains(&k) {
            part_order.push(k);
        }
    }
    for &k in groups.keys() {
        if !is_pre_key(k) && !part_order.contains(&k) {
            part_order.push(k);
        }
    }
    let pre: Vec<u32> = groups.keys().copied().filter(|&k| is_pre_key(k)).collect();

    let nonempty = |k: u32, p: usize| {
        groups
            .get(&k)
            .is_some_and(|g| g.get(p).is_some_and(|v| !v.is_empty()))
    };

    let mut schedule = Vec::new();
    // Stage 0: global pre-wall drain.
    for p in 0..=PRE_WALL_LAST_PHASE.min(phases.saturating_sub(1)) {
        for &k in pre.iter().chain(part_order.iter()) {
            if nonempty(k, p) {
                schedule.push((k, p));
            }
        }
    }
    // Stage 1: island-major.
    // When a layer contains primary bridging lines (phase 6), all bridges across all islands
    // must deposit before any solid skin or infill (phases 7..=11) begins anywhere on the layer
    // (differential oracle CLAIM-248: prevents infill raster lines from drooping into unbridged air).
    // On layers without bridges (the vast majority), each island finishes all its phases
    // contiguously in pure island-major order.
    let layer_has_bridges = groups
        .values()
        .any(|g| g.get(6).is_some_and(|v| !v.is_empty()));
    // Bottom layers: globalize walls (phase 5) — and bridges (6) — across all
    // islands before any fill (7+), so every wall loop incl. text walls prints
    // before any bottom solid fill (see build_island_schedule_for_layer doc).
    if layer_has_bridges || bottom_layer {
        for &k in part_order.iter().chain(pre.iter()) {
            for p in (PRE_WALL_LAST_PHASE + 1)..=6.min(phases.saturating_sub(1)) {
                if nonempty(k, p) {
                    schedule.push((k, p));
                }
            }
        }
        for &k in part_order.iter().chain(pre.iter()) {
            for p in 7..phases {
                if nonempty(k, p) {
                    schedule.push((k, p));
                }
            }
        }
    } else {
        for &k in part_order.iter().chain(pre.iter()) {
            for p in (PRE_WALL_LAST_PHASE + 1)..phases {
                if nonempty(k, p) {
                    schedule.push((k, p));
                }
            }
        }
    }
    schedule
}

/// Flat-slice twin of [`build_island_schedule_for_layer`] operating on a sorted
/// `&[(key, [Range<usize>; N])]` table with zero `BTreeMap` or per-group `Vec` allocations.
/// Returns `(group_index, phase)` pairs in the exact same order.
pub fn build_island_schedule_from_flat<const PHASES: usize>(
    groups: &[(u32, [core::ops::Range<usize>; PHASES])],
    tour: &[u32],
    bottom_layer: bool,
) -> Vec<(usize, usize)> {
    let mut scratch = OrderGroupsScratch::default();
    build_island_schedule_from_flat_into(groups, tour, bottom_layer, &mut scratch);
    scratch.schedule
}

pub fn build_island_schedule_from_flat_into<const PHASES: usize>(
    groups: &[(u32, [core::ops::Range<usize>; PHASES])],
    tour: &[u32],
    bottom_layer: bool,
    scratch: &mut OrderGroupsScratch,
) {
    let ng = groups.len();
    let seen = &mut scratch.seen;
    seen.clear();
    seen.resize(ng, false);
    let part_order = &mut scratch.part_order;
    part_order.clear();
    part_order.reserve(ng);
    for &k in tour {
        if !is_pre_key(k) {
            if let Ok(idx) = groups.binary_search_by_key(&k, |g| g.0) {
                if !seen[idx] {
                    seen[idx] = true;
                    part_order.push(idx);
                }
            }
        }
    }
    let pre = &mut scratch.pre;
    pre.clear();
    for (idx, (k, _)) in groups.iter().enumerate() {
        if is_pre_key(*k) {
            pre.push(idx);
        } else if !seen[idx] {
            seen[idx] = true;
            part_order.push(idx);
        }
    }

    let nonempty = |idx: usize, p: usize| p < PHASES && !groups[idx].1[p].is_empty();

    let schedule = &mut scratch.schedule;
    schedule.clear();
    schedule.reserve(ng * 2);
    // Stage 0: global pre-wall drain.
    for p in 0..=PRE_WALL_LAST_PHASE.min(PHASES.saturating_sub(1)) {
        for &idx in pre.iter().chain(part_order.iter()) {
            if nonempty(idx, p) {
                schedule.push((idx, p));
            }
        }
    }
    let layer_has_bridges = PHASES > 6 && groups.iter().any(|(_, r)| !r[6].is_empty());
    if layer_has_bridges || bottom_layer {
        for &idx in part_order.iter().chain(pre.iter()) {
            for p in (PRE_WALL_LAST_PHASE + 1)..=6.min(PHASES.saturating_sub(1)) {
                if nonempty(idx, p) {
                    schedule.push((idx, p));
                }
            }
        }
        for &idx in part_order.iter().chain(pre.iter()) {
            for p in 7..PHASES {
                if nonempty(idx, p) {
                    schedule.push((idx, p));
                }
            }
        }
    } else {
        for &idx in part_order.iter().chain(pre.iter()) {
            for p in (PRE_WALL_LAST_PHASE + 1)..PHASES {
                if nonempty(idx, p) {
                    schedule.push((idx, p));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn square(x0: f64, y0: f64, s: f64, ccw: bool) -> PolygonContour2D {
        let mut v = vec![[x0, y0], [x0 + s, y0], [x0 + s, y0 + s], [x0, y0 + s]];
        if !ccw {
            v.reverse();
        }
        PolygonContour2D {
            vertices: v,
            signed_area_mm2: if ccw { s * s } else { -s * s },
        }
    }

    fn groups_from(entries: &[(u32, usize)], phases: usize) -> BTreeMap<u32, Vec<Vec<u32>>> {
        let mut g: BTreeMap<u32, Vec<Vec<u32>>> = BTreeMap::new();
        for (i, &(k, p)) in entries.iter().enumerate() {
            g.entry(k).or_insert_with(|| vec![Vec::new(); phases])[p].push(i as u32);
        }
        g
    }

    #[test]
    fn quantized_box_contains_every_vertex_and_rejects_outside() {
        let verts = [[-1.23456, 2.0004], [3.9999, -0.0001], [0.5, 7.25]];
        let b = QuantizedAabb::from_vertices(&verts);
        for v in &verts {
            assert!(b.may_contain(*v));
        }
        assert!(!b.may_contain([4.01, 0.0]));
        assert!(!b.may_contain([-1.3, 0.0]));
        assert!(!b.may_contain([0.0, 7.26]));
        assert!(!b.may_contain([0.0, -0.01]));
        assert_eq!(floor_q(-0.0005), -1);
        assert_eq!(ceil_q(-0.0005), 0);
        assert_eq!(floor_q(1.0), 1000);
        assert_eq!(ceil_q(1.0), 1000);
    }

    #[test]
    fn hole_walls_join_their_outer_island_and_nested_parts_stay_separate() {
        // 0: outer 0..40, 1: hole 10..30, 2: part nested inside the hole 15..25.
        let contours = vec![
            square(0.0, 0.0, 40.0, true),
            square(10.0, 10.0, 20.0, false),
            square(15.0, 15.0, 10.0, true),
        ];
        let loc = IslandLocator::new(&contours);
        assert_eq!(loc.locate([2.0, 2.0]), Some(0)); // outer wall
        assert_eq!(loc.locate([9.5, 20.0]), Some(0)); // hole wall (in solid, beside hole)
        assert_eq!(loc.locate([20.0, 20.0]), Some(2)); // nested part → innermost
        assert_eq!(loc.locate([100.0, 100.0]), None);
        // Holes are never keys.
        assert_ne!(loc.locate([12.0, 12.0]), Some(1));
    }

    #[test]
    fn schedule_key_routes_support_and_pre_wall_by_role() {
        let contours = vec![square(0.0, 0.0, 10.0, true)];
        let loc = IslandLocator::new(&contours);
        // Support whose synthetic ID overflowed into the adhesion range.
        assert_eq!(
            schedule_key(SUPPORT_PHASE, Some([50.0, 50.0]), 90_000, &loc),
            SUPPORT_KEY
        );
        // Infill whose synthetic ID decoded to garbage still lands on island 0.
        assert_eq!(schedule_key(7, Some([5.0, 5.0]), 31_234, &loc), 0);
        // Brim keeps its decoded key.
        assert_eq!(schedule_key(3, Some([5.0, 5.0]), 90_000, &loc), 90_000);
        // Off-contour part bead falls back.
        assert_eq!(schedule_key(5, Some([50.0, 50.0]), 7, &loc), 7);
    }

    #[test]
    fn locate_with_matches_locate_on_nested_and_concave_polygons() {
        let concave = PolygonContour2D {
            vertices: vec![
                [60.0, 0.0],
                [80.0, 0.0],
                [80.0, 20.0],
                [74.0, 20.0],
                [74.0, 6.0],
                [66.0, 6.0],
                [66.0, 20.0],
                [60.0, 20.0],
            ],
            signed_area_mm2: 316.0,
        };
        let contours = vec![
            square(0.0, 0.0, 40.0, true),
            square(10.0, 10.0, 30.0, false),
            square(15.0, 15.0, 25.0, true),
            concave,
        ];
        let loc = IslandLocator::new(&contours);
        let contour_refs: Vec<&PolygonContour2D> = contours.iter().collect();
        let parity = crate::infill_patterns::ScanParityIndex::build(&contour_refs);
        let probes = [
            [2.0, 2.0],
            [9.5, 20.0],
            [12.0, 12.0],
            [20.0, 20.0],
            [100.0, 100.0],
            [63.0, 15.0],
            [70.0, 15.0],
            [70.0, 3.0],
            [77.0, 15.0],
        ];
        for p in probes {
            assert_eq!(loc.locate_with(p, &parity), loc.locate(p), "probe {p:?}");
            assert_eq!(
                schedule_key_indexed(7, Some(p), 999, &loc, &parity),
                schedule_key(7, Some(p), 999, &loc),
                "schedule_key probe {p:?}"
            );
        }
    }

    /// Mirrors Lean `schedule_complete`: every non-empty group appears exactly once.
    #[test]
    fn schedule_is_a_permutation_of_nonempty_groups_even_with_overflowed_keys() {
        let phases = 12;
        let mut entries = Vec::new();
        for isl in 0..45u32 {
            entries.push((isl, 5));
            entries.push((isl, 7));
        }
        entries.push((90_000, 3)); // brim
        entries.push((90_000, 11)); // overflowed support (old bug: dropped)
        entries.push((135_000, 7)); // overflowed infill key (old bug: dropped)
        entries.push((10_000, 0)); // purge
        entries.push((SUPPORT_KEY, 11));
        let g = groups_from(&entries, phases);
        // Tour deliberately omits keys and repeats one; nothing may be lost or duplicated.
        let tour = vec![3, 1, 1, 2];
        let s = build_island_schedule(&g, &tour, phases);
        let mut expect: Vec<(u32, usize)> = entries.clone();
        expect.sort();
        expect.dedup();
        let mut got = s.clone();
        got.sort();
        assert_eq!(got, expect);
        assert_eq!(s.len(), expect.len());
    }

    /// Mirrors Lean `layer0_global_prewall_drain`.
    #[test]
    fn every_prewall_group_precedes_every_part_group() {
        let phases = 12;
        let g = groups_from(
            &[
                (0, 5),
                (0, 4),
                (1, 9),
                (90_000, 1),
                (10_000, 0),
                (1, 3),
                (SUPPORT_KEY, 11),
            ],
            phases,
        );
        let s = build_island_schedule(&g, &[1, 0], phases);
        let first_part = s
            .iter()
            .position(|&(_, p)| p > PRE_WALL_LAST_PHASE)
            .unwrap();
        assert!(s[..first_part]
            .iter()
            .all(|&(_, p)| p <= PRE_WALL_LAST_PHASE));
        assert!(s[first_part..]
            .iter()
            .all(|&(_, p)| p > PRE_WALL_LAST_PHASE));
        // Pre keys lead stage 0.
        assert!(is_pre_key(s[0].0));
    }

    /// Mirrors Lean `island_major_changes_le_islands`: stage 1 visits each key in one
    /// contiguous run, in tour order.
    #[test]
    fn stage_one_is_island_contiguous_in_tour_order() {
        let phases = 12;
        let mut entries = Vec::new();
        for isl in [0u32, 1, 2, 3] {
            // no phase 6 (bridges): pure island-major order is being tested here;
            // with bridges present the schedule globalizes walls+bridges (CLAIM-248)
            for p in [5, 7, 8, 9] {
                entries.push((isl, p));
            }
        }
        let g = groups_from(&entries, phases);
        let s = build_island_schedule(&g, &[2, 0, 3, 1], phases);
        let keys: Vec<u32> = s.iter().map(|&(k, _)| k).collect();
        let changes = keys.windows(2).filter(|w| w[0] != w[1]).count();
        assert_eq!(changes, 3); // K - 1
        let mut runs = keys.clone();
        runs.dedup();
        assert_eq!(runs, vec![2, 0, 3, 1]);
    }

    #[test]
    fn nearest_neighbour_order_visits_closest_first() {
        let items = vec![(10, [100.0, 0.0]), (11, [1.0, 0.0]), (12, [50.0, 0.0])];
        assert_eq!(nearest_neighbour_order(items, [0.0, 0.0]), vec![11, 12, 10]);
    }

    /// Bottom-layer rule: ALL wall groups (phase 5, every island — e.g. a flat
    /// plate island 0 and a small text-wall island 1) precede ANY fill group
    /// (phases 6..=11, e.g. bottom solid skin = 8) in the schedule.
    #[test]
    fn bottom_layer_emits_all_walls_before_any_fill() {
        let phases = 12;
        // island 0: big flat plate with walls + bottom solid; island 1: text walls only.
        let g = groups_from(&[(0, 5), (0, 8), (1, 5), (1, 8)], phases);
        let tour = vec![1, 0]; // text island first in tour — must not matter
        let s = build_island_schedule_for_layer(&g, &tour, phases, true);
        let wall_pos: Vec<usize> = s
            .iter()
            .enumerate()
            .filter(|(_, &(_, p))| p == 5)
            .map(|(i, _)| i)
            .collect();
        let fill_pos: Vec<usize> = s
            .iter()
            .enumerate()
            .filter(|(_, &(_, p))| p >= 6)
            .map(|(i, _)| i)
            .collect();
        assert!(!wall_pos.is_empty() && !fill_pos.is_empty());
        assert!(
            *wall_pos.iter().max().unwrap() < *fill_pos.iter().min().unwrap(),
            "all walls before any fill on bottom layer: {s:?}"
        );
        // every group still present exactly once
        let mut got = s.clone();
        got.sort();
        let mut expect = vec![(0, 5), (0, 8), (1, 5), (1, 8)];
        expect.sort();
        assert_eq!(got, expect);
    }

    /// Non-bottom layers keep pure island-major order (island 0 finishes all its
    /// phases before island 1 starts) — no change from the bottom-layer rule.
    #[test]
    fn non_bottom_layer_keeps_island_major_order() {
        let phases = 12;
        let g = groups_from(&[(0, 5), (0, 8), (1, 5), (1, 8)], phases);
        let s = build_island_schedule_for_layer(&g, &[0, 1], phases, false);
        let keys: Vec<u32> = s.iter().map(|&(k, _)| k).collect();
        assert_eq!(keys, vec![0, 0, 1, 1]);
    }

    /// Empty wall groups must not block fill: island with only fill still emits it.
    #[test]
    fn bottom_layer_empty_wall_groups_do_not_block_fill() {
        let phases = 12;
        let g = groups_from(&[(0, 8), (1, 8)], phases); // no walls at all
        let s = build_island_schedule_for_layer(&g, &[0, 1], phases, true);
        assert_eq!(s.len(), 2);
        assert!(s.iter().all(|&(_, p)| p == 8));
    }
}
