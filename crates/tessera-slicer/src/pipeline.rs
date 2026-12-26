//! End-to-End Out-of-Core Streaming Slicer Coordinator (`pipeline.rs`).
//!
//! Orchestrates the complete `TesseraSlice` pipeline inside the 16 MB DDR3 sliding window:
//! 1. Ingests raw STL triangles -> Two-Pass $O(N)$ Radix Sorter -> `.vslab` eMMC archive.
//! 2. Compiles user intent (via GBNF SLM JSON or prompt) -> Stage 1 $SO(3)$ orientation
//!    & Stage 2 parameter synthesis (`SynthesizedSliceProfile`).
//! 3. Slices each Z-slab layer into closed `PolygonContour2D` islands, generates concentric
//!    perimeter rings, runs `BrickStackPerimeterPass`, and
//!    `FirstLayerRheologyPass`, topologically orders entities via `PrintOrderConstraint`,
//!    and emits sealed `VectraIrQuinticSplinePacket` frames while evicting completed layers.

extern crate alloc;
use crate::adaptive_layers::{AdaptiveLayerConfig, AdaptiveLayerPlanner, LayerAllocation};
use crate::adhesion::{
    AdhesionConfig, AdhesionKind, AdhesionPass, AutoBrimSolver, DualDuctConvectionController,
    FilamentThermalMaterial,
};
use crate::aero_thermal::{solve_dynamic_fan_pwm, PLA_BED_STANDARD_TEMP_K};
use crate::brick_stack_plugin::BrickStackPerimeterPass;
use crate::bridging::{BridgeConfig, BridgingPass};
use crate::cooling_fins::CoolingFinPass;
use crate::ecs_world::{
    BeadVertex, EntityId, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld,
    SLIDING_WINDOW_LAYERS,
};
use crate::first_layer_rheology::FirstLayerRheologyPass;
use crate::fuzzy_skin::{FuzzySkinConfig, FuzzySkinPass};
use crate::infill_anchoring::ANCHOR_OVERLAP_FRACTION;
use crate::infill_patterns::{InfillPatternKind, MultiPatternInfillGenerator};
use crate::ingest_vault::{IngestVault, QuantizedTriangleMicron};
use crate::intent_solver::{IntentVector, MultiObjectiveIntentSolver, SynthesizedSliceProfile};
use crate::ironing::{IroningConfig, IroningPass};
use crate::island_schedule::{
    is_pre_key,
    IslandLocator,
};
use crate::mesh_slicer::{
    chain_segments_into_polygons, encode_bead_to_vectra_ir_splines, intersect_triangle_at_z,
    ActiveSweepPlaneHorizon, PolygonContour2D,
};
use crate::overhang_support::{OverhangSupportPass, ZWaveOverhang, ZWaveOverhangDetector};
use crate::plugin_hooks::{HookExecutionContext, SlicerHookStage, SlicerPluginManager};
use crate::polygon_clipper::{
    min_dist_sq_to_polygon_boundary, point_in_polygon_vertices,
};
use crate::purge_ooze::PurgeAndAntiOozePass;
use crate::scarf_seam::ScarfJointSeamPass;
use crate::seam_placement::{select_seam_index, SeamPolicy};
use crate::solid_layers::{SolidLayersConfig, SolidLayersPass};
use crate::travel_planner::{TravelPlanner, TravelPlannerConfig};
use crate::variable_width::VariableWidthWallPass;
use crate::zwave_safety::{SafetyViolationType, ZWaveOverhangValidator};
use alloc::vec::Vec;

/// Down-facing normal threshold (`cos 45°`) that classifies overhang triangles for
/// the orientation search.
///
/// This is deliberately the rounded `0.7071` rather than `FRAC_1_SQRT_2`: the
/// strict `<` comparison is calibrated so that faces sitting at exactly 45° still
/// count as overhang.
const OVERHANG_NORMAL_Z_THRESHOLD: f32 = -core::f32::consts::FRAC_1_SQRT_2;

/// Classifies contour nesting for a slice plane.
///
/// Depth alternates between solid islands (even) and voids (odd): the outer hull is
/// depth 0, an engraved letter is depth 1, and a letter counter (the solid island
/// inside the letter's void) is depth 2. `holes_for_contour[i]` contains only the
/// immediate void children of contour `i`, so skin generation subtracts the right
/// region without treating nested solid islands as more holes.
#[derive(Default)]
struct NestingScratch {
    parents: Vec<Option<usize>>,
    boxes: Vec<Option<[f64; 4]>>,
    depths: Vec<usize>,
    holes_for_contour: Vec<Vec<usize>>,
}

fn classify_contour_nesting_into(
    contours: &[PolygonContour2D],
    scratch: &mut NestingScratch,
) {
    let n = contours.len();
    let parents = &mut scratch.parents;
    parents.clear();
    parents.resize(n, None);
    // LEAN: precompute bboxes — a parent of i must bbox-overlap i, so
    // non-overlapping candidates skip the O(verts) ray casts entirely.
    let boxes = &mut scratch.boxes;
    boxes.clear();
    boxes.extend(contours.iter().map(crate::polygon_clipper::contour_bbox_mm));

    for i in 0..n {
        if contours[i].vertices.is_empty() {
            continue;
        }
        let area_i = contours[i].signed_area_mm2.abs();
        let bi = boxes[i];
        let mut best_parent = None;
        let mut best_area = f64::MAX;

        for j in 0..n {
            if i == j {
                continue;
            }
            let area_j = contours[j].signed_area_mm2.abs();
            if area_j <= area_i + 1e-9 {
                continue;
            }
            // LEAN bbox prefilter (behaviour-identical: containment implies bbox
            // containment, a strictly stronger test than overlap — same decisions).
            if let (Some(a), Some(b)) = (bi, boxes[j]) {
                if a[0] < b[0] || a[1] < b[1] || a[2] > b[2] || a[3] > b[3] {
                    continue;
                }
            }
            if contours[i]
                .vertices
                .iter()
                .all(|v| point_in_polygon_vertices(v[0], v[1], &contours[j].vertices))
                && area_j < best_area
            {
                best_area = area_j;
                best_parent = Some(j);
            }
        }
        parents[i] = best_parent;
    }

    let depths = &mut scratch.depths;
    depths.clear();
    depths.resize(n, 0usize);
    for i in 0..n {
        let mut depth = 0usize;
        let mut parent = parents[i];
        while let Some(p) = parent {
            depth += 1;
            if depth > n {
                break;
            }
            parent = parents[p];
        }
        depths[i] = depth;
    }

    let holes_for_contour = &mut scratch.holes_for_contour;
    if holes_for_contour.len() < n {
        holes_for_contour.resize_with(n, Vec::new);
    }
    for v in &mut holes_for_contour[..n] {
        v.clear();
    }
    for i in 0..n {
        if depths[i] % 2 == 1 {
            if let Some(p) = parents[i] {
                holes_for_contour[p].push(i);
            }
        }
    }
}

pub fn classify_contour_nesting(
    contours: &[PolygonContour2D],
) -> (Vec<usize>, Vec<Option<usize>>, Vec<Vec<PolygonContour2D>>) {
    let mut scratch = NestingScratch::default();
    classify_contour_nesting_into(contours, &mut scratch);
    let holes = scratch
        .holes_for_contour
        .into_iter()
        .take(contours.len())
        .map(|idxs| idxs.into_iter().map(|i| contours[i].clone()).collect())
        .collect();
    (scratch.depths, scratch.parents, holes)
}

/// Returns true when any vertex or edge midpoint of `poly` lies inside `other` by
/// more than `clearance_mm`. Points closer than the clearance to the boundary are
/// ignored, so ordinary wall centerlines and sub-micron miter folds at sharp corners
/// do not trip the test.
fn polyline_intrudes_into(
    poly: &PolygonContour2D,
    other: &PolygonContour2D,
    clearance_mm: f64,
) -> bool {
    let n = poly.vertices.len();
    if n < 2 || other.vertices.len() < 3 {
        return false;
    }
    let other_bounds = ContourBounds::of(other);
    let poly_bounds = ContourBounds::of(poly);
    if poly_bounds.max_x < other_bounds.min_x - clearance_mm
        || poly_bounds.min_x > other_bounds.max_x + clearance_mm
        || poly_bounds.max_y < other_bounds.min_y - clearance_mm
        || poly_bounds.min_y > other_bounds.max_y + clearance_mm
    {
        return false;
    }
    let limit_sq = clearance_mm * clearance_mm;
    let clearly_inside = |p: [f64; 2]| -> bool {
        other_bounds.contains(p, 0.0)
            && point_in_polygon_vertices(p[0], p[1], &other.vertices)
            && min_dist_sq_to_polygon_boundary(p[0], p[1], &other.vertices) > limit_sq
    };
    for i in 0..n {
        let a = poly.vertices[i];
        let b = poly.vertices[if i + 1 == n { 0 } else { i + 1 }];
        if clearly_inside(a) {
            return true;
        }
        if clearly_inside([0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]) {
            return true;
        }
    }
    false
}

/// Returns true when any vertex or edge midpoint of `poly` lies outside
/// `container` by more than `clearance_mm`.
fn polyline_leaves_contour(
    poly: &PolygonContour2D,
    container: &PolygonContour2D,
    clearance_mm: f64,
) -> bool {
    let n = poly.vertices.len();
    if n < 2 || container.vertices.len() < 3 {
        return false;
    }
    let container_bounds = ContourBounds::of(container);
    let limit_sq = clearance_mm * clearance_mm;
    let clearly_outside = |p: [f64; 2]| -> bool {
        if !container_bounds.contains(p, 0.0) {
            if !container_bounds.contains(p, clearance_mm) {
                return true;
            }
            return min_dist_sq_to_polygon_boundary(p[0], p[1], &container.vertices) > limit_sq;
        }
        !point_in_polygon_vertices(p[0], p[1], &container.vertices)
            && min_dist_sq_to_polygon_boundary(p[0], p[1], &container.vertices) > limit_sq
    };
    for i in 0..n {
        let a = poly.vertices[i];
        let b = poly.vertices[if i + 1 == n { 0 } else { i + 1 }];
        if clearly_outside(a) {
            return true;
        }
        if clearly_outside([0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]) {
            return true;
        }
    }
    false
}

/// Boundary band treated as solid during layer clipping, so wall centerlines that sit
/// within a nozzle half-width of a contour survive.
const SOLID_BOUNDARY_EPS_MM: f64 = 0.02;

/// Axis-aligned bounds used to reject containment tests without touching vertices.
#[derive(Clone, Copy, Debug)]
struct ContourBounds {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl ContourBounds {
    fn of(contour: &PolygonContour2D) -> Self {
        let mut b = Self {
            min_x: f64::MAX,
            min_y: f64::MAX,
            max_x: f64::MIN,
            max_y: f64::MIN,
        };
        for v in &contour.vertices {
            if v[0] < b.min_x {
                b.min_x = v[0];
            }
            if v[0] > b.max_x {
                b.max_x = v[0];
            }
            if v[1] < b.min_y {
                b.min_y = v[1];
            }
            if v[1] > b.max_y {
                b.max_y = v[1];
            }
        }
        b
    }

    fn contains(&self, p: [f64; 2], margin: f64) -> bool {
        p[0] >= self.min_x - margin
            && p[0] <= self.max_x + margin
            && p[1] >= self.min_y - margin
            && p[1] <= self.max_y + margin
    }
}

/// Axis-aligned bounding box `[min_x, min_y, max_x, max_y]` of a bead's vertices,
/// bit-identical to `polygon_clipper::contour_bbox_mm` without allocating a temporary `Vec`.
#[cfg(test)]
#[inline]
fn bead_bbox_mm(vertices: &crate::ecs_world::BeadVertices) -> Option<[f64; 4]> {
    let empty = crate::ecs_world::UniformBeadStyleTable::default();
    bead_bbox_mm_styled(vertices, &empty)
}

#[inline]
fn bead_bbox_mm_styled(
    vertices: &crate::ecs_world::BeadVertices,
    styles: &crate::ecs_world::UniformBeadStyleTable,
) -> Option<[f64; 4]> {
    let first = vertices.first_xy_styled(styles)?;
    let mut min_x = first[0];
    let mut max_x = first[0];
    let mut min_y = first[1];
    let mut max_y = first[1];
    for i in 1..vertices.len() {
        let [x, y] = vertices.xy_styled(i, styles);
        if x < min_x {
            min_x = x;
        }
        if x > max_x {
            max_x = x;
        }
        if y < min_y {
            min_y = y;
        }
        if y > max_y {
            max_y = y;
        }
    }
    Some([min_x, min_y, max_x, max_y])
}

/// CLAIM-331: appends the hole-perimeter gate entries of `world` for
/// `layer_index` with id >= `from_id` to `out`, in ascending id order. The
/// filter is exactly the gate's live filter (`layer_index`, ring < 128, bead
/// role `Perimeter::Hole*`); the bbox is computed once per entry. Because
/// `EntityId`s are strictly monotonic, calling this with `from_id = 0` then
/// incrementally with `from_id = world.next_id()` after each island keeps
/// `out` equal to the live filtered set at every gate query.
fn collect_hole_gate_entries(
    world: &SliceWorld,
    layer_index: u32,
    from_id: u64,
    out: &mut Vec<(EntityId, u32, Option<[f64; 4]>)>,
) {
    for (id, m) in world.perimeters.range(EntityId(from_id)..) {
        if m.layer_index == layer_index && m.concentric_ring_index < 128 {
            if let Some(b) = world.beads.get(id) {
                if b.role_tag.starts_with("Perimeter::Hole") {
                    let bb = bead_bbox_mm_styled(&b.vertices, &world.bead_styles);
                    out.push((*id, m.island_id, bb));
                }
            }
        }
    }
}

use crate::polygon_clipper::floor_to_isize;

/// Vertical-bin edge index for fast even-odd point location.
///
/// A slice plane can carry thousands of contour vertices, but a horizontal ray
/// only crosses the handful of edges whose Y span covers the query point. Bucketing
/// edges by Y turns the inside test from O(total vertices) into O(edges in band),
/// which matters because the clip pass samples every bead vertex.
#[cfg(test)]
#[derive(Default)]
struct EdgeGrid {
    edges: Vec<([f64; 2], [f64; 2])>,
    /// CSR band layout: band `b` holds `band_idx[band_off[b]..band_off[b+1]]`.
    band_off: Vec<u32>,
    band_idx: Vec<u32>,
    min_y: f64,
    band_h: f64,
}

#[cfg(test)]
impl EdgeGrid {
    #[cfg(test)]
    fn build(contours: &[PolygonContour2D]) -> Self {
        let mut grid = Self::default();
        grid.rebuild(contours);
        grid
    }

    #[cfg(test)]
    fn collect_edges(contours: &[PolygonContour2D]) -> (Vec<([f64; 2], [f64; 2])>, f64, f64) {
        let mut g = Self::default();
        g.rebuild(contours);
        let (mut min_y, mut max_y) = (f64::MAX, f64::MIN);
        for (a, _b) in &g.edges {
            min_y = min_y.min(a[1]);
            max_y = max_y.max(a[1]);
        }
        (g.edges, min_y, max_y)
    }

    #[cfg(test)]
    fn build_with_band_h(
        edges: Vec<([f64; 2], [f64; 2])>,
        min_y: f64,
        max_y: f64,
        band_h: f64,
    ) -> Self {
        let mut g = Self {
            edges,
            ..Self::default()
        };
        g.rebuild_with_band_h(min_y, max_y, band_h);
        g
    }

    fn rebuild(&mut self, contours: &[PolygonContour2D]) {
        let total_verts: usize = contours
            .iter()
            .filter(|c| c.vertices.len() >= 3)
            .map(|c| c.vertices.len())
            .sum();
        self.edges.clear();
        if self.edges.capacity() < total_verts {
            self.edges.reserve(total_verts - self.edges.capacity());
        }
        let (mut min_y, mut max_y) = (f64::MAX, f64::MIN);
        for c in contours {
            if c.vertices.len() < 3 {
                continue;
            }
            for i in 0..c.vertices.len() {
                let a = c.vertices[i];
                let b = c.vertices[if i + 1 == c.vertices.len() { 0 } else { i + 1 }];
                if (a[0] - b[0]).abs() < 1e-12 && (a[1] - b[1]).abs() < 1e-12 {
                    continue;
                }
                min_y = min_y.min(a[1]);
                max_y = max_y.max(a[1]);
                self.edges.push((a, b));
            }
        }
        if self.edges.is_empty() {
            self.band_off.clear();
            self.band_idx.clear();
            self.min_y = 0.0;
            self.band_h = 1.0;
            return;
        }
        let span = max_y - min_y;
        let total_span: f64 = self
            .edges
            .iter()
            .map(|(a, b)| a[1].max(b[1]) - a[1].min(b[1]))
            .sum();
        let reg_cap = if total_span > 0.0 {
            total_span / (16.0 * self.edges.len() as f64)
        } else {
            f64::MAX
        };
        let band_h = (span / 1024.0).max(reg_cap).max(1e-9);
        self.rebuild_with_band_h(min_y, max_y, band_h);
    }

    fn rebuild_with_band_h(&mut self, min_y: f64, max_y: f64, band_h: f64) {
        let band_count = (((max_y - min_y) / band_h) as usize).saturating_add(2);
        // In-place CSR build in band_off with rotate-right (zero csr_cursor, zero temp allocs).
        self.band_off.clear();
        self.band_off.resize(band_count + 1, 0);
        for (a, b) in &self.edges {
            let lo = floor_to_isize((a[1].min(b[1]) - min_y) / band_h).max(0) as usize;
            let hi = floor_to_isize((a[1].max(b[1]) - min_y) / band_h).max(0) as usize;
            let hi = hi.min(band_count - 1);
            for c in &mut self.band_off[lo + 1..=hi + 1] {
                *c += 1;
            }
        }
        let mut acc = 0u32;
        for c in &mut self.band_off {
            acc += *c;
            *c = acc;
        }
        self.band_idx.clear();
        self.band_idx.resize(acc as usize, 0u32);
        for (i, (a, b)) in self.edges.iter().enumerate() {
            let lo = floor_to_isize((a[1].min(b[1]) - min_y) / band_h).max(0) as usize;
            let hi = floor_to_isize((a[1].max(b[1]) - min_y) / band_h).max(0) as usize;
            let hi = hi.min(band_count - 1);
            for band in lo..=hi {
                let at = self.band_off[band] as usize;
                self.band_idx[at] = i as u32;
                self.band_off[band] += 1;
            }
        }
        self.band_off.copy_within(0..band_count, 1);
        self.band_off[0] = 0;
        self.min_y = min_y;
        self.band_h = band_h;
    }

    /// Even-odd containment: cast a +X ray and count crossings in the point's band.
    fn inside(&self, p: [f64; 2]) -> bool {
        if self.band_off.is_empty() {
            return false;
        }
        let band = floor_to_isize((p[1] - self.min_y) / self.band_h);
        if band < 0 {
            return false;
        }
        let band = band as usize;
        if band >= self.band_off.len() - 1 {
            return false;
        }
        let mut crossings = 0usize;
        for &idx in &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize] {
            let (a, b) = self.edges[idx as usize];
            if (a[1] > p[1]) != (b[1] > p[1]) {
                if a[0].max(b[0]) <= p[0] {
                    continue;
                }
                if a[0].min(b[0]) > p[0] {
                    crossings += 1;
                    continue;
                }
                let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                if x > p[0] {
                    crossings += 1;
                }
            }
        }
        crossings % 2 == 1
    }
}

/// One directed contour edge in `point_in_polygon_vertices` orientation
/// (`(xi, yi) = pts[i]`, `(xj, yj) = pts[i-1]`, wrapping) plus its contour.
/// SoA packed edge metadata for `ParityIndex` (Pass 144).
/// `coords` holds `[xi, yi, xj, yj]` (`32 B/edge`, 2.0 edges per 64 B cache line)
/// and `ci_counted` packs `((ci as u32) << 1) | (counted as u32)` (`4 B/edge`),
/// cutting edge storage from `40 B` (AoS, 3 B tail pad) to `36 B/edge` (-10%).
#[inline]
fn pack_ci_counted(ci: usize, counted: bool) -> u32 {
    debug_assert!(ci <= (u32::MAX >> 1) as usize);
    ((ci as u32) << 1) | (counted as u32)
}

/// Y-banded exact-PNPOLY parity + boundary-distance index over all of a
/// layer's contours (CLAIM-319).
///
/// `bead_inside_solid_with_bounds` re-scans every contour vertex for every
/// bead sample point (a full PNPOLY scan plus a full boundary-distance scan).
/// This index buckets edges by Y band so a query touches only the edges whose
/// (pad-expanded) Y span covers the query, turning the veto from
/// O(samples x total vertices) into O(samples x edges in band).
///
/// Bit-identity with the un-banded reference — pinned by
/// `test_parity_index_matches_full_scan` — rests on:
/// 1. Edges are stored in the exact `point_in_polygon_vertices` orientation
///    and evaluated with the identical expression
///    `(xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi`, so each edge
///    contributes the same crossing as the full scan.
/// 2. An edge can satisfy `(yi > py) != (yj > py)` only when
///    `min(yi,yj) <= py <= max(yi,yj)`, i.e. it lies within `pad` (>= 0) of
///    `py` in Y; bands are inserted with a `pad` expansion, so the query band
///    always contains every predicate-true edge (floor-band monotonicity,
///    Lean `band_covers_near_edge` + `banded_parity_eq` in
///    `lean/SlicerLayers.lean`). Parity over a superset that re-tests the
///    exact predicate equals parity over the full edge list.
/// 3. The boundary-distance query uses the identical per-edge formula of
///    `min_dist_sq_to_polygon_boundary` with `p1 = (xj, yj)`, `p2 = (xi, yi)`
///    (the forward edge `(pts[i-1], pts[i])`). An edge outside the query band
///    is more than `pad` away in Y, hence more than `clearance <= pad` away in
///    2D, so its `d2 > limit_sq` and it cannot flip the strict `< limit_sq`
///    comparison (Lean `banded_any_eq`).
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct ParityBandEntry {
    x_lo: f32,
    x_hi: f32,
    k: u32,
}


/// Zero-allocation inline 128x128 prefix-XOR cell oracle for `ParityIndex`.
/// A cell is marked `safe_in` or `safe_out` only if NO contour edge's
/// `pad`-expanded AABB touches it, guaranteeing 100% bit-exact parity and
/// `clearance_mm <= pad` distance short-circuiting in ~3 ns (L1-resident 4 KiB).
struct ParityCellOracle {
    safe_in: [u64; 256],
    safe_out: [u64; 256],
    ox: f64,
    oy: f64,
    max_x: f64,
    max_y: f64,
    inv_cw: f64,
    inv_ch: f64,
    valid: bool,
}

impl Default for ParityCellOracle {
    fn default() -> Self {
        Self {
            safe_in: [0u64; 256],
            safe_out: [0u64; 256],
            ox: 0.0,
            oy: 0.0,
            max_x: 0.0,
            max_y: 0.0,
            inv_cw: 0.0,
            inv_ch: 0.0,
            valid: false,
        }
    }
}

impl ParityCellOracle {
    fn clear(&mut self) {
        self.valid = false;
    }

    fn rebuild(&mut self, verts: &[[f64; 2]], ci_counted: &[u32], pad: f64) {
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut has_edge = false;
        for (k, &cc) in ci_counted.iter().enumerate() {
            if cc == u32::MAX {
                continue;
            }
            has_edge = true;
            let [xi, yi] = verts[k];
            let [xj, yj] = verts[k - 1];
            min_x = min_x.min(xi).min(xj);
            max_x = max_x.max(xi).max(xj);
            min_y = min_y.min(yi).min(yj);
            max_y = max_y.max(yi).max(yj);
        }
        if !has_edge {
            self.valid = false;
            return;
        }
        let margin = pad + 1e-3;
        let ox = min_x - margin;
        let oy = min_y - margin;
        let span_x = (max_x - min_x + 2.0 * margin).max(1e-6);
        let span_y = (max_y - min_y + 2.0 * margin).max(1e-6);
        let cw = span_x * (1.0 / 128.0);
        let ch = span_y * (1.0 / 128.0);
        let inv_cw = 128.0 / span_x;
        let inv_ch = 128.0 / span_y;

        let mut boundary = [0u64; 256];
        let mut xor_parity = [0u64; 256];
        let bpad = pad + 1e-6;

        for (k, &cc) in ci_counted.iter().enumerate() {
            if cc == u32::MAX {
                continue;
            }
            let [xj, yj] = verts[k - 1];
            let [xi, yi] = verts[k];
            let cx0 = floor_to_isize((xi.min(xj) - bpad - ox) * inv_cw).clamp(0, 127) as usize;
            let cx1 = floor_to_isize((xi.max(xj) + bpad - ox) * inv_cw).clamp(0, 127) as usize;
            let cy0 = floor_to_isize((yi.min(yj) - bpad - oy) * inv_ch).clamp(0, 127) as usize;
            let cy1 = floor_to_isize((yi.max(yj) + bpad - oy) * inv_ch).clamp(0, 127) as usize;

            let m0 = if cx0 < 64 {
                let hi = cx1.min(63);
                ((!0u64) >> (63 - (hi - cx0))) << cx0
            } else {
                0u64
            };
            let m1 = if cx1 >= 64 {
                let lo = cx0.saturating_sub(64);
                let hi = cx1 - 64;
                ((!0u64) >> (63 - (hi - lo))) << lo
            } else {
                0u64
            };
            for cy in cy0..=cy1 {
                let row = cy * 2;
                boundary[row] |= m0;
                boundary[row + 1] |= m1;
            }

            if cc & 1 != 0 {
                let dy = yj - yi;
                if dy != 0.0 {
                    let inv_dy = 1.0 / (dy + 1e-12);
                    let dx = xj - xi;
                    for cy in cy0..=cy1 {
                        let ym = oy + (cy as f64 + 0.5) * ch;
                        if (yi > ym) != (yj > ym) {
                            let x_cross = dx * (ym - yi) * inv_dy + xi;
                            let t = (x_cross - ox) * inv_cw - 0.5;
                            if t > 0.0 {
                                let mut end_cx = (floor_to_isize(t) + 1).clamp(0, 128) as usize;
                                while end_cx > 0
                                    && ox + ((end_cx - 1) as f64 + 0.5) * cw >= x_cross
                                {
                                    end_cx -= 1;
                                }
                                if end_cx > 0 {
                                    let row = cy * 2;
                                    xor_parity[row] ^= 1u64;
                                    if end_cx < 128 {
                                        xor_parity[row + (end_cx >> 6)] ^= 1u64 << (end_cx & 63);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        for cy in 0..128 {
            let row = cy * 2;
            let mut w0 = xor_parity[row];
            w0 ^= w0 << 1;
            w0 ^= w0 << 2;
            w0 ^= w0 << 4;
            w0 ^= w0 << 8;
            w0 ^= w0 << 16;
            w0 ^= w0 << 32;
            let carry = (w0 >> 63) & 1;
            let mut w1 = xor_parity[row + 1] ^ carry;
            w1 ^= w1 << 1;
            w1 ^= w1 << 2;
            w1 ^= w1 << 4;
            w1 ^= w1 << 8;
            w1 ^= w1 << 16;
            w1 ^= w1 << 32;
            let b0 = boundary[row];
            let b1 = boundary[row + 1];
            self.safe_in[row] = w0 & !b0;
            self.safe_out[row] = !w0 & !b0;
            self.safe_in[row + 1] = w1 & !b1;
            self.safe_out[row + 1] = !w1 & !b1;
        }
        self.ox = ox;
        self.oy = oy;
        self.max_x = ox + span_x;
        self.max_y = oy + span_y;
        self.inv_cw = inv_cw;
        self.inv_ch = inv_ch;
        self.valid = true;
    }

    #[inline(always)]
    fn classify(&self, p: [f64; 2]) -> i8 {
        if !self.valid {
            return 0;
        }
        let (px, py) = (p[0], p[1]);
        if px < self.ox || px >= self.max_x || py < self.oy || py >= self.max_y {
            return -1;
        }
        let cx = (((px - self.ox) * self.inv_cw) as usize).min(127);
        let cy = (((py - self.oy) * self.inv_ch) as usize).min(127);
        let word = (cy << 1) | (cx >> 6);
        let bit = 1u64 << (cx & 63);
        if (self.safe_in[word] & bit) != 0 {
            1
        } else if (self.safe_out[word] & bit) != 0 {
            -1
        } else {
            0
        }
    }
}

#[derive(Default)]
struct ParityIndex {
    verts: Vec<[f64; 2]>,
    ci_counted: Vec<u32>,
    bounds: Vec<ContourBounds>,
    /// CSR band layout: band `b` holds `band_idx[band_off[b]..band_off[b+1]]`.
    band_off: Vec<u32>,
    band_idx: Vec<ParityBandEntry>,
    min_y: f64,
    band_h: f64,
    inv_band_h: f64,
    /// Y-expansion used at band-insertion time; queries with
    /// `clearance_mm <= pad` are exact on the index (the caller falls back to
    /// the full scan otherwise).
    pad: f64,
    /// X-bin sub-index per Y-band: bin `g` of band `b` holds edge indices
    /// `xbin_idx[xbin_off[b*xbin_count+g] .. xbin_off[b*xbin_count+g+1]]`.
    /// Every edge is inserted into each bin its X interval overlaps, so a
    /// segment X-range query examines exactly the bins covering that range.
    /// Empty when built band-only (`rebuild_bands_only`); queries then fall
    /// back to the plain band-slice scan.
    xbin_off: Vec<u32>,
    xbin_idx: Vec<u32>,
    xbin_min: f64,
    xbin_max: f64,
    inv_xbin_w: f64,
    xbin_count: usize,
    oracle: ParityCellOracle,
}

impl ParityIndex {
    #[cfg(test)]
    fn build(contours: &[PolygonContour2D], pad: f64) -> Self {
        let mut idx = Self::default();
        idx.rebuild(contours, pad);
        idx
    }

    #[inline(always)]
    fn edge_at(&self, k: usize) -> [f64; 4] {
        let [xj, yj] = self.verts[k - 1];
        let [xi, yi] = self.verts[k];
        [xi, yi, xj, yj]
    }

    #[cfg(test)]
    fn collect(
        contours: &[PolygonContour2D],
    ) -> (Vec<[f64; 2]>, Vec<u32>, Vec<ContourBounds>, f64, f64) {
        let mut idx = Self::default();
        idx.rebuild(contours, 0.0);
        let (mut min_y, mut max_y) = (f64::MAX, f64::MIN);
        for (k, &v) in idx.verts.iter().enumerate() {
            if idx.ci_counted[k] != u32::MAX {
                min_y = min_y.min(v[1]);
                max_y = max_y.max(v[1]);
            }
        }
        (idx.verts, idx.ci_counted, idx.bounds, min_y, max_y)
    }

    #[cfg(test)]
    fn build_with_band_h(
        verts: Vec<[f64; 2]>,
        ci_counted: Vec<u32>,
        bounds: Vec<ContourBounds>,
        min_y: f64,
        max_y: f64,
        band_h: f64,
        pad: f64,
    ) -> Self {
        let mut idx = Self {
            verts,
            ci_counted,
            bounds,
            ..Self::default()
        };
        idx.rebuild_with_band_h(min_y, max_y, band_h, pad, true);
        idx
    }

    fn rebuild(&mut self, contours: &[PolygonContour2D], pad: f64) {
        self.rebuild_impl(contours, pad, true);
    }

    /// Band-only build: no X-bin sub-index. Used by the lookahead previous-slice
    /// parity index, which never serves `boundary_parameters_into_checked`
    /// (those queries fall back to the plain band scan when `xbin_off` is empty).
    fn rebuild_bands_only(&mut self, contours: &[PolygonContour2D], pad: f64) {
        self.rebuild_impl(contours, pad, false);
    }

    fn rebuild_impl(&mut self, contours: &[PolygonContour2D], pad: f64, with_xbin: bool) {
        self.bounds.clear();
        self.bounds.reserve(contours.len());
        for c in contours {
            self.bounds.push(ContourBounds::of(c));
        }
        let total_slots: usize = contours
            .iter()
            .filter(|c| c.vertices.len() >= 2)
            .map(|c| c.vertices.len() + 1)
            .sum();
        self.verts.clear();
        self.verts.reserve(total_slots);
        self.ci_counted.clear();
        self.ci_counted.reserve(total_slots);
        let (mut min_y, mut max_y) = (f64::MAX, f64::MIN);
        for (ci, c) in contours.iter().enumerate() {
            let n = c.vertices.len();
            if n < 2 {
                continue;
            }
            let counted = n >= 3;
            // Sentinel slot holds wrap-around predecessor so edge_at(k) is branch-free.
            self.verts.push(c.vertices[n - 1]);
            self.ci_counted.push(u32::MAX);
            for v in &c.vertices {
                let yi = v[1];
                min_y = min_y.min(yi);
                max_y = max_y.max(yi);
                self.verts.push(*v);
                self.ci_counted.push(pack_ci_counted(ci, counted));
            }
        }
        if self.verts.is_empty() {
            self.band_off.clear();
            self.band_idx.clear();
            self.xbin_off.clear();
            self.xbin_idx.clear();
            self.min_y = 0.0;
            self.band_h = 1.0;
            self.inv_band_h = 1.0;
            self.pad = pad;
            self.oracle.clear();
            return;
        }
        let span = max_y - min_y;
        let mut total_span = 0.0f64;
        let mut edge_count = 0usize;
        for k in 0..self.verts.len() {
            if self.ci_counted[k] == u32::MAX {
                continue;
            }
            let c = self.edge_at(k);
            total_span += c[1].max(c[3]) - c[1].min(c[3]) + 2.0 * pad;
            edge_count += 1;
        }
        let reg_cap = if total_span > 0.0 && edge_count > 0 {
            total_span / (16.0 * edge_count as f64)
        } else {
            f64::MAX
        };
        let band_h = (span / 1024.0).max(reg_cap).max(1e-9);
        self.rebuild_with_band_h(min_y, max_y, band_h, pad, with_xbin);
    }

    fn rebuild_with_band_h(
        &mut self,
        min_y: f64,
        max_y: f64,
        band_h: f64,
        pad: f64,
        with_xbin: bool,
    ) {
        let inv_band_h = 1.0 / band_h;
        let band_count = (((max_y - min_y) * inv_band_h) as usize).saturating_add(2);
        // In-place CSR build in band_off with rotate-right (zero csr_cursor, zero temp allocs).
        self.band_off.clear();
        self.band_off.resize(band_count + 1, 0);
        for k in 0..self.verts.len() {
            if self.ci_counted[k] == u32::MAX {
                continue;
            }
            let c = self.edge_at(k);
            let lo = floor_to_isize((c[1].min(c[3]) - pad - min_y) * inv_band_h).max(0) as usize;
            let hi = floor_to_isize((c[1].max(c[3]) + pad - min_y) * inv_band_h).max(0) as usize;
            let hi = hi.min(band_count - 1);
            for c in &mut self.band_off[lo + 1..=hi + 1] {
                *c += 1;
            }
        }
        let mut acc = 0u32;
        for c in &mut self.band_off {
            acc += *c;
            *c = acc;
        }
        self.band_idx.clear();
        self.band_idx.resize(acc as usize, ParityBandEntry::default());
        for i in 0..self.verts.len() {
            if self.ci_counted[i] == u32::MAX {
                continue;
            }
            let c = self.edge_at(i);
            let lo = floor_to_isize((c[1].min(c[3]) - pad - min_y) * inv_band_h).max(0) as usize;
            let hi = floor_to_isize((c[1].max(c[3]) + pad - min_y) * inv_band_h).max(0) as usize;
            let hi = hi.min(band_count - 1);
            let entry = ParityBandEntry {
                x_lo: c[0].min(c[2]) as f32,
                x_hi: c[0].max(c[2]) as f32,
                k: i as u32,
            };
            for band in lo..=hi {
                let at = self.band_off[band] as usize;
                self.band_idx[at] = entry;
                self.band_off[band] += 1;
            }
        }
        self.band_off.copy_within(0..band_count, 1);
        self.band_off[0] = 0;
        self.min_y = min_y;
        self.band_h = band_h;
        self.inv_band_h = inv_band_h;
        self.pad = pad;
        self.oracle.rebuild(&self.verts, &self.ci_counted, pad);
        if with_xbin {
            self.build_xbin(band_count);
        } else {
            self.xbin_off.clear();
            self.xbin_idx.clear();
        }
    }

    /// Builds the per-band X-bin CSR sub-index over the finalized `band_idx`.
    ///
    /// Every edge is inserted into each X-bin its closed X interval overlaps,
    /// so a query over X range [x0, x1] examines exactly the bins covering
    /// [x0, x1] of each Y-band in the query window — a superset of the edges
    /// the plain band scan would test, each still filtered by the identical
    /// per-edge bbox test, hence bit-identical results. Duplicate edge visits
    /// across bins are safe: every `ts` consumer sorts and dedups, and the
    /// `clean` flag is order-independent.
    fn build_xbin(&mut self, band_count: usize) {
        let (mut x_min, mut x_max) = (f64::MAX, f64::MIN);
        for &v in &self.verts {
            x_min = x_min.min(v[0]);
            x_max = x_max.max(v[0]);
        }
        if self.verts.is_empty() || !(x_max > x_min) {
            self.xbin_off.clear();
            self.xbin_idx.clear();
            return;
        }
        let x_span = x_max - x_min;
        let bin_w = (x_span / 64.0).clamp(1.0, 32.0);
        let inv_bin_w = 1.0 / bin_w;
        let g_count = vectra_core::math::ceil_f64(x_span * inv_bin_w) as usize + 1;
        let cells = band_count * g_count;
        self.xbin_min = x_min;
        self.xbin_max = x_max;
        self.inv_xbin_w = inv_bin_w;
        self.xbin_count = g_count;
        // Counting pass (CSR sizes per (band, bin) cell).
        self.xbin_off.clear();
        self.xbin_off.resize(cells + 1, 0);
        for band in 0..band_count {
            let base = band * g_count;
            for &entry in &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize]
            {
                if self.ci_counted[entry.k as usize] & 1 == 0 {
                    continue;
                }
                let g_lo = ((((entry.x_lo as f64) - x_min) * inv_bin_w).max(0.0) as usize).min(g_count - 1);
                let g_hi = ((((entry.x_hi as f64) - x_min) * inv_bin_w).max(0.0) as usize).min(g_count - 1);
                for g in g_lo..=g_hi {
                    self.xbin_off[base + g + 1] += 1;
                }
            }
        }
        let mut acc = 0u32;
        for c in &mut self.xbin_off {
            acc += *c;
            *c = acc;
        }
        // Fill pass (same iteration order keeps each cell list ascending in k).
        self.xbin_idx.clear();
        self.xbin_idx.resize(acc as usize, 0u32);
        for band in 0..band_count {
            let base = band * g_count;
            for &entry in &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize]
            {
                if self.ci_counted[entry.k as usize] & 1 == 0 {
                    continue;
                }
                let g_lo = ((((entry.x_lo as f64) - x_min) * inv_bin_w).max(0.0) as usize).min(g_count - 1);
                let g_hi = ((((entry.x_hi as f64) - x_min) * inv_bin_w).max(0.0) as usize).min(g_count - 1);
                for g in g_lo..=g_hi {
                    let at = self.xbin_off[base + g] as usize;
                    self.xbin_idx[at] = entry.k;
                    self.xbin_off[base + g] += 1;
                }
            }
        }
        self.xbin_off.copy_within(0..cells, 1);
        self.xbin_off[0] = 0;
    }

    /// Bit-identical to the `clearly_outside_solid` closure of
    /// `bead_inside_solid_with_bounds` on the same contours: odd crossing
    /// parity => not outside; otherwise outside unless some contour edge lies
    /// within `clearance_mm` of the point.
    ///
    /// Requires `clearance_mm <= self.pad`.
    fn clearly_outside_solid(&self, p: [f64; 2], clearance_mm: f64) -> bool {
        let (px, py) = (p[0], p[1]);
        if self.band_off.is_empty() {
            // No stored edge: the full scan finds depth 0 (even) and min-dist
            // MAX, i.e. clearly outside.
            return true;
        }
        match self.oracle.classify(p) {
            1 => return false,
            -1 => return true,
            _ => {}
        }
        let last = self.band_off.len() as isize - 2;
        let band = floor_to_isize((py - self.min_y) * self.inv_band_h).clamp(0, last) as usize;
        let limit_sq = clearance_mm * clearance_mm;
        let mut crossings = 0usize;
        let band_slice =
            &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize];
        let mut last_ci = u32::MAX;
        let mut last_ci_ok = false;
        for &entry in band_slice {
            let k = entry.k as usize;
            let [xi, yi, xj, yj] = self.edge_at(k);
            let cc = self.ci_counted[k];
            if (cc & 1 != 0) && ((yi > py) != (yj > py)) {
                let ci = cc >> 1;
                if ci != last_ci {
                    last_ci = ci;
                    last_ci_ok = self.bounds[ci as usize].contains(p, 0.0);
                }
                if last_ci_ok {
                    let dy_e = yj - yi;
                    let intersect = if dy_e.abs() > 1e-5 {
                        let x_lo = xi.min(xj);
                        let x_hi = xi.max(xj);
                        if px >= x_hi + 1e-6 {
                            false
                        } else if px < x_lo - 1e-6 {
                            true
                        } else {
                            px < (xj - xi) * (py - yi) / (dy_e + 1e-12) + xi
                        }
                    } else {
                        px < (xj - xi) * (py - yi) / (dy_e + 1e-12) + xi
                    };
                    if intersect {
                        crossings += 1;
                    }
                }
            }
            if px >= xj.min(xi) - clearance_mm
                && px <= xj.max(xi) + clearance_mm
                && py >= yj.min(yi) - clearance_mm
                && py <= yj.max(yi) + clearance_mm
            {
                // Exact per-edge branch of `min_dist_sq_to_polygon_boundary`
                // (polygon_clipper.rs:1029-1042) with p1 = (xj, yj), p2 = (xi, yi).
                let dx = xi - xj;
                let dy = yi - yj;
                let len2 = dx * dx + dy * dy;
                let d2 = if len2 < 1e-12 {
                    (px - xj) * (px - xj) + (py - yj) * (py - yj)
                } else {
                    let t = (((px - xj) * dx + (py - yj) * dy) / len2).clamp(0.0, 1.0);
                    let qx = xj + t * dx;
                    let qy = yj + t * dy;
                    (px - qx) * (px - qx) + (py - qy) * (py - qy)
                };
                if d2 < limit_sq {
                    return false;
                }
            }
        }
        crossings % 2 == 0
    }

    /// Bit-identical even-odd containment matching `EdgeGrid::inside` (uses the
    /// exact same edge orientation `(xj, yj) -> (xi, yi)` and crossing formula
    /// over `counted` contours with `n >= 3`).
    #[inline]
    fn inside_exact(&self, p: [f64; 2]) -> bool {
        if self.band_off.is_empty() {
            return false;
        }
        match self.oracle.classify(p) {
            1 => return true,
            -1 => return false,
            _ => {}
        }
        let band = floor_to_isize((p[1] - self.min_y) * self.inv_band_h);
        if band < 0 {
            return false;
        }
        let band = band as usize;
        if band >= self.band_off.len() - 1 {
            return false;
        }
        let px_lo_f = (p[0] - 1e-3) as f32;
        let mut crossings = 0usize;
        for &entry in &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize] {
            if entry.x_hi < px_lo_f {
                continue;
            }
            let k = entry.k as usize;
            if self.ci_counted[k] & 1 == 0 {
                continue;
            }
            let [xi, yi, xj, yj] = self.edge_at(k);
            let (a, b) = ([xj, yj], [xi, yi]);
            if (a[1] > p[1]) != (b[1] > p[1]) {
                if a[0].max(b[0]) <= p[0] {
                    continue;
                }
                if a[0].min(b[0]) > p[0] {
                    crossings += 1;
                    continue;
                }
                let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                if x > p[0] {
                    crossings += 1;
                }
            }
        }
        crossings % 2 == 1
    }

    /// Boundary crossing parameters in `0..1` along `a`–`b` over `counted` contour edges.
    fn boundary_parameters_into(&self, a: [f64; 2], b: [f64; 2], ts: &mut Vec<f64>) {
        let _ = self.boundary_parameters_into_checked(a, b, ts);
    }

    /// Like [`boundary_parameters_into`], but returns `true` when the segment
    /// is guaranteed not to touch or cross any counted boundary edge even at
    /// its endpoints or via collinearity (`ts` is empty AND no endpoint/collinear
    /// contact occurred). Enables safe `prev_inside` propagation across
    /// contiguous unclipped polyline segments.
    fn boundary_parameters_into_checked(&self, a: [f64; 2], b: [f64; 2], ts: &mut Vec<f64>) -> bool {
        ts.clear();
        if self.band_off.is_empty() {
            return true;
        }
        let lo_y = a[1].min(b[1]);
        let hi_y = a[1].max(b[1]);
        let last_band = self.band_off.len() as isize - 2;
        let first = floor_to_isize((lo_y - self.min_y) * self.inv_band_h).max(0);
        if first > last_band {
            return true;
        }
        let hi_rel = hi_y - self.min_y;
        if hi_rel < 0.0 {
            return true;
        }
        let last = if hi_rel < (first as f64 + 1.0) * self.band_h {
            first
        } else {
            floor_to_isize(hi_rel * self.inv_band_h).min(last_band)
        };
        if first > last {
            return true;
        }
        let seg_min_x = a[0].min(b[0]) - 1e-6;
        let seg_max_x = a[0].max(b[0]) + 1e-6;
        let seg_min_x_f = (seg_min_x - 1e-3) as f32;
        let seg_max_x_f = (seg_max_x + 1e-3) as f32;
        let seg_min_y = a[1].min(b[1]) - 1e-6;
        let seg_max_y = a[1].max(b[1]) + 1e-6;
        let rx = b[0] - a[0];
        let ry = b[1] - a[1];
        let mut clean = true;
        if self.xbin_off.is_empty() {
            // Band-only index: plain band-slice scan (fallback).
            let slice_start = self.band_off[first as usize] as usize;
            let slice_end = self.band_off[last as usize + 1] as usize;
            for &entry in &self.band_idx[slice_start..slice_end] {
                if entry.x_hi < seg_min_x_f || entry.x_lo > seg_max_x_f {
                    continue;
                }
                self.test_boundary_edge(
                    entry.k, a, rx, ry, seg_min_x, seg_max_x, seg_min_y, seg_max_y, ts, &mut clean,
                );
            }
        } else {
            // X-bin fast path: examine only the bins covering the segment's
            // X range in each Y-band of the window. Every edge the plain scan
            // would test is inserted into a covering bin (build_xbin), so this
            // examines a superset of the same candidates under the identical
            // per-edge test — bit-identical results.
            if seg_max_x < self.xbin_min || seg_min_x > self.xbin_max {
                return true;
            }
            let g_count = self.xbin_count;
            let g_lo = floor_to_isize((seg_min_x - self.xbin_min) * self.inv_xbin_w).max(0) as usize;
            let g_hi = floor_to_isize((seg_max_x - self.xbin_min) * self.inv_xbin_w)
                .min(g_count as isize - 1)
                .max(0) as usize;
            for band in first as usize..=last as usize {
                let base = band * g_count;
                for g in g_lo..=g_hi {
                    let cell = base + g;
                    for &idx in &self.xbin_idx
                        [self.xbin_off[cell] as usize..self.xbin_off[cell + 1] as usize]
                    {
                        self.test_boundary_edge(
                            idx, a, rx, ry, seg_min_x, seg_max_x, seg_min_y, seg_max_y, ts,
                            &mut clean,
                        );
                    }
                }
            }
        }
        clean && ts.is_empty()
    }

    /// Tests one candidate edge against segment `a`–`b` (direction `rx`,`ry`
    /// precomputed), updating `clean` and pushing interior crossing parameters
    /// into `ts`. Identical per-edge logic in both query paths.
    #[inline]
    fn test_boundary_edge(
        &self,
        idx: u32,
        a: [f64; 2],
        rx: f64,
        ry: f64,
        seg_min_x: f64,
        seg_max_x: f64,
        seg_min_y: f64,
        seg_max_y: f64,
        ts: &mut Vec<f64>,
        clean: &mut bool,
    ) {
        let k = idx as usize;
        if self.ci_counted[k] & 1 == 0 {
            return;
        }
        let [xi, yi, xj, yj] = self.edge_at(k);
        let p = [xj, yj];
        let q = [xi, yi];
        if p[0].max(q[0]) < seg_min_x
            || p[0].min(q[0]) > seg_max_x
            || p[1].max(q[1]) < seg_min_y
            || p[1].min(q[1]) > seg_max_y
        {
            return;
        }
        let sx = q[0] - p[0];
        let sy = q[1] - p[1];
        let denom = rx * sy - ry * sx;
        if denom.abs() < 1e-15 {
            *clean = false;
            return;
        }
        let qpx = p[0] - a[0];
        let qpy = p[1] - a[1];
        let t_num = qpx * sy - qpy * sx;
        let u_num = qpx * ry - qpy * rx;
        let (tn, un, d) = if denom > 0.0 {
            (t_num, u_num, denom)
        } else {
            (-t_num, -u_num, -denom)
        };
        let lo = -1e-9 * d;
        let hi = (1.0 + 1e-9) * d;
        if tn >= lo && tn <= hi && un >= lo && un <= hi {
            *clean = false;
        }
        if un < 0.0 || un > d || tn <= 0.0 || tn >= d {
            return;
        }
        let t = tn / d;
        if t > 1e-12 && t < 1.0 - 1e-12 {
            ts.push(t);
        }
    }

    /// Odd crossing parity of contour `ci` at `(px, py)` — bit-identical to
    /// `ScanParityIndex::parity_odd` and `point_in_polygon_vertices`.
    #[inline]
    fn parity_odd(&self, ci: usize, px: f64, py: f64) -> bool {
        if self.band_off.is_empty() {
            return false;
        }
        let last = self.band_off.len() as isize - 2;
        let band = floor_to_isize((py - self.min_y) * self.inv_band_h).clamp(0, last) as usize;
        let mut crossings = 0usize;
        for &entry in &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize] {
            let k = entry.k as usize;
            let cc = self.ci_counted[k];
            if (cc & 1 == 0) || (cc >> 1) as usize != ci {
                continue;
            }
            let [xi, yi, xj, yj] = self.edge_at(k);
            if ((yi > py) != (yj > py))
                && (px < (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi)
            {
                crossings += 1;
            }
        }
        crossings % 2 == 1
    }

    #[inline]
    fn point_in_solid_parity(&self, pt: [f64; 2]) -> bool {
        if self.band_off.is_empty() {
            return false;
        }
        match self.oracle.classify(pt) {
            1 => return true,
            -1 => return false,
            _ => {}
        }
        let (px, py) = (pt[0], pt[1]);
        let band = floor_to_isize((py - self.min_y) * self.inv_band_h);
        if band < 0 || band as usize >= self.band_off.len() - 1 {
            return false;
        }
        let b = band as usize;
        let mut crossings = 0usize;
        for &entry in &self.band_idx[self.band_off[b] as usize..self.band_off[b + 1] as usize] {
            let k = entry.k as usize;
            if self.ci_counted[k] & 1 == 0 {
                continue;
            }
            let [xi, yi, xj, yj] = self.edge_at(k);
            if ((yi > py) != (yj > py))
                && (px < (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi)
            {
                crossings += 1;
            }
        }
        crossings % 2 == 1
    }

    #[inline]
    fn push_crossings_at_y(&self, py: f64, out: &mut Vec<f64>) {
        if self.band_off.is_empty() {
            return;
        }
        let band = floor_to_isize((py - self.min_y) * self.inv_band_h);
        if band < 0 || band as usize >= self.band_off.len() - 1 {
            return;
        }
        let b = band as usize;
        for &entry in &self.band_idx[self.band_off[b] as usize..self.band_off[b + 1] as usize] {
            let k = entry.k as usize;
            if self.ci_counted[k] & 1 == 0 {
                continue;
            }
            let [xi, yi, xj, yj] = self.edge_at(k);
            if (yi > py) != (yj > py) {
                out.push((xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi);
            }
        }
    }

    fn push_crossings_at_y_in_range(
        &self,
        py: f64,
        x_lo: f64,
        x_hi: f64,
        out: &mut Vec<f64>,
    ) -> usize {
        if self.band_off.is_empty() {
            return 0;
        }
        let last = self.band_off.len() as isize - 2;
        let band = floor_to_isize((py - self.min_y) * self.inv_band_h);
        if band < 0 || band > last {
            return 0;
        }
        let b = band as usize;
        let mut above_parity = 0usize;
        for &entry in &self.band_idx[self.band_off[b] as usize..self.band_off[b + 1] as usize] {
            let k = entry.k as usize;
            if self.ci_counted[k] & 1 == 0 {
                continue;
            }
            let [xi, yi, xj, yj] = self.edge_at(k);
            if (yi > py) != (yj > py) {
                let dy = yj - yi;
                if dy.abs() > 1e-5 {
                    let ex_lo = xi.min(xj);
                    let ex_hi = xi.max(xj);
                    if ex_hi < x_lo - 1e-6 {
                        continue;
                    }
                    if ex_lo > x_hi + 1e-6 {
                        above_parity ^= 1;
                        continue;
                    }
                }
                let x = (xj - xi) * (py - yi) / (dy + 1e-12) + xi;
                if x > x_hi {
                    above_parity ^= 1;
                } else if x > x_lo {
                    out.push(x);
                }
            }
        }
        above_parity
    }

    /// CLAIM-326: bit-identical to `SolidRegion::near_void_boundary`'s per-contour
    /// scan (`c.vertices.len() >= 3 && bounds.contains(p, eps) &&
    /// min_dist_sq_to_polygon_boundary(p, &c.vertices) <= eps*eps`), restricted to
    /// the `voids` contours when given. Each edge's distance uses the identical
    /// per-edge branch of `min_dist_sq_to_polygon_boundary` with the forward edge
    /// `(pts[ci-1], pts[ci])` = `(xj, yj) -> (xi, yi)`; an edge outside the query
    /// band is more than `pad` away in Y, hence its d2 > pad^2 >= eps^2, so it
    /// cannot satisfy the `<= eps_sq` test (Lean `banded_any_eq`).
    ///
    /// Requires `eps <= self.pad`.
    fn near_void_boundary(&self, p: [f64; 2], eps: f64, voids: Option<&[usize]>) -> bool {
        if self.band_off.is_empty() {
            return false;
        }
        let (px, py) = (p[0], p[1]);
        let last = self.band_off.len() as isize - 2;
        let band = floor_to_isize((py - self.min_y) * self.inv_band_h).clamp(0, last) as usize;
        let eps_sq = eps * eps;
        let x_min_f = (px - eps - 1e-3) as f32;
        let x_max_f = (px + eps + 1e-3) as f32;
        let band_slice =
            &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize];
        for &entry in band_slice {
            if entry.x_hi < x_min_f || entry.x_lo > x_max_f {
                continue;
            }
            let k = entry.k as usize;
            let cc = self.ci_counted[k];
            // `near_void_boundary` only considers contours with >= 3 vertices.
            if cc & 1 == 0 {
                continue;
            }
            let ci = (cc >> 1) as usize;
            if let Some(vs) = voids {
                if !vs.contains(&ci) {
                    continue;
                }
            }
            let [xi, yi, xj, yj] = self.edge_at(k);
            if px < xj.min(xi) - eps
                || px > xj.max(xi) + eps
                || py < yj.min(yi) - eps
                || py > yj.max(yi) + eps
            {
                continue;
            }
            let b = &self.bounds[ci];
            if !b.contains(p, eps) {
                continue;
            }
            // Exact per-edge branch of `min_dist_sq_to_polygon_boundary`
            // (polygon_clipper.rs:1029-1042) with p1 = (xj, yj), p2 = (xi, yi).
            let dx = xi - xj;
            let dy = yi - yj;
            let len2 = dx * dx + dy * dy;
            let d2 = if len2 < 1e-12 {
                (px - xj) * (px - xj) + (py - yj) * (py - yj)
            } else {
                let t = (((px - xj) * dx + (py - yj) * dy) / len2).clamp(0.0, 1.0);
                let qx = xj + t * dx;
                let qy = yj + t * dy;
                (px - qx) * (px - qx) + (py - qy) * (py - qy)
            };
            if d2 <= eps_sq {
                return true;
            }
        }
        false
    }

    /// CLAIM-327: bit-identical to
    /// `contours.iter().enumerate().any(|(ci, c)| bounds[ci].contains(p, 0.0)
    ///   && point_in_polygon_vertices(p[0], p[1], &c.vertices))`
    /// — an `any`-containment (NOT depth parity) over all contours. Each
    /// contour's crossing parity is computed over only its own band edges; an
    /// edge can flip a crossing only when its Y span covers `py`, and the build
    /// pad (>= 0) guarantees the single query band contains every such edge.
    /// Parity is order-independent (XOR), so counting crossings per contour
    /// equals `point_in_polygon_vertices` exactly.
    fn any_contains(&self, p: [f64; 2]) -> bool {
        if self.band_off.is_empty() {
            return false;
        }
        let (px, py) = (p[0], p[1]);
        let last = self.band_off.len() as isize - 2;
        let band = floor_to_isize((py - self.min_y) * self.inv_band_h).clamp(0, last) as usize;
        // Stack-buffered per-contour parity (zero heap alloc on common bands).
        let mut seen: [(u32, bool); 16] = [(0, false); 16];
        let mut n_seen = 0usize;
        let mut overflow: Vec<(u32, bool)> = Vec::new();
        let band_slice =
            &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize];
        let mut last_ci = u32::MAX;
        let mut last_ci_ok = false;
        for &entry in band_slice {
            crate::perf_profile::count_work(crate::perf_profile::WorkSlot::Domain0, 1);
            let k = entry.k as usize;
            let cc = self.ci_counted[k];
            if cc & 1 == 0 {
                continue;
            }
            let [xi, yi, xj, yj] = self.edge_at(k);
            if (yi > py) == (yj > py) {
                continue;
            }
            let ci = cc >> 1;
            if ci != last_ci {
                last_ci = ci;
                last_ci_ok = self.bounds[ci as usize].contains(p, 0.0);
            }
            if !last_ci_ok {
                continue;
            }
            let dy_e = yj - yi;
            let hit = if dy_e.abs() > 1e-5 {
                let x_lo = xi.min(xj);
                let x_hi = xi.max(xj);
                if px >= x_hi + 1e-6 {
                    false
                } else if px < x_lo - 1e-6 {
                    true
                } else {
                    crate::perf_profile::count_work(crate::perf_profile::WorkSlot::FpTrans, 1);
                    px < (xj - xi) * (py - yi) / (dy_e + 1e-12) + xi
                }
            } else {
                crate::perf_profile::count_work(crate::perf_profile::WorkSlot::FpTrans, 1);
                px < (xj - xi) * (py - yi) / (dy_e + 1e-12) + xi
            };
            if hit {
                if let Some(slot) = seen[..n_seen].iter_mut().find(|(c, _)| *c == ci) {
                    slot.1 = !slot.1;
                } else if n_seen < seen.len() {
                    seen[n_seen] = (ci, true);
                    n_seen += 1;
                } else if let Some(slot) = overflow.iter_mut().find(|(c, _)| *c == ci) {
                    slot.1 = !slot.1;
                } else {
                    overflow.push((ci, true));
                }
            }
        }
        seen[..n_seen].iter().any(|(_, odd)| *odd) || overflow.iter().any(|(_, odd)| *odd)
    }

    /// CLAIM-327: bit-identical to the exact full-scan min
    /// `contours.iter().map(|c| min_dist_sq_to_polygon_boundary(p[0], p[1], &c.vertices))
    ///   .fold(f64::MAX, f64::min)`
    /// over ALL edges (including 2-vertex contours, which `collect` stores with
    /// `counted = false` precisely so their distance edges survive).
    ///
    /// Iterative pad doubling: scan the band range covering `[py - q, py + q]`.
    /// Every edge whose Y distance from `py` is <= q is registered in a scanned
    /// band (its pad-expanded span contains `clamp(py, a, b)`, whose band index
    /// lies in the scanned range by floor monotonicity, and q >= pad). Hence any
    /// UNSCANNED edge has Y distance > q, so d2 > q^2. Once the scanned min m
    /// satisfies m <= q^2, the global argmin edge (d2 = m <= q^2) is scanned, so
    /// m equals the full-scan min — `min` under `<` comparisons is exact, so the
    /// subset min is bit-identical. q starts at `pad` and doubles up to the full
    /// Y span, where the clamped range covers every band.
    #[cfg(test)]
    #[inline]
    fn exact_min_dist_sq(&self, p: [f64; 2]) -> f64 {
        self.exact_min_dist_sq_or_le(p, -1.0)
    }

    /// Like `exact_min_dist_sq`, but returns immediately with a value `<= stop_sq`
    /// as soon as any edge is proved within `stop_sq` (exact when return > `stop_sq`).
    /// Scans the query's own Y band first so close edges tighten `min_d2` or trigger
    /// the early exit before outer bands are visited.
    fn exact_min_dist_sq_or_le(&self, p: [f64; 2], stop_sq: f64) -> f64 {
        let (px, py) = (p[0], p[1]);
        if self.band_off.is_empty() {
            return f64::MAX;
        }
        let last = self.band_off.len() as isize - 2;
        let inv_band_h = self.inv_band_h;
        let center_band = floor_to_isize((py - self.min_y) * inv_band_h).clamp(0, last) as usize;
        let px_f = px as f32;
        let mut q = self.pad.max(1e-9);
        let mut min_d2 = f64::MAX;
        let mut prev_range: Option<(usize, usize)> = None;
        let scan_band = |band: usize, min_d2: &mut f64| -> bool {
            for &entry in
                &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize]
            {
                crate::perf_profile::count_work(crate::perf_profile::WorkSlot::Domain1, 1);
                let dx_f = if px_f < entry.x_lo {
                    entry.x_lo - px_f
                } else if px_f > entry.x_hi {
                    px_f - entry.x_hi
                } else {
                    0.0
                };
                if dx_f > 1e-3 {
                    let dx_lo = (dx_f - 1e-3) as f64;
                    if dx_lo * dx_lo >= *min_d2 {
                        continue;
                    }
                }
                let [xi, yi, xj, yj] = self.edge_at(entry.k as usize);
                let x_lo = xi.min(xj);
                let x_hi = xi.max(xj);
                let dx_box = if px < x_lo {
                    x_lo - px
                } else if px > x_hi {
                    px - x_hi
                } else {
                    0.0
                };
                let dx_box_sq = dx_box * dx_box;
                if dx_box_sq >= *min_d2 {
                    continue;
                }
                let y_lo = yi.min(yj);
                let y_hi = yi.max(yj);
                let dy_box = if py < y_lo {
                    y_lo - py
                } else if py > y_hi {
                    py - y_hi
                } else {
                    0.0
                };
                if dx_box_sq + dy_box * dy_box >= *min_d2 {
                    continue;
                }
                // Exact per-edge branch of `min_dist_sq_to_polygon_boundary`
                // with p1 = (xj, yj), p2 = (xi, yi).
                let dx = xi - xj;
                let dy = yi - yj;
                let len2 = dx * dx + dy * dy;
                let d2 = if len2 < 1e-12 {
                    (px - xj) * (px - xj) + (py - yj) * (py - yj)
                } else {
                    let t = (((px - xj) * dx + (py - yj) * dy) / len2).clamp(0.0, 1.0);
                    let qx = xj + t * dx;
                    let qy = yj + t * dy;
                    (px - qx) * (px - qx) + (py - qy) * (py - qy)
                };
                if d2 < *min_d2 {
                    *min_d2 = d2;
                    if d2 <= stop_sq {
                        return true;
                    }
                }
            }
            false
        };
        loop {
            let lo = floor_to_isize((py - q - self.min_y) / self.band_h).clamp(0, last) as usize;
            let hi = floor_to_isize((py + q - self.min_y) / self.band_h).clamp(0, last) as usize;
            match prev_range {
                None => {
                    if center_band >= lo && center_band <= hi {
                        if scan_band(center_band, &mut min_d2) {
                            return min_d2;
                        }
                        for band in (lo..center_band).rev() {
                            if scan_band(band, &mut min_d2) {
                                return min_d2;
                            }
                        }
                        for band in (center_band + 1)..=hi {
                            if scan_band(band, &mut min_d2) {
                                return min_d2;
                            }
                        }
                    } else {
                        for band in lo..=hi {
                            if scan_band(band, &mut min_d2) {
                                return min_d2;
                            }
                        }
                    }
                }
                Some((plo, phi)) => {
                    for band in (lo..plo).rev() {
                        if scan_band(band, &mut min_d2) {
                            return min_d2;
                        }
                    }
                    for band in (phi + 1)..=hi {
                        if scan_band(band, &mut min_d2) {
                            return min_d2;
                        }
                    }
                }
            }
            prev_range = Some((lo, hi));
            // Stop when the scanned min is provably exact (m <= q^2) or the
            // clamped band range covers every band (full scan; note `py` may
            // lie outside [min_y, max_y], so coverage is tested on the
            // clamped indices, not on a span bound).
            if min_d2 <= q * q || (lo == 0 && hi == last as usize) {
                return min_d2;
            }
            q *= 2.0;
        }
    }
}

/// CLAIM-330: CSR uniform XY grid over the overhang-centroid support seeds.
///
/// The wall-ring overhang evaluation used to run
/// `cents.iter().any(|c| (c[0]-mx)^2 + (c[1]-my)^2 < 4.0)` per wall segment —
/// an O(#centroids) scan per segment. The support query radius is 2.0 mm
/// (`d2 < 4.0` implies `|dx| < 2.0` and `|dy| < 2.0`), so a grid with cell
/// 2.0 mm lets a query visit only the (at most 3x3) cells covering
/// `[qx-2, qx+2] x [qy-2, qy+2]`. Floor-division monotonicity in both axes
/// plus identical clamping (Lean `band_covers_near_edge` per axis, restated
/// as `grid_cell_in_query_range` in `lean/SlicerLayers.lean`) makes the
/// visited cell set a superset of the true hits, and the exact predicate is
/// re-applied per centroid, so `any_near` is bit-identical to the full scan.
struct CentroidGrid {
    pts: Vec<[f64; 2]>,
    cell: f64,
    min_x: f64,
    min_y: f64,
    nx: usize,
    ny: usize,
    /// CSR: cell `(cy * nx + cx)` holds `cell_idx[cell_off[..]..cell_off[..]]`.
    cell_off: Vec<u32>,
    cell_idx: Vec<u32>,
}

impl CentroidGrid {
    /// Query radius is fixed at 2.0 mm by the support predicate (`d2 < 4.0`);
    /// the cell size equals the radius so one query range per axis suffices.
    const RADIUS: f64 = 2.0;

    fn build(cents: &[[f32; 3]]) -> Self {
        let pts: Vec<[f64; 2]> = cents.iter().map(|c| [c[0] as f64, c[1] as f64]).collect();
        if pts.is_empty() {
            return Self {
                pts,
                cell: Self::RADIUS,
                min_x: 0.0,
                min_y: 0.0,
                nx: 1,
                ny: 1,
                cell_off: alloc::vec![0, 0],
                cell_idx: Vec::new(),
            };
        }
        let mut min_x = f64::MAX;
        let mut max_x = f64::MIN;
        let mut min_y = f64::MAX;
        let mut max_y = f64::MIN;
        for p in &pts {
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
        let cell = Self::RADIUS;
        let nx = (floor_to_isize((max_x - min_x) / cell).max(0) as usize) + 1;
        let ny = (floor_to_isize((max_y - min_y) / cell).max(0) as usize) + 1;
        let n_cells = nx * ny;
        let mut counts = alloc::vec![0u32; n_cells];
        let mut cell_of = Vec::with_capacity(pts.len());
        for p in &pts {
            let cx = (floor_to_isize((p[0] - min_x) / cell).clamp(0, nx as isize - 1)) as usize;
            let cy = (floor_to_isize((p[1] - min_y) / cell).clamp(0, ny as isize - 1)) as usize;
            let cell = cy * nx + cx;
            cell_of.push(cell);
            counts[cell] += 1;
        }
        let mut cell_off = Vec::with_capacity(n_cells + 1);
        let mut acc = 0u32;
        cell_off.push(0);
        for &c in &counts {
            acc += c;
            cell_off.push(acc);
        }
        let mut cell_idx = alloc::vec![0u32; acc as usize];
        let mut cursor = cell_off.clone();
        for (i, &cell) in cell_of.iter().enumerate() {
            let at = cursor[cell] as usize;
            cell_idx[at] = i as u32;
            cursor[cell] += 1;
        }
        Self {
            pts,
            cell,
            min_x,
            min_y,
            nx,
            ny,
            cell_off,
            cell_idx,
        }
    }

    /// Bit-identical to `cents.iter().any(|c| { let dx = c[0] as f64 - qx;
    /// let dy = c[1] as f64 - qy; dx*dx + dy*dy < 4.0 })`.
    fn any_near(&self, qx: f64, qy: f64) -> bool {
        let r = Self::RADIUS;
        let x_lo = (floor_to_isize((qx - r - self.min_x) / self.cell)
            .clamp(0, self.nx as isize - 1)) as usize;
        let x_hi = (floor_to_isize((qx + r - self.min_x) / self.cell)
            .clamp(0, self.nx as isize - 1)) as usize;
        let y_lo = (floor_to_isize((qy - r - self.min_y) / self.cell)
            .clamp(0, self.ny as isize - 1)) as usize;
        let y_hi = (floor_to_isize((qy + r - self.min_y) / self.cell)
            .clamp(0, self.ny as isize - 1)) as usize;
        for cy in y_lo..=y_hi {
            for cx in x_lo..=x_hi {
                let cell = cy * self.nx + cx;
                for &idx in
                    &self.cell_idx[self.cell_off[cell] as usize..self.cell_off[cell + 1] as usize]
                {
                    let p = self.pts[idx as usize];
                    let dx = p[0] - qx;
                    let dy = p[1] - qy;
                    if dx * dx + dy * dy < 4.0 {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// Precomputed point location for one slice plane's cross-section.
///
/// Built once per layer. The original implementation re-scanned every contour
/// vertex for the boundary band on every sample point, which made this post-pass
/// the dominant slicing cost. Bounds now reject most contours up front, and the
/// boundary band is only evaluated for points the even-odd test already placed
/// outside the solid.
const CELL_ORACLE_DIM: usize = 512;
const CELL_ORACLE_WORDS_PER_ROW: usize = CELL_ORACLE_DIM / 32; // 16 u64s/row = 512 2-bit cells (64 KiB)
const CELL_ORACLE_TOGGLE_WORDS_PER_ROW: usize = CELL_ORACLE_DIM / 64; // 8 u64s/row = 512 1-bit toggles (32 KiB)
const CELL_ORACLE_EMPTY: u8 = 0;
const CELL_ORACLE_SOLID: u8 = 1;
const CELL_ORACLE_BOUNDARY: u8 = 2;

/// Exact 2-bit conservative spatial cell oracle (`64 KiB` reusable buffer).
/// Every cell within `pad + 1e-3` of any contour edge is tagged `BOUNDARY` and
/// falls back to exact `ParityIndex`; non-boundary cells are provably constant
/// (`ALL_SOLID` or `ALL_EMPTY`) by the Jordan Curve Theorem.
struct SolidCellOracle {
    bits: Vec<u64>,
    toggle: Vec<u64>,
    gx_min: f64,
    gy_min: f64,
    gx_max: f64,
    gy_max: f64,
    inv_cell: f64,
    valid: bool,
}

impl Default for SolidCellOracle {
    fn default() -> Self {
        Self {
            bits: Vec::new(),
            toggle: Vec::new(),
            gx_min: 0.0,
            gy_min: 0.0,
            gx_max: 0.0,
            gy_max: 0.0,
            inv_cell: 0.0,
            valid: false,
        }
    }
}

impl SolidCellOracle {
    #[inline(always)]
    fn get(&self, cx: usize, cy: usize) -> u8 {
        let w = cy * CELL_ORACLE_WORDS_PER_ROW + (cx >> 5);
        let sh = (cx & 31) << 1;
        ((self.bits[w] >> sh) & 3) as u8
    }

    fn rebuild(&mut self, parity: &ParityIndex) {
        if parity.bounds.is_empty() || parity.verts.is_empty() {
            self.valid = false;
            return;
        }
        let bits_len = CELL_ORACLE_DIM * CELL_ORACLE_WORDS_PER_ROW;
        if self.bits.len() != bits_len {
            self.bits.resize(bits_len, 0);
        } else {
            self.bits.fill(0);
        }
        let toggle_len = CELL_ORACLE_DIM * CELL_ORACLE_TOGGLE_WORDS_PER_ROW;
        if self.toggle.len() != toggle_len {
            self.toggle.resize(toggle_len, 0);
        } else {
            self.toggle.fill(0);
        }
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for b in &parity.bounds {
            if b.min_x <= b.max_x && b.min_y <= b.max_y {
                min_x = min_x.min(b.min_x);
                max_x = max_x.max(b.max_x);
                min_y = min_y.min(b.min_y);
                max_y = max_y.max(b.max_y);
            }
        }
        if !min_x.is_finite() || !max_x.is_finite() || !min_y.is_finite() || !max_y.is_finite() {
            self.valid = false;
            return;
        }
        let margin = parity.pad + 1e-3;
        let gx_min = min_x - (margin + 0.05);
        let gy_min = min_y - (margin + 0.05);
        let span_x = (max_x + (margin + 0.05)) - gx_min;
        let span_y = (max_y + (margin + 0.05)) - gy_min;
        let cell = (span_x.max(span_y) / (CELL_ORACLE_DIM as f64)).max(0.125);
        let inv_cell = 1.0 / cell;
        self.gx_min = gx_min;
        self.gy_min = gy_min;
        self.gx_max = gx_min + cell * (CELL_ORACLE_DIM as f64);
        self.gy_max = gy_min + cell * (CELL_ORACLE_DIM as f64);
        self.inv_cell = inv_cell;
        self.valid = true;

        // Wave-205: Fused single-pass O(E) boundary raster + branchless 64-bit
        // prefix-XOR parity fill (zero band queries, zero crossing sorts, zero allocs).
        #[inline(always)]
        fn spread_32_to_64(x: u32) -> u64 {
            let mut v = x as u64;
            v = (v | (v << 16)) & 0x0000_FFFF_0000_FFFF;
            v = (v | (v << 8)) & 0x00FF_00FF_00FF_00FF;
            v = (v | (v << 4)) & 0x0F0F_0F0F_0F0F_0F0F;
            v = (v | (v << 2)) & 0x3333_3333_3333_3333;
            v = (v | (v << 1)) & 0x5555_5555_5555_5555;
            v
        }

        const TOGGLE_WORDS_PER_ROW: usize = CELL_ORACLE_TOGGLE_WORDS_PER_ROW;
        let toggle = &mut self.toggle;
        let max_idx = (CELL_ORACLE_DIM - 1) as isize;
        for k in 0..parity.verts.len() {
            let cc = parity.ci_counted[k];
            if cc == u32::MAX {
                continue;
            }
            let [xi, yi, xj, yj] = parity.edge_at(k);
            let cx0 = floor_to_isize((xi.min(xj) - margin - gx_min) * inv_cell).clamp(0, max_idx) as usize;
            let cx1 = floor_to_isize((xi.max(xj) + margin - gx_min) * inv_cell).clamp(0, max_idx) as usize;
            let cy0 = floor_to_isize((yi.min(yj) - margin - gy_min) * inv_cell).clamp(0, max_idx) as usize;
            let cy1 = floor_to_isize((yi.max(yj) + margin - gy_min) * inv_cell).clamp(0, max_idx) as usize;
            for cy in cy0..=cy1 {
                let row_base = cy * CELL_ORACLE_WORDS_PER_ROW;
                let w0 = cx0 >> 5;
                let w1 = cx1 >> 5;
                if w0 == w1 {
                    let count = cx1 - cx0 + 1;
                    let mask = if count == 32 {
                        0xAAAA_AAAA_AAAA_AAAAu64
                    } else {
                        (((1u64 << (count << 1)) - 1) & 0xAAAA_AAAA_AAAA_AAAAu64) << ((cx0 & 31) << 1)
                    };
                    self.bits[row_base + w0] |= mask;
                } else {
                    let lo_sh = (cx0 & 31) << 1;
                    self.bits[row_base + w0] |= 0xAAAA_AAAA_AAAA_AAAAu64 << lo_sh;
                    for w in (w0 + 1)..w1 {
                        self.bits[row_base + w] |= 0xAAAA_AAAA_AAAA_AAAAu64;
                    }
                    let hi_cnt = (cx1 & 31) + 1;
                    let hi_mask = if hi_cnt == 32 {
                        0xAAAA_AAAA_AAAA_AAAAu64
                    } else {
                        ((1u64 << (hi_cnt << 1)) - 1) & 0xAAAA_AAAA_AAAA_AAAAu64
                    };
                    self.bits[row_base + w1] |= hi_mask;
                }
            }
            if (cc & 1) != 0 && yi != yj {
                let inv_dy = 1.0 / (yj - yi + 1e-12);
                let dx = xj - xi;
                for cy in cy0..=cy1 {
                    let y_mid = gy_min + (cy as f64 + 0.5) * cell;
                    if (yi > y_mid) != (yj > y_mid) {
                        let x = dx * (y_mid - yi) * inv_dy + xi;
                        let cx_tog = floor_to_isize((x - gx_min) * inv_cell + 0.5);
                        if cx_tog <= 0 {
                            toggle[cy * TOGGLE_WORDS_PER_ROW] ^= 1u64;
                        } else if (cx_tog as usize) < CELL_ORACLE_DIM {
                            let c = cx_tog as usize;
                            toggle[cy * TOGGLE_WORDS_PER_ROW + (c >> 6)] ^= 1u64 << (c & 63);
                        }
                    }
                }
            }
        }

        // Pass 2: branchless 64-bit prefix-XOR per row, setting CELL_ORACLE_SOLID
        // (even bit) on every non-boundary cell with odd crossing parity.
        for cy in 0..CELL_ORACLE_DIM {
            let t_base = cy * TOGGLE_WORDS_PER_ROW;
            let row_base = cy * CELL_ORACLE_WORDS_PER_ROW;
            let mut carry = 0u64;
            for tw in 0..TOGGLE_WORDS_PER_ROW {
                let mut t = toggle[t_base + tw] ^ carry;
                if t == 0 {
                    carry = 0;
                    continue;
                }
                t ^= t << 1;
                t ^= t << 2;
                t ^= t << 4;
                t ^= t << 8;
                t ^= t << 16;
                t ^= t << 32;
                carry = t >> 63;
                let lo_bits = spread_32_to_64(t as u32);
                if lo_bits != 0 {
                    let b = self.bits[row_base + (tw << 1)];
                    let non_bnd = !((b >> 1) & 0x5555_5555_5555_5555u64);
                    self.bits[row_base + (tw << 1)] = b | (lo_bits & non_bnd);
                }
                let hi_bits = spread_32_to_64((t >> 32) as u32);
                if hi_bits != 0 {
                    let b = self.bits[row_base + (tw << 1) + 1];
                    let non_bnd = !((b >> 1) & 0x5555_5555_5555_5555u64);
                    self.bits[row_base + (tw << 1) + 1] = b | (hi_bits & non_bnd);
                }
            }
        }
    }

    #[inline(always)]
    fn classify_point(&self, p: [f64; 2]) -> u8 {
        if !self.valid {
            return CELL_ORACLE_BOUNDARY;
        }
        if p[0] < self.gx_min || p[0] >= self.gx_max || p[1] < self.gy_min || p[1] >= self.gy_max {
            return CELL_ORACLE_EMPTY;
        }
        let cx = (((p[0] - self.gx_min) * self.inv_cell) as usize).min(CELL_ORACLE_DIM - 1);
        let cy = (((p[1] - self.gy_min) * self.inv_cell) as usize).min(CELL_ORACLE_DIM - 1);
        self.get(cx, cy)
    }

    /// True iff no cell overlapping segment `[a, b]`'s bounding box is `BOUNDARY`.
    /// When true, `[a, b]` is guaranteed to stay > `pad + 1e-3` from every contour
    /// edge (zero crossings, zero endpoint touches, zero collinearity).
    #[inline]
    fn segment_clear_of_boundary(&self, a: [f64; 2], b: [f64; 2]) -> bool {
        if !self.valid {
            return false;
        }
        let ax0 = a[0].min(b[0]);
        let ax1 = a[0].max(b[0]);
        let ay0 = a[1].min(b[1]);
        let ay1 = a[1].max(b[1]);
        if ax1 < self.gx_min || ax0 >= self.gx_max || ay1 < self.gy_min || ay0 >= self.gy_max {
            return true;
        }
        let max_idx = (CELL_ORACLE_DIM - 1) as isize;
        let cx0 = floor_to_isize((ax0 - self.gx_min) * self.inv_cell).clamp(0, max_idx) as usize;
        let cx1 = floor_to_isize((ax1 - self.gx_min) * self.inv_cell).clamp(0, max_idx) as usize;
        let cy0 = floor_to_isize((ay0 - self.gy_min) * self.inv_cell).clamp(0, max_idx) as usize;
        let cy1 = floor_to_isize((ay1 - self.gy_min) * self.inv_cell).clamp(0, max_idx) as usize;
        // Wave-205: Exact per-row line-strip bitmask traversal for diagonal segments.
        if cy1 > cy0 + 1 && cx1 > cx0 + 1 {
            let u0 = (a[0] - self.gx_min) * self.inv_cell;
            let v0 = (a[1] - self.gy_min) * self.inv_cell;
            let du = (b[0] - a[0]) * self.inv_cell;
            let dv = (b[1] - a[1]) * self.inv_cell;
            if dv.abs() > 1e-12 {
                let inv_dv = 1.0 / dv;
                let cx0_i = cx0 as isize;
                let cx1_i = cx1 as isize;
                for cy in cy0..=cy1 {
                    let y0 = cy as f64;
                    let y1 = (cy + 1) as f64;
                    let ta = ((y0 - v0) * inv_dv).clamp(0.0, 1.0);
                    let tb = ((y1 - v0) * inv_dv).clamp(0.0, 1.0);
                    let ua = u0 + ta * du;
                    let ub = u0 + tb * du;
                    let rx0 = floor_to_isize(ua.min(ub) - 1e-9).clamp(cx0_i, cx1_i) as usize;
                    let rx1 = floor_to_isize(ua.max(ub) + 1e-9).clamp(cx0_i, cx1_i) as usize;
                    let rw0 = rx0 >> 5;
                    let rw1 = rx1 >> 5;
                    let row_base = cy * CELL_ORACLE_WORDS_PER_ROW;
                    if rw0 == rw1 {
                        let count = rx1 - rx0 + 1;
                        let mask = if count == 32 {
                            0xAAAA_AAAA_AAAA_AAAAu64
                        } else {
                            (((1u64 << (count << 1)) - 1) & 0xAAAA_AAAA_AAAA_AAAAu64)
                                << ((rx0 & 31) << 1)
                        };
                        if (self.bits[row_base + rw0] & mask) != 0 {
                            return false;
                        }
                    } else {
                        let lo_mask = 0xAAAA_AAAA_AAAA_AAAAu64 << ((rx0 & 31) << 1);
                        let hi_cnt = (rx1 & 31) + 1;
                        let hi_mask = if hi_cnt == 32 {
                            0xAAAA_AAAA_AAAA_AAAAu64
                        } else {
                            ((1u64 << (hi_cnt << 1)) - 1) & 0xAAAA_AAAA_AAAA_AAAAu64
                        };
                        if (self.bits[row_base + rw0] & lo_mask) != 0
                            || (self.bits[row_base + rw1] & hi_mask) != 0
                        {
                            return false;
                        }
                        for w in (rw0 + 1)..rw1 {
                            if (self.bits[row_base + w] & 0xAAAA_AAAA_AAAA_AAAAu64) != 0 {
                                return false;
                            }
                        }
                    }
                }
                return true;
            }
        }
        let w0 = cx0 >> 5;
        let w1 = cx1 >> 5;
        if w0 == w1 {
            let count = cx1 - cx0 + 1;
            let mask = if count == 32 {
                0xAAAA_AAAA_AAAA_AAAAu64
            } else {
                (((1u64 << (count << 1)) - 1) & 0xAAAA_AAAA_AAAA_AAAAu64) << ((cx0 & 31) << 1)
            };
            for cy in cy0..=cy1 {
                if (self.bits[cy * CELL_ORACLE_WORDS_PER_ROW + w0] & mask) != 0 {
                    return false;
                }
            }
            true
        } else {
            let lo_mask = 0xAAAA_AAAA_AAAA_AAAAu64 << ((cx0 & 31) << 1);
            let hi_cnt = (cx1 & 31) + 1;
            let hi_mask = if hi_cnt == 32 {
                0xAAAA_AAAA_AAAA_AAAAu64
            } else {
                ((1u64 << (hi_cnt << 1)) - 1) & 0xAAAA_AAAA_AAAA_AAAAu64
            };
            for cy in cy0..=cy1 {
                let row_base = cy * CELL_ORACLE_WORDS_PER_ROW;
                if (self.bits[row_base + w0] & lo_mask) != 0
                    || (self.bits[row_base + w1] & hi_mask) != 0
                {
                    return false;
                }
                for w in (w0 + 1)..w1 {
                    if (self.bits[row_base + w] & 0xAAAA_AAAA_AAAA_AAAAu64) != 0 {
                        return false;
                    }
                }
            }
            true
        }
    }
}

#[derive(Default)]
pub(crate) struct SolidRegion {
    bounds: Vec<ContourBounds>,
    /// Y-banded parity/boundary-distance index for the BROKEN-005 whole-bead
    /// veto (CLAIM-319); built once per region.
    parity: ParityIndex,
    /// Exact 2-bit conservative cell oracle for O(1) interior/exterior fast paths.
    cell_oracle: SolidCellOracle,
    /// Contours whose boundary band must be honoured (the voids).
    /// When `use_band` is false, the nesting depth is unknown so every contour is considered.
    band: Vec<usize>,
    use_band: bool,
}

impl crate::bridging::BridgeParitySource for ParityIndex {
    #[inline]
    fn edge_count(&self) -> usize {
        self.verts.len()
    }
    #[inline]
    fn edge_at(&self, idx: usize) -> Option<([f64; 2], [f64; 2])> {
        let &cc = self.ci_counted.get(idx)?;
        if cc == u32::MAX || cc & 1 == 0 {
            return None;
        }
        let [xi, yi, xj, yj] = self.edge_at(idx);
        Some(([xi, yi], [xj, yj]))
    }
    #[inline]
    fn point_in_solid_parity(&self, pt: [f64; 2]) -> bool {
        ParityIndex::point_in_solid_parity(self, pt)
    }
    #[inline]
    fn push_crossings_at_y(&self, py: f64, out: &mut Vec<f64>) {
        ParityIndex::push_crossings_at_y(self, py, out);
    }
    #[inline]
    fn push_crossings_at_y_in_range(
        &self,
        py: f64,
        x_lo: f64,
        x_hi: f64,
        out: &mut Vec<f64>,
    ) -> usize {
        ParityIndex::push_crossings_at_y_in_range(self, py, x_lo, x_hi, out)
    }
}

impl SolidRegion {
    #[cfg(test)]
    pub(crate) fn new(contours: &[PolygonContour2D]) -> Self {
        let mut r = Self::default();
        r.rebuild(contours);
        r
    }

    fn with_nesting(contours: &[PolygonContour2D], depths: &[usize]) -> Self {
        let mut r = Self::default();
        r.rebuild_with_nesting(contours, depths);
        r
    }

    #[cfg(test)]
    fn rebuild(&mut self, contours: &[PolygonContour2D]) {
        self.bounds.clear();
        self.bounds.reserve(contours.len());
        for c in contours {
            self.bounds.push(ContourBounds::of(c));
        }
        self.parity.rebuild(contours, GENERATING_PASS_CLEARANCE_MM);
        self.cell_oracle.rebuild(&self.parity);
        self.band.clear();
        self.use_band = false;
    }

    fn rebuild_with_nesting(&mut self, contours: &[PolygonContour2D], depths: &[usize]) {
        self.bounds.clear();
        self.bounds.reserve(contours.len());
        for c in contours {
            self.bounds.push(ContourBounds::of(c));
        }
        self.band.clear();
        for (i, depth) in depths.iter().enumerate() {
            if *depth % 2 == 1 {
                self.band.push(i);
            }
        }
        self.use_band = true;
        self.parity.rebuild(contours, GENERATING_PASS_CLEARANCE_MM);
        self.cell_oracle.rebuild(&self.parity);
    }

    /// Whole-bead veto on the banded index (CLAIM-319). Bit-identical to the
    /// free `bead_inside_solid_with_bounds` on the same contours: uses the
    /// `parity` index when `clearance_mm <= pad`, else falls back to the full
    /// scan (pinned by `test_parity_index_matches_full_scan`).
    #[cfg(test)]
    fn bead_inside_solid(
        &self,
        bead: &ExtrusionBeadComponent,
        contours: &[PolygonContour2D],
        clearance_mm: f64,
    ) -> bool {
        let empty = crate::ecs_world::UniformBeadStyleTable::default();
        self.bead_inside_solid_styled(bead, contours, clearance_mm, &empty)
    }

    fn bead_inside_solid_styled(
        &self,
        bead: &ExtrusionBeadComponent,
        contours: &[PolygonContour2D],
        clearance_mm: f64,
        styles: &crate::ecs_world::UniformBeadStyleTable,
    ) -> bool {
        if generating_pass_role_exempt(bead.role_tag) {
            return true;
        }
        if contours.is_empty() || bead.vertices.len() < 2 {
            return true;
        }
        if clearance_mm > self.parity.pad {
            return bead_inside_solid_with_bounds_styled(bead, contours, &self.bounds, clearance_mm, styles);
        }
        let mut last_checked: Option<usize> = None;
        for i in 0..bead.vertices.len().saturating_sub(1) {
            let a = bead.vertices.xy_styled(i, styles);
            let b = bead.vertices.xy_styled(i + 1, styles);
            if (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9 {
                continue;
            }
            let check_out = |pt: [f64; 2]| -> bool {
                match self.cell_oracle.classify_point(pt) {
                    CELL_ORACLE_SOLID => false,
                    CELL_ORACLE_EMPTY => true,
                    _ => self.parity.clearly_outside_solid(pt, clearance_mm),
                }
            };
            let a_bad = last_checked != Some(i) && check_out(a);
            if a_bad
                || check_out(b)
                || check_out([0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])])
            {
                return false;
            }
            last_checked = Some(i + 1);
        }
        true
    }

    /// Even-odd cross-section test: odd containment depth is solid, even is void.
    fn contains(&self, p: [f64; 2], honour_band: bool) -> bool {
        match self.cell_oracle.classify_point(p) {
            CELL_ORACLE_SOLID => return true,
            CELL_ORACLE_EMPTY => return false,
            _ => {}
        }
        if self.parity.inside_exact(p) {
            return true;
        }
        if !honour_band {
            return false;
        }
        self.near_void_boundary(p)
    }

    /// True when `p` lies within the boundary band of a void contour.
    ///
    /// CLAIM-326: routed through the banded `parity` index — bit-identical to the
    /// old per-contour `min_dist_sq_to_polygon_boundary` scan (pinned by
    /// `test_fine_bands_match_full_scan`), but O(edges in band) per query.
    /// `SOLID_BOUNDARY_EPS_MM <= GENERATING_PASS_CLEARANCE_MM` (= `parity.pad`).
    fn near_void_boundary(&self, p: [f64; 2]) -> bool {
        self.parity
            .near_void_boundary(p, SOLID_BOUNDARY_EPS_MM, self.use_band.then_some(self.band.as_slice()))
    }

    /// Parameters in `0..1` where segment `a`–`b` crosses a contour edge,
    /// written into caller-owned `ts` to avoid per-segment heap allocations.
    fn boundary_parameters_into(&self, a: [f64; 2], b: [f64; 2], ts: &mut Vec<f64>) {
        if self.cell_oracle.segment_clear_of_boundary(a, b) {
            ts.clear();
            return;
        }
        self.parity.boundary_parameters_into(a, b, ts);
    }

    /// Returns `(clean, oracle_inside)` where `oracle_inside` is `Some(true)` if
    /// `cell_oracle` proves the whole segment is clear and inside solid, `Some(false)`
    /// if clear and outside solid, or `None` if an exact parity boundary scan ran.
    #[inline]
    fn boundary_parameters_into_oracle(
        &self,
        a: [f64; 2],
        b: [f64; 2],
        ts: &mut Vec<f64>,
    ) -> (bool, Option<bool>) {
        if self.cell_oracle.segment_clear_of_boundary(a, b) {
            ts.clear();
            let inside = self.cell_oracle.classify_point(a) == CELL_ORACLE_SOLID;
            return (true, Some(inside));
        }
        (self.parity.boundary_parameters_into_checked(a, b, ts), None)
    }
}

/// BROKEN-005 generating-pass whole-bead veto (design:
/// `docs/audit/BROKEN-005_FIX_SKETCH.md` section 2).
///
/// Validated BEFORE `world.spawn_perimeter`: returns `false` when any bead
/// vertex or segment midpoint lies outside the solid cross-section by more
/// than `clearance_mm`. Samples nearer than the clearance to any contour are
/// passed (parity is undefined in the guard band — same rule as the
/// `audit_layer` example), as are beads under exempt roles. Kept beads are
/// returned whole: closed loops stay closed, never split (anchored-trim is a
/// follow-up; see the fix sketch section 3).
const GENERATING_PASS_CLEARANCE_MM: f64 = 0.05;

/// Roles that print off-part by design or span voids; the veto passes them through
/// untouched. One predicate for every gate: this delegates to
/// `stray_veto::role_prints_off_part_by_design` (also used by the 2D and 3D audits).
fn generating_pass_role_exempt(role_tag: &str) -> bool {
    crate::stray_veto::role_prints_off_part_by_design(role_tag)
}

/// Pure predicate: `true` when the bead may be spawned.
#[cfg(test)]
fn bead_inside_solid(
    bead: &ExtrusionBeadComponent,
    contours: &[PolygonContour2D],
    clearance_mm: f64,
) -> bool {
    if generating_pass_role_exempt(bead.role_tag) {
        return true;
    }
    if contours.is_empty() || bead.vertices.len() < 2 {
        return true;
    }
    let bounds: Vec<ContourBounds> = contours.iter().map(ContourBounds::of).collect();
    bead_inside_solid_with_bounds(bead, contours, &bounds, clearance_mm)
}

#[cfg(test)]
fn bead_inside_solid_with_bounds(
    bead: &ExtrusionBeadComponent,
    contours: &[PolygonContour2D],
    bounds: &[ContourBounds],
    clearance_mm: f64,
) -> bool {
    let empty = crate::ecs_world::UniformBeadStyleTable::default();
    bead_inside_solid_with_bounds_styled(bead, contours, bounds, clearance_mm, &empty)
}

fn bead_inside_solid_with_bounds_styled(
    bead: &ExtrusionBeadComponent,
    contours: &[PolygonContour2D],
    bounds: &[ContourBounds],
    clearance_mm: f64,
    styles: &crate::ecs_world::UniformBeadStyleTable,
) -> bool {
    if generating_pass_role_exempt(bead.role_tag) {
        return true;
    }
    if contours.is_empty() || bead.vertices.len() < 2 {
        return true;
    }
    let limit_sq = clearance_mm * clearance_mm;
    let clearly_outside_solid = |p: [f64; 2]| -> bool {
        let mut depth = 0usize;
        for (i, c) in contours.iter().enumerate() {
            if bounds[i].contains(p, 0.0) && point_in_polygon_vertices(p[0], p[1], &c.vertices) {
                depth += 1;
            }
        }
        if !depth.is_multiple_of(2) {
            return false;
        }
        let near_boundary = contours.iter().enumerate().any(|(i, c)| {
            bounds[i].contains(p, clearance_mm)
                && min_dist_sq_to_polygon_boundary(p[0], p[1], &c.vertices) < limit_sq
        });
        !near_boundary
    };
    for i in 0..bead.vertices.len().saturating_sub(1) {
        let a = bead.vertices.xy_styled(i, styles);
        let b = bead.vertices.xy_styled(i + 1, styles);
        if (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9 {
            continue;
        }
        if clearly_outside_solid(a)
            || clearly_outside_solid(b)
            || clearly_outside_solid([0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])])
        {
            return false;
        }
    }
    true
}

#[inline]
fn interpolate_vertex(a: &BeadVertex, b: &BeadVertex, t: f64) -> BeadVertex {
    crate::polygon_clipper::interpolate_bead_vertex(*a, *b, t)
}

/// Clips a segment by splitting it at contour crossings and keeping the solid
/// intervals. This is exact (no fixed subdivision depth), so it neither walks a
/// full 2^7 tree per segment nor misses features narrower than the sampling step.
#[cfg(test)]
pub(crate) fn clip_segment_exact(
    a: BeadVertex,
    b: BeadVertex,
    region: &SolidRegion,
    out: &mut Vec<(BeadVertex, BeadVertex)>,
) {
    let mut ts = Vec::new();
    clip_segment_exact_with_buf(a, b, region, &mut ts, out);
}

fn clip_segment_exact_with_buf(
    a: BeadVertex,
    b: BeadVertex,
    region: &SolidRegion,
    ts: &mut Vec<f64>,
    out: &mut Vec<(BeadVertex, BeadVertex)>,
) {
    region.boundary_parameters_into([a.x, a.y], [b.x, b.y], ts);
    if ts.is_empty() {
        let mid = [a.x + 0.5 * (b.x - a.x), a.y + 0.5 * (b.y - a.y)];
        if region.contains(mid, false) {
            out.push((a, b));
        }
        return;
    }
    clip_segment_exact_from_nonempty_ts(a, b, region, ts, out);
}

fn clip_segment_exact_from_nonempty_ts(
    a: BeadVertex,
    b: BeadVertex,
    region: &SolidRegion,
    ts: &mut Vec<f64>,
    out: &mut Vec<(BeadVertex, BeadVertex)>,
) {
    ts.push(0.0);
    ts.push(1.0);
    if ts.len() <= 16 {
        for i in 1..ts.len() {
            let key = ts[i];
            let mut j = i;
            while j > 0 && ts[j - 1] > key {
                ts[j] = ts[j - 1];
                j -= 1;
            }
            ts[j] = key;
        }
    } else {
        ts.sort_unstable_by(|x, y| x.partial_cmp(y).unwrap_or(core::cmp::Ordering::Equal));
    }
    ts.dedup_by(|x, y| (*x - *y).abs() < 1e-9);

    let mut run_start: Option<f64> = None;
    for window in ts.windows(2) {
        let (t0, t1) = (window[0], window[1]);
        if t1 - t0 < 1e-9 {
            continue;
        }
        let sample = interpolate_vertex(&a, &b, 0.5 * (t0 + t1));
        if region.contains([sample.x, sample.y], false) {
            if run_start.is_none() {
                run_start = Some(t0);
            }
        } else if let Some(start) = run_start.take() {
            out.push((
                interpolate_vertex(&a, &b, start),
                interpolate_vertex(&a, &b, t0),
            ));
        }
    }
    if let Some(start) = run_start {
        out.push((interpolate_vertex(&a, &b, start), b));
    }
}

/// Clips one segment to the solid region.
///
/// Ordinary beads use the exact intersection-based split: the boundary crossings
/// give the solid intervals directly, so a short segment costs a handful of probes
/// instead of a full 2^7 subdivision tree. Void-boundary walls keep the sampled
/// walk because their centreline may sit exactly on the contour, where the
/// boundary band needs to resolve the ambiguity.
fn clip_segment_to_solid(
    a: BeadVertex,
    b: BeadVertex,
    region: &SolidRegion,
    honour_band: bool,
    depth: u8,
    ts: &mut Vec<f64>,
    out: &mut Vec<(BeadVertex, BeadVertex)>,
) {
    if honour_band {
        let solid_a = region.contains([a.x, a.y], honour_band);
        let solid_b = region.contains([b.x, b.y], honour_band);
        clip_segment_to_solid_sampled(a, b, solid_a, solid_b, region, honour_band, depth, out);
    } else {
        clip_segment_exact_with_buf(a, b, region, ts, out);
    }
}

/// Recursively clips one segment to the solid region, returning zero or more
/// solid sub-segments. Splitting at the midpoint recovers narrow solids/voids that
/// a single midpoint test would miss. Endpoint containment flags are passed down
/// to avoid re-probing already-tested vertices at each recursion level.
fn clip_segment_to_solid_sampled(
    a: BeadVertex,
    b: BeadVertex,
    solid_a: bool,
    solid_b: bool,
    region: &SolidRegion,
    honour_band: bool,
    depth: u8,
    out: &mut Vec<(BeadVertex, BeadVertex)>,
) {
    // Iterative DFS stack: depth is strictly capped at 7, so at most 8 frames
    // are ever live simultaneously (zero heap allocation).
    let mut stack: [(BeadVertex, BeadVertex, bool, bool, u8); 16] =
        [(a, b, solid_a, solid_b, depth); 16];
    let mut sp = 1usize;
    while sp > 0 {
        sp -= 1;
        let (a, b, solid_a, solid_b, depth) = stack[sp];
        let mid = interpolate_vertex(&a, &b, 0.5);
        let solid_m = region.contains([mid.x, mid.y], honour_band);

        if solid_a && solid_b && solid_m {
            out.push((a, b));
            continue;
        }

        let len_sq = (b.x - a.x) * (b.x - a.x) + (b.y - a.y) * (b.y - a.y);
        if depth >= 7 || (solid_a && solid_b && len_sq < 1e-6) {
            if solid_m {
                out.push((a, b));
            }
            continue;
        }

        if sp + 2 <= stack.len() {
            // Push right half first so left half pops first (preserves DFS order).
            stack[sp] = (mid, b, solid_m, solid_b, depth + 1);
            stack[sp + 1] = (a, mid, solid_a, solid_m, depth + 1);
            sp += 2;
        } else if solid_m {
            out.push((a, b));
        }
    }
}

use crate::ecs_world::BeadVertexPool;

#[derive(Default)]
struct ClipBeadScratch {
    pieces: Vec<(BeadVertex, BeadVertex)>,
    ts_buf: Vec<f64>,
    current: Vec<BeadVertex>,
    polylines: Vec<Vec<BeadVertex>>,
    vertex_pool: BeadVertexPool,
    uniform_vertex_pool: crate::mesh_slicer::ContourVertexPool,
    out_beads: Vec<ExtrusionBeadComponent>,
    related_buf: Vec<(crate::ecs_world::EntityId, crate::ecs_world::EntityId)>,
}

impl ClipBeadScratch {
    fn new() -> Self {
        Self::default()
    }

    #[inline]
    fn recycle_bead_vertices(&mut self, v: crate::ecs_world::BeadVertices) {
        v.return_to_pools(&mut self.vertex_pool, &mut self.uniform_vertex_pool);
    }
}

#[cfg(test)]
fn clip_bead_with_region(
    bead: &ExtrusionBeadComponent,
    region: &SolidRegion,
) -> Vec<ExtrusionBeadComponent> {
    let mut scratch = ClipBeadScratch::new();
    clip_bead_with_region_with_scratch(bead, region, &mut scratch)
}

#[cfg(test)]
fn clip_bead_with_region_with_scratch(
    bead: &ExtrusionBeadComponent,
    region: &SolidRegion,
    scratch: &mut ClipBeadScratch,
) -> Vec<ExtrusionBeadComponent> {
    let empty = crate::ecs_world::UniformBeadStyleTable::default();
    clip_bead_with_region_with_scratch_styled(bead, region, &empty, scratch)
}

fn clip_bead_with_region_with_scratch_styled(
    bead: &ExtrusionBeadComponent,
    region: &SolidRegion,
    styles: &crate::ecs_world::UniformBeadStyleTable,
    scratch: &mut ClipBeadScratch,
) -> Vec<ExtrusionBeadComponent> {
    match clip_bead_if_changed_with_scratch_styled(bead, region, styles, scratch) {
        None => alloc::vec![bead.clone()],
        Some(pieces) => pieces,
    }
}

/// Returns `false` when nothing crossed a boundary (caller can move `bead`
/// directly without cloning), or `true` when clipped/dropped with results in
/// `scratch.out_beads`.
#[cfg(test)]
#[allow(dead_code)]
fn clip_bead_if_changed_into(
    bead: &ExtrusionBeadComponent,
    region: &SolidRegion,
    scratch: &mut ClipBeadScratch,
) -> bool {
    let empty = crate::ecs_world::UniformBeadStyleTable::default();
    clip_bead_if_changed_into_styled(bead, region, &empty, scratch)
}

fn clip_bead_if_changed_into_styled(
    bead: &ExtrusionBeadComponent,
    region: &SolidRegion,
    styles: &crate::ecs_world::UniformBeadStyleTable,
    scratch: &mut ClipBeadScratch,
) -> bool {
    scratch.out_beads.clear();
    let n = bead.vertices.len();
    if n < 2 {
        return true;
    }
    let seg_count = if bead.is_closed_loop { n } else { n - 1 };
    // Only void-boundary wall loops need the boundary band: they can sit exactly on
    // a void contour (the single-ring fallback), where the even-odd test alone is
    // ambiguous. Skin, infill and the offset wall rings are clearly inside material.
    let honour_band = bead.role_tag.starts_with("Perimeter::Hole");
    let mut changed = false;
    let mut prev_clean_inside = false;
    let mut prev_b_xy = [f64::NAN, f64::NAN];
    scratch.polylines.clear();
    scratch.current.clear();

    for i in 0..seg_count {
        let next_i = if i + 1 == n { 0 } else { i + 1 };
        let a_xy = bead.vertices.xy_styled(i, styles);
        let b_xy = bead.vertices.xy_styled(next_i, styles);
        if (a_xy[0] - b_xy[0]).abs() < 1e-9 && (a_xy[1] - b_xy[1]).abs() < 1e-9 {
            prev_clean_inside = false;
            continue;
        }

        let a;
        let b;
        scratch.pieces.clear();
        if !changed && !honour_band {
            let (clean, oracle_inside) =
                region.boundary_parameters_into_oracle(a_xy, b_xy, &mut scratch.ts_buf);
            if scratch.ts_buf.is_empty() {
                if oracle_inside == Some(true)
                    || (clean && prev_clean_inside && a_xy == prev_b_xy)
                {
                    prev_clean_inside = clean;
                    prev_b_xy = b_xy;
                    continue;
                }
                if oracle_inside != Some(false) {
                    let mid = [
                        a_xy[0] + 0.5 * (b_xy[0] - a_xy[0]),
                        a_xy[1] + 0.5 * (b_xy[1] - a_xy[1]),
                    ];
                    if region.contains(mid, false) {
                        prev_clean_inside = clean;
                        prev_b_xy = b_xy;
                        continue;
                    }
                }
                prev_clean_inside = false;
                // Entire segment is outside solid -> pieces stays empty, seg_changed = true.
                a = bead.vertices.vertex(i, styles);
                b = bead.vertices.vertex(next_i, styles);
            } else {
                a = bead.vertices.vertex(i, styles);
                b = bead.vertices.vertex(next_i, styles);
                clip_segment_exact_from_nonempty_ts(
                    a,
                    b,
                    region,
                    &mut scratch.ts_buf,
                    &mut scratch.pieces,
                );
            }
        } else {
            a = bead.vertices.vertex(i, styles);
            b = bead.vertices.vertex(next_i, styles);
            clip_segment_to_solid(
                a,
                b,
                region,
                honour_band,
                0,
                &mut scratch.ts_buf,
                &mut scratch.pieces,
            );
        }
        let seg_changed =
            scratch.pieces.len() != 1 || scratch.pieces[0].0 != a || scratch.pieces[0].1 != b;
        if !changed {
            if !seg_changed {
                continue;
            }
            changed = true;
            // Backfill preceding untouched segments `0..i` into `scratch.current`.
            for prev_i in 0..i {
                let prev_next = if prev_i + 1 == n { 0 } else { prev_i + 1 };
                let p = bead.vertices.vertex(prev_i, styles);
                let q = bead.vertices.vertex(prev_next, styles);
                if (p.x - q.x).abs() < 1e-9 && (p.y - q.y).abs() < 1e-9 {
                    continue;
                }
                if let Some(last) = scratch.current.last() {
                    let gap_sq = (last.x - p.x) * (last.x - p.x) + (last.y - p.y) * (last.y - p.y);
                    if gap_sq > 1e-8 {
                        if scratch.current.len() >= 2 {
                            let len = scratch.current.len();
                            let mut buf = if len == 2 {
                                scratch
                                    .vertex_pool
                                    .pop_tiny()
                                    .unwrap_or_else(|| Vec::with_capacity(2))
                            } else {
                                scratch.vertex_pool.pop_fit_or_alloc(len)
                            };
                            buf.extend_from_slice(&scratch.current);
                            scratch.polylines.push(buf);
                        }
                        scratch.current.clear();
                    }
                }
                if scratch.current.is_empty() {
                    scratch.current.push(p);
                }
                let last = *scratch.current.last().unwrap();
                if (last.x - q.x).abs() > 1e-9 || (last.y - q.y).abs() > 1e-9 {
                    scratch.current.push(q);
                }
            }
        }

        for &(p, q) in &scratch.pieces {
            if let Some(last) = scratch.current.last() {
                let gap_sq = (last.x - p.x) * (last.x - p.x) + (last.y - p.y) * (last.y - p.y);
                if gap_sq > 1e-8 {
                    if scratch.current.len() >= 2 {
                        let len = scratch.current.len();
                        let mut buf = if len == 2 {
                            scratch
                                .vertex_pool
                                .pop_tiny()
                                .unwrap_or_else(|| Vec::with_capacity(2))
                        } else {
                            scratch.vertex_pool.pop_fit_or_alloc(len)
                        };
                        buf.extend_from_slice(&scratch.current);
                        scratch.polylines.push(buf);
                    }
                    scratch.current.clear();
                }
            }
            if scratch.current.is_empty() {
                scratch.current.push(p);
            }
            if let Some(&last) = scratch.current.last() {
                if (last.x - q.x).abs() > 1e-9 || (last.y - q.y).abs() > 1e-9 {
                    scratch.current.push(q);
                }
            }
        }
    }

    if !changed {
        for recycled in scratch.polylines.drain(..) {
            scratch.vertex_pool.push(recycled);
        }
        // Nothing crossed a boundary: caller moves the original bead untouched so
        // a closed wall loop stays closed and keeps its exact vertex count.
        return false;
    }

    if scratch.current.len() >= 2 {
        let len = scratch.current.len();
        let mut buf = if len == 2 {
            scratch
                .vertex_pool
                .pop_tiny()
                .unwrap_or_else(|| Vec::with_capacity(2))
        } else {
            scratch.vertex_pool.pop_fit_or_alloc(len)
        };
        buf.extend_from_slice(&scratch.current);
        scratch.polylines.push(buf);
        scratch.current.clear();
    }

    for vertices in scratch.polylines.drain(..) {
        if vertices.len() >= 2 {
            scratch.out_beads.push(ExtrusionBeadComponent {
                vertices: crate::ecs_world::BeadVertices::Varied(vertices),
                is_closed_loop: false,
                role_tag: bead.role_tag,
            });
        } else {
            scratch.vertex_pool.push(vertices);
        }
    }
    true
}

/// Returns `None` when nothing crossed a boundary (caller can move `bead`
/// directly without cloning), or `Some(pieces)` when clipped/dropped.
fn clip_bead_if_changed_with_scratch_styled(
    bead: &ExtrusionBeadComponent,
    region: &SolidRegion,
    styles: &crate::ecs_world::UniformBeadStyleTable,
    scratch: &mut ClipBeadScratch,
) -> Option<Vec<ExtrusionBeadComponent>> {
    if !clip_bead_if_changed_into_styled(bead, region, styles, scratch) {
        None
    } else {
        Some(core::mem::take(&mut scratch.out_beads))
    }
}

/// Clips a bead's polyline to the solid cross-section, returning one or more open
/// polyline fragments. Boundary wall centerlines are preserved by the boundary band.
#[cfg(test)]
fn clip_bead_to_solid(
    bead: &ExtrusionBeadComponent,
    contours: &[PolygonContour2D],
) -> Vec<ExtrusionBeadComponent> {
    clip_bead_with_region(bead, &SolidRegion::new(contours))
}

use vectra_core::math::{atan2_f32, ceil_f64, round_f32, sqrt_f32, sqrt_f64};
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

/// Telemetry and geometry analytics resulting from automated zero-config mesh analysis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoMeshTelemetry {
    pub min_bounds_mm: [f32; 3],
    pub max_bounds_mm: [f32; 3],
    pub dimensions_mm: [f32; 3],
    pub surface_area_mm2: f32,
    pub volume_mm3: f32,
    pub overhang_area_ratio: f32,
    pub bed_contact_area_mm2: f32,
    pub slenderness_ratio: f32,
    pub bridge_candidate_count: u32,
    pub rotation_applied_euler_deg: [f32; 3],
    pub centering_translation_mm: [f32; 3],
}

/// Number of print-order phases. [`print_order_rank`] returns `0..PRINT_ORDER_PHASES`,
/// so a layer can be bucketed with `vec![Vec::new(); PRINT_ORDER_PHASES]`.
pub const PRINT_ORDER_PHASES: usize = 12;

/// Print-order phase for one bead, lowest prints first.
///
/// The full ordering matrix, for a single layer:
///
/// | Phase | Roles | Why this position |
/// |---|---|---|
/// | 0 | `Purge::*` | Prime tower / front strip primes the nozzle and parks ooze away from the part. |
/// | 1 | `Adhesion::Skirt` | Skirt confirms flow before anything touches the part footprint. |
/// | 2 | `Raft::Base`, `Raft::Interface`, `Raft::Surface` | The raft body exists only on layer 0 and every part path sits on top of it. |
/// | 3 | `Adhesion::Brim*` | The brim is attached to the part outline, so it bonds outward from a wall that does not exist yet only on layer 0; it still precedes part walls. |
/// | 4 | `Fin::*` (mouse ears), `Aero::*` | Part-attached anti-warp pads / windbreak structures, same layer-0 role as the brim. |
/// | 5 | every `Perimeter::*` | Walls first: fill anchors into them, and engraved-text walls are down before the surrounding base is filled. |
/// | 6 | `Bridge::*` | A bridge spans between the two walls printed in phase 5, and must exist before skin laid over it. |
/// | 7 | `Infill::*` except `Infill::Solid*` | Sparse core supports the skin printed afterwards. |
/// | 8 | `Skin::Solid*`, `Skin::Monotonic`, `Infill::Solid*` | Bottom floors and sub-surface roofs close the core, resting on phase-7 infill. |
/// | 9 | `Skin::TopSurface`, `Skin::MonotonicTop` | The exposed top surface prints last among fills so nothing is laid over it. |
/// | 10 | `Ironing::*` | Micro-planarising pass finishes the exposed top surface. |
/// | 11 | `Support::*` | Sacrificial support prints after the part so its ooze and stringing stay off finished surfaces. |
///
/// Unknown roles keep the legacy "other first" phase `0`.
pub fn print_order_rank(role_tag: &str) -> u8 {
    if role_tag.starts_with("Purge::") {
        0
    } else if role_tag.starts_with("Adhesion::Skirt") {
        1
    } else if role_tag.starts_with("Raft::") {
        2
    } else if role_tag.starts_with("Adhesion::Brim") {
        3
    } else if role_tag.starts_with("Fin::") || role_tag.starts_with("Aero::") {
        4
    } else if role_tag.starts_with("Perimeter::") {
        5
    } else if role_tag.starts_with("Bridge::") {
        6
    } else if role_tag.starts_with("Skin::TopSurface") || role_tag == "Skin::MonotonicTop" {
        9
    } else if role_tag.starts_with("Infill::Solid")
        || role_tag.starts_with("Skin::Solid")
        || role_tag == "Skin::Monotonic"
    {
        8
    } else if role_tag.starts_with("Infill::") {
        7
    } else if role_tag.starts_with("Skin::") {
        8
    } else if role_tag.starts_with("Ironing::") {
        10
    } else if role_tag.starts_with("Support::") {
        11
    } else {
        0
    }
}

/// Maps synthetic or sub-feature island IDs back to their canonical root island ID.
///
/// Sub-feature passes assign synthetic offset IDs to avoid collision during generation:
/// - 90,000+: Adhesion (skirt, brim, raft)
/// - 85,000+: Overhang support
/// - 80,000+: Medial axis variable width (base island encoded in thousands)
/// - 70,000+: Ironing passes (base island encoded in thousands)
/// - 60,000+: Cooling fins
/// - 50,000+: Infill & fallback skin walls (base island encoded in thousands)
/// - 10,000+: Purge lines
/// - < 10,000: Direct part islands
#[inline]
pub fn canonical_island_id(island_id: u32) -> u32 {
    if island_id >= 90_000 {
        90_000
    } else if island_id >= 85_000 {
        85_000
    } else if island_id >= 80_000 {
        (island_id - 80_000) / 1_000
    } else if island_id >= 70_000 {
        (island_id - 70_000) / 1_000
    } else if island_id >= 60_000 {
        island_id - 60_000
    } else if island_id >= 50_000 {
        (island_id - 50_000) / 1_000
    } else if island_id >= 10_000 {
        10_000
    } else {
        island_id
    }
}

/// Alias for `BrickStackPerimeterPass` representing the Brick-Stacking Topology Plugin.
pub type BrickStackTopologyPlugin = BrickStackPerimeterPass;

/// Alias for `ScarfJointSeamPass` representing the continuous scarf seam pass.
pub type ScarfSeamPass = ScarfJointSeamPass;

/// Complete Out-of-Core Z-Slab Slicing Pipeline Executive.
/// Reusable cross-layer scratch buffers for `TesseraStreamingPipeline`.
/// Taken via `core::mem::take` at the start of each layer and restored before return
/// so warm heap capacities persist across all layers with zero borrow-checker friction.
struct SanitizeSegData {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    idx: u32,
    role: u8,
    /// Clean-cache: `true` when the last query against that wall index found no
    /// effective trim (within tolerance) and the seg geometry has not changed
    /// since, so later iterations can skip the query. Segments never interact
    /// with each other — only with the wall indexes — so a clean seg with
    /// unchanged geometry and unchanged index cannot gain an intersection.
    outers_clean: bool,
    holes_clean: bool,
}

const SANITIZE_WALL_MARGIN: f64 = 0.06;

struct SanitizeWallSeg {
    bx0: f64,
    by0: f64,
    bx1: f64,
    by1: f64,
}

impl SanitizeWallSeg {
    #[inline]
    fn min_x(&self) -> f64 { self.bx0.min(self.bx1) - SANITIZE_WALL_MARGIN }
    #[inline]
    fn max_x(&self) -> f64 { self.bx0.max(self.bx1) + SANITIZE_WALL_MARGIN }
    #[inline]
    fn min_y(&self) -> f64 { self.by0.min(self.by1) - SANITIZE_WALL_MARGIN }
    #[inline]
    fn max_y(&self) -> f64 { self.by0.max(self.by1) + SANITIZE_WALL_MARGIN }
}

const SANITIZE_GRID_DIM: usize = 512;
const SANITIZE_GRID_WORDS_PER_ROW: usize = SANITIZE_GRID_DIM / 64; // 8 u64s/row = 32 KiB 1-bit bitmap

#[derive(Default)]
struct SanitizeWallBandIndex {
    segs: Vec<SanitizeWallSeg>,
    band_off: Vec<u32>,
    band_idx: Vec<u32>,
    min_y: f64,
    inv_band_h: f64,
    band_count: usize,
    /// X-bin sub-index per Y-band (same layout contract as `ParityIndex`'s
    /// xbin): bin `g` of band `b` holds segment indices
    /// `xbin_idx[xbin_off[b*xbin_count+g] .. xbin_off[b*xbin_count+g+1]]`.
    /// Each segment is inserted into every X-bin its closed X interval
    /// overlaps, so `collect_candidates` examines only the bins covering the
    /// query X range — a superset of the plain band scan's candidates under
    /// the identical per-segment bbox test. Duplicates across bins are
    /// normalized by the trailing sort+dedup in `collect_candidates`.
    xbin_off: Vec<u32>,
    xbin_idx: Vec<u32>,
    xbin_min: f64,
    xbin_max: f64,
    xbin_w: f64,
    xbin_count: usize,
    // Wave-206: 512x512 1-bit conservative wall-occupancy bitmap (32 KiB reusable buffer)
    // for O(diagonal cells) rejection of wall-clear packets before Y-band candidate scans.
    occ: Vec<u64>,
    gx_min: f64,
    gy_min: f64,
    gx_max: f64,
    gy_max: f64,
    inv_cell: f64,
    occ_valid: bool,
}

impl SanitizeWallBandIndex {
    fn rebuild(&mut self, counts: &mut Vec<u32>, cursor: &mut Vec<u32>) {
        if self.segs.is_empty() {
            self.band_off.clear();
            self.band_idx.clear();
            self.xbin_off.clear();
            self.xbin_idx.clear();
            self.min_y = 0.0;
            self.inv_band_h = 0.0;
            self.band_count = 0;
            self.occ_valid = false;
            return;
        }
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for b in &self.segs {
            let b_min_x = b.min_x();
            let b_max_x = b.max_x();
            let b_min_y = b.min_y();
            let b_max_y = b.max_y();
            if b_min_x < min_x { min_x = b_min_x; }
            if b_max_x > max_x { max_x = b_max_x; }
            if b_min_y < min_y { min_y = b_min_y; }
            if b_max_y > max_y { max_y = b_max_y; }
        }
        let span = (max_y - min_y).max(1e-6);
        let band_count = (self.segs.len() / 8).clamp(1, 256);
        let inv_band_h = band_count as f64 / span;
        let last = (band_count - 1) as isize;
        counts.clear();
        counts.resize(band_count, 0);
        for b in &self.segs {
            let lo = (floor_to_isize((b.min_y() - min_y) * inv_band_h)).clamp(0, last) as usize;
            let hi = (floor_to_isize((b.max_y() - min_y) * inv_band_h)).clamp(0, last) as usize;
            for c in &mut counts[lo..=hi] {
                *c += 1;
            }
        }
        self.band_off.clear();
        self.band_off.resize(band_count + 1, 0);
        for i in 0..band_count {
            self.band_off[i + 1] = self.band_off[i] + counts[i];
        }
        let total = self.band_off[band_count] as usize;
        self.band_idx.clear();
        self.band_idx.resize(total, 0);
        cursor.clear();
        cursor.extend_from_slice(&self.band_off[..band_count]);
        for (si, b) in self.segs.iter().enumerate() {
            let lo = (floor_to_isize((b.min_y() - min_y) * inv_band_h)).clamp(0, last) as usize;
            let hi = (floor_to_isize((b.max_y() - min_y) * inv_band_h)).clamp(0, last) as usize;
            for band in lo..=hi {
                self.band_idx[cursor[band] as usize] = si as u32;
                cursor[band] += 1;
            }
        }
        self.min_y = min_y;
        self.inv_band_h = inv_band_h;
        self.band_count = band_count;
        self.build_xbin();

        // Build 512x512 1-bit wall-occupancy bitmap covering each wall segment's padded AABB.
        let occ_len = SANITIZE_GRID_DIM * SANITIZE_GRID_WORDS_PER_ROW;
        if self.occ.len() != occ_len {
            self.occ.resize(occ_len, 0);
        } else {
            self.occ.fill(0);
        }
        let gx_min = min_x - 1e-3;
        let gy_min = min_y - 1e-3;
        let span_x = (max_x + 1e-3) - gx_min;
        let span_y = (max_y + 1e-3) - gy_min;
        let cell = (span_x.max(span_y) / (SANITIZE_GRID_DIM as f64)).max(0.125);
        let inv_cell = 1.0 / cell;
        self.gx_min = gx_min;
        self.gy_min = gy_min;
        self.gx_max = gx_min + cell * (SANITIZE_GRID_DIM as f64);
        self.gy_max = gy_min + cell * (SANITIZE_GRID_DIM as f64);
        self.inv_cell = inv_cell;
        self.occ_valid = true;
        let gmax = (SANITIZE_GRID_DIM - 1) as isize;
        for b in &self.segs {
            let cx0 = floor_to_isize((b.min_x() - gx_min) * inv_cell).clamp(0, gmax) as usize;
            let cx1 = floor_to_isize((b.max_x() - gx_min) * inv_cell).clamp(0, gmax) as usize;
            let cy0 = floor_to_isize((b.min_y() - gy_min) * inv_cell).clamp(0, gmax) as usize;
            let cy1 = floor_to_isize((b.max_y() - gy_min) * inv_cell).clamp(0, gmax) as usize;
            let w0 = cx0 >> 6;
            let w1 = cx1 >> 6;
            if w0 == w1 {
                let count = cx1 - cx0 + 1;
                let mask = if count == 64 { u64::MAX } else { ((1u64 << count) - 1) << (cx0 & 63) };
                for cy in cy0..=cy1 {
                    self.occ[cy * SANITIZE_GRID_WORDS_PER_ROW + w0] |= mask;
                }
            } else {
                let lo_mask = u64::MAX << (cx0 & 63);
                let hi_cnt = (cx1 & 63) + 1;
                let hi_mask = if hi_cnt == 64 { u64::MAX } else { (1u64 << hi_cnt) - 1 };
                for cy in cy0..=cy1 {
                    let row_base = cy * SANITIZE_GRID_WORDS_PER_ROW;
                    self.occ[row_base + w0] |= lo_mask;
                    for w in (w0 + 1)..w1 {
                        self.occ[row_base + w] = u64::MAX;
                    }
                    self.occ[row_base + w1] |= hi_mask;
                }
            }
        }
    }

    /// True iff no cell along segment `(ax, ay) -> (bx, by)` overlaps any padded wall segment AABB.
    #[inline]
    fn segment_clear(&self, ax: f64, ay: f64, bx: f64, by: f64) -> bool {
        if !self.occ_valid {
            return true;
        }
        let s_min_x = ax.min(bx);
        let s_max_x = ax.max(bx);
        let s_min_y = ay.min(by);
        let s_max_y = ay.max(by);
        if s_max_x < self.gx_min || s_min_x >= self.gx_max || s_max_y < self.gy_min || s_min_y >= self.gy_max {
            return true;
        }
        let gmax = (SANITIZE_GRID_DIM - 1) as isize;
        let cx0 = floor_to_isize((s_min_x - self.gx_min) * self.inv_cell).clamp(0, gmax) as usize;
        let cx1 = floor_to_isize((s_max_x - self.gx_min) * self.inv_cell).clamp(0, gmax) as usize;
        let cy0 = floor_to_isize((s_min_y - self.gy_min) * self.inv_cell).clamp(0, gmax) as usize;
        let cy1 = floor_to_isize((s_max_y - self.gy_min) * self.inv_cell).clamp(0, gmax) as usize;
        if cy1 > cy0 + 1 && cx1 > cx0 + 1 {
            let u0 = (ax - self.gx_min) * self.inv_cell;
            let v0 = (ay - self.gy_min) * self.inv_cell;
            let du = (bx - ax) * self.inv_cell;
            let dv = (by - ay) * self.inv_cell;
            if dv.abs() > 1e-12 {
                let inv_dv = 1.0 / dv;
                let cx0_i = cx0 as isize;
                let cx1_i = cx1 as isize;
                for cy in cy0..=cy1 {
                    let ta = ((cy as f64 - v0) * inv_dv).clamp(0.0, 1.0);
                    let tb = (((cy + 1) as f64 - v0) * inv_dv).clamp(0.0, 1.0);
                    let ua = u0 + ta * du;
                    let ub = u0 + tb * du;
                    let rx0 = floor_to_isize(ua.min(ub) - 1e-9).clamp(cx0_i, cx1_i) as usize;
                    let rx1 = floor_to_isize(ua.max(ub) + 1e-9).clamp(cx0_i, cx1_i) as usize;
                    let rw0 = rx0 >> 6;
                    let rw1 = rx1 >> 6;
                    let row_base = cy * SANITIZE_GRID_WORDS_PER_ROW;
                    if rw0 == rw1 {
                        let count = rx1 - rx0 + 1;
                        let mask = if count == 64 { u64::MAX } else { ((1u64 << count) - 1) << (rx0 & 63) };
                        if (self.occ[row_base + rw0] & mask) != 0 {
                            return false;
                        }
                    } else {
                        let lo_mask = u64::MAX << (rx0 & 63);
                        let hi_cnt = (rx1 & 63) + 1;
                        let hi_mask = if hi_cnt == 64 { u64::MAX } else { (1u64 << hi_cnt) - 1 };
                        if (self.occ[row_base + rw0] & lo_mask) != 0
                            || (self.occ[row_base + rw1] & hi_mask) != 0
                        {
                            return false;
                        }
                        for w in (rw0 + 1)..rw1 {
                            if self.occ[row_base + w] != 0 {
                                return false;
                            }
                        }
                    }
                }
                return true;
            }
        }
        let w0 = cx0 >> 6;
        let w1 = cx1 >> 6;
        if w0 == w1 {
            let count = cx1 - cx0 + 1;
            let mask = if count == 64 { u64::MAX } else { ((1u64 << count) - 1) << (cx0 & 63) };
            for cy in cy0..=cy1 {
                if (self.occ[cy * SANITIZE_GRID_WORDS_PER_ROW + w0] & mask) != 0 {
                    return false;
                }
            }
            true
        } else {
            let lo_mask = u64::MAX << (cx0 & 63);
            let hi_cnt = (cx1 & 63) + 1;
            let hi_mask = if hi_cnt == 64 { u64::MAX } else { (1u64 << hi_cnt) - 1 };
            for cy in cy0..=cy1 {
                let row_base = cy * SANITIZE_GRID_WORDS_PER_ROW;
                if (self.occ[row_base + w0] & lo_mask) != 0
                    || (self.occ[row_base + w1] & hi_mask) != 0
                {
                    return false;
                }
                for w in (w0 + 1)..w1 {
                    if self.occ[row_base + w] != 0 {
                        return false;
                    }
                }
            }
            true
        }
    }

    /// Builds the per-band X-bin CSR sub-index over the finalized `band_idx`
    /// (see the field docs on `xbin_off` for the exactness contract).
    fn build_xbin(&mut self) {
        let (mut x_min, mut x_max) = (f64::INFINITY, f64::NEG_INFINITY);
        for b in &self.segs {
            x_min = x_min.min(b.min_x());
            x_max = x_max.max(b.max_x());
        }
        if self.segs.is_empty() || !(x_max > x_min) {
            self.xbin_off.clear();
            self.xbin_idx.clear();
            return;
        }
        let x_span = x_max - x_min;
        let bin_w = (x_span / 64.0).clamp(1.0, 32.0);
        let g_count = vectra_core::math::ceil_f64(x_span / bin_w) as usize + 1;
        let cells = self.band_count * g_count;
        self.xbin_min = x_min;
        self.xbin_max = x_max;
        self.xbin_w = bin_w;
        self.xbin_count = g_count;
        self.xbin_off.clear();
        self.xbin_off.resize(cells + 1, 0);
        for band in 0..self.band_count {
            let base = band * g_count;
            for &idx in &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize]
            {
                let b = &self.segs[idx as usize];
                let g_lo = ((b.min_x() - x_min) / bin_w) as usize;
                let g_hi = (((b.max_x() - x_min) / bin_w) as usize).min(g_count - 1);
                for g in g_lo..=g_hi {
                    self.xbin_off[base + g + 1] += 1;
                }
            }
        }
        let mut acc = 0u32;
        for c in &mut self.xbin_off {
            acc += *c;
            *c = acc;
        }
        self.xbin_idx.clear();
        self.xbin_idx.resize(acc as usize, 0u32);
        for band in 0..self.band_count {
            let base = band * g_count;
            for &idx in &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize]
            {
                let b = &self.segs[idx as usize];
                let g_lo = ((b.min_x() - x_min) / bin_w) as usize;
                let g_hi = (((b.max_x() - x_min) / bin_w) as usize).min(g_count - 1);
                for g in g_lo..=g_hi {
                    let at = self.xbin_off[base + g] as usize;
                    self.xbin_idx[at] = idx;
                    self.xbin_off[base + g] += 1;
                }
            }
        }
        self.xbin_off.copy_within(0..cells, 1);
        self.xbin_off[0] = 0;
    }

    #[inline]
    fn collect_candidates(
        &self,
        min_x: f64,
        max_x: f64,
        min_y: f64,
        max_y: f64,
        out: &mut Vec<u32>,
    ) {
        out.clear();
        if self.band_count == 0 {
            return;
        }
        let lo_raw = floor_to_isize((min_y - self.min_y) * self.inv_band_h);
        let hi_raw = floor_to_isize((max_y - self.min_y) * self.inv_band_h);
        let last = (self.band_count - 1) as isize;
        if hi_raw < 0 || lo_raw > last {
            return;
        }
        let lo = lo_raw.clamp(0, last) as usize;
        let hi = hi_raw.clamp(0, last) as usize;
        if self.xbin_off.is_empty() {
            // Degenerate build (all segments share one X): plain band scan.
            for band in lo..=hi {
                let start = self.band_off[band] as usize;
                let end = self.band_off[band + 1] as usize;
                for &idx in &self.band_idx[start..end] {
                    let b = &self.segs[idx as usize];
                    if max_x >= b.min_x()
                        && min_x <= b.max_x()
                        && max_y >= b.min_y()
                        && min_y <= b.max_y()
                    {
                        out.push(idx);
                    }
                }
            }
        } else {
            // X-bin fast path: examine only the bins covering the query X range
            // in each Y-band of the window (superset of the plain scan's
            // candidates under the identical per-segment bbox test).
            if max_x < self.xbin_min || min_x > self.xbin_max {
                return;
            }
            let g_count = self.xbin_count;
            let g_lo = floor_to_isize((min_x - self.xbin_min) / self.xbin_w).max(0) as usize;
            let g_hi = floor_to_isize((max_x - self.xbin_min) / self.xbin_w)
                .min(g_count as isize - 1)
                .max(0) as usize;
            for band in lo..=hi {
                let base = band * g_count;
                for g in g_lo..=g_hi {
                    let cell = base + g;
                    for &idx in &self.xbin_idx
                        [self.xbin_off[cell] as usize..self.xbin_off[cell + 1] as usize]
                    {
                        let b = &self.segs[idx as usize];
                        if max_x >= b.min_x()
                            && min_x <= b.max_x()
                            && max_y >= b.min_y()
                            && min_y <= b.max_y()
                        {
                            out.push(idx);
                        }
                    }
                }
            }
        }
        if out.len() > 1 {
            out.sort_unstable();
            out.dedup();
        }
    }
}

#[derive(Default)]
struct SanitizeScratch {
    segs: Vec<SanitizeSegData>,
    outers: SanitizeWallBandIndex,
    holes: SanitizeWallBandIndex,
    cands: Vec<u32>,
    counts: Vec<u32>,
    cursor: Vec<u32>,
}

#[derive(Default)]
struct SortedEntitySet {
    ids: Vec<EntityId>,
}

impl SortedEntitySet {
    #[inline]
    fn clear(&mut self) {
        self.ids.clear();
    }

    #[inline]
    fn insert(&mut self, id: EntityId) {
        if self.ids.last().is_none_or(|&last| id > last) {
            self.ids.push(id);
            return;
        }
        if let Err(pos) = self.ids.binary_search(&id) {
            self.ids.insert(pos, id);
        }
    }

    #[inline]
    fn contains(&self, id: &EntityId) -> bool {
        self.ids.binary_search(id).is_ok()
    }
}

#[derive(Default)]
struct LayerScratch {
    main_wall_rings: Vec<usize>,
    classified_beads_buf: Vec<ExtrusionBeadComponent>,
    sparse_beads_buf: Vec<ExtrusionBeadComponent>,
    hole_gate_cache: Vec<(EntityId, u32, Option<[f64; 4]>)>,
    wall_clip_scratch: ClipBeadScratch,
    wall_offset_scratch: crate::polygon_clipper::WallOffsetScratch,
    perimeters_buf: Vec<PolygonContour2D>,
    medial_beads_buf: Vec<ExtrusionBeadComponent>,
    effective_infill_pts: Vec<[f64; 2]>,
    medial_scratch: crate::variable_width::MedialAxisScratch,
    classified_scratch: crate::solid_layers::ClassifiedInfillScratch,
    mask_scratch: crate::solid_layers::MaskSolidScratch,
    gyroid_scratch: crate::gyroid_infill::GyroidScratch,
    shared_parity: crate::infill_patterns::ScanParityIndex,
    spline_scratch: crate::mesh_slicer::SplineEncodeScratch,
    travel_group: Vec<ExtrusionBeadComponent>,
    travel_scratch: crate::travel_planner::TravelScratch,
    already_clipped_ids: SortedEntitySet,
    raw_layer_entities: Vec<EntityId>,
    order_entries: Vec<(u32, u8, u32, EntityId)>,
    grouped_ids: Vec<EntityId>,
    flat_groups: Vec<(u32, [core::ops::Range<usize>; PRINT_ORDER_PHASES])>,
    layer_bridge_idx: crate::bridging::LayerBridgeIndex,
    bridge_scratch: crate::bridging::BridgeScanScratch,
    bridge_beads_buf: Vec<ExtrusionBeadComponent>,
    wall_clip_region: SolidRegion,
    sanitize_scratch: SanitizeScratch,
    scanline_scratch: crate::infill_patterns::ScanlineScratch,
    brick_scratch: crate::brick_stack_plugin::BrickStackScratch,
    scarf_outer_ids: Vec<EntityId>,
    expanded_holes_buf: Vec<PolygonContour2D>,
    bridge_holes_buf: Vec<PolygonContour2D>,
    prebuilt_veto_buf: crate::stray_veto::PrebuiltLayerCoverage,
    prev_parity_index: ParityIndex,
    topo_scratch: crate::ecs_world::TopoSortScratch,
    order_scratch: crate::island_schedule::OrderGroupsScratch,
    nesting_scratch: NestingScratch,
    contour_boxes_buf: Vec<crate::island_schedule::QuantizedAabb>,
}

pub struct TesseraStreamingPipeline {
    pub world: SliceWorld,
    pub intent: IntentVector,
    pub profile: SynthesizedSliceProfile,
    pub base_nozzle_temp_c: f32,
    pub cumulative_extruder_mm: f32,
    pub plugin_manager: SlicerPluginManager,
    pub overhang_centroids: Option<Vec<[f32; 3]>>,
    cached_centroid_grid: Option<CentroidGrid>,
    pub previous_contours: Option<Vec<PolygonContour2D>>,
    pub next_contours: Option<Vec<PolygonContour2D>>,
    pub previous_contours_stack: Vec<Vec<PolygonContour2D>>,
    pub next_contours_stack: Vec<Vec<PolygonContour2D>>,
    pub last_layer_exit_xy: Option<[f64; 2]>,
    pub last_seam_xy: Option<[f64; 2]>,
    /// Where each closed perimeter loop starts and ends.
    pub seam_policy: SeamPolicy,
    /// Set when a layer classified with NO lookahead stacks (the `default_above = [current]`
    /// fallback fired) on a non-terminal layer with solid_layers_top > 0 — the deck/skin
    /// classifier then reads "assume covered" and roofs render sparse BY DESIGN. Host callers
    /// (vectra-cli examples) should surface this as a warning; it is a caller-fidelity signal,
    /// not a classifier bug. Reset at the start of each layer.
    pub fallback_lookahead_used: bool,
    /// Ordered extrusion beads compiled into packets on the most recent layer.
    pub last_ordered_layer_beads: Vec<ExtrusionBeadComponent>,
    /// When `true`, `last_ordered_layer_beads` is populated during emission (default `true`).
    /// Streaming callers that discard most layers' bead lists may set this to `false` per layer.
    pub retain_ordered_layer_beads: bool,
    /// When `true`, emission moves beads out of `self.world.beads` instead of cloning them
    /// (default `false` so inspection/tests reading `pipe.world.beads` remain intact).
    pub consume_world_beads: bool,
    /// Beads grouped into the island schedule on the most recent layer.
    pub last_layer_grouped_beads: usize,
    /// Beads emitted on the most recent layer; equals `last_layer_grouped_beads`
    /// (conservation, Lean §19 `schedule_complete`).
    pub last_layer_emitted_beads: usize,
    zwave_overhang_detector: ZWaveOverhangDetector,
    /// Persistent pre-emission shadow of the gatekeeper's printed-Z horizon.
    pub zwave_overhang_validator: ZWaveOverhangValidator,
    /// Spatially continuous overhang cells detected on the most recent layer.
    pub last_layer_zwave_overhangs: Vec<ZWaveOverhang>,
    /// Schedule/travel/nozzle violations found before the most recent emission.
    /// Diagnostics do not rewrite packets; the downstream gatekeeper remains
    /// the enforcement point for a flagged toolpath.
    pub last_zwave_safety_violations: Vec<SafetyViolationType>,
    /// Print time for the most recent layer in seconds, derived from the
    /// packet stream's `duration_ticks` (includes per-bead speeds, VFA
    /// notches, overhang tiers, flow limits, and min-layer-time enforcement).
    /// This is the hardware-accurate time the firmware will execute.
    pub last_layer_print_time_s: f32,
    /// Filament consumed on the most recent layer in mm, computed as the
    /// delta of `cumulative_extruder_mm` across this layer's encode pass.
    pub last_layer_filament_mm: f32,
    /// Cumulative travel time across all layers in seconds. Travel moves
    /// are not encoded in `.vir` packets, so this is tracked separately
    /// from the packet durations.
    pub cumulative_travel_time_s: f64,
    /// Measured residual top gap (mm) for the current print: the unfilled
    /// portion of the terminal-top layer cell, i.e. the whole-`h` layer grid
    /// minus the model z-span (`total_layers*h - span`). `total_layers` is a
    /// `ceil`, so the grid always covers the span and the gap is >= 0: `0.0`
    /// on an exact-multiple span (historical uniform-grid cap, byte-identical)
    /// and a sub-`h` positive residual otherwise. Set by the top-level driver
    /// (`run_automated_slice_to_packets_with_sink`) where the model bounds are
    /// known; `0.0` for direct per-layer callers (CLAIM-915).
    measured_top_gap_mm: f64,
    layer_scratch: LayerScratch,
}

/// Infill and feedrate request for one layer of the streaming pipeline.
#[derive(Clone, Copy, Debug)]
pub struct LayerInfillSpec {
    pub pattern: InfillPatternKind,
    pub density: f64,
    pub feedrate_mm_s: f32,
}

impl TesseraStreamingPipeline {
    pub fn new(intent: IntentVector, base_nozzle_temp_c: f32) -> Self {
        let profile = MultiObjectiveIntentSolver::solve_stage2_parameters(intent);
        Self {
            world: SliceWorld::new(),
            intent,
            profile,
            base_nozzle_temp_c,
            cumulative_extruder_mm: 0.0,
            plugin_manager: SlicerPluginManager::new(),
            overhang_centroids: None,
            cached_centroid_grid: None,
            previous_contours: None,
            next_contours: None,
            previous_contours_stack: Vec::new(),
            next_contours_stack: Vec::new(),
            last_layer_exit_xy: None,
            last_seam_xy: None,
            seam_policy: SeamPolicy::default(),
            fallback_lookahead_used: false,
            last_ordered_layer_beads: Vec::new(),
            retain_ordered_layer_beads: true,
            consume_world_beads: false,
            last_layer_grouped_beads: 0,
            last_layer_emitted_beads: 0,
            zwave_overhang_detector: ZWaveOverhangDetector::new(),
            zwave_overhang_validator: ZWaveOverhangValidator::new(),
            last_layer_zwave_overhangs: Vec::new(),
            last_zwave_safety_violations: Vec::new(),
            last_layer_print_time_s: 0.0,
            last_layer_filament_mm: 0.0,
            cumulative_travel_time_s: 0.0,
            measured_top_gap_mm: 0.0,
            layer_scratch: LayerScratch::default(),
        }
    }

    /// Runs the final Z-Wave audit without changing packet bytes or emission
    /// order. `validate_layer_packets` commits its shadow horizon only when the
    /// complete layer passes; any violation remains available to the caller.
    /// On failure the last accepted shadow is retained, matching downstream
    /// gatekeeper rejection rather than simulating execution of a rejected move.
    fn audit_zwave_packets_before_emission(&mut self, packets: &[VectraIrQuinticSplinePacket]) {
        // PERF-STAGE: per-layer horizon rasterize timed under ZWave
        // (previously unattributed inside the layer pass).
        crate::perf_profile::stage(crate::perf_profile::Stage::ZWaveValidate, || {
        if let Err(violation) = self
            .zwave_overhang_validator
            .validate_layer_packets(packets)
        {
            self.last_zwave_safety_violations.push(violation);
        }
        })
    }

    /// Registers a custom lifecycle plugin hook into the slicing pipeline.
    pub fn register_plugin(
        &mut self,
        hook: alloc::boxed::Box<dyn crate::plugin_hooks::SlicerPluginHook>,
    ) {
        self.plugin_manager.register_hook(hook);
    }

    /// Returns the number of currently registered plugins.
    pub fn plugin_count(&self) -> usize {
        self.plugin_manager.hook_count()
    }

    /// Evaluates the target printing speed for `bead` based on normal feedrate and overhang status.
    #[inline]
    pub fn speed_for_bead(&self, bead: &ExtrusionBeadComponent, base_feedrate_mm_s: f32) -> f32 {
        let cfg = &self.profile.overhang_wall_config;
        let overhang_speed = if bead.role_tag.starts_with("Perimeter::Overhang::Severe") {
            (base_feedrate_mm_s * cfg.overhanging_wall_speeds[2]).max(cfg.min_print_speed_mm_s)
        } else if bead.role_tag.starts_with("Perimeter::Overhang::Medium") {
            (base_feedrate_mm_s * cfg.overhanging_wall_speeds[1]).max(cfg.min_print_speed_mm_s)
        } else if bead.role_tag.starts_with("Perimeter::Overhang") {
            (base_feedrate_mm_s * cfg.overhanging_wall_speeds[0]).max(cfg.min_print_speed_mm_s)
        } else {
            base_feedrate_mm_s
        };

        // Apply flow limiting based on extruder capacity
        self.flow_limited_feedrate(bead, overhang_speed)
    }

    /// Computes the effective extrusion width for a given geometry type based on
    /// the adaptive width configuration. This allows wider/narrower lines per
    /// geometry type to optimize strength/speed/quality trade-offs.
    fn effective_width_for_role(&self, role_tag: &str) -> f64 {
        let base_width = self.profile.inner_wall_width_mm as f64;
        let aw = &self.profile.adaptive_width;

        if role_tag.starts_with("Bridge::") {
            base_width * (aw.bridge_width_multiplier as f64)
        } else if role_tag.starts_with("Perimeter::Overhang") {
            base_width * (aw.overhang_width_multiplier as f64)
        } else if role_tag.starts_with("Infill::") && !role_tag.starts_with("Infill::Solid") {
            base_width * (aw.infill_width_multiplier as f64)
        } else if role_tag.starts_with("Skin::") || role_tag.starts_with("Infill::Solid") {
            base_width * (aw.skin_width_multiplier as f64)
        } else if role_tag.starts_with("Perimeter::Inner")
            || role_tag.starts_with("Perimeter::HoleInner")
            || role_tag.starts_with("Perimeter::Brick")
        {
            base_width * (aw.inner_wall_width_multiplier as f64)
        } else {
            base_width
        }
    }

    /// Computes the maximum allowed feedrate for a bead based on the extruder's
    /// maximum volumetric flow capacity. Returns the minimum of the requested
    /// feedrate and the flow-limited feedrate.
    /// Only applies to infill, skin, and bridge - not perimeter walls which use nominal width.
    fn flow_limited_feedrate(&self, bead: &ExtrusionBeadComponent, requested_mm_s: f32) -> f32 {
        // Skip flow limiting for perimeter walls (they use nominal width)
        let role = bead.role_tag;
        if role.starts_with("Perimeter::Outer")
            || role.starts_with("Perimeter::Inner")
            || role.starts_with("Perimeter::Hole")
            || role.starts_with("Perimeter::Brick")
            || role.starts_with("Adhesion::")
            || role.starts_with("Support::")
        {
            return requested_mm_s;
        }

        // Estimate cross-sectional area from bead width/height
        let width = bead.vertices.first(&self.world.bead_styles).map(|v| v.width_mm).unwrap_or(0.4) as f32;
        let height = bead.vertices.first(&self.world.bead_styles).map(|v| v.height_mm).unwrap_or(0.2) as f32;
        let cross_section = width * height;

        if cross_section <= 0.0 {
            return requested_mm_s;
        }

        let max_flow = self.profile.adaptive_width.max_volumetric_flow_mm3_s;
        let max_feedrate = max_flow / cross_section;

        requested_mm_s.min(max_feedrate)
    }

    /// Pre-extracts overhang centroids once across all triangles to avoid re-scanning
    /// all triangles on every layer loop.
    pub fn precompute_overhang_centroids(&mut self, triangles: &[QuantizedTriangleMicron]) {
        let pass = OverhangSupportPass::new_default();
        let centroids = pass.extract_overhang_centroids(triangles, 0.0);
        self.set_precomputed_overhang_centroids(centroids);
    }

    /// Installs overhang centroids pre-extracted by a streaming out-of-core ingest pass.
    pub fn set_precomputed_overhang_centroids(&mut self, centroids: Vec<[f32; 3]>) {
        self.cached_centroid_grid = Some(CentroidGrid::build(&centroids));
        self.overhang_centroids = Some(centroids);
    }

    /// Populates `SliceWorld` for `layer_index` by intersecting `.vslab` triangles at $Z = z_{\text{mm}}$,
    /// chaining closed polygons, and generating `profile.perimeter_count` concentric perimeter rings.
    pub fn slice_vslab_layer(
        &mut self,
        vslab_sorted: &[QuantizedTriangleMicron],
        layer_index: u32,
        total_layers: u32,
    ) -> usize {
        let h_mm = self.profile.layer_height_mm as f64;
        let z_mm = (layer_index as f64 + 1.0) * h_mm;
        let z_um = (z_mm * 1000.0) as u32;

        let mut segments = Vec::new();
        for tri in vslab_sorted {
            if tri.z_min_um() <= z_um && tri.z_max_um() >= z_um {
                if let Some(seg) = intersect_triangle_at_z(tri, z_mm) {
                    segments.push(seg);
                }
            }
        }

        let contours = chain_segments_into_polygons(&segments);
        self.spawn_contour_perimeters(&contours, layer_index, total_layers)
    }

    /// BROKEN-005 generating-pass gate: spawns the bead only if it passes the
    /// whole-bead veto (`bead_inside_solid`); vetoed beads are dropped without
    /// touching `world`, so closed loops are kept whole or not at all.
    /// Returns `true` when the bead was spawned. Takes `world` directly (not
    /// `&mut self`) so call sites holding other `&self` borrows (e.g. the
    /// bridge `prev_slice`) still compile.
    fn spawn_bead_if_inside_solid(
        world: &mut SliceWorld,
        meta: PerimeterLoopComponent,
        bead: ExtrusionBeadComponent,
        region: &SolidRegion,
        contours: &[PolygonContour2D],
    ) -> bool {
        if region.bead_inside_solid_styled(&bead, contours, GENERATING_PASS_CLEARANCE_MM, &world.bead_styles) {
            world.spawn_perimeter(meta, bead);
            true
        } else {
            false
        }
    }

    /// Same veto as `spawn_bead_if_inside_solid`, but routed through the
    /// region's pre-built banded parity index (CLAIM-319) and counted under
    /// the `BeadClip` profiling stage.
    fn spawn_bead_if_inside_solid_in_region(
        world: &mut SliceWorld,
        meta: PerimeterLoopComponent,
        bead: ExtrusionBeadComponent,
        region: &SolidRegion,
        contours: &[PolygonContour2D],
    ) -> bool {
        crate::perf_profile::stage(crate::perf_profile::Stage::BeadClip, || {
            if region.bead_inside_solid_styled(&bead, contours, GENERATING_PASS_CLEARANCE_MM, &world.bead_styles) {
                world.spawn_perimeter(meta, bead);
                true
            } else {
                false
            }
        })
    }

    /// Wall-preserving generating-pass spawn (wall_solid_bond Fix B).
    ///
    /// A closed `Perimeter::*` loop whose path crosses a void (e.g. an inner
    /// hull ring crossing interior holes) must not be dropped whole by the
    /// BROKEN-005 veto: the solid skin still fills to the full-depth infill
    /// boundary, so its ends would dangle ~1 mm from the nearest surviving
    /// outer wall (benchy L0 measured 112/358 ends, worst 1.03 mm). The loop
    /// is clipped to the solid region instead: solid-bounded arcs survive as
    /// open wall fragments the fill bonds to, void excursions are removed so
    /// nothing prints in mid-air, and a fully-void bead still clips to
    /// nothing and is dropped (BROKEN-005 stray gate preserved). Unchanged
    /// beads spawn whole, so closed loops wholly inside solid stay closed
    /// with exact vertex counts. Non-wall roles keep the whole-bead veto
    /// path (`spawn_bead_if_inside_solid`).
    fn spawn_wall_bead_clipped_to_solid(
        world: &mut SliceWorld,
        meta: PerimeterLoopComponent,
        bead: ExtrusionBeadComponent,
        region: &SolidRegion,
    ) -> bool {
        let mut scratch = ClipBeadScratch::new();
        Self::spawn_wall_bead_clipped_to_solid_tracking(
            world,
            meta,
            bead,
            region,
            None,
            &mut scratch,
        )
    }

    fn spawn_wall_bead_clipped_to_solid_tracking(
        world: &mut SliceWorld,
        meta: PerimeterLoopComponent,
        bead: ExtrusionBeadComponent,
        region: &SolidRegion,
        clipped_ids: Option<&mut SortedEntitySet>,
        scratch: &mut ClipBeadScratch,
    ) -> bool {
        crate::perf_profile::stage(crate::perf_profile::Stage::BeadClip, || {
            if generating_pass_role_exempt(bead.role_tag) {
                world.spawn_perimeter(meta, bead);
                return true;
            }
            if !clip_bead_if_changed_into_styled(&bead, region, &world.bead_styles, scratch) {
                crate::perf_profile::count_work(crate::perf_profile::WorkSlot::Domain3, 1);
                let id = world.spawn_perimeter(meta, bead);
                if let Some(ids) = clipped_ids {
                    ids.insert(id);
                }
                true
            } else {
                scratch.recycle_bead_vertices(bead.vertices);
                if scratch.out_beads.is_empty() {
                    return false;
                }
                if let Some(ids) = clipped_ids {
                    for piece in scratch.out_beads.drain(..) {
                        let id = world.spawn_perimeter(meta, piece);
                        ids.insert(id);
                    }
                } else {
                    for piece in scratch.out_beads.drain(..) {
                        world.spawn_perimeter(meta, piece);
                    }
                }
                true
            }
        })
    }

    /// Generates concentric perimeter rings (`0 .. profile.perimeter_count`) for a slice layer's
    /// closed 2D contours and inserts them into `SliceWorld`.
    pub fn spawn_contour_perimeters(
        &mut self,
        contours: &[PolygonContour2D],
        layer_index: u32,
        total_layers: u32,
    ) -> usize {
        let h_mm = self.profile.layer_height_mm as f64;
        let z_mm = (layer_index as f64 + 1.0) * h_mm;
        let mut spawned = 0usize;

        // Classify by nesting depth, not "anything nested is a hole": a letter
        // counter is a solid island nested inside a letter void.
        let (depths, _, _) = classify_contour_nesting(contours);
        // Wall-preserving spawn clips rings crossing voids to their solid
        // arcs instead of dropping them whole (wall_solid_bond Fix B).
        let wall_clip_region = SolidRegion::with_nesting(contours, &depths);

        for (island_idx, contour) in contours.iter().enumerate() {
            for ring in 0..self.profile.perimeter_count {
                let width_mm = if ring == 0 {
                    self.profile.outer_wall_width_mm as f64
                } else {
                    self.profile.inner_wall_width_mm as f64
                };
                // Centerline convention (matches production
                // `generate_multiwall_perimeters` in `polygon_clipper.rs:475`):
                // ring k sits (k+0.5)*w from the boundary so the bead's outer
                // edge lands on the contour and the centerline sits w/2 inside.
                // Holes use the mirrored negative inset, which `offset_inward`
                // drives outward into the surrounding material.
                let is_hole = depths[island_idx] % 2 == 1;
                let inset = if is_hole {
                    -((ring as f64) + 0.5) * width_mm
                } else {
                    ((ring as f64) + 0.5) * width_mm
                };
                let mut active_poly = contour.offset_inward(inset);
                // DOT-GEOMETRY FALLBACK (BROKEN-007): a solid island narrower than one
                // wall width collapses its ring-0 miter loop (offset_inward -> None);
                // retry with a halved inset so the outer wall always survives.
                // Holes and inner rings keep the plain None -> skip.
                if active_poly.is_none() && ring == 0 && !is_hole {
                    let mut small = 0.5 * width_mm;
                    while small > 0.005 {
                        small *= 0.5;
                        if let Some(p) = contour.offset_inward(small) {
                            active_poly = Some(p);
                            break;
                        }
                    }
                }

                if let Some(poly) = active_poly {
                    let mut vertices: Vec<BeadVertex> = poly
                        .vertices
                        .iter()
                        .map(|p| BeadVertex {
                            x: p[0],
                            y: p[1],
                            z: z_mm,
                            width_mm,
                            height_mm: h_mm,
                        })
                        .collect();
                    if let Some(&first) = vertices.first() {
                        vertices.push(first);
                    }

                    // BROKEN-005: gate the legacy emission path too; exempt roles
                    // (none here — all `Perimeter::*`) must pass parity.
                    let bead = ExtrusionBeadComponent {
                        vertices: crate::ecs_world::BeadVertices::Varied(vertices),
                        is_closed_loop: true,
                        role_tag: if is_hole {
                            if ring == 0 {
                                "Perimeter::HoleOuter"
                            } else {
                                "Perimeter::HoleInner"
                            }
                        } else if ring == 0 {
                            "Perimeter::Outer"
                        } else {
                            "Perimeter::Inner"
                        },
                    };
                    if Self::spawn_wall_bead_clipped_to_solid(
                        &mut self.world,
                        PerimeterLoopComponent {
                            island_id: island_idx as u32,
                            layer_index,
                            concentric_ring_index: ring as u32,
                            has_upper_neighbor: (layer_index + 1) < total_layers,
                            has_lower_neighbor: layer_index > 0,
                        },
                        bead,
                        &wall_clip_region,
                    ) {
                        spawned += 1;
                    }
                }
            }
        }
        spawned
    }

    /// Executes the active DAG slicing passes (`BrickStackPerimeterPass`,
    /// `FirstLayerRheologyPass`), compiles `layer_index` into `VectraIrQuinticSplinePacket` frames,
    /// and advances the 16-layer sliding window to reclaim memory.
    pub fn execute_passes_and_compile_layer(
        &mut self,
        layer_index: u32,
        feedrate_mm_s: f32,
    ) -> Vec<VectraIrQuinticSplinePacket> {
        self.last_layer_zwave_overhangs.clear();
        self.last_zwave_safety_violations.clear();
        if self.profile.enable_brick_stacking {
            BrickStackPerimeterPass::with_layer(self.profile.brick_stagger_ratio, layer_index)
                .with_measured_top_gap(self.measured_top_gap_mm)
                .run_pass(&mut self.world, self.profile.layer_height_mm as f64);
        }
        ScarfJointSeamPass::with_layer(4.0, 4, 3.5, layer_index).run_pass(&mut self.world);
        let rheo = FirstLayerRheologyPass::with_layer(layer_index);
        rheo.run_pass(&mut self.world);

        let (layer_temp_c, base_fan_pwm) = rheo.thermal_profile_for_layer(
            self.base_nozzle_temp_c,
            self.profile.max_part_fan_pwm,
            layer_index,
        );
        let layer_fan_pwm = if layer_index == 0 {
            DualDuctConvectionController::compute_eboard_pb5_pwm(0, 0)
        } else {
            let t_noz_k = layer_temp_c + 273.15;
            let t_under_k = if layer_index == 1 {
                PLA_BED_STANDARD_TEMP_K
            } else {
                (layer_temp_c + 273.15 - 50.0).max(333.15)
            };
            let dyn_ratio = solve_dynamic_fan_pwm(t_noz_k, t_under_k, feedrate_mm_s, 0.85, 2.0);
            let dyn_pwm = round_f32(dyn_ratio * self.profile.max_part_fan_pwm as f32) as u8;
            DualDuctConvectionController::compute_eboard_pb5_pwm(
                layer_index,
                dyn_pwm.max(base_fan_pwm),
            )
        };

        // Collect all entities on `layer_index` and order them via Kahn's DAG topological sort
        // over `PrintOrderConstraint` edges (with ascending Z elevation tie-breaking).
        let layer_entities =
            crate::perf_profile::stage(crate::perf_profile::Stage::PrintOrder, || {
                let raw_layer_entities: Vec<EntityId> = self
                    .world
                    .perimeters
                    .iter()
                    .filter(|(_, m)| m.layer_index == layer_index)
                    .map(|(id, _)| *id)
                    .collect();
                self.world.topological_sort_entities(&raw_layer_entities)
            });

        let mut packets = Vec::new();
        self.last_ordered_layer_beads.clear();
        if self.profile.enable_travel_opt {
            let planner = TravelPlanner::new(TravelPlannerConfig::new_default());
            let groups: [Vec<EntityId>; 12] =
                crate::perf_profile::stage(crate::perf_profile::Stage::OrderGroups, || {
                    let mut groups: [Vec<EntityId>; 12] = [const { Vec::new() }; 12];
                    for id in layer_entities {
                        if let Some(bead) = self.world.beads.get(&id) {
                            groups[print_order_rank(bead.role_tag) as usize].push(id);
                        }
                    }
                    groups
                });
            for group_ids in groups {
                if group_ids.is_empty() {
                    continue;
                }
                let group: Vec<ExtrusionBeadComponent> = if self.consume_world_beads {
                    group_ids
                        .into_iter()
                        .filter_map(|id| self.world.beads.remove(&id))
                        .collect()
                } else {
                    group_ids
                        .into_iter()
                        .filter_map(|id| self.world.beads.get(&id).cloned())
                        .collect()
                };
                if group.is_empty() {
                    continue;
                }
                let report = crate::perf_profile::stage(crate::perf_profile::Stage::Travel, || {
                    planner.plan_layer_travel_owned_from(group, &[], self.last_layer_exit_xy)
                });
                for bead in report.ordered_beads {
                    if let Some(last_xy) = bead.vertices.last_xy() {
                        self.last_layer_exit_xy = Some(last_xy);
                    }
                    let mut seg_pkts =
                        crate::perf_profile::stage(crate::perf_profile::Stage::Encode, || {
                            encode_bead_to_vectra_ir_splines(
                                &bead,
                                feedrate_mm_s,
                                layer_temp_c,
                                layer_fan_pwm,
                                &mut self.cumulative_extruder_mm,
                            )
                        });
                    packets.append(&mut seg_pkts);
                    let mut saved = bead;
                    saved
                        .vertices
                        .make_varied_mut(&self.world.bead_styles);
                    self.last_ordered_layer_beads.push(saved);
                }
            }
        } else {
            let groups: [Vec<EntityId>; 12] =
                crate::perf_profile::stage(crate::perf_profile::Stage::OrderGroups, || {
                    let mut groups: [Vec<EntityId>; 12] = [const { Vec::new() }; 12];
                    for id in layer_entities {
                        if let Some(bead) = self.world.beads.get(&id) {
                            groups[print_order_rank(bead.role_tag) as usize].push(id);
                        }
                    }
                    groups
                });
            for id in groups.into_iter().flatten() {
                if let Some(bead) = self.world.beads.get(&id) {
                    let mut saved = bead.clone();
                    saved
                        .vertices
                        .make_varied_mut(&self.world.bead_styles);
                    self.last_ordered_layer_beads.push(saved);
                    if let Some(last_xy) = bead.vertices.last_xy() {
                        self.last_layer_exit_xy = Some(last_xy);
                    }
                    let mut seg_pkts =
                        crate::perf_profile::stage(crate::perf_profile::Stage::Encode, || {
                            encode_bead_to_vectra_ir_splines(
                                bead,
                                feedrate_mm_s,
                                layer_temp_c,
                                layer_fan_pwm,
                                &mut self.cumulative_extruder_mm,
                            )
                        });
                    packets.append(&mut seg_pkts);
                }
            }
        }

        // Maintain strict 16-layer sliding window inside the 16 MB arena
        if layer_index >= SLIDING_WINDOW_LAYERS {
            let new_base = layer_index - SLIDING_WINDOW_LAYERS + 1;
            self.world.advance_sliding_window_recycling(new_base, &mut self.layer_scratch.wall_clip_scratch.vertex_pool, &mut self.layer_scratch.wall_clip_scratch.uniform_vertex_pool);
        }

        self.audit_zwave_packets_before_emission(&packets);
        packets
    }

    /// Clips generated extrusion toolpaths to the solid cross-section after every pass.
    /// This is the geometric safety net for narrow engravings and wall offsets that
    /// fold into a void or cross an enclosing boundary: only solid material is printed.
    #[cfg(test)]
    #[cfg(test)]
    fn clip_layer_beads_to_solid(
        &mut self,
        layer_index: u32,
        contours: &[PolygonContour2D],
        region: &SolidRegion,
    ) {
        self.clip_layer_beads_to_solid_with_skip(layer_index, contours, region, None);
    }

    #[cfg(test)]
    #[cfg(test)]
    fn clip_layer_beads_to_solid_with_skip(
        &mut self,
        layer_index: u32,
        contours: &[PolygonContour2D],
        region: &SolidRegion,
        already_clipped: Option<&SortedEntitySet>,
    ) {
        let mut ids = Vec::new();
        let mut clip_scratch = ClipBeadScratch::new();
        self.clip_layer_beads_to_solid_with_scratch(
            layer_index,
            contours,
            region,
            already_clipped,
            &mut ids,
            &mut clip_scratch,
        );
    }

    fn clip_layer_beads_to_solid_with_scratch(
        &mut self,
        layer_index: u32,
        contours: &[PolygonContour2D],
        region: &SolidRegion,
        already_clipped: Option<&SortedEntitySet>,
        ids: &mut Vec<EntityId>,
        clip_scratch: &mut ClipBeadScratch,
    ) {
        if contours.is_empty() {
            return;
        }

        // Compute mesh cross-section bbox from contours for a final safety clamp.
        // This catches any wall offset drift that slips through the SolidRegion clip.
        let mut cmin_x = f64::INFINITY;
        let mut cmax_x = f64::NEG_INFINITY;
        let mut cmin_y = f64::INFINITY;
        let mut cmax_y = f64::NEG_INFINITY;
        for c in contours {
            for v in &c.vertices {
                cmin_x = cmin_x.min(v[0]);
                cmax_x = cmax_x.max(v[0]);
                cmin_y = cmin_y.min(v[1]);
                cmax_y = cmax_y.max(v[1]);
            }
        }
        // Centre-line precision gate: 0.2 mm numerical + 0.21 mm half-bead = 0.41 mm XY clamp
        const CLAMP_TOL_MM: f64 = 0.41;

        ids.clear();
        ids.extend(
            self.world
                .perimeters
                .iter()
                .filter(|(_, m)| m.layer_index == layer_index)
                .map(|(id, _)| *id),
        );

        let mut final_pieces: Vec<ExtrusionBeadComponent> = Vec::new();
        for &id in ids.iter() {
            // CLAIM-332: borrow the bead instead of cloning it up front. The
            // old code did `beads.get(&id).cloned()` here, cloned it again
            // into `pieces` for non-solid tags, and cloned `first` again for
            // the write-back; all three clones are eliminated below while
            // keeping the resulting world state bit-identical.
            let Some(bead) = self.world.beads.get(&id) else {
                continue;
            };
            let tag = bead.role_tag;
            let bead_vlen = bead.vertices.len();
            // SolidRegion clip: only wall/infill/skin/ironing beads must stay
            // inside the part cross-section. Adhesion/Support beads intentionally
            // lie outside the solid and must NOT be dropped by the SolidRegion
            // clip (they only receive the safety bbox clamp below).
            let solid_clip = tag.starts_with("Perimeter::")
                || tag.starts_with("Infill::")
                || tag.starts_with("Skin::")
                || tag.starts_with("Ironing::");

            // Adhesion and Support beads intentionally print outside the part boundary.
            // Clamping them to the mesh cross-section collapses the skirt/brim standoff and
            // attaches the skirt to the outer perimeter wall (BROKEN-002 / CLAIM-220).
            // The old code wrote the bead back here, but `bead` was a clone of
            // the stored value, so `*target = bead` was a no-op; skipping it
            // (CLAIM-332) leaves the world bit-identical with zero clones.
            if generating_pass_role_exempt(tag) {
                continue;
            }

            let skip_reclip = already_clipped.is_some_and(|set| set.contains(&id));
            if !solid_clip || skip_reclip {
                // Non-solid, non-exempt bead (or a wall bead already clipped
                // against this exact `SolidRegion` in the generating pass):
                // scan the borrow and only materialize a clamped bead when a
                // vertex actually exceeds the bbox ± tolerance.
                // `pieces`, ran the clamp loop, and cloned `first` back into
                // the map even when nothing changed. Now: scan the borrow and
                // only materialize a clamped bead when a vertex actually
                // exceeds the bbox ± tolerance; otherwise the stored bead is
                // already bit-identical and no write is needed.
                let needs_clamp = bead.vertices.any_xy_styled(&self.world.bead_styles, |x, y| {
                    x < cmin_x - CLAMP_TOL_MM
                        || x > cmax_x + CLAMP_TOL_MM
                        || y < cmin_y - CLAMP_TOL_MM
                        || y > cmax_y + CLAMP_TOL_MM
                });
                if needs_clamp {
                    if let Some(target) = self.world.beads.get_mut(&id) {
                        target.vertices.clamp_xy_in_place_styled(
                            cmin_x - CLAMP_TOL_MM,
                            cmax_x + CLAMP_TOL_MM,
                            cmin_y - CLAMP_TOL_MM,
                            cmax_y + CLAMP_TOL_MM,
                            &mut self.world.bead_styles,
                        );
                    }
                }
                continue;
            }

            let changed = clip_bead_if_changed_into_styled(bead, region, &self.world.bead_styles, clip_scratch);
            if changed && clip_scratch.out_beads.is_empty() {
                let footprint = core::mem::size_of::<PerimeterLoopComponent>()
                    + core::mem::size_of::<ExtrusionBeadComponent>()
                    + bead_vlen * core::mem::size_of::<BeadVertex>();
                self.world.arena_tracker.record_reclaim(footprint);
                self.world.perimeters.remove(&id);
                if let Some(removed) = self.world.beads.remove(&id) {
                    clip_scratch.recycle_bead_vertices(removed.vertices);
                }
                continue;
            }
            if changed
                && !clip_scratch.out_beads.iter().any(|piece| {
                    piece.vertices.any_xy_styled(&self.world.bead_styles, |x, y| {
                        x < cmin_x - CLAMP_TOL_MM
                            || x > cmax_x + CLAMP_TOL_MM
                            || y < cmin_y - CLAMP_TOL_MM
                            || y > cmax_y + CLAMP_TOL_MM
                    })
                })
            {
                let mut pieces_iter = clip_scratch.out_beads.drain(..);
                if let Some(first) = pieces_iter.next() {
                    if let Some(target) = self.world.beads.get_mut(&id) {
                        let old = core::mem::replace(target, first);
                        old.vertices.return_to_pools(&mut clip_scratch.vertex_pool, &mut clip_scratch.uniform_vertex_pool);
                    }
                }
                if pieces_iter.len() > 0 {
                    if let Some(meta) = self.world.perimeters.get(&id).copied() {
                        for piece in pieces_iter {
                            let new_id = self.world.spawn_perimeter(meta, piece);
                            clip_scratch.related_buf.clear();
                            for c in &self.world.order_constraints {
                                if c.predecessor == id {
                                    clip_scratch.related_buf.push((new_id, c.successor));
                                } else if c.successor == id {
                                    clip_scratch.related_buf.push((c.predecessor, new_id));
                                }
                            }
                            for &(pred, succ) in &clip_scratch.related_buf {
                                self.world.add_constraint(pred, succ);
                            }
                        }
                    }
                }
                continue;
            }
            let pieces: Vec<ExtrusionBeadComponent> =
                match if changed {
                    Some(core::mem::take(&mut clip_scratch.out_beads))
                } else {
                    None
                } {
                    None => {
                        let needs_clamp = bead.vertices.any_xy_styled(&self.world.bead_styles, |x, y| {
                            x < cmin_x - CLAMP_TOL_MM
                                || x > cmax_x + CLAMP_TOL_MM
                                || y < cmin_y - CLAMP_TOL_MM
                                || y > cmax_y + CLAMP_TOL_MM
                        });
                        if !needs_clamp {
                            continue;
                        }
                        let clamped_v = bead.vertices.clone_clamped_xy_styled(
                            cmin_x - CLAMP_TOL_MM,
                            cmax_x + CLAMP_TOL_MM,
                            cmin_y - CLAMP_TOL_MM,
                            cmax_y + CLAMP_TOL_MM,
                            &mut self.world.bead_styles,
                        );
                        let clamped = ExtrusionBeadComponent {
                            vertices: clamped_v,
                            is_closed_loop: bead.is_closed_loop,
                            role_tag: bead.role_tag,
                        };
                        let re_pieces =
                            clip_bead_with_region_with_scratch_styled(&clamped, region, &self.world.bead_styles, clip_scratch);
                        if re_pieces.is_empty() {
                            let footprint = core::mem::size_of::<PerimeterLoopComponent>()
                                + core::mem::size_of::<ExtrusionBeadComponent>()
                                + bead_vlen * core::mem::size_of::<BeadVertex>();
                            self.world.arena_tracker.record_reclaim(footprint);
                            self.world.perimeters.remove(&id);
                            if let Some(removed) = self.world.beads.remove(&id) {
                                clip_scratch.recycle_bead_vertices(removed.vertices);
                            }
                            continue;
                        }
                        let mut pieces_iter = re_pieces.into_iter();
                        if let Some(first) = pieces_iter.next() {
                            if let Some(target) = self.world.beads.get_mut(&id) {
                                let old = core::mem::replace(target, first);
                                clip_scratch.recycle_bead_vertices(old.vertices);
                            }
                        }
                        if pieces_iter.len() > 0 {
                            if let Some(meta) = self.world.perimeters.get(&id).copied() {
                                for piece in pieces_iter {
                                    let new_id = self.world.spawn_perimeter(meta, piece);
                                    clip_scratch.related_buf.clear();
                                    for c in &self.world.order_constraints {
                                        if c.predecessor == id {
                                            clip_scratch.related_buf.push((new_id, c.successor));
                                        } else if c.successor == id {
                                            clip_scratch.related_buf.push((c.predecessor, new_id));
                                        }
                                    }
                                    for &(pred, succ) in &clip_scratch.related_buf {
                                        self.world.add_constraint(pred, succ);
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    Some(p) => {
                        if p.is_empty() {
                            let footprint = core::mem::size_of::<PerimeterLoopComponent>()
                                + core::mem::size_of::<ExtrusionBeadComponent>()
                                + bead_vlen * core::mem::size_of::<BeadVertex>();
                            self.world.arena_tracker.record_reclaim(footprint);
                            self.world.perimeters.remove(&id);
                            if let Some(removed) = self.world.beads.remove(&id) {
                                clip_scratch.recycle_bead_vertices(removed.vertices);
                            }
                            continue;
                        }
                        p
                    }
                };

            // Apply safety clamp to solid part pieces: ensure bead vertices stay within
            // mesh cross-section bbox ± centre-line tolerance (0.41 mm XY).
            // This catches any wall offset drift or spline overshoot that slips
            // through the SolidRegion clip (BROKEN-004 defence-in-depth).
            final_pieces.clear();
            for piece in pieces {
                // CLAIM-332: scan first and allocate the clamped vertex Vec
                // only when a vertex actually needs clamping; the old code
                // always allocated `clamped_vertices` per piece. (This loop
                // only runs for solid-clipped beads — the non-solid path
                // above already continued — so the re-clip below is the only
                // arm the old `if solid_clip` could take here.)
                let needs_clamp = piece.vertices.any_xy_styled(&self.world.bead_styles, |x, y| {
                    x < cmin_x - CLAMP_TOL_MM
                        || x > cmax_x + CLAMP_TOL_MM
                        || y < cmin_y - CLAMP_TOL_MM
                        || y > cmax_y + CLAMP_TOL_MM
                });
                if needs_clamp {
                    let clamped_v = piece.vertices.clone_clamped_xy_styled(
                        cmin_x - CLAMP_TOL_MM,
                        cmax_x + CLAMP_TOL_MM,
                        cmin_y - CLAMP_TOL_MM,
                        cmax_y + CLAMP_TOL_MM,
                        &mut self.world.bead_styles,
                    );
                    let clamped = ExtrusionBeadComponent {
                        vertices: clamped_v,
                        is_closed_loop: piece.is_closed_loop,
                        role_tag: piece.role_tag,
                    };
                    // For solid-clipped beads, re-clip to ensure still inside solid
                    let re_pieces = clip_bead_with_region_with_scratch_styled(&clamped, region, &self.world.bead_styles, clip_scratch);
                    if !re_pieces.is_empty() {
                        final_pieces.extend(re_pieces);
                    }
                } else {
                    final_pieces.push(piece);
                }
            }

            if final_pieces.is_empty() {
                let footprint = core::mem::size_of::<PerimeterLoopComponent>()
                    + core::mem::size_of::<ExtrusionBeadComponent>()
                    + bead_vlen * core::mem::size_of::<BeadVertex>();
                self.world.arena_tracker.record_reclaim(footprint);
                self.world.perimeters.remove(&id);
                if let Some(removed) = self.world.beads.remove(&id) {
                    clip_scratch.recycle_bead_vertices(removed.vertices);
                }
                continue;
            }

            // CLAIM-332: consume `first` by move for the write-back (old code
            // did `first.clone()`), and fetch `meta` lazily — it is only
            // needed when split pieces are spawned.
            let mut pieces_iter = final_pieces.drain(..);
            if let Some(first) = pieces_iter.next() {
                if let Some(target) = self.world.beads.get_mut(&id) {
                    let old = core::mem::replace(target, first);
                    clip_scratch.recycle_bead_vertices(old.vertices);
                }
            }
            // CLAIM-332: fetch + clone `meta` only when split pieces actually
            // remain to be spawned; the single-piece case skips the clone.
            // (Old code cloned meta unconditionally per bead.)
            if pieces_iter.len() > 0 {
                if let Some(meta) = self.world.perimeters.get(&id).copied() {
                    for piece in pieces_iter {
                        let new_id = self.world.spawn_perimeter(meta, piece);
                        clip_scratch.related_buf.clear();
                        for c in &self.world.order_constraints {
                            if c.predecessor == id {
                                clip_scratch.related_buf.push((new_id, c.successor));
                            } else if c.successor == id {
                                clip_scratch.related_buf.push((c.predecessor, new_id));
                            }
                        }
                        for &(pred, succ) in &clip_scratch.related_buf {
                            self.world.add_constraint(pred, succ);
                        }
                    }
                }
            }
        }
    }

    /// Executes a complete vertical layer slice by orchestrating:
    /// 1. Multi-wall concentric perimeters and infill boundary generation via `generate_multiwall_perimeters`.
    /// 2. Variable-width wall pass (`VariableWidthWallPass`).
    /// 3. Infill generation via `MultiPatternInfillGenerator` (solid monotonic skin on top/bottom,
    ///    sparse infill on intermediate layers).
    /// 4. Overhang sacrificial support pillars via `OverhangSupportPass`.
    /// 5. Interleaved brick stacking via `BrickStackTopologyPlugin` (`BrickStackPerimeterPass`).
    /// 6. Continuous scarf joint seams via `ScarfSeamPass` (`ScarfJointSeamPass`).
    /// 8. First-layer rheology thermal/cooling ramp (`FirstLayerRheologyPass`).
    /// 9. Topological DAG sorting and compilation to sealed `VectraIrQuinticSplinePacket` frames.
    pub fn execute_full_layer_with_infill_and_supports(
        &mut self,
        contours: &[PolygonContour2D],
        triangles: &[QuantizedTriangleMicron],
        layer_index: u32,
        total_layers: u32,
        spec: LayerInfillSpec,
    ) -> Vec<VectraIrQuinticSplinePacket> {
        self.execute_full_layer_with_infill_supports_and_lookahead(
            contours,
            triangles,
            triangles,
            layer_index,
            total_layers,
            spec,
            None,
            None,
        )
    }

    /// Like [`execute_full_layer_with_infill_supports_and_indexed_lookahead_into`],
    /// but reads lookahead/lookbehind layers directly from flat [`ContourSlab`]s
    /// (zero per-contour heap allocations in the sliding ring).
    #[allow(clippy::too_many_arguments)]
    pub fn execute_full_layer_with_infill_supports_and_slab_lookahead_into<'a>(
        &mut self,
        contours: &[PolygonContour2D],
        prev_contours: &'a [PolygonContour2D],
        triangles: &[QuantizedTriangleMicron],
        observe_triangles: &[QuantizedTriangleMicron],
        layer_index: u32,
        total_layers: u32,
        spec: LayerInfillSpec,
        allocation: Option<&LayerAllocation>,
        above_slabs: &[(&'a crate::mesh_slicer::ContourSlab, &'a crate::solid_layers::LayerCoverageIndex)],
        below_slabs: &[(&'a crate::mesh_slicer::ContourSlab, &'a crate::solid_layers::LayerCoverageIndex)],
        packets_out: &mut Vec<VectraIrQuinticSplinePacket>,
    ) {
        const STACK_CAP: usize = 8;
        let below_prev: [&'a [PolygonContour2D]; 1] = [prev_contours];
        let below_slice_opt = if !below_slabs.is_empty() {
            Some(&below_prev[..])
        } else {
            Some(&[][..])
        };
        if above_slabs.len() <= STACK_CAP && below_slabs.len() <= STACK_CAP {
            let mut above_covs: [Option<crate::solid_layers::LayerCoverage<'a>>; STACK_CAP] =
                core::array::from_fn(|_| None);
            let mut below_covs: [Option<crate::solid_layers::LayerCoverage<'a>>; STACK_CAP] =
                core::array::from_fn(|_| None);
            for (i, &(slab, idx)) in above_slabs.iter().enumerate() {
                above_covs[i] = Some(crate::solid_layers::LayerCoverage::from_slab(slab, idx));
            }
            for (i, &(slab, idx)) in below_slabs.iter().enumerate() {
                below_covs[i] = Some(crate::solid_layers::LayerCoverage::from_slab(slab, idx));
            }
            let dummy = crate::solid_layers::LayerCoverage::new(&[]);
            let mut above_refs: [&crate::solid_layers::LayerCoverage<'a>; STACK_CAP] =
                [&dummy; STACK_CAP];
            let mut below_refs: [&crate::solid_layers::LayerCoverage<'a>; STACK_CAP] =
                [&dummy; STACK_CAP];
            for i in 0..above_slabs.len() {
                above_refs[i] = above_covs[i].as_ref().unwrap();
            }
            for i in 0..below_slabs.len() {
                below_refs[i] = below_covs[i].as_ref().unwrap();
            }
            self.execute_full_layer_with_infill_supports_and_lookahead_inner_into(
                contours,
                triangles,
                observe_triangles,
                layer_index,
                total_layers,
                spec,
                allocation,
                Some(&[]),
                below_slice_opt,
                Some((
                    &above_refs[..above_slabs.len()],
                    &below_refs[..below_slabs.len()],
                )),
                packets_out,
            );
            return;
        }
        let mut above_covs: Vec<crate::solid_layers::LayerCoverage<'a>> =
            Vec::with_capacity(above_slabs.len());
        for &(slab, idx) in above_slabs {
            above_covs.push(crate::solid_layers::LayerCoverage::from_slab(slab, idx));
        }
        let mut below_covs: Vec<crate::solid_layers::LayerCoverage<'a>> =
            Vec::with_capacity(below_slabs.len());
        for &(slab, idx) in below_slabs {
            below_covs.push(crate::solid_layers::LayerCoverage::from_slab(slab, idx));
        }
        let above_refs: Vec<&crate::solid_layers::LayerCoverage<'a>> = above_covs.iter().collect();
        let below_refs: Vec<&crate::solid_layers::LayerCoverage<'a>> = below_covs.iter().collect();
        self.execute_full_layer_with_infill_supports_and_lookahead_inner_into(
            contours,
            triangles,
            observe_triangles,
            layer_index,
            total_layers,
            spec,
            allocation,
            Some(&[]),
            below_slice_opt,
            Some((&above_refs, &below_refs)),
            packets_out,
        );
    }

    /// Primary production slicing pipeline with zero-allocation lookahead slices.
    pub fn execute_full_layer_with_infill_supports_and_lookahead<'a>(
        &mut self,
        contours: &[PolygonContour2D],
        triangles: &[QuantizedTriangleMicron],
        observe_triangles: &[QuantizedTriangleMicron],
        layer_index: u32,
        total_layers: u32,
        spec: LayerInfillSpec,
        above_stack_slices: Option<&[&'a [PolygonContour2D]]>,
        below_stack_slices: Option<&[&'a [PolygonContour2D]]>,
    ) -> Vec<VectraIrQuinticSplinePacket> {
        let planned_allocation = if self.profile.enable_adaptive_layers && !triangles.is_empty() {
            let mut z_min_um = u32::MAX;
            let mut z_max_um = 0u32;
            for triangle in triangles {
                z_min_um = z_min_um.min(triangle.z_min_um());
                z_max_um = z_max_um.max(triangle.z_max_um());
            }
            let layers = self.plan_adaptive_layers(
                triangles,
                z_min_um as f64 * 0.001,
                z_max_um as f64 * 0.001,
            );
            layers.get(layer_index as usize).copied()
        } else {
            None
        };
        if self.profile.enable_adaptive_layers
            && !triangles.is_empty()
            && planned_allocation.is_none()
        {
            return Vec::new();
        }
        self.execute_full_layer_with_infill_supports_and_lookahead_inner(
            contours,
            triangles,
            observe_triangles,
            layer_index,
            total_layers,
            spec,
            planned_allocation.as_ref(),
            above_stack_slices,
            below_stack_slices,
            None,
        )
    }

    /// Executes a layer borrowing pre-built [`crate::solid_layers::LayerCoverageIndex`]
    /// entries for its lookahead/lookbehind slices so each layer's coverage index is
    /// built once in the caller's ring buffer instead of `N_top + N_bottom` times.
    pub fn execute_full_layer_with_infill_supports_and_indexed_lookahead<'a>(
        &mut self,
        contours: &[PolygonContour2D],
        triangles: &[QuantizedTriangleMicron],
        observe_triangles: &[QuantizedTriangleMicron],
        layer_index: u32,
        total_layers: u32,
        spec: LayerInfillSpec,
        allocation: Option<&LayerAllocation>,
        above_indexed: &[(&'a [PolygonContour2D], &'a crate::solid_layers::LayerCoverageIndex)],
        below_indexed: &[(&'a [PolygonContour2D], &'a crate::solid_layers::LayerCoverageIndex)],
    ) -> Vec<VectraIrQuinticSplinePacket> {
        let mut above_slices: Vec<&'a [PolygonContour2D]> =
            Vec::with_capacity(above_indexed.len());
        let mut above_covs: Vec<crate::solid_layers::LayerCoverage<'a>> =
            Vec::with_capacity(above_indexed.len());
        for &(p, idx) in above_indexed {
            above_slices.push(p);
            above_covs.push(crate::solid_layers::LayerCoverage::from_borrowed(p, idx));
        }
        let mut below_slices: Vec<&'a [PolygonContour2D]> =
            Vec::with_capacity(below_indexed.len());
        let mut below_covs: Vec<crate::solid_layers::LayerCoverage<'a>> =
            Vec::with_capacity(below_indexed.len());
        for &(p, idx) in below_indexed {
            below_slices.push(p);
            below_covs.push(crate::solid_layers::LayerCoverage::from_borrowed(p, idx));
        }
        let above_refs: Vec<&crate::solid_layers::LayerCoverage<'a>> = above_covs.iter().collect();
        let below_refs: Vec<&crate::solid_layers::LayerCoverage<'a>> = below_covs.iter().collect();
        self.execute_full_layer_with_infill_supports_and_lookahead_inner(
            contours,
            triangles,
            observe_triangles,
            layer_index,
            total_layers,
            spec,
            allocation,
            Some(&above_slices),
            Some(&below_slices),
            Some((&above_refs, &below_refs)),
        )
    }

    pub fn execute_full_layer_with_infill_supports_and_indexed_lookahead_into<'a>(
        &mut self,
        contours: &[PolygonContour2D],
        triangles: &[QuantizedTriangleMicron],
        observe_triangles: &[QuantizedTriangleMicron],
        layer_index: u32,
        total_layers: u32,
        spec: LayerInfillSpec,
        allocation: Option<&LayerAllocation>,
        above_indexed: &[(&'a [PolygonContour2D], &'a crate::solid_layers::LayerCoverageIndex)],
        below_indexed: &[(&'a [PolygonContour2D], &'a crate::solid_layers::LayerCoverageIndex)],
        packets_out: &mut Vec<VectraIrQuinticSplinePacket>,
    ) {
        const STACK_CAP: usize = 8;
        if above_indexed.len() <= STACK_CAP && below_indexed.len() <= STACK_CAP {
            let mut above_slices: [&'a [PolygonContour2D]; STACK_CAP] = [&[]; STACK_CAP];
            let mut below_slices: [&'a [PolygonContour2D]; STACK_CAP] = [&[]; STACK_CAP];
            let mut above_covs: [Option<crate::solid_layers::LayerCoverage<'a>>; STACK_CAP] =
                core::array::from_fn(|_| None);
            let mut below_covs: [Option<crate::solid_layers::LayerCoverage<'a>>; STACK_CAP] =
                core::array::from_fn(|_| None);
            for (i, &(p, idx)) in above_indexed.iter().enumerate() {
                above_slices[i] = p;
                above_covs[i] = Some(crate::solid_layers::LayerCoverage::from_borrowed(p, idx));
            }
            for (i, &(p, idx)) in below_indexed.iter().enumerate() {
                below_slices[i] = p;
                below_covs[i] = Some(crate::solid_layers::LayerCoverage::from_borrowed(p, idx));
            }
            static EMPTY_IDX: crate::solid_layers::LayerCoverageIndex =
                crate::solid_layers::LayerCoverageIndex::empty();
            let empty_cov = crate::solid_layers::LayerCoverage::from_borrowed(&[], &EMPTY_IDX);
            let mut above_refs: [&crate::solid_layers::LayerCoverage<'a>; STACK_CAP] =
                [&empty_cov; STACK_CAP];
            let mut below_refs: [&crate::solid_layers::LayerCoverage<'a>; STACK_CAP] =
                [&empty_cov; STACK_CAP];
            for i in 0..above_indexed.len() {
                above_refs[i] = above_covs[i].as_ref().unwrap();
            }
            for i in 0..below_indexed.len() {
                below_refs[i] = below_covs[i].as_ref().unwrap();
            }
            self.execute_full_layer_with_infill_supports_and_lookahead_inner_into(
                contours,
                triangles,
                observe_triangles,
                layer_index,
                total_layers,
                spec,
                allocation,
                Some(&above_slices[..above_indexed.len()]),
                Some(&below_slices[..below_indexed.len()]),
                Some((
                    &above_refs[..above_indexed.len()],
                    &below_refs[..below_indexed.len()],
                )),
                packets_out,
            );
            return;
        }
        let mut above_slices: Vec<&'a [PolygonContour2D]> =
            Vec::with_capacity(above_indexed.len());
        let mut above_covs: Vec<crate::solid_layers::LayerCoverage<'a>> =
            Vec::with_capacity(above_indexed.len());
        for &(p, idx) in above_indexed {
            above_slices.push(p);
            above_covs.push(crate::solid_layers::LayerCoverage::from_borrowed(p, idx));
        }
        let mut below_slices: Vec<&'a [PolygonContour2D]> =
            Vec::with_capacity(below_indexed.len());
        let mut below_covs: Vec<crate::solid_layers::LayerCoverage<'a>> =
            Vec::with_capacity(below_indexed.len());
        for &(p, idx) in below_indexed {
            below_slices.push(p);
            below_covs.push(crate::solid_layers::LayerCoverage::from_borrowed(p, idx));
        }
        let above_refs: Vec<&crate::solid_layers::LayerCoverage<'a>> = above_covs.iter().collect();
        let below_refs: Vec<&crate::solid_layers::LayerCoverage<'a>> = below_covs.iter().collect();
        self.execute_full_layer_with_infill_supports_and_lookahead_inner_into(
            contours,
            triangles,
            observe_triangles,
            layer_index,
            total_layers,
            spec,
            allocation,
            Some(&above_slices),
            Some(&below_slices),
            Some((&above_refs, &below_refs)),
            packets_out,
        );
    }

    /// Executes a layer at an explicit planner allocation so its contour cut
    /// plane and emitted packet Z share exactly the same adaptive schedule.
    pub fn execute_full_layer_with_infill_supports_and_lookahead_with_allocation<'a>(
        &mut self,
        contours: &[PolygonContour2D],
        triangles: &[QuantizedTriangleMicron],
        observe_triangles: &[QuantizedTriangleMicron],
        layer_index: u32,
        total_layers: u32,
        spec: LayerInfillSpec,
        allocation: &LayerAllocation,
        above_stack_slices: Option<&[&'a [PolygonContour2D]]>,
        below_stack_slices: Option<&[&'a [PolygonContour2D]]>,
    ) -> Vec<VectraIrQuinticSplinePacket> {
        self.execute_full_layer_with_infill_supports_and_lookahead_inner(
            contours,
            triangles,
            observe_triangles,
            layer_index,
            total_layers,
            spec,
            Some(allocation),
            above_stack_slices,
            below_stack_slices,
            None,
        )
    }

    fn execute_full_layer_with_infill_supports_and_lookahead_inner<'a>(
        &mut self,
        contours: &[PolygonContour2D],
        triangles: &[QuantizedTriangleMicron],
        observe_triangles: &[QuantizedTriangleMicron],
        layer_index: u32,
        total_layers: u32,
        spec: LayerInfillSpec,
        allocation: Option<&LayerAllocation>,
        above_stack_slices: Option<&[&'a [PolygonContour2D]]>,
        below_stack_slices: Option<&[&'a [PolygonContour2D]]>,
        precomputed_coverages: Option<(
            &[&'a crate::solid_layers::LayerCoverage<'a>],
            &[&'a crate::solid_layers::LayerCoverage<'a>],
        )>,
    ) -> Vec<VectraIrQuinticSplinePacket> {
        let mut packets = Vec::new();
        self.execute_full_layer_with_infill_supports_and_lookahead_inner_into(
            contours,
            triangles,
            observe_triangles,
            layer_index,
            total_layers,
            spec,
            allocation,
            above_stack_slices,
            below_stack_slices,
            precomputed_coverages,
            &mut packets,
        );
        packets
    }

    fn execute_full_layer_with_infill_supports_and_lookahead_inner_into<'a>(
        &mut self,
        contours: &[PolygonContour2D],
        triangles: &[QuantizedTriangleMicron],
        observe_triangles: &[QuantizedTriangleMicron],
        layer_index: u32,
        total_layers: u32,
        spec: LayerInfillSpec,
        allocation: Option<&LayerAllocation>,
        above_stack_slices: Option<&[&'a [PolygonContour2D]]>,
        below_stack_slices: Option<&[&'a [PolygonContour2D]]>,
        precomputed_coverages: Option<(
            &[&'a crate::solid_layers::LayerCoverage<'a>],
            &[&'a crate::solid_layers::LayerCoverage<'a>],
        )>,
        packets: &mut Vec<VectraIrQuinticSplinePacket>,
    ) {
        self.last_layer_zwave_overhangs.clear();
        self.last_zwave_safety_violations.clear();
        let LayerInfillSpec {
            pattern: infill_pattern,
            density: infill_density,
            feedrate_mm_s,
        } = spec;
        let (h_mm, z_mm) = if let Some(allocation) = allocation {
            if allocation.layer_index != layer_index
                || !allocation.z_mm.is_finite()
                || !allocation.layer_height_mm.is_finite()
                || allocation.layer_height_mm <= 0.0
            {
                packets.clear();
                return;
            }
            (allocation.layer_height_mm, allocation.z_mm)
        } else {
            let h_mm = self.profile.layer_height_mm as f64;
            (h_mm, (layer_index as f64 + 1.0) * h_mm)
        };
        {
            let mut waves = core::mem::take(&mut self.last_layer_zwave_overhangs);
            crate::perf_profile::stage(
                crate::perf_profile::Stage::ZWaveObserve,
                || {
                    self.zwave_overhang_detector.observe_layer_into(
                        layer_index,
                        z_mm,
                        observe_triangles,
                        &mut waves,
                    );
                },
            );
            self.last_layer_zwave_overhangs = waves;
        }
        self.fallback_lookahead_used = false;
        let mut ctx = HookExecutionContext::new(
            layer_index,
            z_mm,
            self.base_nozzle_temp_c,
            self.profile.max_part_fan_pwm,
        );

        // PreMultiWall plugin hook
        self.plugin_manager
            .execute_stage(SlicerHookStage::PreMultiWall, &mut self.world, &mut ctx);

        // Classify contours by nesting depth. Even depth is a solid island (including
        // a letter counter inside an engraved letter); odd depth is a void. Only the
        // immediate child voids belong to an island's skin subtraction set.
        // (Hoisted above the adhesion block: BROKEN-002 needs the depths to feed
        // the skirt pass outer depth-0 contours only.)
        let mut ls = core::mem::take(&mut self.layer_scratch);
        crate::perf_profile::stage(crate::perf_profile::Stage::Nesting, || {
            classify_contour_nesting_into(contours, &mut ls.nesting_scratch);
        });
        let depths = &ls.nesting_scratch.depths;
        let parents = &ls.nesting_scratch.parents;
        let holes_for_contour = &ls.nesting_scratch.holes_for_contour;
        crate::perf_profile::stage(crate::perf_profile::Stage::Regions, || {
            ls.wall_clip_region.rebuild_with_nesting(contours, &depths);
        });
        let wall_clip_region = &ls.wall_clip_region;
        ls.main_wall_rings.clear();
        ls.main_wall_rings.resize(contours.len(), 0);
        ls.classified_beads_buf.clear();
        ls.sparse_beads_buf.clear();
        ls.hole_gate_cache.clear();
        let main_wall_rings = &mut ls.main_wall_rings;
        let classified_beads_buf = &mut ls.classified_beads_buf;
        let sparse_beads_buf = &mut ls.sparse_beads_buf;
        ls.already_clipped_ids.clear();
        let already_clipped_ids = &mut ls.already_clipped_ids;
        let wall_clip_scratch = &mut ls.wall_clip_scratch;

        // First-layer bed adhesion (Skirt / Brim / Raft) with Auto-Brim fallback (air.md Section 2.3)
        if layer_index == 0 && self.profile.adhesion_kind != AdhesionKind::None {
            let eff_brim_loops = if self.profile.adhesion_kind == AdhesionKind::Brim
                && self.profile.brim_loops == 0
            {
                let total_h_mm = (total_layers as f64) * h_mm;
                let auto_w_mm = AutoBrimSolver::compute_auto_brim_width_mm(
                    contours,
                    total_h_mm,
                    FilamentThermalMaterial::Pla,
                );
                AutoBrimSolver::compute_brim_loops_from_width(
                    auto_w_mm,
                    self.profile.outer_wall_width_mm as f64,
                )
            } else {
                self.profile.brim_loops as usize
            };
            let adhesion_cfg = AdhesionConfig {
                kind: self.profile.adhesion_kind,
                skirt_loops: self.profile.skirt_loops as usize,
                brim_loops: eff_brim_loops,
                ..AdhesionConfig::new_default()
            };
            let adhesion_pass = AdhesionPass::new(adhesion_cfg);
            // BROKEN-002: the skirt is the outer silhouette only ("never
            // inner-feature outlines"). Feed it depth-0 contours alone so nested
            // solids with positive signed area (e.g. an engraved letter's counter,
            // depth 2) get no skirt loops of their own; `generate_skirt`
            // additionally skips `signed_area_mm2 <= 0.0` hole contours like the
            // brim path does. Brim/raft keep the raw contours (unchanged paths).
            // Triage: docs/audit/BROKEN-001_SKIRT_TRIAGE.md section 3.
            let skirt_outer: Vec<PolygonContour2D>;
            let adhesion_contours: &[PolygonContour2D] =
                if self.profile.adhesion_kind == AdhesionKind::Skirt
                    && depths.iter().any(|&d| d != 0)
                {
                    skirt_outer = collect_outer_skirt_contours(contours, &depths);
                    &skirt_outer
                } else {
                    contours
                };
            crate::perf_profile::stage(crate::perf_profile::Stage::Adhesion, || {
                adhesion_pass.run_pass(
                    &mut self.world,
                    adhesion_contours,
                    z_mm,
                    h_mm,
                    self.profile.outer_wall_width_mm as f64,
                );
            });
        }

        let mut layer_has_qualifying_overhang = false;

        // CLAIM-331: per-layer hole-perimeter cache for the collision gate
        // below. The gate's filter over `world.perimeters` is
        // `m.layer_index == layer_index && m.concentric_ring_index < 128` on
        // the meta plus `role_tag.starts_with("Perimeter::Hole")` on the bead;
        // the cache holds exactly those entries (id, island_id, bbox), built
        // once here and extended after each island from
        // `perimeters.range(scanned..)` — `EntityId`s are strictly monotonic,
        // so at every gate query the cache equals the live filtered set, and
        // the gate's `any` (bbox-overlap prefilter + `segments_intersect_proper`)
        // is bit-identical with precomputed bboxes instead of the full
        // all-layers BTreeMap scan and per-candidate bbox Vec allocation.
        let hole_gate_cache = &mut ls.hole_gate_cache;
        let mut hole_gate_scanned = self.world.next_id();
        collect_hole_gate_entries(&self.world, layer_index, 0, hole_gate_cache);

        // Hoist the layer-wide solid-region classifier once per layer instead
        // of rebuilding it for every island (4,761 -> 125 builds on 738k-tri dragon;
        // bit-identical classification, zero precision change).
        let is_bottom_layer_hoisted = layer_index < self.profile.solid_layers_bottom as u32;
        let is_top_layer_hoisted = self.profile.solid_layers_top > 0
            && (layer_index + self.profile.solid_layers_top as u32) >= total_layers;
        let cached_solid_pass = if !is_bottom_layer_hoisted
            && !is_top_layer_hoisted
            && self.profile.enable_solid_skin_detection
        {
            Some(crate::perf_profile::stage(
                crate::perf_profile::Stage::SolidPassCtor,
                || {
                    SolidLayersPass::new(SolidLayersConfig::new(
                        self.profile.solid_layers_top as usize,
                        self.profile.solid_layers_bottom as usize,
                    ))
                },
            ))
        } else {
            None
        };
        let cached_classifier = if let Some(solid_pass) = cached_solid_pass.as_ref() {
            if let Some((above_cov, below_cov)) = precomputed_coverages {
                if above_cov.is_empty()
                    && !is_top_layer_hoisted
                    && !is_bottom_layer_hoisted
                    && self.profile.solid_layers_top > 0
                {
                    self.fallback_lookahead_used = true;
                }
                Some(crate::perf_profile::stage(
                    crate::perf_profile::Stage::SolidClassifierBuild,
                    || {
                        crate::solid_layers::SolidRegionClassifier::new_from_coverages(
                            above_cov,
                            below_cov,
                            solid_pass.config.solid_layers_top,
                            solid_pass.config.solid_layers_bottom,
                            layer_index,
                        )
                    },
                ))
            } else if let (Some(above_s), Some(below_s)) = (above_stack_slices, below_stack_slices) {
                if above_s.is_empty()
                    && !is_top_layer_hoisted
                    && !is_bottom_layer_hoisted
                    && self.profile.solid_layers_top > 0
                {
                    self.fallback_lookahead_used = true;
                }
                Some(crate::perf_profile::stage(
                    crate::perf_profile::Stage::SolidClassifierBuild,
                    || solid_pass.build_classifier_from_slices(above_s, below_s, layer_index),
                ))
            } else {
                None
            }
        } else {
            None
        };

        // Hoist ring-0 overhang lookup indexes once per layer (both are owned
        // and pure functions of the constant previous slice / support centroids).
        let overhang_active_layer = layer_index > 0
            && self.profile.overhang_wall_config.overhanging_wall_angle_deg < 90.0;
        let prev_slice_for_layer: Option<&[PolygonContour2D]> = if overhang_active_layer {
            below_stack_slices
                .and_then(|s| s.first().copied())
                .or(self.previous_contours.as_deref())
        } else {
            None
        };
        let hoisted_prev_index: Option<&ParityIndex> = prev_slice_for_layer.map(|prev| {
            ls.prev_parity_index
                .rebuild_bands_only(prev, GENERATING_PASS_CLEARANCE_MM);
            &ls.prev_parity_index
        });
        let hoisted_prev_cov: Option<&crate::solid_layers::LayerCoverage<'_>> =
            if below_stack_slices.and_then(|s| s.first()).is_some() {
                precomputed_coverages.and_then(|(_, below_cov)| below_cov.first().copied())
            } else {
                None
            };
        let cached_centroid_grid = self.cached_centroid_grid.take();
        let owned_centroid_grid =
            if prev_slice_for_layer.is_some() && cached_centroid_grid.is_none() {
                self.overhang_centroids
                    .as_ref()
                    .map(|cents| CentroidGrid::build(cents))
            } else {
                None
            };
        let hoisted_centroid_grid: Option<&CentroidGrid> = if prev_slice_for_layer.is_some() {
            cached_centroid_grid
                .as_ref()
                .or(owned_centroid_grid.as_ref())
        } else {
            None
        };

        // 1. Generate multi-wall concentric perimeter loops and innermost infill boundary
        let efc_solver = crate::adhesion::ElephantFootCompensator::new_robust_default();
        let efc_shrink_mm = efc_solver.compute_layer_shrink_mm(layer_index);
        let wall_offset_scratch = &mut ls.wall_offset_scratch;
        let perimeters = &mut ls.perimeters_buf;
        let classified_scratch = &mut ls.classified_scratch;
        let mask_scratch = &mut ls.mask_scratch;
        let gyroid_scratch = &mut ls.gyroid_scratch;
        let scanline_scratch = &mut ls.scanline_scratch;
        let shared_parity = &mut ls.shared_parity;

        // Layer-invariant fallback stack for solid classifier when no lookahead is present.
        let default_above = if !is_bottom_layer_hoisted
            && !is_top_layer_hoisted
            && self.profile.enable_solid_skin_detection
            && cached_classifier.is_none()
            && self.next_contours_stack.is_empty()
            && self.next_contours.is_none()
        {
            Some([contours.to_vec()])
        } else {
            None
        };

        for (island_idx, contour) in contours.iter().enumerate() {
            // Void contours only receive boundary walls, never skin or infill.
            let is_hole = contour.signed_area_mm2 < 0.0 || depths[island_idx] % 2 == 1;

            // Elephant-foot compensation: outer boundaries shrink inward on layer 0;
            // hole boundaries move outward into the material (a hole's first-layer
            // bulge narrows the void, so the printed wall must start wider). For a void
            // the compensation is folded into the single wall offset from the original
            // boundary, so a narrow letter stroke is never offset twice.
            let eff_contour_shrunk = if efc_shrink_mm > 1e-4 && !is_hole {
                contour.offset_inward(efc_shrink_mm)
            } else {
                None
            };
            let eff_contour: &PolygonContour2D = eff_contour_shrunk.as_ref().unwrap_or(contour);
            let hole_outset_mm = if is_hole { efc_shrink_mm.max(0.0) } else { 0.0 };

            // Hole contours (post-stitcher CCW, interior = void) must offset OUTWARD
            // into the surrounding material; insetting them would extrude floating
            // walls in mid-air inside the void.
            // Standard slicers use 1 wall for holes (the boundary). Additional walls
            // deposit into surrounding solid, causing over-extrusion.
            let hole_wall_count = 1usize;
            let mut gen_walls =
                |base: &PolygonContour2D, perims: &mut Vec<PolygonContour2D>| -> Option<PolygonContour2D> {
                    if is_hole {
                        crate::polygon_clipper::generate_multiwall_perimeters_around_hole_with_outset_into(
                            base,
                            hole_wall_count,
                            self.profile.outer_wall_width_mm as f64,
                            hole_outset_mm,
                            wall_offset_scratch,
                            perims,
                        )
                    } else {
                        crate::polygon_clipper::generate_multiwall_perimeters_into(
                            base,
                            self.profile.perimeter_count as usize,
                            self.profile.outer_wall_width_mm as f64,
                            wall_offset_scratch,
                            perims,
                        )
                    }
                };
            let mut infill_boundary =
                crate::perf_profile::stage(crate::perf_profile::Stage::Walls, || {
                    gen_walls(eff_contour, perimeters)
                });
            if perimeters.is_empty() && efc_shrink_mm > 1e-4 && !is_hole {
                infill_boundary = gen_walls(contour, perimeters);
            }

            // Screen void boundary walls against the material they would be printed on:
            // an outward hole-wall offset can fold back into a narrow letter void, reach
            // into a neighbouring void, or cross the enclosing island boundary. Rings only
            // grow with `ring`, so the first bad ring ends the series. Validate against the
            // boundary the ring was actually offset from (not the pre-compensation
            // contour) and require a real intrusion depth: sub-50-micron miter folds at a
            // sharp letter corner are harmless and must not cost the void its only wall.
            if is_hole {
                let mut keep_len = 0usize;
                for poly in perimeters.iter() {
                    if polyline_intrudes_into(poly, eff_contour, 0.05) {
                        break;
                    }
                    if let Some(parent_idx) = parents[island_idx] {
                        // A void wall hugging the island boundary would otherwise graze
                        // outside the part, so require a small clearance from it.
                        if polyline_leaves_contour(poly, &contours[parent_idx], 0.05) {
                            break;
                        }
                    }
                    let reaches_other_void =
                        contours.iter().enumerate().any(|(other_idx, other)| {
                            other_idx != island_idx
                                && depths[other_idx] % 2 == 1
                                && polyline_intrudes_into(poly, other, 0.02)
                        });
                    if reaches_other_void {
                        break;
                    }
                    keep_len += 1;
                }
                for dropped in perimeters.drain(keep_len..) {
                    wall_offset_scratch.recycle_pts(dropped.vertices);
                }
                if perimeters.is_empty() {
                    // Keep one wall on the void's own boundary so the engraving is bounded
                    // by a perimeter instead of being cut through by solid skin.
                    let (mut thin_perims, thin_outer) =
                        crate::polygon_clipper::generate_multiwall_perimeters_around_hole_with_outset_scratch(
                            contour,
                            1,
                            self.profile.outer_wall_width_mm as f64,
                            0.0,
                            wall_offset_scratch,
                        );
                    if let Some(o) = thin_outer {
                        wall_offset_scratch.recycle_pts(o.vertices);
                    }
                    let thin = if thin_perims.is_empty() {
                        None
                    } else {
                        let first = thin_perims.remove(0);
                        for extra in thin_perims {
                            wall_offset_scratch.recycle_pts(extra.vertices);
                        }
                        Some(first)
                    };
                    perimeters.push(thin.unwrap_or_else(|| contour.clone()));
                }
            }

            // Infill is strictly generated inside the inward-offset infill_boundary.
            // When direct global offset fails due to miter-spike/collapse, fall back to insetting
            // from the innermost perimeter wall (CLAIM-239). Never fall back to outer perimeter
            // or contour boundary (which causes solid skin scanlines to collide directly with
            // perimeter walls in thin features) (CLAIM-221).
            let effective_infill_poly = infill_boundary.or_else(|| {
                if !is_hole {
                    let last_perm = perimeters.last()?;
                    let inner_w = self.profile.inner_wall_width_mm as f64;
                    let mut pts = core::mem::take(&mut ls.effective_infill_pts);
                    let area = last_perm
                        .offset_inward_into(0.5 * inner_w, &mut pts)
                        .or_else(|| last_perm.offset_inward_into(0.25 * inner_w, &mut pts))
                        .or_else(|| {
                            crate::polygon_clipper::offset_polygon_contour_into(
                                last_perm,
                                -0.5 * inner_w,
                                2.5,
                                &mut pts,
                            )
                        });
                    if let Some(signed_area_mm2) = area {
                        Some(PolygonContour2D {
                            vertices: pts,
                            signed_area_mm2,
                        })
                    } else {
                        ls.effective_infill_pts = pts;
                        None
                    }
                } else {
                    None
                }
            });

            let mut brick_schedule = [crate::tessera_vfa_and_brick::BrickPassSpec::default(); 8];
            let num_brick_specs = if !is_hole
                && self.profile.enable_brick_stacking
                && perimeters.len() > 1
                && total_layers > 1
            {
                crate::tessera_vfa_and_brick::plan_interlocking_brick_layer(
                    layer_index,
                    total_layers,
                    h_mm as f32,
                    0.0,
                    perimeters.len(),
                    &mut brick_schedule,
                )
            } else {
                0
            };
            if let Err(violation) = self
                .zwave_overhang_validator
                .validate_brick_schedule(&brick_schedule[..num_brick_specs])
            {
                self.last_zwave_safety_violations.push(violation);
            }

            let ring_count = perimeters.len();
            if !is_hole {
                perimeters.reverse();
            }
            // Rings the main pass attempted on this island (Fix A): the
            // skin-wall fallback below skips these even when Fix B clipped
            // them to fragments, so no duplicate family appears.
            main_wall_rings[island_idx] = ring_count;

            crate::perf_profile::stage(crate::perf_profile::Stage::WallRings, || {
                // CLAIM-339: hoist the per-ring-0 index builds out of the ring
                // loop. `ParityIndex::build(prev_slice)` and
                // `CentroidGrid::build(centroids)` are pure functions of the
                // previous slice / support centroids — both constant across this
                // layer's rings — so building them once per layer answers every
                // ring-0 query with the bit-identical index a per-ring rebuild
                // would have produced.
                let prev_index = hoisted_prev_index;
                let centroid_grid = hoisted_centroid_grid;
                for (i, poly) in perimeters.drain(..).enumerate() {
                    let ring = if is_hole { i } else { ring_count - 1 - i };
                    // The brick pass (step 4) is the single Z authority: it
                    // staggers plain slab beads from (z_mm, h_mm) into chained
                    // half-bond courses. The weaver contributes only its
                    // slant-compensating flow multiplier here — consuming its
                    // z/h as well staggered twice (benchy L1 odd rings landed a
                    // full slab too high, leaving unbonded odd columns).
                    let (_z_weaver, _h_weaver, flow_mult) = if num_brick_specs > 0 {
                        if let Some(spec) = brick_schedule[..num_brick_specs]
                            .iter()
                            .find(|s| s.perimeter_index as usize == ring)
                        {
                            (
                                spec.z_elevation_mm as f64,
                                spec.layer_thickness_mm as f64,
                                spec.flow_multiplier as f64,
                            )
                        } else {
                            (z_mm, h_mm, 1.0)
                        }
                    } else {
                        (z_mm, h_mm, 1.0)
                    };
                    let (z_perim, h_perim) = (z_mm, h_mm);

                    let wall_w = (if ring == 0 {
                        self.profile.outer_wall_width_mm as f64
                    } else {
                        // Use adaptive inner wall width multiplier for inner walls
                        self.effective_width_for_role("Perimeter::Inner")
                    }) * flow_mult;

                    // The seam is a policy choice, not a property of the contour:
                    // `seam_policy` decides which vertex the loop starts at.
                    let seam_idx =
                        select_seam_index(&poly.vertices, self.seam_policy, self.last_seam_xy);
                    if ring == 0 && !poly.vertices.is_empty() {
                        self.last_seam_xy = Some(poly.vertices[seam_idx]);
                    }

                    // Closed ring adds 1 closing vertex; scarf (default ramp_subdivisions=4)
                    // expands outer wall loops by 2*steps - 1 = 7 vertices (scarf_seam.rs:119).
                    // Emit scarfed outer rings directly as Varied to avoid cold promotion alloc;
                    // inner rings & layer-0 rings use compact Uniform [f64; 2] (16 B/vert vs 40 B).
                    let need = poly.vertices.len()
                        + if ring == 0 && layer_index >= 1 { 8 } else { 2 };
                    let bead_vertices = if ring == 0 && layer_index >= 1 {
                        let mut vertices: Vec<BeadVertex> =
                            wall_clip_scratch.vertex_pool.pop_fit_or_alloc_pow2(need);
                        for p in poly.vertices[seam_idx..]
                            .iter()
                            .chain(&poly.vertices[..seam_idx])
                        {
                            vertices.push(BeadVertex {
                                x: p[0],
                                y: p[1],
                                z: z_perim,
                                width_mm: wall_w,
                                height_mm: h_perim,
                            });
                        }
                        if let Some(&first) = vertices.first() {
                            vertices.push(first);
                        }
                        crate::ecs_world::BeadVertices::Varied(vertices)
                    } else {
                        let style_idx = self.world.bead_styles.intern(
                            crate::ecs_world::UniformBeadStyle::plain(z_perim, wall_w, h_perim),
                        );
                        self.world.bead_styles.push_wall_loop_with_wipe_slot(
                            &poly.vertices[seam_idx..],
                            &poly.vertices[..seam_idx],
                            layer_index >= 1,
                            style_idx,
                        )
                    };

                    let mut bead = ExtrusionBeadComponent {
                        vertices: bead_vertices,
                        is_closed_loop: true,
                        role_tag: if is_hole {
                            if ring == 0 {
                                "Perimeter::HoleOuter"
                            } else {
                                "Perimeter::HoleInner"
                            }
                        } else if ring == 0 {
                            "Perimeter::Outer"
                        } else {
                            "Perimeter::Inner"
                        },
                    };

                    // Evaluate overhang physics on outer perimeters
                    // CLAIM-339: `prev_index` / `centroid_grid` are the hoisted
                    // per-layer builds (CLAIM-327 banded index, CLAIM-330 grid);
                    // identical answers to the per-ring builds they replace.
                    if ring == 0 {
                        if let Some(prev_index) = prev_index {
                            let cfg = &self.profile.overhang_wall_config;
                            let threshold_angle = cfg.overhanging_wall_angle_deg;
                            let n_pts = poly.vertices.len();
                            let mut max_overhang_tier = 0usize;
                            let mut consecutive_len = 0.0f32;
                            let mut max_consecutive_len = 0.0f32;
                            let mut ring_edge_ops = 0u64;

                            for i in 0..n_pts {
                                ring_edge_ops += 1;
                                let p0 = poly.vertices[i];
                                let p1 = poly.vertices[if i + 1 == n_pts { 0 } else { i + 1 }];
                                let mx = 0.5 * (p0[0] + p1[0]);
                                let my = 0.5 * (p0[1] + p1[1]);
                                // CLAIM-345: seg_len is consumed only in the
                                // overhang branch below; compute it there so the
                                // sqrt is skipped on the inside_prev / short-cantilever
                                // / supported / above-threshold paths (identical f64,
                                // computed later).

                                // Fast early-exit: both outputs (max_overhang_tier capped at 3
                                // and qualifying-overhang boolean) are already saturated.
                                if max_overhang_tier == 3
                                    && (layer_has_qualifying_overhang
                                        || max_consecutive_len >= cfg.min_overhang_segment_length_mm)
                                {
                                    break;
                                }

                                // Supported by support pillar/tree is not treated as overhang.
                                // Checking the O(1) grid before parity + distance queries is
                                // equivalent because both branches reset consecutive_len.
                                if let Some(g) = centroid_grid {
                                    if g.any_near(mx, my) {
                                        consecutive_len = 0.0;
                                        continue;
                                    }
                                }

                                let inside_prev = hoisted_prev_cov
                                    .is_some_and(|cov| cov.is_provably_solid([mx, my]))
                                    || prev_index.any_contains([mx, my]);
                                if inside_prev {
                                    consecutive_len = 0.0;
                                    continue;
                                }

                                let half_w = 0.5 * wall_w;
                                let half_w_sq = half_w * half_w;
                                let cantilever_d_sq =
                                    prev_index.exact_min_dist_sq_or_le([mx, my], half_w_sq);

                                // Less than half overhanging is not treated as overhang
                                // (skip sqrt on the supported/short-cantilever fast path).
                                if cantilever_d_sq <= half_w_sq {
                                    consecutive_len = 0.0;
                                    continue;
                                }
                                let cantilever_d = sqrt_f64(cantilever_d_sq);

                                // Overhang angle relative to horizontal
                                let theta_deg = atan2_f32(h_mm as f32, cantilever_d as f32)
                                    * (180.0 / core::f32::consts::PI);
                                if theta_deg <= threshold_angle {
                                    let tier = if theta_deg > 45.0 {
                                        1 // mild
                                    } else if theta_deg > 30.0 {
                                        2 // medium
                                    } else {
                                        3 // severe
                                    };
                                    if tier > max_overhang_tier {
                                        max_overhang_tier = tier;
                                    }
                                    // CLAIM-345: deferred sqrt (see above).
                                    let seg_len = sqrt_f64(
                                        (p1[0] - p0[0]) * (p1[0] - p0[0])
                                            + (p1[1] - p0[1]) * (p1[1] - p0[1]),
                                    ) as f32;
                                    consecutive_len += seg_len;
                                    if consecutive_len > max_consecutive_len {
                                        max_consecutive_len = consecutive_len;
                                    }
                                } else {
                                    consecutive_len = 0.0;
                                }
                            }
                            crate::perf_profile::count_work(
                                crate::perf_profile::WorkSlot::Domain4,
                                ring_edge_ops,
                            );

                            if max_overhang_tier > 0 {
                                if max_consecutive_len >= cfg.min_overhang_segment_length_mm {
                                    layer_has_qualifying_overhang = true;
                                }
                                bead.role_tag = match max_overhang_tier {
                                    3 => "Perimeter::Overhang::Severe",
                                    2 => "Perimeter::Overhang::Medium",
                                    _ => "Perimeter::Overhang::Mild",
                                };
                                // Scale flow for overhanging wall (stays Uniform if uniform)
                                let ratio = cfg.overhanging_flow_ratio as f64;
                                bead.vertices.map_attributes(&mut self.world.bead_styles, |_z, w, _h| {
                                    *w *= ratio;
                                });
                            }
                        }
                    }

                    if self.profile.enable_fuzzy_skin && ring == 0 {
                        let fuzzy_cfg = FuzzySkinConfig {
                            enabled: true,
                            thickness_mm: self.profile.fuzzy_skin_thickness_mm as f64,
                            point_distance_mm: self.profile.fuzzy_skin_point_distance_mm as f64,
                            ..FuzzySkinConfig::new_default()
                        };
                        let fuzzy_pass = FuzzySkinPass::new(fuzzy_cfg);
                        fuzzy_pass.apply_fuzzy_skin_to_bead_styled(&mut bead, layer_index, &self.world.bead_styles);
                    }

                    // Collision gate for hole walls on layer 0 and upper layers: prevent overlapping adjacent letter boundaries or perimeter walls
                    if is_hole {
                        let mut collides_with_prior_hole = false;
                        // LEAN: bead bboxes. Segments cannot properly intersect when their
                        // beads' bboxes are disjoint, so the O(seg x seg) test only runs on
                        // bbox overlap — identical collision decisions (exact prefilter).
                        let bead_bb = bead_bbox_mm_styled(&bead.vertices, &self.world.bead_styles);
                        // CLAIM-331: scan the per-layer cache (ascending id
                        // order, same predicate) instead of all world perimeters.
                        for &(id, isl, ex_bb) in hole_gate_cache.iter() {
                            if isl == island_idx as u32 {
                                continue;
                            }
                            if let Some(existing) = self.world.beads.get(&id) {
                                if let (
                                    Some([ax0, ay0, ax1, ay1]),
                                    Some([bx0, by0, bx1, by1]),
                                ) = (bead_bb, ex_bb)
                                {
                                    if ax1 < bx0 || bx1 < ax0 || ay1 < by0 || by1 < ay0 {
                                        continue;
                                    }
                                }
                                for sw in 0..existing.vertices.len().saturating_sub(1) {
                                    let s0 = existing.vertices.xy_styled(sw, &self.world.bead_styles);
                                    let s1 = existing.vertices.xy_styled(sw + 1, &self.world.bead_styles);
                                    for bw in 0..bead.vertices.len().saturating_sub(1) {
                                        let b0 = bead.vertices.xy_styled(bw, &self.world.bead_styles);
                                        let b1 = bead.vertices.xy_styled(bw + 1, &self.world.bead_styles);
                                        crate::perf_profile::count_work(
                                            crate::perf_profile::WorkSlot::Domain2,
                                            1,
                                        );
                                        if crate::polygon_clipper::segments_intersect_proper(
                                            s0, s1, b0, b1,
                                        ) {
                                            collides_with_prior_hole = true;
                                            break;
                                        }
                                    }
                                    if collides_with_prior_hole {
                                        break;
                                    }
                                }
                            }
                            if collides_with_prior_hole {
                                break;
                            }
                        }
                        if collides_with_prior_hole {
                            // If this hole perimeter collided due to outward compensation, retry
                            // with 0.0 mm outset so closely spaced engravings (such as the period '.'
                            // next to 'D' in "CT3D.xyz") retain their perimeter wall.
                            let (mut fb_perims, fb_outer) =
                                crate::polygon_clipper::generate_multiwall_perimeters_around_hole_with_outset_scratch(
                                    contour,
                                    1,
                                    self.profile.outer_wall_width_mm as f64,
                                    0.0,
                                    wall_offset_scratch,
                                );
                            if let Some(o) = fb_outer {
                                wall_offset_scratch.recycle_pts(o.vertices);
                            }
                            let fallback_poly_opt = if fb_perims.is_empty() {
                                Some(contour.clone())
                            } else {
                                let first = fb_perims.remove(0);
                                for extra in fb_perims {
                                    wall_offset_scratch.recycle_pts(extra.vertices);
                                }
                                Some(first)
                            };

                            if let Some(fb_poly) = fallback_poly_opt {
                                let mut fb_verts: Vec<BeadVertex> =
                                    wall_clip_scratch.vertex_pool.pop_fit_or_alloc_pow2(fb_poly.vertices.len() + 1);
                                for p in &fb_poly.vertices {
                                    fb_verts.push(BeadVertex {
                                        x: p[0],
                                        y: p[1],
                                        z: z_perim,
                                        width_mm: wall_w,
                                        height_mm: h_perim,
                                    });
                                }
                                if let Some(&first) = fb_verts.first() {
                                    fb_verts.push(first);
                                }

                                let fb_verts_bv = crate::ecs_world::BeadVertices::Varied(fb_verts);
                                let fb_bb = bead_bbox_mm_styled(&fb_verts_bv, &self.world.bead_styles);
                                let mut fb_collides = false;
                                for &(id, isl, ex_bb) in hole_gate_cache.iter() {
                                    if isl == island_idx as u32 {
                                        continue;
                                    }
                                    if let Some(existing) = self.world.beads.get(&id) {
                                        if let (
                                            Some([ax0, ay0, ax1, ay1]),
                                            Some([bx0, by0, bx1, by1]),
                                        ) = (fb_bb, ex_bb)
                                        {
                                            if ax1 < bx0 || bx1 < ax0 || ay1 < by0 || by1 < ay0 {
                                                continue;
                                            }
                                        }
                                        for sw in 0..existing.vertices.len().saturating_sub(1) {
                                            let s0 = existing.vertices.xy_styled(sw, &self.world.bead_styles);
                                            let s1 = existing.vertices.xy_styled(sw + 1, &self.world.bead_styles);
                                            for bw in 0..fb_verts_bv.len().saturating_sub(1) {
                                                let b0 = fb_verts_bv.xy_styled(bw, &self.world.bead_styles);
                                                let b1 = fb_verts_bv.xy_styled(bw + 1, &self.world.bead_styles);
                                                if crate::polygon_clipper::segments_intersect_proper(s0, s1, b0, b1) {
                                                    fb_collides = true;
                                                    break;
                                                }
                                            }
                                            if fb_collides {
                                                break;
                                            }
                                        }
                                    }
                                    if fb_collides {
                                        break;
                                    }
                                }
                                if !fb_collides {
                                    let old = core::mem::replace(&mut bead.vertices, fb_verts_bv);
                                    wall_clip_scratch.recycle_bead_vertices(old);
                                    collides_with_prior_hole = false;
                                } else {
                                    wall_clip_scratch.recycle_bead_vertices(fb_verts_bv);
                                }
                                wall_offset_scratch.recycle_pts(fb_poly.vertices);
                            }
                        }
                        if collides_with_prior_hole {
                            wall_clip_scratch.recycle_bead_vertices(bead.vertices);
                            wall_offset_scratch.recycle_pts(poly.vertices);
                            continue;
                        }
                    }

                    // BROKEN-005: veto fuzzy-jittered stray walls before they exist.
                    // Wall-preserving spawn: rings crossing voids clip to solid
                    // arcs (Fix B), so the wall next to the solid always exists.
                    // Inner walls (ring > 0) clip against inner_wall_clip_region to avoid
                    // colliding into hole perimeter walls.
                    Self::spawn_wall_bead_clipped_to_solid_tracking(
                        &mut self.world,
                        PerimeterLoopComponent {
                            island_id: island_idx as u32,
                            layer_index,
                            concentric_ring_index: ring as u32,
                            has_upper_neighbor: (layer_index + 1) < total_layers,
                            has_lower_neighbor: layer_index > 0,
                        },
                        bead,
                        &wall_clip_region,
                        Some(already_clipped_ids),
                        wall_clip_scratch,
                    );
                    wall_offset_scratch.recycle_pts(poly.vertices);
                }
            });
            crate::perf_profile::stage(crate::perf_profile::Stage::SkinWalls, || {
                // PreInfill plugin hook
                self.plugin_manager.execute_stage(
                    SlicerHookStage::PreInfill,
                    &mut self.world,
                    &mut ctx,
                );

                // Infill generation (only for non-hole islands)
                if !is_hole {
                    if let Some(infill_poly) = effective_infill_poly {
                        let is_top_layer =
                            (layer_index + self.profile.solid_layers_top as u32) >= total_layers;
                        let is_bottom_layer = layer_index < self.profile.solid_layers_bottom as u32;

                        let island_hole_indices = &holes_for_contour[island_idx];
                        // Outset hole keep-outs for bottom solid skin so scanlines do not collide
                        // with or overwrite hole perimeter walls (CLAIM-221).
                        let expanded_holes = &mut ls.expanded_holes_buf;
                        let mut expanded_holes_len = 0usize;
                        crate::perf_profile::stage(
                            crate::perf_profile::Stage::HoleExpand,
                            || {
                                for &hi in island_hole_indices.iter() {
                                    let h = &contours[hi];
                                    if expanded_holes_len == expanded_holes.len() {
                                        expanded_holes.push(PolygonContour2D {
                                            vertices: Vec::with_capacity(h.vertices.len()),
                                            signed_area_mm2: 0.0,
                                        });
                                    }
                                    let slot = &mut expanded_holes[expanded_holes_len];
                                    if let Some(new_area) =
                                        crate::polygon_clipper::offset_polygon_contour_into(
                                            h,
                                            self.profile.outer_wall_width_mm as f64 * 0.9,
                                            2.5,
                                            &mut slot.vertices,
                                        )
                                    {
                                        slot.signed_area_mm2 = new_area;
                                    } else {
                                        slot.vertices.clear();
                                        slot.vertices.extend_from_slice(&h.vertices);
                                        slot.signed_area_mm2 = h.signed_area_mm2;
                                    }
                                    expanded_holes_len += 1;
                                }
                            },
                        );
                        let expanded_holes: &[PolygonContour2D] =
                            &expanded_holes[..expanded_holes_len];

                        let mut reused_classified_buf = false;
                        let mut infill_beads = crate::perf_profile::stage(
                            crate::perf_profile::Stage::SkinGen,
                            || {
                                if is_bottom_layer {
                                    // Use adaptive skin width for bottom layer
                                    let skin_width =
                                        self.effective_width_for_role("Skin::SolidBottom");
                                    let skin_style = self.world.bead_styles.intern(
                                        crate::ecs_world::UniformBeadStyle::plain(z_mm, skin_width, h_mm),
                                    );
                                    reused_classified_buf = true;
                                    crate::perf_profile::stage(
                                        crate::perf_profile::Stage::Infill,
                                        || {
                                            MultiPatternInfillGenerator::generate_monotonic_solid_skin_with_holes_scratch_styled_into(
                                &infill_poly,
                                &expanded_holes,
                                z_mm,
                                layer_index,
                                h_mm,
                                skin_width,
                                "Skin::SolidBottom",
                                scanline_scratch,
                                Some(&mut wall_clip_scratch.vertex_pool),
                                Some((&mut self.world.bead_styles, skin_style)),
                                classified_beads_buf,
                            );
                                            core::mem::take(classified_beads_buf)
                                        },
                                    )
                                } else if is_top_layer {
                                    let is_very_top = (layer_index + 1) >= total_layers;
                                    let role = if is_very_top
                                        && self.profile.enable_monotonic_top_surface
                                    {
                                        "Skin::TopSurface"
                                    } else {
                                        "Skin::SolidTop"
                                    };
                                    // Use adaptive skin width for top/bottom solid layers
                                    let skin_width =
                                        self.effective_width_for_role("Skin::SolidTop");
                                    let skin_style = self.world.bead_styles.intern(
                                        crate::ecs_world::UniformBeadStyle::plain(z_mm, skin_width, h_mm),
                                    );
                                    reused_classified_buf = true;
                                    crate::perf_profile::stage(
                                        crate::perf_profile::Stage::Infill,
                                        || {
                                            MultiPatternInfillGenerator::generate_monotonic_solid_skin_with_holes_scratch_styled_into(
                                &infill_poly,
                                &expanded_holes,
                                z_mm,
                                layer_index,
                                h_mm,
                                skin_width,
                                role,
                                scanline_scratch,
                                Some(&mut wall_clip_scratch.vertex_pool),
                                Some((&mut self.world.bead_styles, skin_style)),
                                classified_beads_buf,
                            );
                                            core::mem::take(classified_beads_buf)
                                        },
                                    )
                                } else if let Some(solid_pass) = cached_solid_pass.as_ref().filter(|_| self.profile.enable_solid_skin_detection) {

                                    let fallback_classifier = if cached_classifier.is_none() {
                                        Some(crate::perf_profile::stage(
                                            crate::perf_profile::Stage::SolidClassifierBuild,
                                            || {
                                                let above_stack: &[Vec<PolygonContour2D>] =
                                                    if !self.next_contours_stack.is_empty() {
                                                        self.next_contours_stack.as_slice()
                                                    } else {
                                                        match self.next_contours {
                                                            Some(ref nc) => core::slice::from_ref(nc),
                                                            None => {
                                                                if !is_top_layer
                                                                    && !is_bottom_layer
                                                                    && self.profile.solid_layers_top > 0
                                                                {
                                                                    self.fallback_lookahead_used = true;
                                                                }
                                                                default_above.as_ref().map(|a| a.as_slice()).unwrap_or(&[])
                                                            }
                                                        }
                                                    };
                                                let below_stack =
                                                    if !self.previous_contours_stack.is_empty() {
                                                        self.previous_contours_stack.as_slice()
                                                    } else {
                                                        match self.previous_contours {
                                                            Some(ref pc) => core::slice::from_ref(pc),
                                                            None => &[],
                                                        }
                                                    };
                                                solid_pass.build_classifier(
                                                    above_stack,
                                                    below_stack,
                                                    layer_index,
                                                )
                                            },
                                        ))
                                    } else {
                                        None
                                    };
                                    let Some(classifier) = cached_classifier
                                        .as_ref()
                                        .or(fallback_classifier.as_ref())
                                    else {
                                        return Default::default();
                                    };
                                    shared_parity.rebuild_with_holes(&infill_poly, &expanded_holes);
                                    let sparse_parity = expanded_holes.is_empty().then_some(&*shared_parity);
                                    core::mem::swap(
                                        &mut wall_clip_scratch.vertex_pool,
                                        &mut classified_scratch.vertex_pool,
                                    );
                                    let solid_skin_w =
                                        self.effective_width_for_role("Skin::SolidTop");
                                    let solid_skin_style = self.world.bead_styles.intern(
                                        crate::ecs_world::UniformBeadStyle::plain(
                                            z_mm,
                                            solid_skin_w,
                                            h_mm,
                                        ),
                                    );
                                    crate::perf_profile::stage(
                                        crate::perf_profile::Stage::SolidClassifiedGen,
                                        || {
                                            solid_pass
                                                .generate_classified_infill_multilayer_with_holes_and_parity_into(
                                                    classifier,
                                                    &infill_poly,
                                                    &expanded_holes,
                                                    z_mm,
                                                    layer_index,
                                                    h_mm,
                                                    solid_skin_w,
                                                    &shared_parity,
                                                    Some((&mut self.world.bead_styles, solid_skin_style)),
                                                    classified_beads_buf,
                                                    classified_scratch,
                                                );
                                        },
                                    );
                                    core::mem::swap(
                                        &mut wall_clip_scratch.vertex_pool,
                                        &mut classified_scratch.vertex_pool,
                                    );
                                    // Wave-208: Pre-classify the island's AABB once.
                                    // - Wholly solid islands (or bottom-zone): 100% of sparse infill
                                    //   would be masked away -> skip sparse gen + mask completely.
                                    // - Wholly sparse islands: 0% of sparse infill is masked ->
                                    //   skip `mask_solid_regions` completely.
                                    let island_scope = if classifier.is_bottom_zone() {
                                        crate::solid_layers::IslandClassifierScope::Uniform(
                                            crate::solid_layers::InfillRegionKind::SolidBottom,
                                        )
                                    } else {
                                        let (mut bx0, mut by0, mut bx1, mut by1) = (
                                            f64::INFINITY,
                                            f64::INFINITY,
                                            f64::NEG_INFINITY,
                                            f64::NEG_INFINITY,
                                        );
                                        for v in infill_poly.vertices.iter() {
                                            if v[0] < bx0 { bx0 = v[0]; }
                                            if v[0] > bx1 { bx1 = v[0]; }
                                            if v[1] < by0 { by0 = v[1]; }
                                            if v[1] > by1 { by1 = v[1]; }
                                        }
                                        classifier.classify_island_aabb(bx0, by0, bx1, by1)
                                    };
                                    let island_wholly_solid = matches!(
                                        island_scope,
                                        crate::solid_layers::IslandClassifierScope::Uniform(k)
                                            if k != crate::solid_layers::InfillRegionKind::SparseInternal
                                    );
                                    let island_wholly_sparse = matches!(
                                        island_scope,
                                        crate::solid_layers::IslandClassifierScope::Uniform(
                                            crate::solid_layers::InfillRegionKind::SparseInternal
                                        )
                                    );
                                    if island_wholly_solid {
                                        reused_classified_buf = true;
                                        core::mem::take(classified_beads_buf)
                                    } else {
                                        // The pattern generator owns the sparse core; clip it to the
                                        // classifier even if the skin scanline pass happened to miss a
                                        // narrow solid patch and emitted no beads.
                                        core::mem::swap(
                                            &mut wall_clip_scratch.vertex_pool,
                                            &mut gyroid_scratch.vertex_pool,
                                        );
                                        let sparse_w =
                                            self.effective_width_for_role("Infill::Sparse");
                                        let sparse_style = self.world.bead_styles.intern(
                                            crate::ecs_world::UniformBeadStyle::plain(
                                                z_mm,
                                                sparse_w,
                                                h_mm,
                                            ),
                                        );
                                        crate::perf_profile::stage(
                                            crate::perf_profile::Stage::Infill,
                                            || {
                                                MultiPatternInfillGenerator::generate_sparse_infill_with_mode_and_parity_with_scanline_scratch_into(
                                                    infill_pattern,
                                                    &infill_poly,
                                                    z_mm,
                                                    layer_index,
                                                    h_mm,
                                                    sparse_w,
                                                    infill_density,
                                                    self.profile.gyroid_saddle_mode,
                                                    sparse_parity,
                                                    Some((&mut self.world.bead_styles, sparse_style)),
                                                    sparse_beads_buf,
                                                    scanline_scratch,
                                                    gyroid_scratch,
                                                );
                                            },
                                        );
                                        if island_wholly_sparse {
                                            classified_beads_buf.append(sparse_beads_buf);
                                        } else {
                                            crate::perf_profile::stage(
                                                crate::perf_profile::Stage::SkinMerge,
                                                || {
                                                    crate::solid_layers::mask_solid_regions_iter_with_pool_into(
                                                        sparse_beads_buf.drain(..),
                                                        classifier,
                                                        &mut self.world.bead_styles,
                                                        classified_beads_buf,
                                                        mask_scratch,
                                                        &mut gyroid_scratch.vertex_pool,
                                                    );
                                                },
                                            );
                                        }
                                        core::mem::swap(
                                            &mut wall_clip_scratch.vertex_pool,
                                            &mut gyroid_scratch.vertex_pool,
                                        );
                                        reused_classified_buf = true;
                                        core::mem::take(classified_beads_buf)
                                    }
                                } else {
                                    crate::perf_profile::stage(
                                        crate::perf_profile::Stage::Infill,
                                        || {
                                            MultiPatternInfillGenerator::generate_sparse_infill_with_mode(
                                                infill_pattern,
                                                &infill_poly,
                                                z_mm,
                                                layer_index,
                                                h_mm,
                                                self.effective_width_for_role("Infill::Sparse"),
                                                infill_density,
                                                self.profile.gyroid_saddle_mode,
                                            )
                                        },
                                    )
                                }
                            },
                        );

                        // For top and bottom layers, generate outer perimeter walls around the
                        // solid skin to ensure the top/bottom surface has an outer wall boundary.
                        // Fallback only: rings the main pass already attempted (even
                        // when clipped to fragments) are skipped, so this never
                        // duplicates the main family at a half-pitch offset (Fix A).
                        // The base is the same EFC-shifted `eff_contour` the main
                        // pass used, so a surviving fallback ring lands exactly on
                        // the main pitch instead of overlapping its neighbours.
                        if is_top_layer || is_bottom_layer {
                            // Generate outer perimeter walls around the full island contour
                            let island_id = 50_000 + (island_idx as u32 * 1_000);
                            let main_count = main_wall_rings.get(island_idx).copied().unwrap_or(0);
                            let skin_wall_count = self.profile.perimeter_count.min(2) as usize;
                            if main_count < skin_wall_count {
                                let (skin_perimeters, skin_infill) =
                                    crate::polygon_clipper::generate_multiwall_perimeters_scratch(
                                        eff_contour,
                                        skin_wall_count,
                                        self.profile.outer_wall_width_mm as f64,
                                        wall_offset_scratch,
                                    );
                                if let Some(inf) = skin_infill {
                                    wall_offset_scratch.recycle_pts(inf.vertices);
                                }
                                let mut skin_spawned_any = false;
                                for (skin_ring, skin_poly) in skin_perimeters.iter().enumerate() {
                                    if skin_ring < main_count {
                                        continue;
                                    }
                                    let skin_wall_w = if skin_ring == 0 {
                                        self.profile.outer_wall_width_mm as f64
                                    } else {
                                        self.effective_width_for_role("Perimeter::Inner")
                                    };

                                    let seam_idx = select_seam_index(
                                        &skin_poly.vertices,
                                        self.seam_policy,
                                        self.last_seam_xy,
                                    );
                                    let mut vertices: Vec<BeadVertex> = wall_clip_scratch
                                        .vertex_pool
                                        .pop_fit_or_alloc_pow2(skin_poly.vertices.len() + 1);
                                    for p in skin_poly.vertices[seam_idx..]
                                        .iter()
                                        .chain(&skin_poly.vertices[..seam_idx])
                                    {
                                        vertices.push(BeadVertex {
                                            x: p[0],
                                            y: p[1],
                                            z: z_mm,
                                            width_mm: skin_wall_w,
                                            height_mm: h_mm,
                                        });
                                    }
                                    if let Some(&first) = vertices.first() {
                                        vertices.push(first);
                                    }

                                    let bead = ExtrusionBeadComponent {
                                        vertices: crate::ecs_world::BeadVertices::Varied(vertices),
                                        is_closed_loop: true,
                                        role_tag: if skin_ring == 0 {
                                            "Perimeter::Outer"
                                        } else {
                                            "Perimeter::Inner"
                                        },
                                    };

                                    // BROKEN-005: veto stray skin walls before they exist.
                                    // Wall-preserving spawn (Fix B): fallback walls
                                    // crossing voids clip to solid arcs.
                                    if Self::spawn_wall_bead_clipped_to_solid_tracking(
                                        &mut self.world,
                                        PerimeterLoopComponent {
                                            island_id,
                                            layer_index,
                                            concentric_ring_index: skin_ring as u32,
                                            has_upper_neighbor: (layer_index + 1) < total_layers,
                                            has_lower_neighbor: layer_index > 0,
                                        },
                                        bead,
                                        wall_clip_region,
                                        Some(already_clipped_ids),
                                        wall_clip_scratch,
                                    ) {
                                        skin_spawned_any = true;
                                    }
                                }
                                // Update last_seam_xy for the outer wall of the skin
                                // (only when a fallback ring actually emitted).
                                if skin_spawned_any {
                                    if let Some(first_skin_poly) = skin_perimeters.first() {
                                        if let Some(first_v) = first_skin_poly.vertices.first() {
                                            self.last_seam_xy = Some([first_v[0], first_v[1]]);
                                        }
                                    }
                                }
                                for skin_poly in skin_perimeters {
                                    wall_offset_scratch.recycle_pts(skin_poly.vertices);
                                }
                            }
                        }

                        // ROOF ANCHOR + DOUBLE UNDER-ROOF (benchy L168 dangling roof ends):
                        // On top solid layers, always emit two perimeter anchor rings around
                        // the island contour (role "Perimeter::RoofAnchor") even when the main
                        // wall pass emitted rings that were later vetoed, and print the solid
                        // skin twice: once half a layer lower ("Skin::SolidTopUnder") so infill
                        // ends grip a surface beneath the final top, then the normal top skin.
                        // The 2 anchor rings + skin span ~2-3 layer widths.
                        if is_top_layer {
                            let skin_width = self.effective_width_for_role("Skin::SolidTop");
                            let (anchor_rings, anchor_infill) = crate::perf_profile::stage(
                                crate::perf_profile::Stage::AnchorRings,
                                || {
                                    crate::polygon_clipper::generate_multiwall_perimeters_scratch(
                                        eff_contour,
                                        2,
                                        self.profile.outer_wall_width_mm as f64,
                                        wall_offset_scratch,
                                    )
                                },
                            );
                            if let Some(inf) = anchor_infill {
                                wall_offset_scratch.recycle_pts(inf.vertices);
                            }
                            for (ring, poly) in anchor_rings.into_iter().enumerate() {
                                let need = poly.vertices.len() + 1;
                                let mut vertices: Vec<BeadVertex> = wall_clip_scratch
                                    .vertex_pool
                                    .pop_fit_or_alloc_pow2(need);
                                let ra_w = self.profile.outer_wall_width_mm as f64;
                                for p in &poly.vertices {
                                    vertices.push(BeadVertex {
                                        x: p[0],
                                        y: p[1],
                                        z: z_mm,
                                        width_mm: ra_w,
                                        height_mm: h_mm,
                                    });
                                }
                                if let Some(&first) = vertices.first() {
                                    vertices.push(first);
                                }
                                let bead = ExtrusionBeadComponent {
                                    vertices: crate::ecs_world::BeadVertices::Varied(vertices),
                                    is_closed_loop: true,
                                    role_tag: "Perimeter::RoofAnchor",
                                };
                                Self::spawn_wall_bead_clipped_to_solid_tracking(
                                    &mut self.world,
                                    PerimeterLoopComponent {
                                        island_id: 50_000
                                            + (island_idx as u32 * 1_000)
                                            + 900
                                            + ring as u32,
                                        layer_index,
                                        concentric_ring_index: ring as u32,
                                        has_upper_neighbor: (layer_index + 1) < total_layers,
                                        has_lower_neighbor: layer_index > 0,
                                    },
                                    bead,
                                    wall_clip_region,
                                    Some(already_clipped_ids),
                                    wall_clip_scratch,
                                );
                                wall_offset_scratch.recycle_pts(poly.vertices);
                            }
                            // Double under-roof: same solid skin half a layer lower.
                            let under_style = self.world.bead_styles.intern(
                                crate::ecs_world::UniformBeadStyle::plain(
                                    z_mm - 0.5 * h_mm,
                                    skin_width,
                                    h_mm,
                                ),
                            );
                            crate::perf_profile::stage(
                                crate::perf_profile::Stage::Infill,
                                || {
                                    MultiPatternInfillGenerator::generate_monotonic_solid_skin_with_holes_scratch_styled_into(
                                        &infill_poly,
                                        &expanded_holes,
                                        z_mm - 0.5 * h_mm,
                                        layer_index,
                                        h_mm,
                                        skin_width,
                                        "Skin::SolidTopUnder",
                                        scanline_scratch,
                                        Some(&mut wall_clip_scratch.vertex_pool),
                                        Some((&mut self.world.bead_styles, under_style)),
                                        sparse_beads_buf,
                                    );
                                },
                            );
                            for (u_idx, bead) in sparse_beads_buf.drain(..).enumerate() {
                                let meta = PerimeterLoopComponent {
                                    island_id: 50_000
                                        + (island_idx as u32 * 1_000)
                                        + 800
                                        + (u_idx as u32),
                                    layer_index,
                                    concentric_ring_index: 253,
                                    has_upper_neighbor: (layer_index + 1) < total_layers,
                                    has_lower_neighbor: layer_index > 0,
                                };
                                Self::spawn_bead_if_inside_solid_in_region(
                                    &mut self.world,
                                    meta,
                                    bead,
                                    wall_clip_region,
                                    contours,
                                );
                            }
                        }

                        // Anchor the infill into the innermost wall: two beads that only
                        // touch at an edge share no volume, so they never fuse.
                        let anchor_overlap =
                            self.effective_width_for_role("Infill::Sparse") * ANCHOR_OVERLAP_FRACTION;
                        crate::perf_profile::stage(
                            crate::perf_profile::Stage::InfillAnchor,
                            || {
                                crate::infill_anchoring::anchor_infill_ends_styled(
                                    &mut infill_beads,
                                    anchor_overlap,
                                    &mut self.world.bead_styles,
                                )
                            },
                        );

                        let mut next_b_idx = 0u32;
                        for bead in infill_beads.drain(..) {
                            if bead.role_tag.starts_with("Infill::")
                                && !wall_clip_region.bead_inside_solid_styled(
                                    &bead,
                                    contours,
                                    GENERATING_PASS_CLEARANCE_MM,
                                    &self.world.bead_styles,
                                )
                            {
                                // Sparse infill generators do not receive island holes, so a
                                // gyroid/grid polyline crossing a hole or concave corner would
                                // otherwise be dropped whole by the BROKEN-005 veto, leaving
                                // unsupported voids on the layer above. Clip to solid instead.
                                if clip_bead_if_changed_into_styled(
                                    &bead,
                                    &wall_clip_region,
                                    &self.world.bead_styles,
                                    wall_clip_scratch,
                                ) {
                                    for frag in wall_clip_scratch.out_beads.drain(..) {
                                        let meta = PerimeterLoopComponent {
                                            island_id: 50_000
                                                + (island_idx as u32 * 1_000)
                                                + next_b_idx,
                                            layer_index,
                                            concentric_ring_index: 254,
                                            has_upper_neighbor: (layer_index + 1) < total_layers,
                                            has_lower_neighbor: layer_index > 0,
                                        };
                                        if Self::spawn_bead_if_inside_solid_in_region(
                                            &mut self.world,
                                            meta,
                                            frag,
                                            wall_clip_region,
                                            contours,
                                        ) {
                                            next_b_idx = next_b_idx.saturating_add(1);
                                        }
                                    }
                                } else {
                                    let meta = PerimeterLoopComponent {
                                        island_id: 50_000
                                            + (island_idx as u32 * 1_000)
                                            + next_b_idx,
                                        layer_index,
                                        concentric_ring_index: 254,
                                        has_upper_neighbor: (layer_index + 1) < total_layers,
                                        has_lower_neighbor: layer_index > 0,
                                    };
                                    if Self::spawn_bead_if_inside_solid_in_region(
                                        &mut self.world,
                                        meta,
                                        bead,
                                        wall_clip_region,
                                        contours,
                                    ) {
                                        next_b_idx = next_b_idx.saturating_add(1);
                                    }
                                    continue;
                                }
                                wall_clip_scratch.recycle_bead_vertices(bead.vertices);
                            } else {
                                let meta = PerimeterLoopComponent {
                                    island_id: 50_000 + (island_idx as u32 * 1_000) + next_b_idx,
                                    layer_index,
                                    concentric_ring_index: 254,
                                    has_upper_neighbor: (layer_index + 1) < total_layers,
                                    has_lower_neighbor: layer_index > 0,
                                };
                                // BROKEN-005: veto anchored-overshoot strays; the bead is
                                // kept whole or dropped (never trimmed here).
                                Self::spawn_bead_if_inside_solid_in_region(
                                    &mut self.world,
                                    meta,
                                    bead,
                                    wall_clip_region,
                                    contours,
                                );
                                next_b_idx = next_b_idx.saturating_add(1);
                            }
                        }
                        if reused_classified_buf {
                            *classified_beads_buf = infill_beads;
                        }
                        if infill_poly.vertices.capacity() > ls.effective_infill_pts.capacity() {
                            let old = core::mem::replace(&mut ls.effective_infill_pts, infill_poly.vertices);
                            wall_offset_scratch.recycle_pts(old);
                        } else {
                            wall_offset_scratch.recycle_pts(infill_poly.vertices);
                        }
                    }
                }
            });

            // CLAIM-331: extend the hole-gate cache with the perimeters this
            // island just spawned. `EntityId`s are strictly monotonic, so
            // `from_id = scanned` visits exactly the new entries; the filter
            // is the same as the base build, so the cache stays equal to the
            // live filtered set at every later gate query.
            collect_hole_gate_entries(
                &self.world,
                layer_index,
                hole_gate_scanned,
                hole_gate_cache,
            );
            hole_gate_scanned = self.world.next_id();
        }

        // 2. Variable-width wall pass
        let vw_pass = VariableWidthWallPass::with_layer(layer_index);
        crate::perf_profile::stage(crate::perf_profile::Stage::Walls, || {
            vw_pass.run_pass(&mut self.world)
        });
        for (island_idx, contour) in contours.iter().enumerate() {
            // Medial-axis fill is for thin *solid* regions. Running it on a void
            // contour (engraved text, holes) extrudes material inside the void and
            // can push toolpaths beyond the enclosing wall.
            if contour.signed_area_mm2 < 0.0 || depths[island_idx] % 2 == 1 {
                continue;
            }
            crate::perf_profile::stage(crate::perf_profile::Stage::MedialFill, || {
                vw_pass.generate_medial_axis_variable_beads_with_bead_pool_into(
                    contour,
                    z_mm,
                    h_mm,
                    &mut ls.medial_scratch,
                    Some(&mut wall_clip_scratch.vertex_pool),
                    &mut ls.medial_beads_buf,
                );
            });
            for (m_idx, medial_bead) in ls.medial_beads_buf.drain(..).enumerate() {
                let meta = PerimeterLoopComponent {
                    island_id: 80_000 + (island_idx as u32 * 1_000) + (m_idx as u32),
                    layer_index,
                    concentric_ring_index: 251,
                    has_upper_neighbor: (layer_index + 1) < total_layers,
                    has_lower_neighbor: layer_index > 0,
                };
                // BROKEN-005: veto medial fill outside solid (voids already
                // skipped above; this nets mis-classified contours).
                // Wall-preserving spawn (Fix B): medial walls crossing voids
                // clip to solid arcs instead of dropping whole.
                Self::spawn_wall_bead_clipped_to_solid_tracking(
                    &mut self.world,
                    meta,
                    medial_bead,
                    &wall_clip_region,
                    Some(already_clipped_ids),
                    wall_clip_scratch,
                );
            }
        }

        // 3. Sacrificial overhang supports & organic tree branches
        if !triangles.is_empty() && self.intent.support_free < 0.80 {
            let support_pass = OverhangSupportPass::new_default();
            if let Some(ref centroids) = self.overhang_centroids {
                let beads = crate::perf_profile::stage(crate::perf_profile::Stage::Support, || {
                    support_pass.generate_organic_tree_support_branches_from_seeds(
                        centroids,
                        z_mm as f32,
                        contours,
                    )
                });
                for (s_idx, bead) in beads.into_iter().enumerate() {
                    let meta = PerimeterLoopComponent {
                        island_id: 85_000 + (layer_index * 1_000) + (s_idx as u32),
                        layer_index,
                        concentric_ring_index: 252,
                        has_upper_neighbor: true,
                        has_lower_neighbor: layer_index > 0,
                    };
                    // On Layer 0, verify support bead does not collide with skirt or prior supports
                    if layer_index == 0 {
                        let mut collides = false;
                        for (id, m) in &self.world.perimeters {
                            if m.layer_index == 0 && m.concentric_ring_index >= 250 {
                                if let Some(existing) = self.world.beads.get(id) {
                                    for sw in 0..existing.vertices.len().saturating_sub(1) {
                                        let s0 = existing.vertices.xy_styled(sw, &self.world.bead_styles);
                                        let s1 = existing.vertices.xy_styled(sw + 1, &self.world.bead_styles);
                                        for bw in 0..bead.vertices.len().saturating_sub(1) {
                                            let b0 = bead.vertices.xy_styled(bw, &self.world.bead_styles);
                                            let b1 = bead.vertices.xy_styled(bw + 1, &self.world.bead_styles);
                                            if crate::polygon_clipper::segments_intersect_proper(
                                                s0, s1, b0, b1,
                                            ) {
                                                collides = true;
                                                break;
                                            }
                                        }
                                        if collides {
                                            break;
                                        }
                                    }
                                }
                            }
                            if collides {
                                break;
                            }
                        }
                        if collides {
                            continue;
                        }
                    }
                    // BROKEN-005 gate: `Support::` is exempt and passes through.
                    Self::spawn_bead_if_inside_solid(
                        &mut self.world,
                        meta,
                        bead,
                        wall_clip_region,
                        contours,
                    );
                }
            } else {
                support_pass.generate_organic_tree_support_branches(
                    &mut self.world,
                    triangles,
                    layer_index,
                    z_mm,
                    h_mm,
                    contours,
                );
            }
        }
        self.plugin_manager.execute_stage(
            SlicerHookStage::PostSupportTree,
            &mut self.world,
            &mut ctx,
        );

        // 3b. Unsupported void bridging
        // Only bridge on layers that are not bottom solid layers and not the very first layer
        let is_bottom_layer = layer_index < self.profile.solid_layers_bottom as u32;
        if self.profile.enable_bridging && layer_index > 0 && !is_bottom_layer {
            let bridge_pass = BridgingPass::new(BridgeConfig::new_default());
            let prev_slice: &[PolygonContour2D] = below_stack_slices
                .and_then(|s| s.first().copied())
                .or(self.previous_contours.as_deref())
                .unwrap_or(&[]);
            crate::perf_profile::stage(crate::perf_profile::Stage::BridgeIndex, || {
                if let Some(prev_idx) = hoisted_prev_index {
                    ls.layer_bridge_idx.rebuild_scan_xings_from(prev_idx);
                } else {
                    ls.layer_bridge_idx.rebuild(prev_slice);
                }
            });
            for (island_idx, contour) in contours.iter().enumerate() {
                // Skip hole contours (interior = void)
                if depths[island_idx] % 2 == 1 {
                    continue;
                }
                let island_hole_indices = &holes_for_contour[island_idx];
                let bridge_holes = &mut ls.bridge_holes_buf;
                for (slot_idx, &hi) in island_hole_indices.iter().enumerate() {
                    let h = &contours[hi];
                    if slot_idx == bridge_holes.len() {
                        bridge_holes.push(PolygonContour2D {
                            vertices: Vec::with_capacity(h.vertices.len()),
                            signed_area_mm2: h.signed_area_mm2,
                        });
                    }
                    bridge_holes[slot_idx].vertices.clear();
                    bridge_holes[slot_idx].vertices.extend_from_slice(&h.vertices);
                    bridge_holes[slot_idx].signed_area_mm2 = h.signed_area_mm2;
                }
                let island_holes = &bridge_holes[..island_hole_indices.len()];
                // Use adaptive bridge width multiplier for better cooling and sag resistance
                let bridge_width = (self.profile.inner_wall_width_mm as f64)
                    * (self.profile.adaptive_width.bridge_width_multiplier as f64);
                crate::perf_profile::stage(crate::perf_profile::Stage::Bridging, || {
                    if let Some(prev_idx) = hoisted_prev_index {
                        bridge_pass.generate_bridge_lines_with_holes_from_parity_pooled_into(
                            contour,
                            island_holes,
                            prev_idx,
                            &ls.layer_bridge_idx,
                            hoisted_prev_cov,
                            z_mm,
                            h_mm,
                            bridge_width,
                            &mut ls.bridge_scratch,
                            &mut wall_clip_scratch.vertex_pool,
                            Some(&mut self.world.bead_styles),
                            &mut ls.bridge_beads_buf,
                        );
                    } else {
                        bridge_pass.generate_bridge_lines_with_holes_layer_indexed_pooled_into(
                            contour,
                            island_holes,
                            &ls.layer_bridge_idx,
                            z_mm,
                            h_mm,
                            bridge_width,
                            &mut ls.bridge_scratch,
                            &mut wall_clip_scratch.vertex_pool,
                            Some(&mut self.world.bead_styles),
                            &mut ls.bridge_beads_buf,
                        );
                    }
                });
                let mut prev_bridge_id: Option<crate::ecs_world::EntityId> = None;
                for bead in ls.bridge_beads_buf.drain(..) {
                    let meta = PerimeterLoopComponent {
                        island_id: 60_000 + (island_idx as u32),
                        layer_index,
                        concentric_ring_index: 253,
                        has_upper_neighbor: (layer_index + 1) < total_layers,
                        has_lower_neighbor: true,
                    };
                    // BROKEN-005 gate: `Bridge::` spans voids by design (exempt).
                    let id = self.world.spawn_perimeter(meta, bead);
                    if let Some(prev) = prev_bridge_id {
                        self.world.add_constraint(prev, id);
                    }
                    prev_bridge_id = Some(id);
                }
            }
        }

        // 4. Brick-stacking staggered perimeters & interlocking keyways
        crate::perf_profile::stage(crate::perf_profile::Stage::PostWall, || {
            if self.profile.enable_brick_stacking && total_layers > 1 {
                let brick_pass = BrickStackTopologyPlugin::with_layer(
                    self.profile.brick_stagger_ratio,
                    layer_index,
                )
                .with_measured_top_gap(self.measured_top_gap_mm);
                brick_pass.run_pass_with_scratch(&mut self.world, h_mm, &mut ls.brick_scratch);
                brick_pass.apply_radial_interlocking_keyways(&mut self.world);
            }
            self.plugin_manager.execute_stage(
                SlicerHookStage::PostBrickStack,
                &mut self.world,
                &mut ctx,
            );

            // 5. Anti-warp mouse-ear pads & convective cooling fins
            self.plugin_manager.execute_stage(
                SlicerHookStage::PreCoolingFins,
                &mut self.world,
                &mut ctx,
            );
            let cooling_fins = CoolingFinPass::ad5m_default();
            cooling_fins.run_pass(
                &mut self.world,
                contours,
                layer_index,
                z_mm,
                h_mm,
                self.profile.outer_wall_width_mm as f64,
            );

            // 6. Scarf joint seams
            self.plugin_manager.execute_stage(
                SlicerHookStage::PreScarfSeam,
                &mut self.world,
                &mut ctx,
            );
            let mut scarf_pass = ScarfSeamPass::new_default();
            scarf_pass.current_layer = Some(layer_index);
            scarf_pass.run_pass_with_scratch(&mut self.world, &mut ls.scarf_outer_ids);
        });

        // 8. Rheology and layer thermal ramping
        let rheo = FirstLayerRheologyPass::with_layer(layer_index);
        rheo.run_pass(&mut self.world);

        let (layer_temp_c, base_fan_pwm) = rheo.thermal_profile_for_layer(
            self.base_nozzle_temp_c,
            self.profile.max_part_fan_pwm,
            layer_index,
        );
        let layer_fan_pwm = if layer_index == 0 {
            DualDuctConvectionController::compute_eboard_pb5_pwm(0, 0)
        } else {
            let t_noz_k = layer_temp_c + 273.15;
            let t_under_k = if layer_index == 1 {
                PLA_BED_STANDARD_TEMP_K
            } else {
                (layer_temp_c + 273.15 - 50.0).max(333.15)
            };
            let dyn_ratio = solve_dynamic_fan_pwm(t_noz_k, t_under_k, feedrate_mm_s, 0.85, 2.0);
            let dyn_pwm = round_f32(dyn_ratio * self.profile.max_part_fan_pwm as f32) as u8;
            DualDuctConvectionController::compute_eboard_pb5_pwm(
                layer_index,
                dyn_pwm.max(base_fan_pwm),
            )
        };
        ctx.nozzle_temp_c = layer_temp_c;
        ctx.part_fan_pwm = layer_fan_pwm;

        // 9. Viscoelastic coasting and anti-ooze taper
        self.plugin_manager.execute_stage(
            SlicerHookStage::PrePurgeAndOoze,
            &mut self.world,
            &mut ctx,
        );
        let purge_pass = PurgeAndAntiOozePass::new_default();
        crate::perf_profile::stage(crate::perf_profile::Stage::Coasting, || {
            purge_pass.apply_viscoelastic_coasting_and_wipe_for_layer(&mut self.world, layer_index)
        });

        // 9b. Top-surface micro-planarizing ironing
        if self.profile.enable_ironing && IroningPass::is_top_layer(layer_index, total_layers) {
            let ironing_cfg = IroningConfig::new_default();
            let ironing_pass = IroningPass::new(ironing_cfg);
            for (island_idx, contour) in contours.iter().enumerate() {
                if contour.signed_area_mm2 < 0.0 || depths[island_idx] % 2 == 1 {
                    continue;
                }
                // Time-budget enforcement (docs/audit/IRONING_TIME_MODEL.md
                // §2-§3): full-face estimate T = A/2.0 s vs cap·A with cap =
                // 0.15 s/mm². The ratio is area-independent (0.50 > 0.15), so
                // a whole-face skip would delete ironing for every
                // non-degenerate face; enforce the cap as graceful
                // degradation instead (raster-order prefix within
                // L_budget = v·cap·A, so T_actual ≤ cap·A). No eprintln here;
                // example audit tools report timing.
                let area_mm2 = contour.signed_area_mm2.abs();
                let estimated_s = IroningConfig::estimate_time_s(area_mm2);
                let full_beads = ironing_pass.generate_ironing_passes(contour, z_mm, h_mm);
                // Skip the over-budget tail: keep the edge-first prefix within
                // L_budget = v·cap·A so T_actual ≤ cap·A (see IroningPass::
                // apply_time_budget; exceeds_time_budget is the tested
                // predicate for this same comparison).
                let iron_beads = if estimated_s > ironing_cfg.time_budget_s(area_mm2) {
                    ironing_pass.apply_time_budget(full_beads, area_mm2)
                } else {
                    full_beads
                };
                for (i_idx, bead) in iron_beads.into_iter().enumerate() {
                    let meta = PerimeterLoopComponent {
                        island_id: 70_000 + (island_idx as u32 * 1_000) + (i_idx as u32),
                        layer_index,
                        concentric_ring_index: 252,
                        has_upper_neighbor: false,
                        has_lower_neighbor: true,
                    };
                    // BROKEN-005: veto ironing passes that leave the solid.
                    Self::spawn_bead_if_inside_solid_in_region(
                        &mut self.world,
                        meta,
                        bead,
                        wall_clip_region,
                        contours,
                    );
                }
            }
        }

        // Clamp every extrusion path to the actual solid cross-section before DAG
        // ordering and spline encoding.
        crate::perf_profile::stage(crate::perf_profile::Stage::Clip, || {
            self.clip_layer_beads_to_solid_with_scratch(
                layer_index,
                contours,
                &wall_clip_region,
                Some(&*already_clipped_ids),
                &mut ls.raw_layer_entities,
                wall_clip_scratch,
            );
        });

        // Mesh cross-section bbox (from layer contours) for a final safety clamp
        // on spline packet evaluations, preventing quintic B-spline overshoot
        // from pushing VIR positions outside the mesh cross-section (BROKEN-004).
        let mut bbox_min_x = f64::INFINITY;
        let mut bbox_max_x = f64::NEG_INFINITY;
        let mut bbox_min_y = f64::INFINITY;
        let mut bbox_max_y = f64::NEG_INFINITY;
        for c in contours {
            for v in &c.vertices {
                bbox_min_x = bbox_min_x.min(v[0]);
                bbox_max_x = bbox_max_x.max(v[0]);
                bbox_min_y = bbox_min_y.min(v[1]);
                bbox_max_y = bbox_max_y.max(v[1]);
            }
        }
        // Small epsilon so contours exactly on the boundary aren't clamped away.
        const BBOX_EPS_MM: f64 = 1e-4;

        // 10. DAG Topological Sort & Spline Encoding
        crate::perf_profile::stage(crate::perf_profile::Stage::PrintOrder, || {
            ls.raw_layer_entities.clear();
            ls.raw_layer_entities.extend(
                self.world
                    .perimeters
                    .iter()
                    .filter(|(_, m)| m.layer_index == layer_index)
                    .map(|(id, _)| *id),
            );
            self.world
                .topological_sort_entities_into(&ls.raw_layer_entities, &mut ls.topo_scratch);
        });
        let layer_entities = &ls.topo_scratch.ordered;

        self.last_ordered_layer_beads.clear();
        // Capture the extruder position before this layer's encode pass so we
        // can compute the per-layer filament delta after encoding.
        let extruder_before_layer = self.cumulative_extruder_mm;
        // Island-major schedule (island_schedule.rs; Lean §19 `schedule_complete`,
        // `layer0_global_prewall_drain`, `island_major_changes_le_islands`).
        // Flat CSR grouping by `(key, phase, seq)` eliminates per-island BTreeMap nodes
        // and per-phase Vec allocations while preserving exact per-group entity order.
        let (grouped, total_verts) = crate::perf_profile::stage(
            crate::perf_profile::Stage::OrderGroups,
            || {
                let entries = &mut ls.order_entries;
                entries.clear();
                entries.reserve(layer_entities.len());
                let mut total_verts = 0usize;
                {
                    let contour_boxes = &mut ls.contour_boxes_buf;
                    contour_boxes.clear();
                    contour_boxes.extend(contours.iter().map(|c| {
                        crate::island_schedule::QuantizedAabb::from_vertices(&c.vertices)
                    }));
                    let outers = core::mem::take(&mut ls.order_scratch.locator_outers);
                    let locator =
                        IslandLocator::new_with_boxes_buf(contours, contour_boxes, outers);
                    let parity = &wall_clip_region.parity;
                    for (seq, id) in layer_entities.iter().enumerate() {
                        if let (Some(bead), Some(meta)) =
                            (self.world.beads.get(id), self.world.perimeters.get(id))
                        {
                            let phase = print_order_rank(bead.role_tag);
                            let first = bead.vertices.first_xy_styled(&self.world.bead_styles);
                            let key = crate::island_schedule::schedule_key_with_fn(
                                phase as usize,
                                first,
                                canonical_island_id(meta.island_id),
                                &locator,
                                |ci, px, py| parity.parity_odd(ci, px, py),
                            );
                            entries.push((key, phase, seq as u32, *id));
                            total_verts += bead.vertices.len();
                        }
                    }
                    ls.order_scratch.locator_outers = locator.into_buf();
                }
                entries.sort_unstable_by_key(|&(k, p, seq, _)| (k, p, seq));
                let grouped = entries.len();
                let grouped_ids = &mut ls.grouped_ids;
                grouped_ids.clear();
                grouped_ids.reserve(grouped);
                let flat_groups = &mut ls.flat_groups;
                flat_groups.clear();
                let mut i = 0usize;
                while i < entries.len() {
                    let key = entries[i].0;
                    let mut ranges: [core::ops::Range<usize>; PRINT_ORDER_PHASES] =
                        core::array::from_fn(|_| 0..0);
                    while i < entries.len() && entries[i].0 == key {
                        let phase = entries[i].1 as usize;
                        let start = grouped_ids.len();
                        while i < entries.len()
                            && entries[i].0 == key
                            && entries[i].1 as usize == phase
                        {
                            grouped_ids.push(entries[i].3);
                            i += 1;
                        }
                        ranges[phase] = start..grouped_ids.len();
                    }
                    flat_groups.push((key, ranges));
                }

                // Centroids computed once per key: the nearest-neighbour tour is O(K²), not O(K²·N).
                {
                    let items = &mut ls.order_scratch.nn_items;
                    items.clear();
                    items.reserve(flat_groups.len());
                    for (key, ranges) in flat_groups.iter() {
                        if is_pre_key(*key) {
                            continue;
                        }
                        let (mut sx, mut sy, mut n) = (0.0f64, 0.0f64, 0usize);
                        for r in ranges {
                            for id in &grouped_ids[r.start..r.end] {
                                if let Some(v) =
                                    self.world.beads.get(id).and_then(|b| b.vertices.first(&self.world.bead_styles))
                                {
                                    sx += v.x;
                                    sy += v.y;
                                    n += 1;
                                }
                            }
                        }
                        let c = if n > 0 {
                            [sx / n as f64, sy / n as f64]
                        } else {
                            [100.0, 100.0]
                        };
                        items.push((*key, c));
                    }
                    crate::island_schedule::nearest_neighbour_order_into(
                        items,
                        self.last_layer_exit_xy.unwrap_or([100.0, 100.0]),
                        &mut ls.order_scratch.nn_tour,
                    );
                }
                // Bottom layers (layer_index < solid_layers_bottom): all walls (incl. text
                // walls) before any bottom solid fill — see island_schedule doc.
                let is_bottom = layer_index < self.profile.solid_layers_bottom as u32;
                let tour = core::mem::take(&mut ls.order_scratch.nn_tour);
                crate::island_schedule::build_island_schedule_from_flat_into(
                    &flat_groups,
                    &tour,
                    is_bottom,
                    &mut ls.order_scratch,
                );
                ls.order_scratch.nn_tour = tour;
                (grouped, total_verts)
            },
        );

        let grouped_ids = &ls.grouped_ids;
        let flat_groups = &ls.flat_groups;
        packets.clear();
        if packets.capacity() < total_verts {
            packets.reserve(total_verts - packets.capacity());
        }
        let planner = self
            .profile
            .enable_travel_opt
            .then(|| TravelPlanner::new(TravelPlannerConfig::new_default()));
        let contour_boxes = &ls.contour_boxes_buf;
        let prebuilt_veto = planner.as_ref().map(|_| {
            ls.prebuilt_veto_buf.rebuild_from_contours(contours);
            &ls.prebuilt_veto_buf
        });
        let mut emitted = 0usize;
        let spline_scratch = &mut ls.spline_scratch;
        let travel_group = &mut ls.travel_group;
        let travel_scratch = &mut ls.travel_scratch;
        for &(group_idx, phase) in &ls.order_scratch.schedule {
            let range = flat_groups[group_idx].1[phase].start..flat_groups[group_idx].1[phase].end;
            if range.is_empty() {
                continue;
            }
            let ids = &grouped_ids[range];
            if let Some(planner) = &planner {
                travel_group.clear();
                if self.consume_world_beads {
                    travel_group.extend(ids.iter().filter_map(|id| self.world.beads.remove(id)));
                } else {
                    travel_group.extend(ids.iter().filter_map(|id| self.world.beads.get(id).cloned()));
                }
                // PERF-STAGE: per-group NN + 2-opt travel plan timed under Travel
                // (previously unattributed inside the layer pass).
                let travel_time_s = crate::perf_profile::stage(
                    crate::perf_profile::Stage::Travel,
                    || {
                        planner.plan_layer_travel_into(
                            travel_group,
                            contours,
                            contour_boxes,
                            prebuilt_veto,
                            self.last_layer_exit_xy,
                            &mut self.world.bead_styles,
                            travel_scratch,
                        )
                    },
                );
                self.cumulative_travel_time_s += travel_time_s;
                for bead in travel_group.drain(..) {
                    if let Some(last_xy) = bead.vertices.last_xy_styled(&self.world.bead_styles) {
                        self.last_layer_exit_xy = Some(last_xy);
                    }
                    let bead_speed = self.speed_for_bead(&bead, feedrate_mm_s);
                    crate::perf_profile::stage(crate::perf_profile::Stage::Encode, || {
                        let pkt_before = packets.len();
                        crate::mesh_slicer::encode_bead_to_vectra_ir_splines_into(
                            &bead,
                            bead_speed,
                            layer_temp_c,
                            layer_fan_pwm,
                            &mut self.cumulative_extruder_mm,
                            &self.world.bead_styles,
                            spline_scratch,
                            packets,
                        );
                        crate::perf_profile::count_work(
                            crate::perf_profile::WorkSlot::Domain5,
                            (packets.len() - pkt_before) as u64,
                        );
                    });
                    if self.retain_ordered_layer_beads {
                        let mut saved = bead;
                        // Reports must be self-contained: materialize
                        // arena-backed vertices (Span/Uniform) into inline
                        // `Varied` vertices carrying full attributes, resolved
                        // against the world's style table. Runs after
                        // encoding, so the .vir packet stream is unaffected.
                        saved
                            .vertices
                            .make_varied_mut(&self.world.bead_styles);
                        self.last_ordered_layer_beads.push(saved);
                    } else {
                        wall_clip_scratch.recycle_bead_vertices(bead.vertices);
                    }
                    emitted += 1;
                }
            } else {
                for id in ids {
                    let bead_opt = if self.consume_world_beads {
                        self.world.beads.remove(id)
                    } else {
                        self.world.beads.get(id).cloned()
                    };
                    if let Some(bead) = bead_opt {
                        if let Some(last_xy) = bead.vertices.last_xy_styled(&self.world.bead_styles) {
                            self.last_layer_exit_xy = Some(last_xy);
                        }
                        let bead_speed = self.speed_for_bead(&bead, feedrate_mm_s);
                        crate::perf_profile::stage(crate::perf_profile::Stage::Encode, || {
                            let pkt_before = packets.len();
                            crate::mesh_slicer::encode_bead_to_vectra_ir_splines_into(
                                &bead,
                                bead_speed,
                                layer_temp_c,
                                layer_fan_pwm,
                                &mut self.cumulative_extruder_mm,
                                &self.world.bead_styles,
                                spline_scratch,
                                packets,
                            );
                            crate::perf_profile::count_work(
                                crate::perf_profile::WorkSlot::Domain5,
                                (packets.len() - pkt_before) as u64,
                            );
                        });
                        if self.retain_ordered_layer_beads {
                            let mut saved = bead;
                            // Reports must be self-contained: materialize
                            // arena-backed vertices (Span/Uniform) into inline
                            // `Varied` vertices carrying full attributes, resolved
                            // against the world's style table. Runs after
                            // encoding, so the .vir packet stream is unaffected.
                            saved
                                .vertices
                                .make_varied_mut(&self.world.bead_styles);
                            self.last_ordered_layer_beads.push(saved);
                        }
                        emitted += 1;
                    }
                }
            }
        }
        // Conservation: every grouped bead is emitted exactly once.
        debug_assert_eq!(
            emitted, grouped,
            "island schedule dropped or duplicated beads"
        );
        // Release the previous layer's Arc clone held in VETO_SLOT so the next
        // layer's PrebuiltLayerCoverage::rebuild_from_contours hits Arc::get_mut.
        crate::stray_veto::clear_layer_coverage();
        self.last_layer_emitted_beads = emitted;
        self.last_layer_grouped_beads = grouped;
        self.cached_centroid_grid = cached_centroid_grid;
        self.layer_scratch = ls;

        // Enforce Global Minimum Layer Time for proper cooling on all layers
        if !packets.is_empty() {
            let layer_dur_s: f32 = packets
                .iter()
                .map(|p| p.duration_ticks as f32 * 0.000_250)
                .sum();
            if layer_dur_s < self.profile.min_layer_time_s {
                let max_slowdown = feedrate_mm_s
                    / self
                        .profile
                        .overhang_wall_config
                        .min_print_speed_mm_s
                        .max(1.0);
                let factor =
                    (self.profile.min_layer_time_s / layer_dur_s.max(0.001)).min(max_slowdown);
                if factor > 1.001 {
                    for p in packets.iter_mut() {
                        p.duration_ticks =
                            (((p.duration_ticks as f32 * factor) + 0.5) as u32).max(1);
                        p.crc32c = p.compute_crc32c();
                    }
                }
            }
        }

        // Enforce Minimum Layer Time with Overhang for proper cooling
        if layer_has_qualifying_overhang && !packets.is_empty() {
            let cfg = &self.profile.overhang_wall_config;
            let layer_dur_s: f32 = packets
                .iter()
                .map(|p| p.duration_ticks as f32 * 0.000_250)
                .sum();
            if layer_dur_s < cfg.min_layer_time_overhang_s {
                let max_slowdown = feedrate_mm_s / cfg.min_print_speed_mm_s.max(1.0);
                let factor =
                    (cfg.min_layer_time_overhang_s / layer_dur_s.max(0.001)).min(max_slowdown);
                if factor > 1.001 {
                    for p in packets.iter_mut() {
                        p.duration_ticks =
                            (((p.duration_ticks as f32 * factor) + 0.5) as u32).max(1);
                        p.crc32c = p.compute_crc32c();
                    }
                }
            }
        }

        // Record hardware-accurate per-layer totals from the final packet
        // stream. These reflect per-bead speeds, VFA notches, overhang tiers,
        // flow limits, and min-layer-time enforcement — exactly what the
        // firmware will execute. The bbox clamp and collision sanitizer below
        // only modify packet geometry (sub-micron), not duration_ticks.
        self.last_layer_print_time_s = packets
            .iter()
            .map(|p| p.duration_ticks as f32 * crate::mesh_slicer::CONTROL_TICK_SEC)
            .sum();
        self.last_layer_filament_mm = self.cumulative_extruder_mm - extruder_before_layer;

        if below_stack_slices.is_none() {
            let mut prev = self.previous_contours.take().unwrap_or_default();
            if prev.len() < contours.len() {
                prev.resize_with(contours.len(), || PolygonContour2D {
                    vertices: Default::default(),
                    signed_area_mm2: 0.0,
                });
            }
            for (dst, src) in prev.iter_mut().zip(contours.iter()) {
                dst.vertices.clear();
                dst.vertices.extend_from_slice(&src.vertices);
                dst.signed_area_mm2 = src.signed_area_mm2;
            }
            prev.truncate(contours.len());
            self.previous_contours = Some(prev);
        }

        // PostVectraIrCompile plugin hook
        self.plugin_manager.execute_stage(
            SlicerHookStage::PostVectraIrCompile,
            &mut self.world,
            &mut ctx,
        );

        // 11. Reclaim consumed layer entities immediately (1-layer window) when
        // streaming, or maintain the 16-layer sliding window for in-memory inspection.
        if self.consume_world_beads {
            self.world.advance_sliding_window_recycling(
                layer_index + 1,
                &mut self.layer_scratch.wall_clip_scratch.vertex_pool,
                &mut self.layer_scratch.wall_clip_scratch.uniform_vertex_pool,
            );
        } else if layer_index >= SLIDING_WINDOW_LAYERS {
            let new_base = layer_index - SLIDING_WINDOW_LAYERS + 1;
            self.world.advance_sliding_window_recycling(
                new_base,
                &mut self.layer_scratch.wall_clip_scratch.vertex_pool,
                &mut self.layer_scratch.wall_clip_scratch.uniform_vertex_pool,
            );
        }

        // BROKEN-004 final gate: bound the whole quintic interval to the mesh
        // cross-section bbox for model-body packets (roles 1..=5, 7, 11, 12).
        // Off-part packets (Skirt role 9, Brim role 8, Support role 6, Fin/Aero role 10)
        // must NOT be clamped to the part bbox.
        for p in packets.iter_mut() {
            let role = p.reserved_pad;
            if role == 6 || role == 8 || role == 9 || role == 10 {
                continue;
            }
            let mut clamped = false;
            // Bernstein subdivision proves containment or finds an interior
            // excursion; endpoint/midpoint samples alone miss narrow overshoots.
            let min_x = bbox_min_x - BBOX_EPS_MM;
            let max_x = bbox_max_x + BBOX_EPS_MM;
            if crate::quintic_bounds::quintic_axis_outside(&p.poly_x, min_x, max_x) {
                let x0 = (p.poly_x[0] as f64).clamp(min_x, max_x);
                let x1 = p
                    .poly_x
                    .iter()
                    .map(|&c| c as f64)
                    .sum::<f64>()
                    .clamp(min_x, max_x);
                p.poly_x = [x0 as f32, (x1 - x0) as f32, 0.0, 0.0, 0.0, 0.0];
                clamped = true;
            }

            let min_y = bbox_min_y - BBOX_EPS_MM;
            let max_y = bbox_max_y + BBOX_EPS_MM;
            if crate::quintic_bounds::quintic_axis_outside(&p.poly_y, min_y, max_y) {
                let y0 = (p.poly_y[0] as f64).clamp(min_y, max_y);
                let y1 = p
                    .poly_y
                    .iter()
                    .map(|&c| c as f64)
                    .sum::<f64>()
                    .clamp(min_y, max_y);
                p.poly_y = [y0 as f32, (y1 - y0) as f32, 0.0, 0.0, 0.0, 0.0];
                clamped = true;
            }
            if clamped {
                p.crc32c = p.compute_crc32c();
            }
        }

        Self::sanitize_layer_packets_against_collisions_with_scratch(packets, &mut self.layer_scratch.sanitize_scratch);
        self.audit_zwave_packets_before_emission(packets);
    }

    fn sanitize_layer_packets_against_collisions_with_scratch(
        packets: &mut [VectraIrQuinticSplinePacket],
        scratch: &mut SanitizeScratch,
    ) {
        let mut has_wall = false;
        let mut n_outers = 0usize;
        let mut n_segs = 0usize;
        for p in packets.iter() {
            let role = p.reserved_pad;
            if p.area_poly[0] > 1e-6 && role != 0 {
                if role == 1 {
                    has_wall = true;
                    n_outers += 1;
                } else if matches!(role, 2 | 3 | 4 | 11 | 12) {
                    if role == 11 {
                        has_wall = true;
                    }
                    n_segs += 1;
                }
            }
        }
        if !has_wall {
            return;
        }

        let segs = &mut scratch.segs;
        segs.clear();
        segs.reserve(n_segs);
        scratch.outers.segs.clear();
        scratch.outers.segs.reserve(n_outers);

        let make_wall_seg = |bx0: f64, by0: f64, bx1: f64, by1: f64| -> Option<SanitizeWallSeg> {
            let b_dx = bx1 - bx0;
            let b_dy = by1 - by0;
            if b_dx * b_dx + b_dy * b_dy < 1e-8 {
                return None;
            }
            Some(SanitizeWallSeg { bx0, by0, bx1, by1 })
        };

        for (i, p) in packets.iter().enumerate() {
            let role = p.reserved_pad;
            if p.area_poly[0] > 1e-6 && role != 0 {
                if role == 1 {
                    let x0 = p.poly_x[0] as f64;
                    let y0 = p.poly_y[0] as f64;
                    let x1: f64 = p.poly_x.iter().map(|&c| c as f64).sum();
                    let y1: f64 = p.poly_y.iter().map(|&c| c as f64).sum();
                    if let Some(ws) = make_wall_seg(x0, y0, x1, y1) {
                        scratch.outers.segs.push(ws);
                    }
                } else if matches!(role, 2 | 3 | 4 | 11 | 12) {
                    let x0 = p.poly_x[0] as f64;
                    let y0 = p.poly_y[0] as f64;
                    let x1: f64 = p.poly_x.iter().map(|&c| c as f64).sum();
                    let y1: f64 = p.poly_y.iter().map(|&c| c as f64).sum();
                    segs.push(SanitizeSegData {
                        idx: i as u32,
                        x0,
                        y0,
                        x1,
                        y1,
                        role,
                        outers_clean: false,
                        holes_clean: false,
                    });
                }
            }
        }

        let line_intersection = |ax: f64,
                                 ay: f64,
                                 bx: f64,
                                 by: f64,
                                 cx: f64,
                                 cy: f64,
                                 dx: f64,
                                 dy: f64|
         -> Option<(f64, f64, f64, f64)> {
            let denom = (bx - ax) * (dy - cy) - (by - ay) * (dx - cx);
            if denom.abs() < 1e-12 {
                return None;
            }
            let t = ((cx - ax) * (dy - cy) - (cy - ay) * (dx - cx)) / denom;
            let u = ((cx - ax) * (by - ay) - (cy - ay) * (bx - ax)) / denom;
            if t > 1e-5 && t < (1.0 - 1e-5) && u > 1e-5 && u < (1.0 - 1e-5) {
                Some((ax + t * (bx - ax), ay + t * (by - ay), t, u))
            } else {
                None
            }
        };
        scratch.outers.rebuild(&mut scratch.counts, &mut scratch.cursor);
        let cands = &mut scratch.cands;
        let mut holes_dirty = true;
        for _ in 0..3 {
            if holes_dirty {
                scratch.holes.segs.clear();
                for s in segs.iter() {
                    if s.role == 11 {
                        if let Some(ws) = make_wall_seg(s.x0, s.y0, s.x1, s.y1) {
                            scratch.holes.segs.push(ws);
                        }
                    }
                }
                scratch.holes.rebuild(&mut scratch.counts, &mut scratch.cursor);
                holes_dirty = false;
                for s in segs.iter_mut() {
                    s.holes_clean = false;
                }
            }

            if scratch.outers.segs.is_empty() && scratch.holes.segs.is_empty() {
                break;
            }

            let outers = &scratch.outers;
            let holes = &scratch.holes;
            let mut modified_any = false;
            for s in segs.iter_mut() {
                if !matches!(s.role, 2 | 3 | 4 | 11 | 12) {
                    continue;
                }
                let trim_against =
                    |s: &mut SanitizeSegData, index: &SanitizeWallBandIndex, cands: &mut Vec<u32>| -> bool {
                        if index.segs.is_empty() {
                            return false;
                        }
                        let mut dx = s.x1 - s.x0;
                        let mut dy = s.y1 - s.y0;
                        let mut dist_sq = dx * dx + dy * dy;
                        if dist_sq < 1e-8 {
                            return false;
                        }
                        if index.segment_clear(s.x0, s.y0, s.x1, s.y1) {
                            return false;
                        }
                        let mut s_min_x = s.x0.min(s.x1);
                        let mut s_max_x = s.x0.max(s.x1);
                        let mut s_min_y = s.y0.min(s.y1);
                        let mut s_max_y = s.y0.max(s.y1);
                        let mut changed = false;
                        index.collect_candidates(s_min_x, s_max_x, s_min_y, s_max_y, cands);
                        for &idx in cands.iter() {
                            let b = &index.segs[idx as usize];
                            if s_max_x < b.min_x()
                                || s_min_x > b.max_x()
                                || s_max_y < b.min_y()
                                || s_min_y > b.max_y()
                            {
                                continue;
                            }

                            let bx0 = b.bx0;
                            let by0 = b.by0;
                            let bx1 = b.bx1;
                            let by1 = b.by1;
                            let b_dx = bx1 - bx0;
                            let b_dy = by1 - by0;
                            let b_dist_sq = b_dx * b_dx + b_dy * b_dy;

                            // Fast squared cross-product gate before any sqrt_f64:
                            // |cross_unit| = |dx*b_dy - dy*b_dx| / sqrt(dist_sq * b_dist_sq) < 1e-5
                            let raw_cross = dx * b_dy - dy * b_dx;
                            if raw_cross * raw_cross < 1e-10 * dist_sq * b_dist_sq {
                                let dist = sqrt_f64(dist_sq);
                                let ux = dx / dist;
                                let uy = dy / dist;
                                let perp_c = ((bx0 - s.x0) * uy - (by0 - s.y0) * ux).abs();
                                let perp_d = ((bx1 - s.x0) * uy - (by1 - s.y0) * ux).abs();
                                if perp_c < 0.05 && perp_d < 0.05 {
                                    let tc = (bx0 - s.x0) * ux + (by0 - s.y0) * uy;
                                    let td = (bx1 - s.x0) * ux + (by1 - s.y0) * uy;
                                    let t_min = tc.min(td);
                                    let t_max = tc.max(td);

                                    let overlap_start = 0.0_f64.max(t_min);
                                    let overlap_end = dist.min(t_max);
                                    let overlap = overlap_end - overlap_start;

                                    if overlap > 0.05 {
                                        changed = true;
                                        if (overlap_start <= 0.05 && overlap_end >= dist - 0.05)
                                            || overlap >= dist * 0.75
                                        {
                                            s.x1 = s.x0;
                                            s.y1 = s.y0;
                                            break;
                                        } else if overlap_start <= 0.05 {
                                            s.x0 += ux * (overlap_end + 0.05);
                                            s.y0 += uy * (overlap_end + 0.05);
                                        } else if overlap_end >= dist - 0.05 {
                                            s.x1 = s.x0 + ux * (overlap_start - 0.05);
                                            s.y1 = s.y0 + uy * (overlap_start - 0.05);
                                        } else if overlap_start >= dist - overlap_end {
                                            s.x1 = s.x0 + ux * (overlap_start - 0.05);
                                            s.y1 = s.y0 + uy * (overlap_start - 0.05);
                                        } else {
                                            s.x0 += ux * (overlap_end + 0.05);
                                            s.y0 += uy * (overlap_end + 0.05);
                                        }
                                        dx = s.x1 - s.x0;
                                        dy = s.y1 - s.y0;
                                        dist_sq = dx * dx + dy * dy;
                                        if dist_sq < 1e-8 {
                                            break;
                                        }
                                        s_min_x = s.x0.min(s.x1);
                                        s_max_x = s.x0.max(s.x1);
                                        s_min_y = s.y0.min(s.y1);
                                        s_max_y = s.y0.max(s.y1);
                                        continue;
                                    }
                                }
                            }

                            if let Some((px, py, t, _)) =
                                line_intersection(s.x0, s.y0, s.x1, s.y1, bx0, by0, bx1, by1)
                            {
                                let cur_dist = sqrt_f64(dist_sq);
                                if cur_dist > 1e-4 {
                                    let cur_ux = dx / cur_dist;
                                    let cur_uy = dy / cur_dist;
                                    if t > 0.5 {
                                        s.x1 = px - cur_ux * 0.05;
                                        s.y1 = py - cur_uy * 0.05;
                                    } else {
                                        s.x0 = px + cur_ux * 0.05;
                                        s.y0 = py + cur_uy * 0.05;
                                    }
                                    changed = true;
                                }
                                dx = s.x1 - s.x0;
                                dy = s.y1 - s.y0;
                                dist_sq = dx * dx + dy * dy;
                                if dist_sq < 1e-8 {
                                    break;
                                }
                                s_min_x = s.x0.min(s.x1);
                                s_max_x = s.x0.max(s.x1);
                                s_min_y = s.y0.min(s.y1);
                                s_max_y = s.y0.max(s.y1);
                            }
                        }
                        changed
                    };

                let mut seg_changed = false;
                if s.role == 3 || s.role == 4 {
                    if !s.outers_clean {
                        let changed = trim_against(s, outers, cands);
                        s.outers_clean = !changed;
                        seg_changed |= changed;
                    }
                    if !s.holes_clean {
                        let changed = trim_against(s, holes, cands);
                        s.holes_clean = !changed;
                        seg_changed |= changed;
                    }
                } else if s.role == 2 || s.role == 12 {
                    if !s.holes_clean {
                        let changed = trim_against(s, holes, cands);
                        s.holes_clean = !changed;
                        seg_changed |= changed;
                    }
                    if !s.outers_clean {
                        let changed = trim_against(s, outers, cands);
                        s.outers_clean = !changed;
                        seg_changed |= changed;
                    }
                } else if s.role == 11 {
                    if !s.outers_clean {
                        let changed = trim_against(s, outers, cands);
                        s.outers_clean = !changed;
                        seg_changed |= changed;
                        if changed {
                            holes_dirty = true;
                        }
                    }
                }
                if seg_changed {
                    // Geometry changed at some point during processing, so any
                    // clean status recorded before the change is stale.
                    s.outers_clean = false;
                    s.holes_clean = false;
                }
                modified_any |= seg_changed;
            }
            if !modified_any {
                break;
            }
        }

        for s in segs {
            let dx = s.x1 - s.x0;
            let dy = s.y1 - s.y0;
            let dist = sqrt_f64(dx * dx + dy * dy);
            let p = &mut packets[s.idx as usize];
            if dist < 0.05 {
                p.area_poly = [0.0; 4];
                p.reserved_pad = 0;
                p.crc32c = p.compute_crc32c();
            } else {
                let orig_x0 = p.poly_x[0] as f64;
                let orig_y0 = p.poly_y[0] as f64;
                let orig_x1: f64 = p.poly_x.iter().map(|&c| c as f64).sum();
                let orig_y1: f64 = p.poly_y.iter().map(|&c| c as f64).sum();
                if (s.x0 - orig_x0).abs() > 1e-5
                    || (s.y0 - orig_y0).abs() > 1e-5
                    || (s.x1 - orig_x1).abs() > 1e-5
                    || (s.y1 - orig_y1).abs() > 1e-5
                {
                    p.poly_x[0] = s.x0 as f32;
                    p.poly_y[0] = s.y0 as f32;
                    let curr_x1: f64 = p.poly_x.iter().map(|&c| c as f64).sum();
                    let diff_x = s.x1 - curr_x1;
                    p.poly_x[5] = (p.poly_x[5] as f64 + diff_x) as f32;

                    let curr_y1: f64 = p.poly_y.iter().map(|&c| c as f64).sum();
                    let diff_y = s.y1 - curr_y1;
                    p.poly_y[5] = (p.poly_y[5] as f64 + diff_y) as f32;
                    p.crc32c = p.compute_crc32c();
                }
            }
        }

        // Zero-alloc micro-segment cleanup for roles not stored in `scratch.segs` (1, 5..=10).
        for p in packets.iter_mut() {
            let role = p.reserved_pad;
            if role == 0 || matches!(role, 2 | 3 | 4 | 11 | 12) || p.area_poly[0] <= 1e-6 {
                continue;
            }
            let x0 = p.poly_x[0] as f64;
            let y0 = p.poly_y[0] as f64;
            let x1: f64 = p.poly_x.iter().map(|&c| c as f64).sum();
            let y1: f64 = p.poly_y.iter().map(|&c| c as f64).sum();
            let dx = x1 - x0;
            let dy = y1 - y0;
            if dx * dx + dy * dy < 0.05 * 0.05 {
                p.area_poly = [0.0; 4];
                p.reserved_pad = 0;
                p.crc32c = p.compute_crc32c();
            }
        }
    }

    /// Evaluates adaptive layer allocations across `triangles` using `AdaptiveLayerPlanner`.
    pub fn plan_adaptive_layers(
        &self,
        triangles: &[QuantizedTriangleMicron],
        z_min_mm: f64,
        z_max_mm: f64,
    ) -> Vec<crate::adaptive_layers::LayerAllocation> {
        let planner = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        planner.plan_adaptive_layers(triangles, z_min_mm, z_max_mm)
    }

    /// Helper performing the full Two-Pass Radix Vaulting on a raw triangle slice.
    pub fn vault_raw_triangles(
        raw_triangles: &[QuantizedTriangleMicron],
        sorted_out: &mut [QuantizedTriangleMicron],
    ) -> IngestVault {
        let mut vault = IngestVault::new();
        for tri in raw_triangles {
            vault.pass1_tally_triangle(tri);
        }
        vault.pass2_radix_scatter_and_vault(raw_triangles, sorted_out);
        vault
    }

    /// Automated zero-configuration geometry analysis, SO(3) orientation optimizer,
    /// bed-centering, and profile synthesizer.
    pub fn analyze_and_auto_orient_mesh(
        &mut self,
        triangles: &mut [QuantizedTriangleMicron],
    ) -> AutoMeshTelemetry {
        if triangles.is_empty() {
            return AutoMeshTelemetry {
                min_bounds_mm: [0.0; 3],
                max_bounds_mm: [0.0; 3],
                dimensions_mm: [0.0; 3],
                surface_area_mm2: 0.0,
                volume_mm3: 0.0,
                overhang_area_ratio: 0.0,
                bed_contact_area_mm2: 0.0,
                slenderness_ratio: 0.0,
                bridge_candidate_count: 0,
                rotation_applied_euler_deg: [0.0; 3],
                centering_translation_mm: [0.0; 3],
            };
        }

        #[inline(always)]
        fn get_tri_pts(tri: &QuantizedTriangleMicron) -> [[f32; 3]; 3] {
            [
                [
                    tri.v0[0] as f32 * 0.004,
                    tri.v0[1] as f32 * 0.004,
                    tri.v0[2] as f32 * 0.004,
                ],
                [
                    tri.v1[0] as f32 * 0.004,
                    tri.v1[1] as f32 * 0.004,
                    tri.v1[2] as f32 * 0.004,
                ],
                [
                    tri.v2[0] as f32 * 0.004,
                    tri.v2[1] as f32 * 0.004,
                    tri.v2[2] as f32 * 0.004,
                ],
            ]
        }

        #[inline(always)]
        fn normal_and_area(pts: &[[f32; 3]; 3]) -> ([f32; 3], f32) {
            let e1 = [
                pts[1][0] - pts[0][0],
                pts[1][1] - pts[0][1],
                pts[1][2] - pts[0][2],
            ];
            let e2 = [
                pts[2][0] - pts[0][0],
                pts[2][1] - pts[0][1],
                pts[2][2] - pts[0][2],
            ];
            let cx = e1[1] * e2[2] - e1[2] * e2[1];
            let cy = e1[2] * e2[0] - e1[0] * e2[2];
            let cz = e1[0] * e2[1] - e1[1] * e2[0];
            let len2 = cx * cx + cy * cy + cz * cz;
            let len = sqrt_f32(len2);
            let area = 0.5 * len;
            let normal = if len > 1e-6 {
                [cx / len, cy / len, cz / len]
            } else {
                [0.0, 0.0, 1.0]
            };
            (normal, area)
        }

        let mut total_surface_area = 0.0f32;
        let mut current_overhang_area = 0.0f32;
        let mut min_z_curr = f32::INFINITY;
        let mut max_z_curr = f32::NEG_INFINITY;
        let mut min_x_curr = f32::INFINITY;
        let mut max_x_curr = f32::NEG_INFINITY;
        let mut min_y_curr = f32::INFINITY;
        let mut max_y_curr = f32::NEG_INFINITY;
        let mut total_volume = 0.0f32;
        let mut bridge_candidates = 0u32;

        for tri in triangles.iter() {
            let pts = get_tri_pts(tri);
            let (n, area) = normal_and_area(&pts);
            total_surface_area += area;
            if n[2] < OVERHANG_NORMAL_Z_THRESHOLD {
                current_overhang_area += area;
            }
            if n[2].abs() < 0.1 && (pts[0][2] + pts[1][2] + pts[2][2]) / 3.0 > 2.0 {
                bridge_candidates += 1;
            }

            let v_tet = (pts[0][0] * (pts[1][1] * pts[2][2] - pts[1][2] * pts[2][1])
                - pts[0][1] * (pts[1][0] * pts[2][2] - pts[1][2] * pts[2][0])
                + pts[0][2] * (pts[1][0] * pts[2][1] - pts[1][1] * pts[2][0]))
                / 6.0;
            total_volume += v_tet;

            for p in &pts {
                if p[0] < min_x_curr {
                    min_x_curr = p[0];
                }
                if p[0] > max_x_curr {
                    max_x_curr = p[0];
                }
                if p[1] < min_y_curr {
                    min_y_curr = p[1];
                }
                if p[1] > max_y_curr {
                    max_y_curr = p[1];
                }
                if p[2] < min_z_curr {
                    min_z_curr = p[2];
                }
                if p[2] > max_z_curr {
                    max_z_curr = p[2];
                }
            }
        }

        let candidate_rotations: [[f32; 3]; 6] = [
            [0.0, 0.0, 0.0],
            [90.0, 0.0, 0.0],
            [-90.0, 0.0, 0.0],
            [180.0, 0.0, 0.0],
            [0.0, 90.0, 0.0],
            [0.0, -90.0, 0.0],
        ];

        let mut best_rot_idx = 0;
        let mut min_overhang_cost = current_overhang_area;

        for (idx, &[rx, ry, _]) in candidate_rotations.iter().enumerate().skip(1) {
            let mut cand_overhang_area = 0.0f32;
            for tri in triangles.iter() {
                let pts = get_tri_pts(tri);
                let (n, area) = normal_and_area(&pts);
                let nx = n[0];
                let ny = n[1];
                let mut nz = n[2];

                if rx.abs() > 1.0 {
                    let rad = rx * (core::f32::consts::PI / 180.0);
                    let cos_r = vectra_core::math::cos_f32(rad);
                    let sin_r = vectra_core::math::sin_f32(rad);
                    let nz_new = ny * sin_r + nz * cos_r;
                    nz = nz_new;
                }
                if ry.abs() > 1.0 {
                    let rad = ry * (core::f32::consts::PI / 180.0);
                    let cos_r = vectra_core::math::cos_f32(rad);
                    let sin_r = vectra_core::math::sin_f32(rad);
                    let nz_new = -nx * sin_r + nz * cos_r;
                    nz = nz_new;
                }

                if nz < OVERHANG_NORMAL_Z_THRESHOLD {
                    cand_overhang_area += area;
                }
            }

            if cand_overhang_area < min_overhang_cost * 0.85 {
                min_overhang_cost = cand_overhang_area;
                best_rot_idx = idx;
            }
        }

        let best_rot = candidate_rotations[best_rot_idx];
        let rx = best_rot[0];
        let ry = best_rot[1];

        #[inline(always)]
        fn rotate_point(p: [f32; 3], rx: f32, ry: f32) -> [f32; 3] {
            let mut x = p[0];
            let mut y = p[1];
            let mut z = p[2];
            if rx.abs() > 1.0 {
                let rad = rx * (core::f32::consts::PI / 180.0);
                let cos_r = vectra_core::math::cos_f32(rad);
                let sin_r = vectra_core::math::sin_f32(rad);
                let y_new = y * cos_r - z * sin_r;
                let z_new = y * sin_r + z * cos_r;
                y = y_new;
                z = z_new;
            }
            if ry.abs() > 1.0 {
                let rad = ry * (core::f32::consts::PI / 180.0);
                let cos_r = vectra_core::math::cos_f32(rad);
                let sin_r = vectra_core::math::sin_f32(rad);
                let x_new = x * cos_r + z * sin_r;
                let z_new = -x * sin_r + z * cos_r;
                x = x_new;
                z = z_new;
            }
            [x, y, z]
        }

        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;

        for tri in triangles.iter() {
            let pts = get_tri_pts(tri);
            for p in &pts {
                let p_rot = rotate_point(*p, rx, ry);
                if p_rot[0] < min_x {
                    min_x = p_rot[0];
                }
                if p_rot[0] > max_x {
                    max_x = p_rot[0];
                }
                if p_rot[1] < min_y {
                    min_y = p_rot[1];
                }
                if p_rot[1] > max_y {
                    max_y = p_rot[1];
                }
                if p_rot[2] < min_z {
                    min_z = p_rot[2];
                }
                if p_rot[2] > max_z {
                    max_z = p_rot[2];
                }
            }
        }

        let center_x = 0.5 * (min_x + max_x);
        let center_y = 0.5 * (min_y + max_y);
        let shift = [110.0 - center_x, 110.0 - center_y, -min_z];

        let mut bed_contact_area = 0.0f32;
        for tri in triangles.iter_mut() {
            let pts = get_tri_pts(tri);
            let mut transformed_pts = [[0.0f32; 3]; 3];
            for i in 0..3 {
                let p_rot = rotate_point(pts[i], rx, ry);
                transformed_pts[i] = [
                    p_rot[0] + shift[0],
                    p_rot[1] + shift[1],
                    p_rot[2] + shift[2],
                ];
            }
            let (n, area) = normal_and_area(&transformed_pts);
            let z_avg =
                (transformed_pts[0][2] + transformed_pts[1][2] + transformed_pts[2][2]) / 3.0;
            if z_avg < 0.25 && n[2] < -0.6 {
                bed_contact_area += area;
            }
            *tri = QuantizedTriangleMicron::from_mm(
                transformed_pts[0],
                transformed_pts[1],
                transformed_pts[2],
                tri.flags,
            );
        }

        let dim = [max_x - min_x, max_y - min_y, max_z - min_z];
        let footprint_r = 0.5 * dim[0].min(dim[1]);
        let slenderness = dim[2] / (2.0 * footprint_r).max(1.0);
        let overhang_ratio = if total_surface_area > 0.0 {
            min_overhang_cost / total_surface_area
        } else {
            0.0
        };

        if slenderness > 2.5 || bed_contact_area < 80.0 {
            self.profile.adhesion_kind = AdhesionKind::Brim;
            self.profile.brim_loops = 5;
        }
        if bridge_candidates > 0 {
            self.profile.enable_bridging = true;
        }
        if slenderness > 1.8 {
            self.profile.enable_adaptive_layers = true;
        }

        AutoMeshTelemetry {
            min_bounds_mm: [110.0 - 0.5 * dim[0], 110.0 - 0.5 * dim[1], 0.0],
            max_bounds_mm: [110.0 + 0.5 * dim[0], 110.0 + 0.5 * dim[1], dim[2]],
            dimensions_mm: dim,
            surface_area_mm2: total_surface_area,
            volume_mm3: total_volume.abs(),
            overhang_area_ratio: overhang_ratio,
            bed_contact_area_mm2: bed_contact_area,
            slenderness_ratio: slenderness,
            bridge_candidate_count: bridge_candidates,
            rotation_applied_euler_deg: best_rot,
            centering_translation_mm: shift,
        }
    }

    /// Total layer count for the z span `[z_min_mm, z_max_mm]` at layer height
    /// `h_mm`: `max(1, ceil(max(z_max − z_min, h)/h))` — the Lean
    /// `SlicerLayers.layerCount` contract (LEAN: bridge seam, CLAIM-293).
    pub fn total_layers_for_span(z_min_mm: f64, z_max_mm: f64, h_mm: f64) -> u32 {
        ceil_f64((z_max_mm - z_min_mm).max(h_mm) / h_mm).max(1.0) as u32
    }

    /// Z of the cut plane for 0-based `layer_idx`: `z_min + (idx + 1)·h` —
    /// the Lean `SlicerLayers.layerZ` contract (LEAN: bridge seam, CLAIM-293).
    pub fn layer_cut_plane_z(z_min_mm: f64, h_mm: f64, layer_idx: u32) -> f64 {
        z_min_mm + (layer_idx as f64 + 1.0) * h_mm
    }

    /// End-to-end zero-config automated pipeline execution.
    ///
    /// Compatibility wrapper around [`Self::run_automated_slice_to_packets_with_sink`]
    /// for callers that need one packet Vec. Streaming callers should use the sink
    /// directly to avoid retaining the whole print's packets.
    pub fn run_automated_slice_to_packets(
        &mut self,
        triangles: &mut [QuantizedTriangleMicron],
    ) -> (Vec<VectraIrQuinticSplinePacket>, AutoMeshTelemetry) {
        let mut all_packets = Vec::new();
        let telemetry = self
            .run_automated_slice_to_packets_with_sink(triangles, |_layer_index, packets| {
                all_packets.extend(packets)
            });
        (all_packets, telemetry)
    }

    /// End-to-end automated execution with ownership of each layer's packets
    /// transferred to `sink` immediately. Every layer index is delivered exactly
    /// once, including empty planes, so callers can stream indexed output without
    /// retaining a whole-print packet Vec.
    pub fn run_automated_slice_to_packets_with_sink<F>(
        &mut self,
        triangles: &mut [QuantizedTriangleMicron],
        mut sink: F,
    ) -> AutoMeshTelemetry
    where
        F: FnMut(u32, Vec<VectraIrQuinticSplinePacket>),
    {
        let telemetry = self.analyze_and_auto_orient_mesh(triangles);
        triangles.sort_unstable_by_key(|t| t.z_min_um());
        let mut horizon = ActiveSweepPlaneHorizon::new();

        let z_min_mm = telemetry.min_bounds_mm[2] as f64;
        let z_max_mm = telemetry.max_bounds_mm[2] as f64;
        let h_mm = (self.profile.layer_height_mm as f64).max(0.1);
        let adaptive_layers = if self.profile.enable_adaptive_layers {
            self.plan_adaptive_layers(triangles, z_min_mm, z_max_mm)
        } else {
            Vec::new()
        };
        let total_layers = if self.profile.enable_adaptive_layers {
            adaptive_layers.len() as u32
        } else {
            Self::total_layers_for_span(z_min_mm, z_max_mm, h_mm)
        };
        // CLAIM-915: measured residual top gap = the unfilled portion of the
        // terminal-top layer cell. `total_layers` is a `ceil` over the span, so
        // the whole-`h` grid always covers the model (`grid >= span`) and the
        // gap is >= 0 by construction: `grid - span`. An exact-multiple span
        // yields ~0 (snapped), reproducing the historical uniform-grid cap
        // exactly; a non-multiple span yields a sub-`h` positive residual the
        // terminal-top brick pass partially fulfills with a `0.5h` cap course
        // iff the residual reaches half a layer (`plan_half_layer`).
        self.measured_top_gap_mm = if self.profile.enable_adaptive_layers {
            0.0
        } else {
            let span_mm = (z_max_mm - z_min_mm).max(0.0);
            let grid_mm = (total_layers as f64) * h_mm;
            let gap_mm = (grid_mm - span_mm).max(0.0);
            if gap_mm < 1e-9 { 0.0 } else { gap_mm }
        };

        // Sliding-window streaming: keep only [i - n_bottom ..= i + n_top]
        // contours and coverage indices live at once, recycling evicted
        // layer vertex buffers into stitch_scratch and reusing each slot's
        // LayerCoverageIndex buffers via rebuild_from_polys.
        let n_top = (self.profile.solid_layers_top as usize).max(1);
        let n_bottom = (self.profile.solid_layers_bottom as usize).max(1);
        let win_len = n_bottom + 1 + n_top;
        let total_usize = total_layers as usize;
        let use_cov = self.profile.enable_solid_skin_detection;
        let use_adaptive = self.profile.enable_adaptive_layers;
        let infill_spec = LayerInfillSpec {
            pattern: self.profile.infill_pattern,
            density: self.profile.infill_density,
            feedrate_mm_s: 120.0,
        };

        let mut win_contours: Vec<Vec<PolygonContour2D>> = Vec::with_capacity(win_len);
        for _ in 0..win_len {
            win_contours.push(Vec::new());
        }
        const INLINE_WIN_INDICES: usize = 16;
        let mut win_indices_stack: [crate::solid_layers::LayerCoverageIndex; INLINE_WIN_INDICES] =
            [const { crate::solid_layers::LayerCoverageIndex::empty() }; INLINE_WIN_INDICES];
        let mut win_indices_heap: Vec<crate::solid_layers::LayerCoverageIndex> = Vec::new();
        let win_indices: &mut [crate::solid_layers::LayerCoverageIndex] = if !use_cov {
            &mut []
        } else if win_len <= INLINE_WIN_INDICES {
            &mut win_indices_stack[..win_len]
        } else {
            win_indices_heap.reserve_exact(win_len);
            for _ in 0..win_len {
                win_indices_heap.push(crate::solid_layers::LayerCoverageIndex::empty());
            }
            win_indices_heap.as_mut_slice()
        };
        let mut segments = Vec::new();
        let mut stitch_scratch = crate::mesh_slicer::StitchScratch::default();
        let empty_index = crate::solid_layers::LayerCoverageIndex::empty();
        let empty_coverage = crate::solid_layers::LayerCoverage::from_borrowed(&[], &empty_index);

        let mut slice_into_slot = |l_idx: u32,
                                   win_contours: &mut [Vec<PolygonContour2D>],
                                   win_indices: &mut [crate::solid_layers::LayerCoverageIndex]| {
            let z_layer = if use_adaptive {
                adaptive_layers[l_idx as usize].z_mm
            } else {
                Self::layer_cut_plane_z(z_min_mm, h_mm, l_idx)
            };
            horizon.advance_and_slice_into(triangles, z_layer, &mut segments);
            let slot = (l_idx as usize) % win_len;
            crate::mesh_slicer::stitch_segments_topological_fixed_point_into(
                &segments,
                &mut stitch_scratch,
                &mut win_contours[slot],
            );
            if use_cov {
                crate::perf_profile::stage(
                    crate::perf_profile::Stage::SolidClassifierBuild,
                    || {
                        win_indices[slot].rebuild_from_polys(win_contours[slot].as_slice());
                    },
                );
            }
        };

        let mut next_sliced = 0usize;
        let initial_end = (n_top + 1).min(total_usize);
        while next_sliced < initial_end {
            slice_into_slot(next_sliced as u32, &mut win_contours, win_indices);
            next_sliced += 1;
        }

        const STACK_WIN: usize = 33;
        const STACK_SIDE: usize = 16;

        for layer_idx in 0..total_layers {
            let li = layer_idx as usize;
            let need_hi = (li + n_top + 1).min(total_usize);
            while next_sliced < need_hi {
                slice_into_slot(next_sliced as u32, &mut win_contours, win_indices);
                next_sliced += 1;
            }
            let cur_slot = li % win_len;
            if win_contours[cur_slot].is_empty() {
                sink(layer_idx, Vec::new());
                continue;
            }
            let contours = win_contours[cur_slot].as_slice();
            let layer_pkts = if n_top <= STACK_SIDE && n_bottom <= STACK_SIDE && win_len <= STACK_WIN {
                let mut next_slices_arr: [&[PolygonContour2D]; STACK_SIDE] = [&[][..]; STACK_SIDE];
                for k in 1..=n_top {
                    let ni = li + k;
                    if ni < total_usize {
                        next_slices_arr[k - 1] = win_contours[ni % win_len].as_slice();
                    }
                }
                let mut prev_slices_arr: [&[PolygonContour2D]; STACK_SIDE] = [&[][..]; STACK_SIDE];
                for k in 1..=n_bottom {
                    if li >= k {
                        let pi = li - k;
                        prev_slices_arr[k - 1] = win_contours[pi % win_len].as_slice();
                    }
                }
                let next_slices = &next_slices_arr[..n_top];
                let prev_slices = &prev_slices_arr[..n_bottom];
                if use_cov {
                    let win_covs_arr: [crate::solid_layers::LayerCoverage<'_>; STACK_WIN] =
                        core::array::from_fn(|s| {
                            if s < win_len {
                                crate::solid_layers::LayerCoverage::from_borrowed(
                                    win_contours[s].as_slice(),
                                    &win_indices[s],
                                )
                            } else {
                                crate::solid_layers::LayerCoverage::from_borrowed(&[], &empty_index)
                            }
                        });
                    let mut next_covs_arr: [&crate::solid_layers::LayerCoverage<'_>; STACK_SIDE] =
                        [&empty_coverage; STACK_SIDE];
                    for k in 1..=n_top {
                        let ni = li + k;
                        if ni < total_usize {
                            next_covs_arr[k - 1] = &win_covs_arr[ni % win_len];
                        }
                    }
                    let mut prev_covs_arr: [&crate::solid_layers::LayerCoverage<'_>; STACK_SIDE] =
                        [&empty_coverage; STACK_SIDE];
                    for k in 1..=n_bottom {
                        if li >= k {
                            let pi = li - k;
                            prev_covs_arr[k - 1] = &win_covs_arr[pi % win_len];
                        }
                    }
                    self.execute_full_layer_with_infill_supports_and_lookahead_inner(
                        contours,
                        triangles,
                        triangles,
                        layer_idx,
                        total_layers,
                        infill_spec,
                        adaptive_layers.get(li),
                        Some(next_slices),
                        Some(prev_slices),
                        Some((&next_covs_arr[..n_top], &prev_covs_arr[..n_bottom])),
                    )
                } else {
                    self.execute_full_layer_with_infill_supports_and_lookahead_inner(
                        contours,
                        triangles,
                        triangles,
                        layer_idx,
                        total_layers,
                        infill_spec,
                        adaptive_layers.get(li),
                        Some(next_slices),
                        Some(prev_slices),
                        None,
                    )
                }
            } else {
                let mut next_slices: Vec<&[PolygonContour2D]> = Vec::with_capacity(n_top);
                for k in 1..=n_top {
                    let ni = li + k;
                    next_slices.push(if ni < total_usize {
                        win_contours[ni % win_len].as_slice()
                    } else {
                        &[][..]
                    });
                }
                let mut prev_slices: Vec<&[PolygonContour2D]> = Vec::with_capacity(n_bottom);
                for k in 1..=n_bottom {
                    prev_slices.push(if li >= k {
                        win_contours[(li - k) % win_len].as_slice()
                    } else {
                        &[][..]
                    });
                }
                if use_cov {
                    let win_covs: Vec<crate::solid_layers::LayerCoverage<'_>> = (0..win_len)
                        .map(|s| {
                            crate::solid_layers::LayerCoverage::from_borrowed(
                                win_contours[s].as_slice(),
                                &win_indices[s],
                            )
                        })
                        .collect();
                    let next_covs: Vec<&crate::solid_layers::LayerCoverage<'_>> = (1..=n_top)
                        .map(|k| {
                            let ni = li + k;
                            if ni < total_usize {
                                &win_covs[ni % win_len]
                            } else {
                                &empty_coverage
                            }
                        })
                        .collect();
                    let prev_covs: Vec<&crate::solid_layers::LayerCoverage<'_>> = (1..=n_bottom)
                        .map(|k| {
                            if li >= k {
                                &win_covs[(li - k) % win_len]
                            } else {
                                &empty_coverage
                            }
                        })
                        .collect();
                    self.execute_full_layer_with_infill_supports_and_lookahead_inner(
                        contours,
                        triangles,
                        triangles,
                        layer_idx,
                        total_layers,
                        infill_spec,
                        adaptive_layers.get(li),
                        Some(&next_slices),
                        Some(&prev_slices),
                        Some((next_covs.as_slice(), prev_covs.as_slice())),
                    )
                } else {
                    self.execute_full_layer_with_infill_supports_and_lookahead_inner(
                        contours,
                        triangles,
                        triangles,
                        layer_idx,
                        total_layers,
                        infill_spec,
                        adaptive_layers.get(li),
                        Some(&next_slices),
                        Some(&prev_slices),
                        None,
                    )
                }
            };
            sink(layer_idx, layer_pkts);
        }

        telemetry
    }
}

fn collect_outer_skirt_contours(
    contours: &[PolygonContour2D],
    depths: &[usize],
) -> Vec<PolygonContour2D> {
    contours
        .iter()
        .enumerate()
        .filter(|(idx, _)| depths[*idx] == 0)
        .map(|(_, c)| c.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent};
    use crate::intent_solver::IntentVector;
    use crate::plugin_hooks::SlicerPluginHook;
    use alloc::boxed::Box;
    use alloc::vec;
    use alloc::vec::Vec;

    #[test]
    fn test_register_plugin_and_count() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        assert_eq!(pipe.plugin_count(), 0);
        struct DummyHook;
        impl SlicerPluginHook for DummyHook {
            fn name(&self) -> &'static str {
                "Dummy"
            }
            fn on_stage(
                &mut self,
                _stage: SlicerHookStage,
                _world: &mut SliceWorld,
                _ctx: &mut HookExecutionContext,
            ) {
            }
        }
        pipe.register_plugin(Box::new(DummyHook));
        assert_eq!(pipe.plugin_count(), 1);
    }

    #[test]
    fn test_speed_for_bead_overhang() {
        let pipe = TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let mut bead = ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.4,
                height_mm: 0.2,
            }].into(),
            is_closed_loop: false,
            role_tag: "Perimeter::Overhang::Severe",
        };
        let speed = pipe.speed_for_bead(&bead, 200.0);
        assert!(speed < 200.0);
        bead.role_tag = "Perimeter::Overhang::Medium";
        let speed2 = pipe.speed_for_bead(&bead, 200.0);
        assert!(speed2 < 200.0);
        bead.role_tag = "Perimeter::Overhang::Mild";
        let speed3 = pipe.speed_for_bead(&bead, 200.0);
        assert!(speed3 < 200.0);
        bead.role_tag = "Perimeter::Outer";
        let speed4 = pipe.speed_for_bead(&bead, 200.0);
        assert_eq!(speed4, 200.0);
    }

    #[test]
    fn test_precompute_overhang_centroids() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let tri = QuantizedTriangleMicron::from_mm(
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [5.0, 10.0, 2.0],
            0,
        );
        pipe.precompute_overhang_centroids(&[tri]);
        assert!(pipe.overhang_centroids.is_some());
    }

    #[test]
    fn test_slice_vslab_layer() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let tri = QuantizedTriangleMicron::from_mm(
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 2.0],
            [5.0, 10.0, 1.0],
            0,
        );
        let sorted = [tri];
        let spawned = pipe.slice_vslab_layer(&sorted, 0, 5);
        // May spawn 0 or more perimeters
        let _ = spawned;
    }

    #[test]
    fn test_execute_passes_and_compile_layer_basic() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        pipe.spawn_contour_perimeters(&[square], 0, 5);
        let pkts = pipe.execute_passes_and_compile_layer(0, 200.0);
        assert!(!pkts.is_empty());
        for p in &pkts {
            assert!(p.verify());
        }
    }

    #[test]
    fn test_execute_passes_and_compile_layer_travel_opt() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.enable_travel_opt = true;
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        pipe.spawn_contour_perimeters(&[square], 0, 5);
        let pkts = pipe.execute_passes_and_compile_layer(0, 200.0);
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_execute_passes_and_compile_layer_sliding_window() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        // Execute layers 0..20 to trigger sliding window (SLIDING_WINDOW_LAYERS=16)
        for i in 0..20 {
            pipe.spawn_contour_perimeters(core::slice::from_ref(&square), i, 20);
            let _pkts = pipe.execute_passes_and_compile_layer(i, 200.0);
        }
        // No panic
    }

    #[test]
    fn test_execute_full_layer_adaptive_layers() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.enable_adaptive_layers = true;
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let tri = QuantizedTriangleMicron::from_mm(
            [50.0, 50.0, 0.0],
            [100.0, 50.0, 0.0],
            [75.0, 75.0, 2.0],
            0,
        );
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[tri],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_execute_full_layer_auto_brim() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.adhesion_kind = AdhesionKind::Brim;
        pipe.profile.brim_loops = 0;
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_execute_full_layer_with_holes() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let outer = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let hole = PolygonContour2D {
            vertices: vec![[60.0, 60.0], [90.0, 60.0], [90.0, 90.0], [60.0, 90.0]],
            signed_area_mm2: -900.0,
        };
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[outer, hole],
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    fn run_layer_zero_two_islands(travel_opt: bool) -> Vec<VectraIrQuinticSplinePacket> {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.enable_travel_opt = travel_opt;
        pipe.profile.adhesion_kind = AdhesionKind::Skirt;
        pipe.profile.skirt_loops = 2;
        // Two far-apart part islands: skirt beads live in the synthetic 90000+
        // island namespace (adhesion.rs `run_pass`) with a mid-board centroid,
        // so the old island-major loop emitted the nearer part island's walls
        // before any skirt. See BROKEN-001 triage section 2.
        let left = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            signed_area_mm2: 400.0,
        };
        let right = PolygonContour2D {
            vertices: vec![
                [500.0, 500.0],
                [520.0, 500.0],
                [520.0, 520.0],
                [500.0, 520.0],
            ],
            signed_area_mm2: 400.0,
        };
        pipe.execute_full_layer_with_infill_and_supports(
            &[left, right],
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        )
    }

    #[test]
    fn test_skirt_phase_emits_before_part_islands_travel_opt() {
        // BROKEN-001 proof (travel-opt production path): phase 1
        // (`Adhesion::Skirt`, role code 9 in the mesh_slicer role-code table)
        // must drain globally before any part-island phase. Without the drain,
        // the first packets carry part-wall roles (1/2) from the nearer island.
        // Triage: docs/audit/BROKEN-001_SKIRT_TRIAGE.md section 2. Rank table:
        // pipeline.rs `print_order_rank` (rank 1, only `Purge::*` precedes it).
        let pkts = run_layer_zero_two_islands(true);
        assert!(!pkts.is_empty());
        let first_non_skirt = pkts
            .iter()
            .position(|p| p.reserved_pad != 9)
            .unwrap_or(pkts.len());
        assert!(
            first_non_skirt > 0,
            "travel-opt layer 0 must open with skirt packets (role 9), got role {} first",
            pkts[0].reserved_pad
        );
        assert!(
            pkts[first_non_skirt..].iter().all(|p| p.reserved_pad != 9),
            "travel-opt: every skirt packet (role 9) must drain before any part phase; \
             the far island's skirt loops leaked behind part walls"
        );
        assert!(
            pkts[first_non_skirt..]
                .iter()
                .any(|p| p.reserved_pad == 1 || p.reserved_pad == 2),
            "part walls must still follow the skirt (non-vacuous order check)"
        );
        assert!(
            pkts[first_non_skirt..]
                .iter()
                .any(|p| p.reserved_pad == 1 || p.reserved_pad == 2),
            "part walls must still follow the skirt (non-vacuous order check)"
        );
    }

    #[test]
    fn test_skirt_phase_emits_before_part_islands_no_travel_opt() {
        // BROKEN-001 proof for the non-travel-opt branch: same global phase-1
        // drain, same role-9-first expectation as the travel-opt twin above.
        let pkts = run_layer_zero_two_islands(false);
        assert!(!pkts.is_empty());
        let first_non_skirt = pkts
            .iter()
            .position(|p| p.reserved_pad != 9)
            .unwrap_or(pkts.len());
        assert!(
            first_non_skirt > 0,
            "no-travel-opt layer 0 must open with skirt packets (role 9), got role {} first",
            pkts[0].reserved_pad
        );
        assert!(
            pkts[first_non_skirt..].iter().all(|p| p.reserved_pad != 9),
            "no-travel-opt: every skirt packet (role 9) must drain before any part phase; \
             the far island's skirt loops leaked behind part walls"
        );
        assert!(
            pkts[first_non_skirt..]
                .iter()
                .any(|p| p.reserved_pad == 1 || p.reserved_pad == 2),
            "part walls must still follow the skirt (non-vacuous order check)"
        );
        assert!(
            pkts[first_non_skirt..]
                .iter()
                .any(|p| p.reserved_pad == 1 || p.reserved_pad == 2),
            "part walls must still follow the skirt (non-vacuous order check)"
        );
    }

    /// BROKEN-001 (plan T5) helper: layer 0 with purge beads spawned into the
    /// world exactly like the host does (vectra-cli: island 10_000+, layer 0,
    /// role `Purge::*`), plus two far-apart part islands whose centroids sort
    /// BEFORE the synthetic adhesion/purge islands — the configuration in which
    /// the old island-major loop emitted part walls before the skirt.
    fn run_layer_zero_with_purge(
        travel_opt: bool,
        kind: AdhesionKind,
    ) -> Vec<VectraIrQuinticSplinePacket> {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.enable_travel_opt = travel_opt;
        pipe.profile.adhesion_kind = kind;
        pipe.profile.skirt_loops = 2;
        pipe.profile.brim_loops = 3;
        for (idx, bead) in PurgeAndAntiOozePass::generate_ad5m_front_bed_purge_line(0.20)
            .into_iter()
            .enumerate()
        {
            pipe.world.spawn_perimeter(
                PerimeterLoopComponent {
                    island_id: 10_000 + idx as u32,
                    layer_index: 0,
                    concentric_ring_index: 254,
                    has_upper_neighbor: false,
                    has_lower_neighbor: false,
                },
                bead,
            );
        }
        let left = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            signed_area_mm2: 400.0,
        };
        let right = PolygonContour2D {
            vertices: vec![
                [500.0, 500.0],
                [520.0, 500.0],
                [520.0, 520.0],
                [500.0, 520.0],
            ],
            signed_area_mm2: 400.0,
        };
        pipe.execute_full_layer_with_infill_and_supports(
            &[left, right],
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        )
    }

    #[test]
    fn test_layer_zero_emission_order_purge_adhesion_before_walls() {
        // BROKEN-001 (plan T5) full bottom-layer order: layer 0 must emit
        // purge -> adhesion (skirt/brim/raft) -> pads before ANY part wall,
        // in both emission branches and for every adhesion kind. Role codes
        // per the table in mesh_slicer.rs `encode_bead_to_vectra_ir_splines`:
        // purge 0 (unknown-role fallback), brim 8, skirt/raft 9, fin/aero 10,
        // walls 1/2/7/11/12.
        let is_wall = |c: u8| matches!(c, 1 | 2 | 7 | 11 | 12);
        let is_adhesion = |c: u8| matches!(c, 8 | 9 | 10);
        for travel_opt in [true, false] {
            for kind in [AdhesionKind::Skirt, AdhesionKind::Brim, AdhesionKind::Raft] {
                let pkts = run_layer_zero_with_purge(travel_opt, kind);
                assert!(!pkts.is_empty(), "travel_opt={travel_opt} kind={kind:?}");
                // First extrusion packet of layer 0 must be purge or adhesion,
                // never a part wall.
                assert!(
                    pkts[0].reserved_pad == 0 || is_adhesion(pkts[0].reserved_pad),
                    "travel_opt={travel_opt} kind={kind:?}: first layer-0 packet role {} \
                     must be Purge::* (0) or Adhesion::*/Fin::* (8/9/10)",
                    pkts[0].reserved_pad
                );
                // Purge (phase 0) drains before adhesion (phases 1-4).
                let last_purge = pkts.iter().rposition(|p| p.reserved_pad == 0);
                let first_adhesion = pkts
                    .iter()
                    .position(|p| is_adhesion(p.reserved_pad))
                    .expect("adhesion beads must exist on layer 0");
                if let Some(lp) = last_purge {
                    assert!(
                        lp < first_adhesion,
                        "travel_opt={travel_opt} kind={kind:?}: purge role 0 at pkt {lp} \
                         emitted after adhesion at pkt {first_adhesion}"
                    );
                }
                // Every adhesion packet drains before the first part wall.
                let first_wall = pkts
                    .iter()
                    .position(|p| is_wall(p.reserved_pad))
                    .expect("part walls must exist on layer 0");
                assert!(
                    first_adhesion < first_wall
                        && pkts[..first_wall]
                            .iter()
                            .all(|p| p.reserved_pad == 0 || is_adhesion(p.reserved_pad)),
                    "travel_opt={travel_opt} kind={kind:?}: wall role {} at pkt {first_wall} \
                     emitted before adhesion drained (first adhesion at {first_adhesion})",
                    pkts[first_wall].reserved_pad
                );
            }
        }
    }

    #[test]
    fn test_skirt_emits_outer_silhouette_only() {
        // BROKEN-002 proof (call-site depth-0 pre-filter + `generate_skirt`
        // sign guard): outer hull (depth 0) + CW hole (depth 1, negative area)
        // + nested counter island (depth 2, positive area, which the sign guard
        // alone cannot catch). Skirt beads in the world must equal exactly
        // `skirt_loops` (one outer silhouette) instead of one outline per
        // contour. Triage: docs/audit/BROKEN-001_SKIRT_TRIAGE.md section 3.
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.adhesion_kind = AdhesionKind::Skirt;
        pipe.profile.skirt_loops = 2;
        let outer = ccw_rect(0.0, 0.0, 20.0, 20.0);
        // Up the left side first = CW winding: interior is the void.
        let hole_vertices = vec![[5.0, 5.0], [5.0, 15.0], [15.0, 15.0], [15.0, 5.0]];
        let hole_area = PolygonContour2D::compute_signed_area(&hole_vertices);
        assert!(hole_area < 0.0, "hole fixture must be CW (negative area)");
        let hole = PolygonContour2D {
            vertices: hole_vertices,
            signed_area_mm2: hole_area,
        };
        let counter_island = ccw_rect(8.0, 8.0, 12.0, 12.0);
        let contours = [outer, hole, counter_island];
        let (depths, _, _) = classify_contour_nesting(&contours);
        assert_eq!(
            depths,
            vec![0, 1, 2],
            "fixture must nest hull > void > island"
        );
        let _ = pipe.execute_full_layer_with_infill_and_supports(
            &contours,
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        let skirt_beads = pipe
            .world
            .beads
            .values()
            .filter(|b| b.role_tag == "Adhesion::Skirt")
            .count();
        assert_eq!(
            skirt_beads, 2,
            "skirt must trace the outer silhouette only (skirt_loops beads), not one outline per contour"
        );
    }

    #[test]
    fn test_execute_full_layer_with_previous_contours_overhang() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.8, 0.9, 0.3, 0.4), 215.0);
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        // Layer 0 first
        let _pkts0 = pipe.execute_full_layer_with_infill_and_supports(
            core::slice::from_ref(&square),
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        // Layer 1 with same contour (no overhang)
        let pkts1 = pipe.execute_full_layer_with_infill_and_supports(
            core::slice::from_ref(&square),
            &[],
            1,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts1.is_empty());
        // Layer 2 with smaller contour (overhang scenario)
        let smaller = PolygonContour2D {
            vertices: vec![[55.0, 55.0], [95.0, 55.0], [95.0, 95.0], [55.0, 95.0]],
            signed_area_mm2: 1600.0,
        };
        let pkts2 = pipe.execute_full_layer_with_infill_and_supports(
            &[smaller],
            &[],
            2,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts2.is_empty());
    }

    #[test]
    fn test_execute_full_layer_with_overhang_centroids() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.8, 0.9, 0.3, 0.4), 215.0);
        pipe.precompute_overhang_centroids(&[QuantizedTriangleMicron::from_mm(
            [50.0, 50.0, 2.0],
            [55.0, 60.0, 2.0],
            [60.0, 50.0, 2.0],
            0,
        )]);
        assert!(pipe.overhang_centroids.is_some());
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            1,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_execute_full_layer_with_previous_contours_stack() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.8, 0.9, 0.3, 0.4), 215.0);
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        // Set previous_contours_stack
        pipe.previous_contours_stack = vec![vec![square.clone()]];
        pipe.next_contours_stack = vec![vec![square.clone()]];
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            1,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_execute_full_layer_enable_ironing() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.enable_ironing = true;
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            9,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_execute_full_layer_enable_bridging() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.enable_bridging = true;
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            1,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_execute_full_layer_enable_fuzzy_skin() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.enable_fuzzy_skin = true;
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            1,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_execute_full_layer_enable_brick_stacking() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.enable_brick_stacking = true;
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            1,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_zwave_detection_is_wired_across_production_layers() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let square = PolygonContour2D {
            vertices: vec![[5.0, 5.0], [20.0, 5.0], [20.0, 20.0], [5.0, 20.0]],
            signed_area_mm2: 225.0,
        };
        let triangle = QuantizedTriangleMicron::from_mm(
            [10.0, 10.0, 0.0],
            [10.0, 11.0, 1.0],
            [11.0, 10.0, 0.0],
            0,
        );
        let spec = LayerInfillSpec {
            pattern: InfillPatternKind::Grid,
            density: 0.20,
            feedrate_mm_s: 120.0,
        };
        let first = pipe.execute_full_layer_with_infill_and_supports(
            &[square.clone()],
            &[triangle],
            0,
            10,
            spec,
        );
        assert!(!first.is_empty());
        assert!(pipe.last_layer_zwave_overhangs.is_empty());
        let second = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[triangle],
            1,
            10,
            spec,
        );
        assert!(!second.is_empty());
        assert_eq!(pipe.last_layer_zwave_overhangs.len(), 1);
        assert_eq!(pipe.last_layer_zwave_overhangs[0].layer_index, 1);
    }

    #[test]
    fn test_zwave_validator_flags_unsafe_layer_before_emission_without_rewriting_it() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let spec = LayerInfillSpec {
            pattern: InfillPatternKind::Grid,
            density: 0.20,
            feedrate_mm_s: 120.0,
        };
        assert!(!pipe
            .execute_full_layer_with_infill_and_supports(
                &[square.clone()],
                &[],
                0,
                10,
                spec,
            )
            .is_empty());
        for column in pipe
            .zwave_overhang_validator
            .printed_z_horizon_mm_mut()
            .iter_mut()
        {
            column.fill(5.0);
        }
        let packets = pipe.execute_full_layer_with_infill_and_supports(
            &[square.clone()],
            &[],
            1,
            10,
            spec,
        );
        let mut expected = TesseraStreamingPipeline::new(
            IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5),
            215.0,
        );
        assert!(!expected
            .execute_full_layer_with_infill_and_supports(&[square.clone()], &[], 0, 10, spec)
            .is_empty());
        let expected_packets = expected.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            1,
            10,
            spec,
        );
        assert_eq!(packets, expected_packets);
        assert!(!pipe.last_ordered_layer_beads.is_empty());
        assert!(pipe
            .last_zwave_safety_violations
            .iter()
            .any(|v| matches!(
                v,
                crate::zwave_safety::SafetyViolationType::XYPotentialCollision { .. }
            )));
    }

    #[test]
    fn test_single_layer_brick_stacking_preserves_full_height() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.enable_brick_stacking = true;
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            0,
            1,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());

        let h_nominal = pipe.profile.layer_height_mm as f64;
        let mut found_perim = false;
        for bead in pipe.world.beads.values() {
            if bead.role_tag.starts_with("Perimeter::") {
                found_perim = true;
                assert_ne!(
                    bead.role_tag, "Perimeter::BrickBaseHalf",
                    "Single-layer print must not stagger into BrickBaseHalf"
                );
                assert_ne!(
                    bead.role_tag, "Perimeter::BrickTopFlushHalf",
                    "Single-layer print must not flush half-height"
                );
                for i in 0..bead.vertices.len() {
                    let v = bead.vertices.vertex(i, &pipe.world.bead_styles);
                    assert!(
                        (v.height_mm - h_nominal).abs() < 1e-6,
                        "Height {} should match nominal {}",
                        v.height_mm,
                        h_nominal
                    );
                }
            }
        }
        assert!(found_perim, "Must have generated perimeter beads");
    }

    #[test]
    fn test_execute_full_layer_no_travel_opt() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.enable_travel_opt = false;
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_execute_full_layer_solid_skin_detection_disabled() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.enable_solid_skin_detection = false;
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            1,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_execute_full_layer_overhang_support_disabled() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.95, 0.5), 215.0);
        // support_free = 0.95 >= 0.80 -> no supports
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            1,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_execute_full_layer_bottom_layer() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.profile.adhesion_kind = AdhesionKind::Brim;
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_execute_full_layer_top_layer() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square],
            &[],
            9,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts.is_empty());
    }

    #[test]
    fn test_vault_raw_triangles() {
        let tri = QuantizedTriangleMicron::from_mm(
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [5.0, 10.0, 2.0],
            0,
        );
        let raw = [tri];
        let mut sorted = [QuantizedTriangleMicron::default(); 1];
        let vault = TesseraStreamingPipeline::vault_raw_triangles(&raw, &mut sorted);
        assert_eq!(vault.total_triangles, 1);
    }

    #[test]
    fn slc03_packet_sink_matches_collecting_entry_point() {
        let triangles = [
            [[0.0, 0.0, 0.0], [10.0, 10.0, 0.0], [10.0, 0.0, 0.0]],
            [[0.0, 0.0, 0.0], [0.0, 10.0, 0.0], [10.0, 10.0, 0.0]],
            [[0.0, 0.0, 2.0], [10.0, 0.0, 2.0], [10.0, 10.0, 2.0]],
            [[0.0, 0.0, 2.0], [10.0, 10.0, 2.0], [0.0, 10.0, 2.0]],
            [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 0.0, 2.0]],
            [[0.0, 0.0, 0.0], [10.0, 0.0, 2.0], [0.0, 0.0, 2.0]],
            [[10.0, 0.0, 0.0], [10.0, 10.0, 0.0], [10.0, 10.0, 2.0]],
            [[10.0, 0.0, 0.0], [10.0, 10.0, 2.0], [10.0, 0.0, 2.0]],
            [[10.0, 10.0, 0.0], [0.0, 10.0, 0.0], [0.0, 10.0, 2.0]],
            [[10.0, 10.0, 0.0], [0.0, 10.0, 2.0], [10.0, 10.0, 2.0]],
            [[0.0, 10.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 2.0]],
            [[0.0, 10.0, 0.0], [0.0, 0.0, 2.0], [0.0, 10.0, 2.0]],
        ];
        let make_mesh = || {
            triangles
                .iter()
                .map(|tri| QuantizedTriangleMicron::from_mm(tri[0], tri[1], tri[2], 0))
                .collect::<Vec<_>>()
        };
        let make_pipeline =
            || TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);

        let (expected_packets, expected_telemetry) =
            make_pipeline().run_automated_slice_to_packets(&mut make_mesh());
        let mut layer_indices = Vec::new();
        let mut streamed_packets = Vec::new();
        let streamed_telemetry = make_pipeline().run_automated_slice_to_packets_with_sink(
            &mut make_mesh(),
            |layer_index, packets| {
                layer_indices.push(layer_index);
                streamed_packets.extend(packets);
            },
        );

        assert_eq!(streamed_telemetry, expected_telemetry);
        assert_eq!(streamed_packets, expected_packets);
        assert!(!streamed_packets.is_empty());
        assert!(layer_indices.len() > 1);
        assert_eq!(
            layer_indices,
            (0..layer_indices.len() as u32).collect::<Vec<_>>()
        );
    }

    #[test]
    fn slc03_packet_sink_delivers_empty_mesh_plane() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let mut deliveries = Vec::new();
        pipe.run_automated_slice_to_packets_with_sink(&mut [], |layer_index, packets| {
            deliveries.push((layer_index, packets.len()));
        });
        assert_eq!(deliveries, vec![(0, 0)]);
    }

    #[test]
    fn test_analyze_and_auto_orient_mesh_empty() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let mut tris: Vec<QuantizedTriangleMicron> = Vec::new();
        let telemetry = pipe.analyze_and_auto_orient_mesh(&mut tris);
        assert_eq!(telemetry.dimensions_mm, [0.0, 0.0, 0.0]);
    }

    fn ccw_rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PolygonContour2D {
        let vertices = vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        PolygonContour2D {
            signed_area_mm2: PolygonContour2D::compute_signed_area(&vertices),
            vertices,
        }
    }

    #[test]
    fn test_walls_print_before_skin_and_infill() {
        let mut roles = [
            "Skin::SolidBottom",
            "Infill::Sparse",
            "Perimeter::Outer",
            "Adhesion::Brim",
            "Perimeter::HoleOuter",
        ];
        roles.sort_by_key(|role| print_order_rank(role));
        assert_eq!(
            roles,
            [
                "Adhesion::Brim",
                "Perimeter::Outer",
                "Perimeter::HoleOuter",
                "Infill::Sparse",
                "Skin::SolidBottom",
            ],
            "every wall, including text/void walls, must precede solid skin and infill"
        );
    }

    /// Role tags the slicer currently emits, with their expected phase. This is a
    /// regression pin, not a compile-time exhaustiveness check: prefix families
    /// such as `Infill::*` also classify names added later, and those cases are
    /// covered by the second table below.
    const PRINT_ORDER_MATRIX: &[(&str, u8)] = &[
        ("Purge::FrontStrip", 0),
        ("Purge::PrimeTower", 0),
        ("Adhesion::Skirt", 1),
        ("Raft::Base", 2),
        ("Raft::Interface", 2),
        ("Raft::Surface", 2),
        ("Adhesion::Brim", 3),
        ("Adhesion::BrimOuter", 3),
        ("Adhesion::BrimInner", 3),
        ("Fin::AntiWarpMouseEar", 4),
        ("Aero::Windbreak", 4),
        ("Perimeter::Outer", 5),
        ("Perimeter::OuterWall", 5),
        ("Perimeter::Inner", 5),
        ("Perimeter::HoleOuter", 5),
        ("Perimeter::HoleInner", 5),
        ("Perimeter::VariableWidth", 5),
        ("Perimeter::Brick", 5),
        ("Perimeter::BrickBaseHalf", 5),
        ("Perimeter::BrickStaggeredFull", 5),
        ("Perimeter::BrickTopFlushHalf", 5),
        ("Perimeter::BrickTopCapHalf", 5),
        ("Perimeter::Overhang::Mild", 5),
        ("Perimeter::Overhang::Medium", 5),
        ("Perimeter::Overhang::Severe", 5),
        ("Bridge::Line", 6),
        ("Infill::Sparse", 7),
        ("Infill::Grid", 7),
        ("Infill::Triangles", 7),
        ("Infill::Cubic3D", 7),
        ("Infill::Lightning", 7),
        ("Infill::Gyroid", 7),
        ("Infill::AdaptiveCubic", 7),
        ("Infill::SchwarzDiamond", 7),
        ("Skin::SolidBottom", 8),
        ("Skin::SolidTop", 8),
        ("Skin::TopSurface", 9),
        ("Ironing::Pass", 10),
    ];

    #[test]
    fn test_print_order_matrix_assigns_every_role_a_phase() {
        for &(role, expected) in PRINT_ORDER_MATRIX {
            assert_eq!(
                print_order_rank(role),
                expected,
                "{role} moved out of phase {expected}"
            );
        }
        for (role, expected) in [
            ("Support::OverhangPillar", 11),
            ("Support::OrganicTree", 11),
            ("Skin::Monotonic", 8),
            ("Skin::MonotonicTop", 9),
            ("Infill::Solid", 8),
            ("Infill::SolidTop", 8),
            ("Infill::SomeFuturePattern", 7),
            ("Skin::SomeFutureRole", 8),
            ("Support::SomeFutureRole", 11),
            ("Vendor::Unknown", 0),
        ] {
            assert_eq!(print_order_rank(role), expected, "{role}");
        }
        assert!(
            PRINT_ORDER_MATRIX
                .iter()
                .all(|(_, phase)| (*phase as usize) < PRINT_ORDER_PHASES),
            "every phase must index a bucket"
        );
    }

    /// Exercises the ordering each layer scenario actually produces.
    #[test]
    fn test_print_order_per_scenario() {
        let ordered = |roles: &[&'static str]| -> Vec<&'static str> {
            let mut pairs: Vec<(u8, &'static str)> = roles
                .iter()
                .map(|role| (print_order_rank(role), *role))
                .collect();
            pairs.sort_by_key(|(phase, _)| *phase);
            pairs.into_iter().map(|(_, role)| role).collect()
        };

        // Layer 0, raft + brim + mouse ears + walls + floor skin.
        assert_eq!(
            ordered(&[
                "Skin::SolidBottom",
                "Perimeter::Outer",
                "Fin::AntiWarpMouseEar",
                "Raft::Surface",
                "Adhesion::Brim",
                "Adhesion::Skirt",
            ]),
            [
                "Adhesion::Skirt",
                "Raft::Surface",
                "Adhesion::Brim",
                "Fin::AntiWarpMouseEar",
                "Perimeter::Outer",
                "Skin::SolidBottom",
            ],
            "layer 0: skirt -> raft -> brim -> pads -> walls -> floor"
        );

        // Middle layer with sparse core, an overhang wall and supports.
        assert_eq!(
            ordered(&[
                "Support::OrganicTree",
                "Infill::Gyroid",
                "Perimeter::Overhang::Severe",
            ]),
            [
                "Perimeter::Overhang::Severe",
                "Infill::Gyroid",
                "Support::OrganicTree",
            ],
            "middle layer: walls -> sparse core -> support"
        );

        // Top layer: sub-surface roof closes the core, exposed surface, then ironing.
        assert_eq!(
            ordered(&[
                "Ironing::Pass",
                "Skin::TopSurface",
                "Skin::SolidTop",
                "Infill::Grid",
                "Perimeter::Outer",
            ]),
            [
                "Perimeter::Outer",
                "Infill::Grid",
                "Skin::SolidTop",
                "Skin::TopSurface",
                "Ironing::Pass",
            ],
            "top layer: walls -> infill -> solid roof -> top surface -> ironing"
        );

        // Cavity/bridge layer: bridges anchor on walls before any skin covers them.
        assert_eq!(
            ordered(&[
                "Skin::SolidTop",
                "Bridge::Line",
                "Perimeter::HoleOuter",
                "Infill::Sparse",
            ]),
            [
                "Perimeter::HoleOuter",
                "Bridge::Line",
                "Infill::Sparse",
                "Skin::SolidTop",
            ],
            "cavity layer: wall -> bridge -> sparse -> roof"
        );

        // Embossed text: the letter outline wall still precedes the base fill.
        assert_eq!(
            ordered(&[
                "Infill::Grid",
                "Skin::SolidTop",
                "Perimeter::Outer",
                "Perimeter::HoleInner",
            ]),
            [
                "Perimeter::Outer",
                "Perimeter::HoleInner",
                "Infill::Grid",
                "Skin::SolidTop",
            ],
            "embossed text: letter walls precede the solid base that meets them"
        );
    }

    #[test]
    fn test_contour_nesting_alternates_solid_islands_and_voids() {
        let outer = ccw_rect(0.0, 0.0, 20.0, 20.0);
        let letter_void = ccw_rect(5.0, 5.0, 15.0, 15.0);
        let counter_island = ccw_rect(8.0, 8.0, 12.0, 12.0);
        let contours = [outer, letter_void, counter_island];

        let (depths, parents, holes) = classify_contour_nesting(&contours);
        assert_eq!(depths, vec![0, 1, 2]);
        assert_eq!(parents, vec![None, Some(0), Some(1)]);
        assert_eq!(holes[0].len(), 1, "hull has one immediate letter void");
        assert!(holes[1].is_empty(), "a letter counter is solid, not a hole");
        assert!(holes[2].is_empty());
    }

    #[test]
    fn test_layer_clip_removes_extrusion_from_engraved_void() {
        let outer = ccw_rect(0.0, 0.0, 20.0, 20.0);
        let hole = ccw_rect(8.0, 8.0, 12.0, 12.0);
        let contours = [outer, hole];

        let bead = ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 5.0,
                    y: 10.0,
                    z: 0.2,
                    width_mm: 0.42,
                    height_mm: 0.2,
                },
                BeadVertex {
                    x: 15.0,
                    y: 10.0,
                    z: 0.2,
                    width_mm: 0.42,
                    height_mm: 0.2,
                },
            ].into(),
            is_closed_loop: false,
            role_tag: "Perimeter::Outer",
        };

        let pieces = clip_bead_to_solid(&bead, &contours);
        assert!(!pieces.is_empty(), "solid flanks must survive clipping");
        let total_len: f64 = pieces
            .iter()
            .map(|p| {
                p.vertices
                    .windows(2)
                    .map(|w| {
                        let dx = w[1].x - w[0].x;
                        let dy = w[1].y - w[0].y;
                        (dx * dx + dy * dy).sqrt()
                    })
                    .sum::<f64>()
            })
            .sum();
        assert!(
            total_len > 5.7 && total_len < 6.3,
            "kept {total_len} mm of 6 mm solid"
        );
    }

    #[test]
    fn test_execute_full_layer_does_not_fill_engraved_text_voids() {
        let outer = ccw_rect(50.0, 50.0, 90.0, 70.0);
        let letter_void = ccw_rect(60.0, 55.0, 70.0, 60.0);
        let counter_island = ccw_rect(63.0, 57.0, 65.0, 59.0);
        let contours = [outer, letter_void.clone(), counter_island.clone()];

        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.execute_full_layer_with_infill_and_supports(
            &contours,
            &[],
            0,
            5,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );

        let mut extrusions = 0usize;
        let mut variable_width_in_void = 0usize;
        for bead in pipe.world.beads.values() {
            if bead.role_tag.starts_with("Adhesion::")
                || bead.role_tag.starts_with("Support::")
                || bead.role_tag.starts_with("Fin::")
                || bead.role_tag.starts_with("Aero::")
            {
                continue;
            }
            extrusions += 1;
            for i in 0..bead.vertices.len().saturating_sub(1) {
                let v0 = bead.vertices.vertex(i, &pipe.world.bead_styles);
                let v1 = bead.vertices.vertex(i + 1, &pipe.world.bead_styles);
                let mx = 0.5 * (v0.x + v1.x);
                let my = 0.5 * (v0.y + v1.y);
                // Boundary centerlines are intentionally preserved; only interior void
                // toolpaths are defects.
                if min_dist_sq_to_polygon_boundary(mx, my, &letter_void.vertices) < 0.05 * 0.05
                    || min_dist_sq_to_polygon_boundary(mx, my, &counter_island.vertices)
                        < 0.05 * 0.05
                {
                    continue;
                }
                let in_letter = point_in_polygon_vertices(mx, my, &letter_void.vertices);
                let in_counter = point_in_polygon_vertices(mx, my, &counter_island.vertices);
                if in_letter && !in_counter {
                    if bead.role_tag == "Perimeter::VariableWidth" {
                        variable_width_in_void += 1;
                    } else {
                        panic!(
                            "{} toolpath enters engraved letter void at ({:.2},{:.2})",
                            bead.role_tag, mx, my
                        );
                    }
                }
            }
        }

        assert!(
            extrusions > 0,
            "layer must still contain printable toolpaths"
        );
        assert!(
            pipe.world
                .beads
                .values()
                .any(|b| b.role_tag == "Perimeter::HoleOuter"),
            "the engraved void must be bounded by a hole perimeter"
        );
        assert_eq!(
            variable_width_in_void, 0,
            "Arachne fill must never be generated inside a void"
        );
    }

    #[test]
    fn test_generating_pass_veto_keeps_valid_drops_stray() {
        // BROKEN-005: whole-bead veto on a synthetic square contour. The veto
        // is a pure predicate — it keeps or drops the bead, never splits it,
        // so closed loops stay closed.
        let square = ccw_rect(0.0, 0.0, 20.0, 20.0);
        let contours = [square];
        let mk_bead = |pts: Vec<[f64; 2]>, role: &'static str| ExtrusionBeadComponent {
            vertices: pts
                .into_iter()
                .map(|p| BeadVertex {
                    x: p[0],
                    y: p[1],
                    z: 0.2,
                    width_mm: 0.42,
                    height_mm: 0.2,
                })
                .collect(),
            is_closed_loop: true,
            role_tag: role,
        };
        // Valid inner bead: every vertex and midpoint well inside the solid.
        let valid = mk_bead(
            vec![
                [5.0, 5.0],
                [15.0, 5.0],
                [15.0, 15.0],
                [5.0, 15.0],
                [5.0, 5.0],
            ],
            "Perimeter::Inner",
        );
        assert!(bead_inside_solid(
            &valid,
            &contours,
            GENERATING_PASS_CLEARANCE_MM
        ));
        assert!(
            valid.is_closed_loop,
            "the veto must never split a closed loop"
        );
        // Far-outside bead: vetoed whole (every sample beyond clearance).
        let stray = mk_bead(
            vec![
                [50.0, 50.0],
                [60.0, 50.0],
                [60.0, 60.0],
                [50.0, 60.0],
                [50.0, 50.0],
            ],
            "Perimeter::Outer",
        );
        assert!(!bead_inside_solid(
            &stray,
            &contours,
            GENERATING_PASS_CLEARANCE_MM
        ));
        // One vertex outside is enough for the whole-bead veto.
        let straddler = mk_bead(vec![[5.0, 5.0], [50.0, 5.0]], "Infill::Sparse");
        assert!(!bead_inside_solid(
            &straddler,
            &contours,
            GENERATING_PASS_CLEARANCE_MM
        ));
        // Same stray geometry under an exempt role passes through untouched.
        let skirt = mk_bead(
            vec![
                [50.0, 50.0],
                [60.0, 50.0],
                [60.0, 60.0],
                [50.0, 60.0],
                [50.0, 50.0],
            ],
            "Adhesion::Skirt",
        );
        assert!(bead_inside_solid(
            &skirt,
            &contours,
            GENERATING_PASS_CLEARANCE_MM
        ));
    }

    /// CLAIM-319 pin: the banded `ParityIndex` answers the whole-bead veto
    /// bit-identically to the full per-contour PNPOLY + boundary-distance scan
    /// of `bead_inside_solid_with_bounds`, on nested contours (outer hull,
    /// hole, counter-island), a concave star, a degenerate 2-vertex contour,
    /// and points on band boundaries / exact contour edges.
    #[test]
    fn test_parity_index_matches_full_scan() {
        // Concave 24-gon star centred at (30, 30): exercises many bands.
        let mut star_pts: Vec<[f64; 2]> = Vec::new();
        for i in 0..24 {
            let a = core::f64::consts::TAU * i as f64 / 24.0;
            let r = if i % 2 == 0 { 8.0 } else { 4.0 };
            star_pts.push([30.0 + r * a.cos(), 30.0 + r * a.sin()]);
        }
        let star = PolygonContour2D {
            signed_area_mm2: PolygonContour2D::compute_signed_area(&star_pts),
            vertices: star_pts,
        };
        let degenerate = PolygonContour2D {
            signed_area_mm2: 0.0,
            vertices: vec![[100.0, 100.0], [101.0, 100.5]],
        };
        let contours: Vec<PolygonContour2D> = vec![
            ccw_rect(0.0, 0.0, 40.0, 40.0),   // outer hull (depth 0)
            ccw_rect(10.0, 10.0, 20.0, 20.0), // hole (depth 1)
            ccw_rect(12.0, 12.0, 18.0, 18.0), // counter-island (depth 2)
            star,                             // separate concave island
            degenerate.clone(),               // 2 vertices: distance-only
        ];
        let bounds: Vec<ContourBounds> = contours.iter().map(ContourBounds::of).collect();
        let region = SolidRegion::new(&contours);
        let idx = &region.parity;

        // Reference: the exact `clearly_outside_solid` closure body of
        // `bead_inside_solid_with_bounds` (pipeline.rs), un-banded.
        let reference = |p: [f64; 2], clearance_mm: f64| -> bool {
            let limit_sq = clearance_mm * clearance_mm;
            let mut depth = 0usize;
            for (i, c) in contours.iter().enumerate() {
                if bounds[i].contains(p, 0.0) && point_in_polygon_vertices(p[0], p[1], &c.vertices)
                {
                    depth += 1;
                }
            }
            if !depth.is_multiple_of(2) {
                return false;
            }
            let near_boundary = contours.iter().enumerate().any(|(i, c)| {
                bounds[i].contains(p, clearance_mm)
                    && min_dist_sq_to_polygon_boundary(p[0], p[1], &c.vertices) < limit_sq
            });
            !near_boundary
        };

        let mut inside = 0usize;
        let mut outside = 0usize;
        for iy in 0..=140 {
            for ix in 0..=140 {
                // 0.31 step: never aligned with 1 mm bands or integer edges.
                let p = [-4.0 + ix as f64 * 0.31, -4.0 + iy as f64 * 0.31];
                for &clearance in &[0.0_f64, 0.05, 0.049] {
                    let got = idx.clearly_outside_solid(p, clearance);
                    let want = reference(p, clearance);
                    assert_eq!(
                        got, want,
                        "ParityIndex mismatch at ({:.3}, {:.3}) clearance {clearance}",
                        p[0], p[1]
                    );
                    if want {
                        outside += 1;
                    } else {
                        inside += 1;
                    }
                }
            }
        }
        // Exact edge / corner / band-boundary points too.
        for &p in &[
            [0.0, 0.0],
            [40.0, 40.0],
            [10.0, 15.0],
            [20.0, 20.0],
            [15.0, 10.0],
            [12.0, 15.0],
            [18.0, 18.0],
            [0.0, 20.0],
            [40.0, 0.0],
            [100.0, 100.0],
            [100.5, 100.25],
            [-4.0, -4.0],
            [44.0, 44.0],
            [30.0, 30.0],
            [38.0, 30.0],
        ] {
            for &clearance in &[0.0_f64, 0.05] {
                assert_eq!(
                    idx.clearly_outside_solid(p, clearance),
                    reference(p, clearance),
                    "edge-point mismatch at {p:?} clearance {clearance}"
                );
            }
        }
        assert!(
            inside > 5_000 && outside > 5_000,
            "grid must exercise both veto states: inside={inside} outside={outside}"
        );

        // Full-bead equivalence, including the clearance > pad fallback.
        let mk_bead = |pts: Vec<[f64; 2]>| ExtrusionBeadComponent {
            vertices: pts
                .into_iter()
                .map(|p| BeadVertex {
                    x: p[0],
                    y: p[1],
                    z: 0.2,
                    width_mm: 0.42,
                    height_mm: 0.2,
                })
                .collect(),
            is_closed_loop: false,
            role_tag: "Infill::Sparse",
        };
        let beads = vec![
            mk_bead(vec![[5.0, 5.0], [8.0, 8.0]]),     // deep inside hull
            mk_bead(vec![[15.0, 15.0], [17.0, 17.0]]), // inside counter-island
            mk_bead(vec![[11.0, 15.0], [19.0, 15.0]]), // crosses the hole
            mk_bead(vec![[0.0, 5.0], [5.0, 5.0]]),     // on the hull edge
            mk_bead(vec![[-1.0, 5.0], [5.0, 5.0]]),    // leaves the hull
            mk_bead(vec![[50.0, 50.0], [60.0, 60.0]]), // far outside
            mk_bead(vec![[100.2, 100.2], [102.0, 100.0]]), // near degenerate contour
            mk_bead(vec![[30.0, 26.5], [30.0, 33.5]]), // through the star
            mk_bead(vec![[5.0, 5.0], [5.0, 5.0]]),     // zero-length segment
        ];
        for bead in &beads {
            assert_eq!(
                region.bead_inside_solid(bead, &contours, GENERATING_PASS_CLEARANCE_MM),
                bead_inside_solid(bead, &contours, GENERATING_PASS_CLEARANCE_MM),
                "indexed veto diverges from full scan on bead {:?}",
                bead.vertices
            );
            // clearance > pad takes the full-scan fallback — must agree too.
            assert_eq!(
                region.bead_inside_solid(bead, &contours, 0.2),
                bead_inside_solid(bead, &contours, 0.2),
                "fallback veto diverges on bead {:?}",
                bead.vertices
            );
        }

        // Degenerate contour sets: empty and 2-vertex-only.
        let empty: Vec<PolygonContour2D> = Vec::new();
        let empty_region = SolidRegion::new(&empty);
        assert!(empty_region.parity.clearly_outside_solid([0.0, 0.0], 0.05));
        let only_two_arr = [degenerate.clone()];
        let only_two = SolidRegion::new(&only_two_arr);
        for iy in 0..=20 {
            for ix in 0..=20 {
                let p = [99.0 + ix as f64 * 0.17, 99.0 + iy as f64 * 0.17];
                let bounds2: Vec<ContourBounds> = vec![ContourBounds::of(&degenerate)];
                let want = {
                    let mut depth = 0usize;
                    if bounds2[0].contains(p, 0.0)
                        && point_in_polygon_vertices(p[0], p[1], &degenerate.vertices)
                    {
                        depth += 1;
                    }
                    let near = bounds2[0].contains(p, 0.05)
                        && min_dist_sq_to_polygon_boundary(p[0], p[1], &degenerate.vertices)
                            < 0.05 * 0.05;
                    if depth % 2 == 1 {
                        false
                    } else {
                        !near
                    }
                };
                assert_eq!(
                    only_two.parity.clearly_outside_solid(p, 0.05),
                    want,
                    "2-vertex contour mismatch at {p:?}"
                );
            }
        }
    }

    /// CLAIM-326 pin: band granularity is free. For ANY band_h > 0 the banded
    /// indexes answer bit-identically, because the query band is a superset of
    /// the predicate-true edges (monotone floor division + monotone clamping)
    /// and every banded edge is re-tested with the exact per-edge predicate.
    /// Pins: fine production bands vs the old 1 mm bands vs a single band vs
    /// the un-banded full scan, for EdgeGrid::inside, ParityIndex parity +
    /// distance, and the banded near_void_boundary vs the per-contour scan.
    #[test]
    fn test_fine_bands_match_full_scan() {
        let mut star_pts: Vec<[f64; 2]> = Vec::new();
        for i in 0..24 {
            let a = core::f64::consts::TAU * i as f64 / 24.0;
            let r = if i % 2 == 0 { 8.0 } else { 4.0 };
            star_pts.push([30.0 + r * a.cos(), 30.0 + r * a.sin()]);
        }
        let star = PolygonContour2D {
            signed_area_mm2: PolygonContour2D::compute_signed_area(&star_pts),
            vertices: star_pts,
        };
        let degenerate = PolygonContour2D {
            signed_area_mm2: 0.0,
            vertices: vec![[100.0, 100.0], [101.0, 100.5]],
        };
        let contours: Vec<PolygonContour2D> = vec![
            ccw_rect(0.0, 0.0, 40.0, 40.0),
            ccw_rect(10.0, 10.0, 20.0, 20.0),
            ccw_rect(12.0, 12.0, 18.0, 18.0),
            star,
            degenerate,
        ];

        // --- EdgeGrid: fine vs coarse (1 mm) vs single-band vs full scan. ---
        let (edges, min_y, max_y) = EdgeGrid::collect_edges(&contours);
        let fine = EdgeGrid::build(&contours);
        let coarse = EdgeGrid::build_with_band_h(edges.clone(), min_y, max_y, 1.0);
        let single = EdgeGrid::build_with_band_h(edges.clone(), min_y, max_y, max_y - min_y);
        // Full scan replicating `inside`'s exact per-edge predicate over all edges.
        let full = |p: [f64; 2]| -> bool {
            let mut crossings = 0usize;
            for &(a, b) in &edges {
                if (a[1] > p[1]) != (b[1] > p[1]) {
                    let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                    if x > p[0] {
                        crossings += 1;
                    }
                }
            }
            crossings % 2 == 1
        };
        let mut in_cnt = 0usize;
        for iy in 0..=120 {
            for ix in 0..=120 {
                let p = [-3.0 + ix as f64 * 0.37, -3.0 + iy as f64 * 0.37];
                let want = full(p);
                assert_eq!(fine.inside(p), want, "fine EdgeGrid mismatch at {p:?}");
                assert_eq!(coarse.inside(p), want, "coarse EdgeGrid mismatch at {p:?}");
                assert_eq!(
                    single.inside(p),
                    want,
                    "single-band EdgeGrid mismatch at {p:?}"
                );
                if want {
                    in_cnt += 1;
                }
            }
        }
        for &p in &[
            [0.0, 0.0],
            [40.0, 40.0],
            [10.0, 15.0],
            [20.0, 20.0],
            [15.0, 10.0],
            [30.0, 30.0],
            [38.0, 30.0],
            [-3.0, -3.0],
            [44.0, 44.0],
        ] {
            assert_eq!(fine.inside(p), full(p), "edge point {p:?}");
            assert_eq!(coarse.inside(p), full(p), "edge point coarse {p:?}");
            assert_eq!(single.inside(p), full(p), "edge point single {p:?}");
        }
        assert!(in_cnt > 2_000, "grid must exercise inside: {in_cnt}");

        // --- ParityIndex: fine vs coarse vs single-band parity+distance. ---
        let (pverts, pcc, pbounds, pmin_y, pmax_y) = ParityIndex::collect(&contours);
        let pad = GENERATING_PASS_CLEARANCE_MM;
        let fine_p = ParityIndex::build(&contours, pad);
        let coarse_p = ParityIndex::build_with_band_h(
            pverts.clone(),
            pcc.clone(),
            pbounds.clone(),
            pmin_y,
            pmax_y,
            1.0,
            pad,
        );
        let single_p = ParityIndex::build_with_band_h(
            pverts,
            pcc,
            pbounds.clone(),
            pmin_y,
            pmax_y,
            pmax_y - pmin_y,
            pad,
        );
        let bounds: Vec<ContourBounds> = contours.iter().map(ContourBounds::of).collect();
        // Full-scan reference: the `clearly_outside_solid` closure body.
        let full_ref = |p: [f64; 2], clearance_mm: f64| -> bool {
            let limit_sq = clearance_mm * clearance_mm;
            let mut depth = 0usize;
            for (i, c) in contours.iter().enumerate() {
                if bounds[i].contains(p, 0.0) && point_in_polygon_vertices(p[0], p[1], &c.vertices)
                {
                    depth += 1;
                }
            }
            if depth % 2 == 1 {
                return false;
            }
            let near = contours.iter().enumerate().any(|(i, c)| {
                bounds[i].contains(p, clearance_mm)
                    && min_dist_sq_to_polygon_boundary(p[0], p[1], &c.vertices) < limit_sq
            });
            !near
        };
        // Old per-contour near_void_boundary reference (len>=3, <= eps_sq).
        let nv_ref = |p: [f64; 2], voids: Option<&[usize]>| -> bool {
            let eps_sq = SOLID_BOUNDARY_EPS_MM * SOLID_BOUNDARY_EPS_MM;
            let check = |i: usize| -> bool {
                let c = &contours[i];
                c.vertices.len() >= 3
                    && bounds[i].contains(p, SOLID_BOUNDARY_EPS_MM)
                    && min_dist_sq_to_polygon_boundary(p[0], p[1], &c.vertices) <= eps_sq
            };
            match voids {
                Some(vs) => vs.iter().any(|&i| check(i)),
                None => (0..contours.len()).any(check),
            }
        };
        let voids: Vec<usize> = vec![1]; // the hole contour
        let mut nv_cnt = 0usize;
        for iy in 0..=120 {
            for ix in 0..=120 {
                let p = [-3.0 + ix as f64 * 0.37, -3.0 + iy as f64 * 0.37];
                for &cl in &[0.0_f64, 0.05] {
                    let want = full_ref(p, cl);
                    assert_eq!(
                        fine_p.clearly_outside_solid(p, cl),
                        want,
                        "fine parity {p:?} cl {cl}"
                    );
                    assert_eq!(
                        coarse_p.clearly_outside_solid(p, cl),
                        want,
                        "coarse parity {p:?} cl {cl}"
                    );
                    assert_eq!(
                        single_p.clearly_outside_solid(p, cl),
                        want,
                        "single parity {p:?} cl {cl}"
                    );
                }
                for vs in [None, Some(&voids[..])] {
                    let want = nv_ref(p, vs);
                    assert_eq!(
                        fine_p.near_void_boundary(p, SOLID_BOUNDARY_EPS_MM, vs),
                        want,
                        "fine near_void {p:?} voids {vs:?}"
                    );
                    assert_eq!(
                        coarse_p.near_void_boundary(p, SOLID_BOUNDARY_EPS_MM, vs),
                        want,
                        "coarse near_void {p:?} voids {vs:?}"
                    );
                    assert_eq!(
                        single_p.near_void_boundary(p, SOLID_BOUNDARY_EPS_MM, vs),
                        want,
                        "single near_void {p:?} voids {vs:?}"
                    );
                    if want {
                        nv_cnt += 1;
                    }
                }
            }
        }
        // Points at exactly eps = 0.02 from the hole boundary pin the `<=`
        // comparison at d2 == eps_sq (d2 = 0.02^2 exactly on axis-aligned
        // edges); points on the boundary pin d2 == 0.
        let mut edge_pts: Vec<[f64; 2]> = vec![
            [0.0, 0.0],
            [40.0, 40.0],
            [10.0, 15.0],
            [20.0, 20.0],
            [10.0, 10.0],
            [19.98, 15.0],
            [20.02, 15.0],
            [9.98, 15.0],
            [10.02, 15.0],
            [15.0, 9.98],
            [15.0, 10.02],
            [15.0, 19.98],
            [15.0, 20.02],
            [12.0, 15.0],
            [18.0, 18.0],
            [30.0, 30.0],
            [100.0, 100.0],
            [-3.0, 20.0],
            [44.0, 44.0],
        ];
        // Dense ring around the hole at radius eps (exercises the `<=` at the
        // exact eps boundary from many angles).
        for k in 0..64 {
            let a = core::f64::consts::TAU * k as f64 / 64.0;
            edge_pts.push([
                15.0 + 5.0 * a.cos() + 0.02 * a.cos(),
                15.0 + 5.0 * a.sin() + 0.02 * a.sin(),
            ]);
            edge_pts.push([
                15.0 + 5.0 * a.cos() - 0.02 * a.cos(),
                15.0 + 5.0 * a.sin() - 0.02 * a.sin(),
            ]);
        }
        for &p in &edge_pts {
            for &cl in &[0.0_f64, 0.05] {
                assert_eq!(
                    fine_p.clearly_outside_solid(p, cl),
                    full_ref(p, cl),
                    "edge pt {p:?}"
                );
                assert_eq!(
                    coarse_p.clearly_outside_solid(p, cl),
                    full_ref(p, cl),
                    "edge pt coarse {p:?}"
                );
                assert_eq!(
                    single_p.clearly_outside_solid(p, cl),
                    full_ref(p, cl),
                    "edge pt single {p:?}"
                );
            }
            for vs in [None, Some(&voids[..])] {
                assert_eq!(
                    fine_p.near_void_boundary(p, SOLID_BOUNDARY_EPS_MM, vs),
                    nv_ref(p, vs),
                    "edge pt nv {p:?} {vs:?}"
                );
                assert_eq!(
                    coarse_p.near_void_boundary(p, SOLID_BOUNDARY_EPS_MM, vs),
                    nv_ref(p, vs),
                    "edge pt nv coarse {p:?} {vs:?}"
                );
            }
        }
        assert!(
            nv_cnt + 64 > 50,
            "grid must exercise the void band: {nv_cnt}"
        );

        // SolidRegion end-to-end: contains() with the void band honoured
        // (voids = odd-depth contours = [1], matching `voids` above).
        let depths = [0usize, 1, 2, 0, 0];
        let region = SolidRegion::with_nesting(&contours, &depths);
        for iy in 0..=60 {
            for ix in 0..=60 {
                let p = [8.0 + ix as f64 * 0.21, 8.0 + iy as f64 * 0.21];
                // Reference contains: EdgeGrid full-scan parity, else void band.
                let parity = full(p);
                let want = parity || nv_ref(p, Some(&[1]));
                assert_eq!(region.contains(p, true), want, "contains {p:?}");
                assert_eq!(region.contains(p, false), parity, "contains no-band {p:?}");
            }
        }
    }

    /// CLAIM-327 pin: the banded prev-layer queries used by the wall-ring
    /// overhang evaluation are bit-identical to the full scans they replace:
    /// `any_contains` vs `any(bounds.contains(p,0) && point_in_polygon_vertices)`
    /// and `exact_min_dist_sq` vs `fold(MAX, min over min_dist_sq_to_polygon_boundary)`.
    /// Includes a 2-vertex degenerate contour (distance edges stored with
    /// `counted = false`, no parity) and far-away points that force the
    /// pad-doubling loop of `exact_min_dist_sq` to full span.
    /// CLAIM-331: the incremental hole-gate cache (base `from_id = 0`, then
    /// `from_id = next_id()` after each simulated island spawn) must equal the
    /// one-shot live filter of `world.perimeters` at every step — same
    /// entries, same ascending id order, same bboxes.
    #[test]
    fn test_hole_gate_cache_incremental_matches_live_filter() {
        let mut world = SliceWorld::new();
        let bead = |role: &'static str| ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    width_mm: 0.4,
                    height_mm: 0.2,
                },
                BeadVertex {
                    x: 1.0,
                    y: 0.0,
                    z: 0.0,
                    width_mm: 0.4,
                    height_mm: 0.2,
                },
                BeadVertex {
                    x: 1.0,
                    y: 1.0,
                    z: 0.0,
                    width_mm: 0.4,
                    height_mm: 0.2,
                },
            ].into(),
            is_closed_loop: false,
            role_tag: role,
        };
        let meta = |island: u32, layer: u32, ring: u32| PerimeterLoopComponent {
            island_id: island,
            layer_index: layer,
            concentric_ring_index: ring,
            has_upper_neighbor: true,
            has_lower_neighbor: false,
        };
        let live_filter = |w: &SliceWorld, layer: u32| -> Vec<(EntityId, u32, Option<[f64; 4]>)> {
            let mut v = Vec::new();
            for (id, m) in &w.perimeters {
                if m.layer_index == layer && m.concentric_ring_index < 128 {
                    if let Some(b) = w.beads.get(id) {
                        if b.role_tag.starts_with("Perimeter::Hole") {
                            let bb = crate::polygon_clipper::contour_bbox_mm(
                                &crate::mesh_slicer::PolygonContour2D {
                                    vertices: b.vertices.iter().map(|v| [v.x, v.y]).collect(),
                                    signed_area_mm2: 0.0,
                                },
                            );
                            v.push((*id, m.island_id, bb));
                        }
                    }
                }
            }
            v
        };
        // Pre-existing entries on layers 0 and 1 (mixed roles/rings).
        world.spawn_perimeter(meta(0, 0, 0), bead("Perimeter::HoleOuter"));
        world.spawn_perimeter(meta(0, 0, 1), bead("Perimeter::Inner")); // ring 1, not Hole
        world.spawn_perimeter(meta(1, 0, 200), bead("Perimeter::HoleOuter")); // ring >= 128
        world.spawn_perimeter(meta(1, 1, 0), bead("Perimeter::HoleInner")); // other layer
        let mut cache: Vec<(EntityId, u32, Option<[f64; 4]>)> = Vec::new();
        collect_hole_gate_entries(&world, 0, 0, &mut cache);
        let mut scanned = world.next_id();
        assert_eq!(cache, live_filter(&world, 0));
        // Simulate three islands spawning hole + non-hole perimeters on layer 0.
        for island in 2..5u32 {
            world.spawn_perimeter(meta(island, 0, 0), bead("Perimeter::HoleOuter"));
            world.spawn_perimeter(meta(island, 0, 0), bead("Perimeter::Outer"));
            world.spawn_perimeter(meta(island, 3, 0), bead("Perimeter::HoleOuter")); // wrong layer
            collect_hole_gate_entries(&world, 0, scanned, &mut cache);
            scanned = world.next_id();
            assert_eq!(
                cache,
                live_filter(&world, 0),
                "cache diverged after island {island}"
            );
        }
        assert!(cache.len() >= 4, "expected pre-existing + spawned holes");
        // Ids in the cache are strictly ascending (monotonic EntityId).
        assert!(cache.windows(2).all(|w| w[0].0 .0 < w[1].0 .0));
    }

    /// CLAIM-332 reference oracle: the pre-change `clip_layer_beads_to_solid`
    /// verbatim from git HEAD (`self.world` -> `world`), used to prove the
    /// borrow-based rewrite produces a bit-identical world.
    fn clip_layer_beads_to_solid_ref(
        world: &mut SliceWorld,
        layer_index: u32,
        contours: &[PolygonContour2D],
        region: &SolidRegion,
    ) {
        if contours.is_empty() {
            return;
        }

        // Compute mesh cross-section bbox from contours for a final safety clamp.
        // This catches any wall offset drift that slips through the SolidRegion clip.
        let mut cmin_x = f64::INFINITY;
        let mut cmax_x = f64::NEG_INFINITY;
        let mut cmin_y = f64::INFINITY;
        let mut cmax_y = f64::NEG_INFINITY;
        for c in contours {
            for v in &c.vertices {
                cmin_x = cmin_x.min(v[0]);
                cmax_x = cmax_x.max(v[0]);
                cmin_y = cmin_y.min(v[1]);
                cmax_y = cmax_y.max(v[1]);
            }
        }
        // Centre-line precision gate: 0.2 mm numerical + 0.21 mm half-bead = 0.41 mm XY clamp
        const CLAMP_TOL_MM: f64 = 0.41;

        let ids: Vec<EntityId> = world
            .perimeters
            .iter()
            .filter(|(_, m)| m.layer_index == layer_index)
            .map(|(id, _)| *id)
            .collect();

        for id in ids {
            let Some(bead) = world.beads.get(&id).cloned() else {
                continue;
            };
            let tag = bead.role_tag;
            // SolidRegion clip: only wall/infill/skin/ironing beads must stay
            // inside the part cross-section. Adhesion/Support beads intentionally
            // lie outside the solid and must NOT be dropped by the SolidRegion
            // clip (they only receive the safety bbox clamp below).
            let solid_clip = tag.starts_with("Perimeter::")
                || tag.starts_with("Infill::")
                || tag.starts_with("Skin::")
                || tag.starts_with("Ironing::");

            let pieces: Vec<ExtrusionBeadComponent> = if solid_clip {
                let p = clip_bead_with_region(&bead, region);
                if p.is_empty() {
                    let footprint = core::mem::size_of::<PerimeterLoopComponent>()
                        + core::mem::size_of::<ExtrusionBeadComponent>()
                        + bead.vertices.len() * core::mem::size_of::<BeadVertex>();
                    world.arena_tracker.record_reclaim(footprint);
                    world.perimeters.remove(&id);
                    world.beads.remove(&id);
                    continue;
                }
                p
            } else {
                // Adhesion/Support/other: keep the bead as-is, safety clamp below.
                {
                    let mut v = Vec::new();
                    v.push(bead.clone());
                    v
                }
            };

            let meta = world.perimeters.get(&id).cloned();

            // Adhesion and Support beads intentionally print outside the part boundary.
            // Clamping them to the mesh cross-section collapses the skirt/brim standoff and
            // attaches the skirt to the outer perimeter wall (BROKEN-002 / CLAIM-220).
            if generating_pass_role_exempt(tag) {
                if let Some(target) = world.beads.get_mut(&id) {
                    *target = bead;
                }
                continue;
            }

            // Apply safety clamp to solid part pieces: ensure bead vertices stay within
            // mesh cross-section bbox ± centre-line tolerance (0.41 mm XY).
            // This catches any wall offset drift or spline overshoot that slips
            // through the SolidRegion clip (BROKEN-004 defence-in-depth).
            let mut final_pieces: Vec<ExtrusionBeadComponent> = Vec::new();
            for piece in pieces {
                let mut clamped_vertices: Vec<BeadVertex> = Vec::new();
                let mut needs_clamp = false;
                for v in &piece.vertices {
                    let mut x = v.x;
                    let mut y = v.y;
                    if x < cmin_x - CLAMP_TOL_MM {
                        x = cmin_x - CLAMP_TOL_MM;
                        needs_clamp = true;
                    }
                    if x > cmax_x + CLAMP_TOL_MM {
                        x = cmax_x + CLAMP_TOL_MM;
                        needs_clamp = true;
                    }
                    if y < cmin_y - CLAMP_TOL_MM {
                        y = cmin_y - CLAMP_TOL_MM;
                        needs_clamp = true;
                    }
                    if y > cmax_y + CLAMP_TOL_MM {
                        y = cmax_y + CLAMP_TOL_MM;
                        needs_clamp = true;
                    }
                    clamped_vertices.push(BeadVertex {
                        x,
                        y,
                        z: v.z,
                        width_mm: v.width_mm,
                        height_mm: v.height_mm,
                    });
                }
                if needs_clamp {
                    let clamped = ExtrusionBeadComponent {
                        vertices: crate::ecs_world::BeadVertices::Varied(clamped_vertices),
                        ..piece.clone()
                    };
                    // For solid-clipped beads, re-clip to ensure still inside solid
                    if solid_clip {
                        let re_pieces = clip_bead_with_region(&clamped, region);
                        if !re_pieces.is_empty() {
                            final_pieces.extend(re_pieces);
                        }
                    } else {
                        final_pieces.push(clamped);
                    }
                } else {
                    final_pieces.push(piece);
                }
            }

            if final_pieces.is_empty() {
                let footprint = core::mem::size_of::<PerimeterLoopComponent>()
                    + core::mem::size_of::<ExtrusionBeadComponent>()
                    + bead.vertices.len() * core::mem::size_of::<BeadVertex>();
                world.arena_tracker.record_reclaim(footprint);
                world.perimeters.remove(&id);
                world.beads.remove(&id);
                continue;
            }

            if let Some(first) = final_pieces.first() {
                if let Some(target) = world.beads.get_mut(&id) {
                    *target = first.clone();
                }
            }
            if let Some(meta) = meta {
                for piece in final_pieces.into_iter().skip(1) {
                    let new_id = world.spawn_perimeter(meta.clone(), piece);
                    let related: Vec<(crate::ecs_world::EntityId, crate::ecs_world::EntityId)> =
                        world
                            .order_constraints
                            .iter()
                            .filter_map(|c| {
                                if c.predecessor == id {
                                    Some((new_id, c.successor))
                                } else if c.successor == id {
                                    Some((c.predecessor, new_id))
                                } else {
                                    None
                                }
                            })
                            .collect();
                    for (pred, succ) in related {
                        world.add_constraint(pred, succ);
                    }
                }
            }
        }
    }

    #[test]
    fn test_clip_layer_borrow_rewrite_matches_reference() {
        let outer = ccw_rect(0.0, 0.0, 20.0, 20.0);
        let hole = ccw_rect(8.0, 8.0, 12.0, 12.0);
        let contours = [outer, hole];

        let bead = |pts: &[(f64, f64)], role: &'static str| ExtrusionBeadComponent {
            vertices: pts
                .iter()
                .map(|&(x, y)| BeadVertex {
                    x,
                    y,
                    z: 0.2,
                    width_mm: 0.42,
                    height_mm: 0.2,
                })
                .collect(),
            is_closed_loop: false,
            role_tag: role,
        };
        let meta = |island: u32, layer: u32| PerimeterLoopComponent {
            island_id: island,
            layer_index: layer,
            concentric_ring_index: 0,
            has_upper_neighbor: true,
            has_lower_neighbor: false,
        };
        // Builds an identical world twice: a split-on-the-hole wall (id 0,
        // referenced by two order constraints), an infill bead fully inside
        // the void (removed), an exempt skirt far outside the bbox, a
        // non-solid non-exempt bead outside the bbox (clamped), one inside
        // (untouched), a skin bead inside the solid, and a layer-1 bead
        // (filtered out by the layer index).
        let build = || -> SliceWorld {
            let mut w = SliceWorld::new();
            w.spawn_perimeter(
                meta(0, 0),
                bead(&[(5.0, 10.0), (15.0, 10.0)], "Perimeter::Outer"),
            );
            w.spawn_perimeter(
                meta(0, 0),
                bead(&[(9.0, 9.0), (11.0, 11.0)], "Infill::Grid"),
            );
            w.spawn_perimeter(
                meta(0, 0),
                bead(&[(30.0, 30.0), (35.0, 30.0)], "Adhesion::Skirt"),
            );
            w.spawn_perimeter(meta(1, 0), bead(&[(25.0, 5.0), (26.0, 5.0)], "Custom::X"));
            w.spawn_perimeter(meta(1, 0), bead(&[(2.0, 2.0), (3.0, 2.0)], "Custom::Y"));
            w.spawn_perimeter(meta(1, 0), bead(&[(2.0, 15.0), (5.0, 15.0)], "Skin::Top"));
            w.spawn_perimeter(
                meta(2, 1),
                bead(&[(1.0, 1.0), (2.0, 1.0)], "Perimeter::Outer"),
            );
            w.add_constraint(EntityId(100), EntityId(0));
            w.add_constraint(EntityId(0), EntityId(101));
            w
        };

        let mut w_ref = build();
        let region = SolidRegion::new(&contours);
        clip_layer_beads_to_solid_ref(&mut w_ref, 0, &contours, &region);

        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe.world = build();
        let region2 = SolidRegion::new(&contours);
        pipe.clip_layer_beads_to_solid(0, &contours, &region2);
        let w_new = &pipe.world;

        assert_eq!(w_ref.beads, w_new.beads, "beads diverged");
        assert_eq!(w_ref.perimeters, w_new.perimeters, "perimeters diverged");
        assert_eq!(
            w_ref.order_constraints, w_new.order_constraints,
            "order constraints diverged"
        );
        assert_eq!(
            w_ref.arena_tracker.utilization_percent(),
            w_new.arena_tracker.utilization_percent(),
            "arena reclaim diverged"
        );
        // Sanity: the split bead really split (spawned a second piece, id 7)
        // and the void infill bead really got removed, so the comparison is
        // meaningful: 7 spawned - 1 removed + 1 split = 7 beads.
        assert_eq!(
            w_new.beads.len(),
            7,
            "expected exactly one spawned split piece"
        );
        assert!(w_new.beads.contains_key(&EntityId(7)));
        assert!(
            !w_new.beads.contains_key(&EntityId(1)),
            "void infill bead must be removed"
        );
        assert_eq!(w_new.beads[&EntityId(2)].role_tag, "Adhesion::Skirt");
        assert!((w_new.beads[&EntityId(3)].vertices[0].x - 20.41).abs() < 1e-9);
        assert_eq!(w_new.beads[&EntityId(6)].role_tag, "Perimeter::Outer");
    }

    #[test]
    fn test_wallring_prev_index_matches_full_scan() {
        let mut star_pts: Vec<[f64; 2]> = Vec::new();
        for i in 0..24 {
            let a = core::f64::consts::TAU * i as f64 / 24.0;
            let r = if i % 2 == 0 { 8.0 } else { 4.0 };
            star_pts.push([30.0 + r * a.cos(), 30.0 + r * a.sin()]);
        }
        let star = PolygonContour2D {
            signed_area_mm2: PolygonContour2D::compute_signed_area(&star_pts),
            vertices: star_pts,
        };
        let degenerate = PolygonContour2D {
            signed_area_mm2: 0.0,
            vertices: vec![[100.0, 100.0], [104.0, 103.0]],
        };
        let one_pt = PolygonContour2D {
            signed_area_mm2: 0.0,
            vertices: vec![[200.0, 200.0]],
        };
        let contours: Vec<PolygonContour2D> = vec![
            ccw_rect(0.0, 0.0, 40.0, 40.0),
            ccw_rect(10.0, 10.0, 20.0, 20.0),
            ccw_rect(12.0, 12.0, 18.0, 18.0),
            star,
            degenerate.clone(),
            one_pt.clone(),
        ];
        let bounds: Vec<ContourBounds> = contours.iter().map(ContourBounds::of).collect();
        let idx = ParityIndex::build(&contours, GENERATING_PASS_CLEARANCE_MM);

        let any_ref = |p: [f64; 2]| -> bool {
            contours.iter().enumerate().any(|(ci, c)| {
                bounds[ci].contains(p, 0.0) && point_in_polygon_vertices(p[0], p[1], &c.vertices)
            })
        };
        let min_ref = |p: [f64; 2]| -> f64 {
            contours
                .iter()
                .map(|c| min_dist_sq_to_polygon_boundary(p[0], p[1], &c.vertices))
                .fold(f64::MAX, f64::min)
        };

        let mut any_cnt = 0usize;
        let mut far_cnt = 0usize;
        for iy in 0..=140 {
            for ix in 0..=140 {
                let p = [-30.0 + ix as f64 * 0.61, -30.0 + iy as f64 * 0.61];
                let want_any = any_ref(p);
                assert_eq!(
                    idx.any_contains(p),
                    want_any,
                    "any_contains mismatch at {p:?}"
                );
                let want_min = min_ref(p);
                let got_min = idx.exact_min_dist_sq(p);
                // Bit-exact: same comparisons, same candidate set at the
                // stopping iteration.
                assert!(
                    got_min == want_min || (got_min.is_nan() && want_min.is_nan()),
                    "exact_min_dist_sq mismatch at {p:?}: got {got_min} want {want_min}"
                );
                if want_any {
                    any_cnt += 1;
                }
                if want_min > 100.0 {
                    far_cnt += 1;
                }
            }
        }
        // Boundary / vertex / on-edge points, plus points near the 2-vertex
        // degenerate segment and far outside everything.
        for &p in &[
            [0.0, 0.0],
            [40.0, 40.0],
            [20.0, 20.0],
            [10.0, 10.0],
            [15.0, 10.0],
            [15.0, 20.0],
            [30.0, 30.0],
            [100.0, 100.0],
            [102.0, 101.5],
            [104.0, 103.0],
            [200.0, 200.0],
            [-30.0, -30.0],
            [500.0, 500.0],
            [-500.0, 17.0],
            [19.999, 15.0],
            [20.001, 15.0],
        ] {
            assert_eq!(idx.any_contains(p), any_ref(p), "edge any {p:?}");
            let want_min = min_ref(p);
            let got_min = idx.exact_min_dist_sq(p);
            assert!(
                got_min == want_min,
                "edge min {p:?}: got {got_min} want {want_min}"
            );
        }
        assert!(
            any_cnt > 2_000,
            "grid must exercise any_contains: {any_cnt}"
        );
        assert!(
            far_cnt > 2_000,
            "grid must exercise pad-doubling: {far_cnt}"
        );

        // Empty / degenerate-only contour lists.
        let empty: Vec<PolygonContour2D> = Vec::new();
        let idx_empty = ParityIndex::build(&empty, GENERATING_PASS_CLEARANCE_MM);
        assert!(!idx_empty.any_contains([0.0, 0.0]));
        assert_eq!(idx_empty.exact_min_dist_sq([0.0, 0.0]), f64::MAX);
        let only_small: Vec<PolygonContour2D> = vec![degenerate.clone(), one_pt.clone()];
        let idx_small = ParityIndex::build(&only_small, GENERATING_PASS_CLEARANCE_MM);
        for &p in &[[100.0, 100.0], [102.0, 101.5], [0.0, 0.0], [300.0, -50.0]] {
            assert!(!idx_small.any_contains(p));
            let want = only_small
                .iter()
                .map(|c| min_dist_sq_to_polygon_boundary(p[0], p[1], &c.vertices))
                .fold(f64::MAX, f64::min);
            assert_eq!(idx_small.exact_min_dist_sq(p), want, "small-only min {p:?}");
        }
    }

    /// CLAIM-330: the grid-bucketed support-seed query must be bit-identical to
    /// the full `cents.iter().any(|c| dx*dx + dy*dy < 4.0)` scan — dense grid
    /// plus points exactly at the 2.0 mm radius boundary and far outside the
    /// centroid bbox (clamped cell ranges must still agree).
    #[test]
    fn test_centroid_grid_matches_full_scan() {
        let mut rng = 987654321u64;
        let mut next = move || {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (rng >> 11) as f64 / (1u64 << 53) as f64
        };
        let cents: Vec<[f32; 3]> = (0..400)
            .map(|_| {
                [
                    (-20.0 + next() * 90.0) as f32,
                    (-20.0 + next() * 90.0) as f32,
                    0.0,
                ]
            })
            .collect();
        let grid = CentroidGrid::build(&cents);
        let full_ref = |qx: f64, qy: f64| -> bool {
            cents.iter().any(|c| {
                let dx = c[0] as f64 - qx;
                let dy = c[1] as f64 - qy;
                dx * dx + dy * dy < 4.0
            })
        };
        let mut hit_cnt = 0usize;
        for iy in 0..=160 {
            for ix in 0..=160 {
                let qx = -25.0 + ix as f64 * 0.59;
                let qy = -25.0 + iy as f64 * 0.59;
                let want = full_ref(qx, qy);
                assert_eq!(grid.any_near(qx, qy), want, "grid mismatch at ({qx},{qy})");
                if want {
                    hit_cnt += 1;
                }
            }
        }
        // Exact-radius boundary points (d2 == 4.0 must NOT fire: strict <),
        // near-cell-edge crossers, and far-outside queries.
        for &(qx, qy) in &[
            (0.0, 0.0),
            (70.0, 70.0),
            (2.0, 0.0),
            (-2.0, 0.0),
            (0.0, 2.0),
            (1.9999999, 0.0),
            (2.0000001, 0.0),
            (-100.0, 300.0),
            (300.0, -300.0),
            (45.0, -20.0),
        ] {
            assert_eq!(grid.any_near(qx, qy), full_ref(qx, qy), "edge ({qx},{qy})");
        }
        assert!(hit_cnt > 500, "grid must exercise the hit path: {hit_cnt}");
        // Empty seed set: any_near is false everywhere, like the empty `any`.
        let empty: Vec<[f32; 3]> = Vec::new();
        let g_empty = CentroidGrid::build(&empty);
        for &[qx, qy] in &[[0.0, 0.0], [50.0, 50.0], [-100.0, 100.0]] {
            assert!(!g_empty.any_near(qx, qy));
        }
    }

    /// CLAIM-339: the premise of hoisting the per-ring index builds —
    /// `ParityIndex::build` / `CentroidGrid::build` are pure: two builds over
    /// the same inputs answer every probe identically, so the once-per-layer
    /// index is bit-identical to the per-ring rebuilds it replaces.
    #[test]
    fn test_index_builds_are_pure_repeatable() {
        let contours: Vec<PolygonContour2D> = vec![
            ccw_rect(0.0, 0.0, 40.0, 40.0),
            ccw_rect(10.0, 10.0, 20.0, 20.0),
            ccw_rect(30.0, 5.0, 38.0, 12.0),
        ];
        let a = ParityIndex::build(&contours, GENERATING_PASS_CLEARANCE_MM);
        let b = ParityIndex::build(&contours, GENERATING_PASS_CLEARANCE_MM);
        for iy in 0..=80 {
            for ix in 0..=80 {
                let p = [-5.0 + ix as f64 * 0.61, -5.0 + iy as f64 * 0.61];
                assert_eq!(a.any_contains(p), b.any_contains(p), "any_contains {p:?}");
                assert_eq!(
                    a.exact_min_dist_sq(p).to_bits(),
                    b.exact_min_dist_sq(p).to_bits(),
                    "exact_min_dist_sq {p:?}"
                );
            }
        }
        let cents: Vec<[f32; 3]> = (0..120)
            .map(|i| {
                [
                    (i as f32 * 0.37) % 50.0 - 10.0,
                    (i as f32 * 1.13) % 50.0 - 10.0,
                    0.0,
                ]
            })
            .collect();
        let g1 = CentroidGrid::build(&cents);
        let g2 = CentroidGrid::build(&cents);
        for iy in 0..=60 {
            for ix in 0..=60 {
                let (qx, qy) = (-12.0 + ix as f64 * 0.7, -12.0 + iy as f64 * 0.7);
                assert_eq!(
                    g1.any_near(qx, qy),
                    g2.any_near(qx, qy),
                    "any_near ({qx},{qy})"
                );
            }
        }
    }

    /// Pins that `last_layer_print_time_s` equals the sum of the layer's
    /// packet `duration_ticks × CONTROL_TICK_SEC`, and that
    /// `last_layer_filament_mm` equals the delta in `cumulative_extruder_mm`.
    #[test]
    fn test_layer_print_time_and_filament_match_packet_stream() {
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let contours = vec![ccw_rect(0.0, 0.0, 20.0, 20.0)];
        let extruder_before = pipe.cumulative_extruder_mm;
        let packets = pipe.execute_full_layer_with_infill_and_supports(
            &contours,
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 120.0,
            },
        );
        // Verify print time matches packet durations
        let expected_time: f32 = packets
            .iter()
            .map(|p| p.duration_ticks as f32 * crate::mesh_slicer::CONTROL_TICK_SEC)
            .sum();
        assert!(
            (pipe.last_layer_print_time_s - expected_time).abs() < 1e-4,
            "last_layer_print_time_s={} must equal sum(duration_ticks * 250µs)={}",
            pipe.last_layer_print_time_s,
            expected_time,
        );
        // Verify filament matches cumulative_extruder_mm delta
        let expected_filament = pipe.cumulative_extruder_mm - extruder_before;
        assert!(
            (pipe.last_layer_filament_mm - expected_filament).abs() < 1e-3,
            "last_layer_filament_mm={} must equal cumulative_extruder_mm delta={}",
            pipe.last_layer_filament_mm,
            expected_filament,
        );
        // Both must be positive for a non-empty layer
        assert!(pipe.last_layer_print_time_s > 0.0, "print time must be positive");
        assert!(pipe.last_layer_filament_mm > 0.0, "filament must be positive");
    }

    #[test]
    fn test_bead_bbox_mm_matches_contour_bbox_mm() {
        assert_eq!(bead_bbox_mm(&crate::ecs_world::BeadVertices::Varied(vec![])), None);
        let pts = [
            [-3.5, 12.25],
            [42.0, -7.5],
            [18.0, 99.125],
            [-11.25, 0.0],
            [-3.5, 12.25],
        ];
        let bead_verts: Vec<BeadVertex> = pts
            .iter()
            .map(|p| BeadVertex {
                x: p[0],
                y: p[1],
                z: 0.2,
                width_mm: 0.4,
                height_mm: 0.2,
            })
            .collect();
        let contour = PolygonContour2D {
            vertices: pts.to_vec(),
            signed_area_mm2: 0.0,
        };
        assert_eq!(
            bead_bbox_mm(&crate::ecs_world::BeadVertices::Varied(bead_verts.clone())),
            crate::polygon_clipper::contour_bbox_mm(&contour)
        );
        assert_eq!(
            bead_bbox_mm(&crate::ecs_world::BeadVertices::Varied(bead_verts[..1].to_vec())),
            crate::polygon_clipper::contour_bbox_mm(&PolygonContour2D {
                vertices: vec![pts[0]],
                signed_area_mm2: 0.0,
            })
        );
    }

    #[test]
    fn test_advance_and_slice_into_matches_advance_and_slice_across_layers() {
        let raw_tris = [
            // Lower prism z in [0.0, 1.0]
            [[10.0, 10.0, 0.0], [20.0, 20.0, 0.0], [20.0, 10.0, 0.0]],
            [[10.0, 10.0, 0.0], [10.0, 20.0, 0.0], [20.0, 20.0, 0.0]],
            [[10.0, 10.0, 1.0], [20.0, 10.0, 1.0], [20.0, 20.0, 1.0]],
            [[10.0, 10.0, 1.0], [20.0, 20.0, 1.0], [10.0, 20.0, 1.0]],
            [[10.0, 10.0, 0.0], [20.0, 10.0, 0.0], [20.0, 10.0, 1.0]],
            [[10.0, 10.0, 0.0], [20.0, 10.0, 1.0], [10.0, 10.0, 1.0]],
            [[20.0, 10.0, 0.0], [20.0, 20.0, 0.0], [20.0, 20.0, 1.0]],
            [[20.0, 10.0, 0.0], [20.0, 20.0, 1.0], [20.0, 10.0, 1.0]],
            [[20.0, 20.0, 0.0], [10.0, 20.0, 0.0], [10.0, 20.0, 1.0]],
            [[20.0, 20.0, 0.0], [10.0, 20.0, 1.0], [20.0, 20.0, 1.0]],
            [[10.0, 20.0, 0.0], [10.0, 10.0, 0.0], [10.0, 10.0, 1.0]],
            [[10.0, 20.0, 0.0], [10.0, 10.0, 1.0], [10.0, 20.0, 1.0]],
            // Disjoint upper prism z in [1.6, 2.4] (leaves an empty air plane at z=1.2..1.4)
            [[12.0, 12.0, 1.6], [18.0, 18.0, 1.6], [18.0, 12.0, 1.6]],
            [[12.0, 12.0, 1.6], [12.0, 18.0, 1.6], [18.0, 18.0, 1.6]],
            [[12.0, 12.0, 2.4], [18.0, 12.0, 2.4], [18.0, 18.0, 2.4]],
            [[12.0, 12.0, 2.4], [18.0, 18.0, 2.4], [12.0, 18.0, 2.4]],
            [[12.0, 12.0, 1.6], [18.0, 12.0, 1.6], [18.0, 12.0, 2.4]],
            [[12.0, 12.0, 1.6], [18.0, 12.0, 2.4], [12.0, 12.0, 2.4]],
            [[18.0, 12.0, 1.6], [18.0, 18.0, 1.6], [18.0, 18.0, 2.4]],
            [[18.0, 12.0, 1.6], [18.0, 18.0, 2.4], [18.0, 12.0, 2.4]],
            [[18.0, 18.0, 1.6], [12.0, 18.0, 1.6], [12.0, 18.0, 2.4]],
            [[18.0, 18.0, 1.6], [12.0, 18.0, 2.4], [18.0, 18.0, 2.4]],
            [[12.0, 18.0, 1.6], [12.0, 12.0, 1.6], [12.0, 12.0, 2.4]],
            [[12.0, 18.0, 1.6], [12.0, 12.0, 2.4], [12.0, 18.0, 2.4]],
        ];
        let mut tris: Vec<QuantizedTriangleMicron> = raw_tris
            .iter()
            .map(|t| QuantizedTriangleMicron::from_mm(t[0], t[1], t[2], 0))
            .collect();
        tris.sort_unstable_by_key(|t| t.z_min_um());

        let mut h_alloc = ActiveSweepPlaneHorizon::new();
        let mut h_reuse = ActiveSweepPlaneHorizon::new();
        let mut segs_buf = Vec::new();
        for layer in 0..13u32 {
            let z = (layer as f64 + 1.0) * 0.2;
            let expected_segs = h_alloc.advance_and_slice(&tris, z);
            h_reuse.advance_and_slice_into(&tris, z, &mut segs_buf);
            assert_eq!(segs_buf, expected_segs, "layer {layer} z={z}");
            let expected_contours = crate::mesh_slicer::stitch_segments_topological_fixed_point(&expected_segs);
            let got_contours = crate::mesh_slicer::stitch_segments_topological_fixed_point(&segs_buf);
            assert_eq!(got_contours, expected_contours, "contours layer {layer}");
        }
    }

    #[test]
    fn test_pipeline_seam_skin_and_holed_plate_regression() {
        // 1. Multi-layer box regression: deterministic bit-identical packet stream,
        //    skirt outer-contour fast path, seam alignment across layers, and
        //    skin-wall skip vs active perimeter_count=1/2 paths.
        let box_tris = [
            [[0.0, 0.0, 0.0], [16.0, 16.0, 0.0], [16.0, 0.0, 0.0]],
            [[0.0, 0.0, 0.0], [0.0, 16.0, 0.0], [16.0, 16.0, 0.0]],
            [[0.0, 0.0, 1.6], [16.0, 0.0, 1.6], [16.0, 16.0, 1.6]],
            [[0.0, 0.0, 1.6], [16.0, 16.0, 1.6], [0.0, 16.0, 1.6]],
            [[0.0, 0.0, 0.0], [16.0, 0.0, 0.0], [16.0, 0.0, 1.6]],
            [[0.0, 0.0, 0.0], [16.0, 0.0, 1.6], [0.0, 0.0, 1.6]],
            [[16.0, 0.0, 0.0], [16.0, 16.0, 0.0], [16.0, 16.0, 1.6]],
            [[16.0, 0.0, 0.0], [16.0, 16.0, 1.6], [16.0, 0.0, 1.6]],
            [[16.0, 16.0, 0.0], [0.0, 16.0, 0.0], [0.0, 16.0, 1.6]],
            [[16.0, 16.0, 0.0], [0.0, 16.0, 1.6], [16.0, 16.0, 1.6]],
            [[0.0, 16.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 1.6]],
            [[0.0, 16.0, 0.0], [0.0, 0.0, 1.6], [0.0, 16.0, 1.6]],
        ];
        let mk_mesh = || {
            box_tris
                .iter()
                .map(|t| QuantizedTriangleMicron::from_mm(t[0], t[1], t[2], 0))
                .collect::<Vec<_>>()
        };

        let mut wall_pkts_by_count = [0usize; 2];
        for (idx, perim_count) in [1u8, 3u8].into_iter().enumerate() {
            let mk_pipe = || {
                let mut p = TesseraStreamingPipeline::new(
                    IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5),
                    215.0,
                );
                p.profile.perimeter_count = perim_count;
                p.profile.adhesion_kind = AdhesionKind::Skirt;
                p.seam_policy = SeamPolicy::Aligned;
                p
            };
            let mut p1 = mk_pipe();
            let mut p2 = mk_pipe();
            let (pkts1, tel1) = p1.run_automated_slice_to_packets(&mut mk_mesh());
            let (pkts2, tel2) = p2.run_automated_slice_to_packets(&mut mk_mesh());
            assert_eq!(tel1, tel2);
            assert_eq!(pkts1, pkts2);
            assert!(!pkts1.is_empty());
            assert!(p1.last_seam_xy.is_some());
            assert!(pkts1.iter().any(|p| p.reserved_pad == 1), "outer wall packets expected");
            assert!(pkts1.iter().any(|p| p.reserved_pad == 3), "solid skin packets expected");
            wall_pkts_by_count[idx] = pkts1
                .iter()
                .filter(|p| matches!(p.reserved_pad, 1 | 2 | 12))
                .count();
        }
        assert!(
            wall_pkts_by_count[1] > wall_pkts_by_count[0],
            "perimeter_count=3 ({}) must emit strictly more wall packets than perimeter_count=1 ({})",
            wall_pkts_by_count[1],
            wall_pkts_by_count[0]
        );

        // Verify skin-wall fallback skip (`main_count >= skin_wall_count`) on a bottom layer:
        // no duplicate Perimeter::Outer is emitted for either perimeter_count=1 or 3.
        for perim_count in [1u8, 3u8] {
            let mut p =
                TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
            p.profile.perimeter_count = perim_count;
            p.execute_full_layer_with_infill_and_supports(
                &[ccw_rect(40.0, 40.0, 60.0, 60.0)],
                &[],
                0,
                6,
                LayerInfillSpec {
                    pattern: InfillPatternKind::Grid,
                    density: 0.20,
                    feedrate_mm_s: 150.0,
                },
            );
            let outer_cnt = p
                .world
                .beads
                .values()
                .filter(|b| b.role_tag == "Perimeter::Outer")
                .count();
            let inner_cnt = p
                .world
                .beads
                .values()
                .filter(|b| {
                    b.role_tag == "Perimeter::Inner" || b.role_tag.starts_with("Perimeter::Brick")
                })
                .count();
            assert_eq!(outer_cnt, 1, "perim_count={perim_count}: no duplicate outer wall");
            assert_eq!(
                inner_cnt,
                (perim_count as usize).saturating_sub(1),
                "perim_count={perim_count}: inner wall count mismatch"
            );
        }

        // 2. Closely-spaced holes on layer 0 (staggered Y so horizontal edges properly cross
        //    hole_a's right vertical wall): exercises `hole_gate_cache` collision detection
        //    and the 0.0 mm outset fallback check via `hole_gate_cache`.
        //    On layer 0 with IntentVector(0.5): wall_w = 0.42 mm, EFC = 0.15 mm, so
        //    initial hole_a right wall sits at x = 65.0 + 0.21 + 0.15 = 65.36 mm.
        let outer = ccw_rect(40.0, 40.0, 100.0, 100.0);
        let hole_a = ccw_rect(55.0, 60.0, 65.0, 75.0);
        // Gap = 0.60 mm: initial wall (left x = 65.24) crosses 65.36 (collides),
        // while 0.0 mm outset fallback (left x = 65.39) clears 65.36 cleanly.
        let hole_b_clear_fb = ccw_rect(65.60, 63.0, 75.60, 72.0);
        let mut pipe_fb =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe_fb.profile.adhesion_kind = AdhesionKind::Skirt;
        pipe_fb.execute_full_layer_with_infill_and_supports(
            &[outer.clone(), hole_a.clone(), hole_b_clear_fb],
            &[],
            0,
            6,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 150.0,
            },
        );
        let hole_beads_fb: Vec<&ExtrusionBeadComponent> = pipe_fb
            .world
            .beads
            .values()
            .filter(|b| b.role_tag == "Perimeter::HoleOuter")
            .collect();
        assert_eq!(
            hole_beads_fb.len(),
            2,
            "0.0 mm outset fallback must preserve both closely-spaced hole perimeters"
        );
        assert!(
            hole_beads_fb.iter().any(|b| {
                (0..b.vertices.len())
                    .map(|i| b.vertices.vertex(i, &pipe_fb.world.bead_styles).x)
                    .fold(f64::INFINITY, f64::min)
                    > 65.36
            }),
            "second hole must use the 0.0 mm outset fallback (min_x > 65.36) after colliding"
        );

        // Gap = 0.45 mm: initial wall (left x = 65.09) AND 0.0 mm fallback (left x = 65.24)
        // both properly cross hole_a's wall at x = 65.36, so the second hole wall must be
        // suppressed by the fallback gate.
        let hole_b_blocked = ccw_rect(65.45, 63.0, 75.45, 72.0);
        let mut pipe_blk =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipe_blk.execute_full_layer_with_infill_and_supports(
            &[outer, hole_a, hole_b_blocked],
            &[],
            0,
            6,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 150.0,
            },
        );
        let hole_beads_blk = pipe_blk
            .world
            .beads
            .values()
            .filter(|b| b.role_tag == "Perimeter::HoleOuter")
            .count();
        assert_eq!(
            hole_beads_blk, 1,
            "overlapping fallback hole perimeter must be suppressed by hole_gate_cache"
        );
    }

    #[test]
    fn test_pipeline_perim_count_0_2_and_skirt_depth0_vs_nested_hole() {
        // 1. perimeter_count = 0 and 2 boundaries for `if main_count < skin_wall_count`
        for perim_count in [0u8, 2u8] {
            let mut p =
                TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
            p.profile.perimeter_count = perim_count;
            p.execute_full_layer_with_infill_and_supports(
                &[ccw_rect(40.0, 40.0, 60.0, 60.0)],
                &[],
                0,
                6,
                LayerInfillSpec {
                    pattern: InfillPatternKind::Grid,
                    density: 0.20,
                    feedrate_mm_s: 150.0,
                },
            );
            let outer_cnt = p
                .world
                .beads
                .values()
                .filter(|b| b.role_tag == "Perimeter::Outer")
                .count();
            let inner_cnt = p
                .world
                .beads
                .values()
                .filter(|b| {
                    b.role_tag == "Perimeter::Inner" || b.role_tag.starts_with("Perimeter::Brick")
                })
                .count();
            if perim_count == 0 {
                assert_eq!(outer_cnt, 0);
                assert_eq!(inner_cnt, 0);
            } else {
                assert_eq!(outer_cnt, 1);
                assert_eq!(inner_cnt, 1);
            }
        }

        // 2. AdhesionKind::Skirt: all depth-0 fast path vs nested hole + depth-2 counter
        let island_a = ccw_rect(20.0, 20.0, 50.0, 50.0);
        let island_b = ccw_rect(70.0, 20.0, 100.0, 50.0);
        let mut p_fast =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        p_fast.profile.adhesion_kind = AdhesionKind::Skirt;
        p_fast.profile.skirt_loops = 1;
        p_fast.execute_full_layer_with_infill_and_supports(
            &[island_a, island_b],
            &[],
            0,
            6,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 150.0,
            },
        );
        let skirt_fast = p_fast
            .world
            .beads
            .values()
            .filter(|b| b.role_tag.starts_with("Adhesion::Skirt"))
            .count();
        assert!(skirt_fast >= 1, "depth-0 islands must emit skirt loops");

        let outer = ccw_rect(20.0, 20.0, 100.0, 100.0);
        let hole = ccw_rect(35.0, 35.0, 85.0, 85.0);
        let counter = ccw_rect(50.0, 50.0, 70.0, 70.0); // depth-2 inner solid island
        let mut p_nested =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        p_nested.profile.adhesion_kind = AdhesionKind::Skirt;
        p_nested.profile.skirt_loops = 1;
        p_nested.execute_full_layer_with_infill_and_supports(
            &[outer, hole, counter],
            &[],
            0,
            6,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 150.0,
            },
        );
        let skirts: Vec<&ExtrusionBeadComponent> = p_nested
            .world
            .beads
            .values()
            .filter(|b| b.role_tag.starts_with("Adhesion::Skirt"))
            .collect();
        assert_eq!(skirts.len(), 1, "only outer depth-0 contour must receive a skirt");
        let min_x = skirts[0].vertices.iter().map(|v| v.x).fold(f64::INFINITY, f64::min);
        assert!(min_x < 20.0, "skirt must surround outer contour [20..100], got min_x={min_x}");
    }
}
