//! Multi-Pattern Infill & Monotonic Solid Skin Generation Engine (`infill_patterns.rs`).
//!
//! Implements production toolpath generators for dense and sparse infill architectures:
//! - `MonotonicSolid`: Strictly unidirectional alternating $+45^\circ / -45^\circ$ scanlines clipped against
//!   contours with `role_tag: "Skin::Monotonic"` for ridge-free top and bottom surfaces.
//! - `Grid`: Orthogonal 2-axis crossed rectilinear lattice.
//! - `Triangles`: 3-way $0^\circ, 60^\circ, 120^\circ$ isotropic triangular truss lattice.
//! - `Cubic3D`: 3D tilted cube lattice with phase shifting along the $Z$ elevation.
//! - `Lightning`: Perimeter-anchored branching tree segments supporting upper roofs.
//! - `Gyroid`: Continuous Triply Periodic Minimal Surface delegated to `GyroidLatticeInfillPass`.

extern crate alloc;
use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent};
use crate::gyroid_infill::{GyroidLatticeInfillPass, GyroidSaddleMode};
use crate::mesh_slicer::PolygonContour2D;
use alloc::vec;
use alloc::vec::Vec;
use vectra_core::math::{ceil_f64, cos_f32, sin_f32};

/// Supported infill pattern architectures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfillPatternKind {
    Gyroid,
    Grid,
    Triangles,
    Cubic3D,
    MonotonicSolid,
    Lightning,
    SchwarzDiamond,
    AdaptiveCubic,
}

/// Per-scanline sample bundle: line offset `c`, source edge index, and the
/// `(s_start, s_end)` chord intervals clipped from that line.
#[cfg(test)]
type ScanlineSamples = (f64, usize, Vec<(f64, f64)>);

/// Scanline sweep parameters: angle, spacing, phase, layer geometry and bead role.
#[derive(Clone, Copy, Debug)]
pub struct ScanlineSpec {
    pub angle_rad: f64,
    pub spacing_mm: f64,
    pub phase_mm: f64,
    pub z_mm: f64,
    pub layer_height_mm: f64,
    pub width_mm: f64,
    pub role_tag: &'static str,
    pub unidirectional: bool,
}

use crate::polygon_clipper::floor_to_isize;

/// Y-banded exact-PNPOLY parity index over a set of contours (CLAIM-328).
///
/// `generate_parallel_scanlines_with_holes` used to run a full
/// `point_in_polygon_vertices` O(V) scan for every interval midpoint and every
/// hole bisection probe. This index buckets each contour's edges into Y bands
/// (pad 0) so a query touches only the edges in the query's band.
///
/// Bit-identity with `point_in_polygon_vertices` per contour rests on the
/// same superset argument as `ParityIndex` in `pipeline.rs` (CLAIM-321/326/327;
/// Lean `band_covers_near_edge`, `banded_parity_eq`, `any_contains_banded_eq`
/// in `SlicerLayers.lean`, restated for the scanline hit set in
/// `SlicerInfill.lean`): an edge can satisfy the crossing predicate
/// `(yi > py) != (yj > py)` only when `min(yi,yj) <= py <= max(yi,yj)`, and
/// floor-division monotonicity puts the query's single band inside the
/// edge's insertion range, so the query band contains every predicate-true
/// edge; every banded edge is re-tested with the exact per-edge predicate.
/// Contours with < 3 vertices store no edges, matching the
/// `point_in_polygon_vertices` early `false` for `n < 3`.
#[derive(Default)]
pub(crate) struct ScanParityIndex {
    /// `(xi, yi, xj, yj, ci)` in `point_in_polygon_vertices` orientation:
    /// `(xi, yi) = pts[i]`, `(xj, yj) = pts[i-1]` (wrapping), contour `ci`.
    edges: Vec<(f64, f64, f64, f64, u32)>,
    /// Per-contour bbox (`contour_bbox_mm`), used only by the boxed `any`
    /// query to mirror the reference closure's bbox precheck exactly.
    boxes: Vec<Option<[f64; 4]>>,
    /// CSR band layout: band `b` holds `band_idx[band_off[b]..band_off[b+1]]`.
    band_off: Vec<u32>,
    band_idx: Vec<u32>,
    min_y: f64,
    band_h: f64,
    inv_band_h: f64,
}

impl ScanParityIndex {
    pub(crate) fn build(contours: &[&PolygonContour2D]) -> Self {
        let mut idx = Self::default();
        idx.rebuild(contours);
        idx
    }

    pub(crate) fn rebuild(&mut self, contours: &[&PolygonContour2D]) {
        self.rebuild_iter(contours.iter().copied());
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn rebuild_slice(&mut self, contours: &[PolygonContour2D]) {
        self.rebuild_iter(contours.iter());
    }

    pub(crate) fn rebuild_with_holes(
        &mut self,
        outer: &PolygonContour2D,
        holes: &[PolygonContour2D],
    ) {
        self.rebuild_iter(core::iter::once(outer).chain(holes.iter()));
    }

    fn rebuild_iter<'a>(&mut self, contours: impl Iterator<Item = &'a PolygonContour2D>) {
        self.boxes.clear();
        self.edges.clear();
        let (mut min_y, mut max_y) = (f64::MAX, f64::MIN);
        for (ci, c) in contours.enumerate() {
            self.boxes.push(crate::polygon_clipper::contour_bbox_mm(c));
            let n = c.vertices.len();
            if n < 3 {
                continue;
            }
            for i in 0..n {
                let (xi, yi) = (c.vertices[i][0], c.vertices[i][1]);
                let j = if i == 0 { n - 1 } else { i - 1 };
                let (xj, yj) = (c.vertices[j][0], c.vertices[j][1]);
                min_y = min_y.min(yi).min(yj);
                max_y = max_y.max(yi).max(yj);
                self.edges.push((xi, yi, xj, yj, ci as u32));
            }
        }
        if self.edges.is_empty() {
            self.band_off.clear();
            self.band_idx.clear();
            self.min_y = 0.0;
            self.band_h = 1.0;
            self.inv_band_h = 1.0;
            return;
        }
        let span = max_y - min_y;
        let total_span: f64 = self.edges.iter().map(|e| e.1.max(e.3) - e.1.min(e.3)).sum();
        let reg_cap = if total_span > 0.0 {
            total_span / (16.0 * self.edges.len() as f64)
        } else {
            f64::MAX
        };
        let band_h = (span / 1024.0).max(reg_cap).max(1e-9);
        let inv_band_h = 1.0 / band_h;
        let band_count = (((max_y - min_y) * inv_band_h) as usize).saturating_add(2);
        self.band_off.clear();
        self.band_off.resize(band_count + 1, 0);
        for e in &self.edges {
            let lo = floor_to_isize((e.1.min(e.3) - min_y) * inv_band_h).max(0) as usize;
            let hi = (floor_to_isize((e.1.max(e.3) - min_y) * inv_band_h).max(0) as usize)
                .min(band_count - 1);
            for c in &mut self.band_off[lo + 1..=hi + 1] {
                *c += 1;
            }
        }
        let mut acc = 0u32;
        for b in 0..band_count {
            let c = self.band_off[b + 1];
            self.band_off[b] = acc;
            acc += c;
        }
        self.band_off[band_count] = acc;
        self.band_idx.clear();
        self.band_idx.resize(acc as usize, 0);
        for (i, e) in self.edges.iter().enumerate() {
            let lo = floor_to_isize((e.1.min(e.3) - min_y) * inv_band_h).max(0) as usize;
            let hi = (floor_to_isize((e.1.max(e.3) - min_y) * inv_band_h).max(0) as usize)
                .min(band_count - 1);
            for band in lo..=hi {
                let at = self.band_off[band] as usize;
                self.band_idx[at] = i as u32;
                self.band_off[band] = (at + 1) as u32;
            }
        }
        for b in (1..=band_count).rev() {
            self.band_off[b] = self.band_off[b - 1];
        }
        self.band_off[0] = 0;
        #[cfg(debug_assertions)]
        for b in 0..band_count {
            let slice = &self.band_idx[self.band_off[b] as usize..self.band_off[b + 1] as usize];
            for w in slice.windows(2) {
                debug_assert!(
                    self.edges[w[0] as usize].4 <= self.edges[w[1] as usize].4,
                    "ScanParityIndex band_idx must be non-decreasing in contour index"
                );
            }
        }
        self.min_y = min_y;
        self.band_h = band_h;
        self.inv_band_h = inv_band_h;
    }

    #[inline(always)]
    fn band_of(&self, py: f64) -> usize {
        let last = self.band_off.len() as isize - 2;
        floor_to_isize((py - self.min_y) * self.inv_band_h).clamp(0, last) as usize
    }

    /// Odd crossing parity of contour `ci` at `(px, py)` — bit-identical to
    /// `point_in_polygon_vertices(px, py, contour.vertices)` (the caller
    /// guarantees the contour has >= 3 vertices; the n < 3 case returns
    /// false and stores no edges).
    pub(crate) fn parity_odd(&self, ci: usize, px: f64, py: f64) -> bool {
        if self.band_off.is_empty() {
            return false;
        }
        let band = self.band_of(py);
        let mut crossings = 0usize;
        for &idx in &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize] {
            let (xi, yi, xj, yj, eci) = self.edges[idx as usize];
            if eci as usize != ci {
                continue;
            }
            // Exact `point_in_polygon_vertices` predicate (polygon_clipper.rs)
            // with X-extent fast-path to skip f64 division on ~90%+ of crossings.
            let intersect = ((yi > py) != (yj > py))
                && px < xi.max(xj)
                && (px < xi.min(xj) || px < (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi);
            if intersect {
                crossings += 1;
            }
        }
        crossings % 2 == 1
    }

    /// `any` over contours `from..` of odd parity, NO bbox precheck —
    /// bit-identical to `holes.iter().any(|h| point_in_polygon_vertices(px, py,
    /// &h.vertices))` (call sites without a bbox precheck, e.g.
    /// `solid_layers.rs`): per-contour parity over the query band equals the
    /// full scan (superset + exact predicate), and `any` over parities is
    /// order-independent (Lean `any_contains_banded_eq` / `scan_any_contains_banded_eq`).
    pub(crate) fn contains_any_from(&self, from: usize, px: f64, py: f64) -> bool {
        if self.band_off.is_empty() {
            return false;
        }
        let band = self.band_of(py);
        let mut cur_ci: Option<u32> = None;
        let mut cur_odd = false;
        for &idx in &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize] {
            let (xi, yi, xj, yj, ci) = self.edges[idx as usize];
            if (ci as usize) < from {
                continue;
            }
            if cur_ci != Some(ci) {
                if cur_odd {
                    return true;
                }
                cur_ci = Some(ci);
                cur_odd = false;
            }
            // Exact `point_in_polygon_vertices` predicate (polygon_clipper.rs)
            // with X-extent fast-path to skip f64 division on ~90%+ of crossings.
            let intersect = ((yi > py) != (yj > py))
                && px < xi.max(xj)
                && (px < xi.min(xj) || px < (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi);
            if intersect {
                cur_odd = !cur_odd;
            }
        }
        cur_odd
    }

    /// `any` over contours `from..` of (bbox-pass && odd parity) — bit-identical
    /// to the reference `holes.iter().zip(hole_boxes).any(|(h, b)| b.is_none_or(
    /// |[x0, y0, x1, y1]| pt in box) && point_in_polygon(pt, h))`: the bbox
    /// precheck is the same per-contour test, and per-contour parity over the
    /// query band equals the full scan (superset + exact predicate; parity is
    /// order-independent XOR, Lean `any_contains_banded_eq`).
    fn contains_any_boxed_from(&self, from: usize, px: f64, py: f64) -> bool {
        if self.band_off.is_empty() {
            return false;
        }
        let band = self.band_of(py);
        let mut cur_ci: Option<u32> = None;
        let mut cur_odd = false;
        for &idx in &self.band_idx[self.band_off[band] as usize..self.band_off[band + 1] as usize] {
            let (xi, yi, xj, yj, ci) = self.edges[idx as usize];
            let ciu = ci as usize;
            if ciu < from {
                continue;
            }
            if let Some([x0, y0, x1, y1]) = self.boxes[ciu] {
                if !(px >= x0 && px <= x1 && py >= y0 && py <= y1) {
                    continue;
                }
            }
            if cur_ci != Some(ci) {
                if cur_odd {
                    return true;
                }
                cur_ci = Some(ci);
                cur_odd = false;
            }
            // Exact `point_in_polygon_vertices` predicate (polygon_clipper.rs)
            // with X-extent fast-path to skip f64 division on ~90%+ of crossings.
            let intersect = ((yi > py) != (yj > py))
                && px < xi.max(xj)
                && (px < xi.min(xj) || px < (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi);
            if intersect {
                cur_odd = !cur_odd;
            }
        }
        cur_odd
    }
}

/// Clamped scanline index range `[k_lo, k_hi]` of the scanlines that can hit an
/// edge whose normal-coordinate span is `[clo, chi]`: scanline k sits at
/// `c_k = start_c + k * spacing`, and the per-edge hit test `t ∈ [0,1]` holds
/// iff `clo <= c_k <= chi`, i.e. `k ∈ [ceil((clo-start_c)/spacing),
/// floor((chi-start_c)/spacing)]`. Both ends clamp into `[0, n_scan-1]`
/// monotonically (clamping down/up only widens the range), so the band is a
/// superset of the true hits and the per-edge test is re-applied by callers.
pub(crate) fn scanline_k_range(
    clo: f64,
    chi: f64,
    start_c: f64,
    spacing: f64,
    n_scan: usize,
) -> (usize, usize) {
    let q_lo = (clo - start_c) / spacing;
    let k_lo = (ceil_f64(q_lo).max(0.0) as usize).min(n_scan - 1);
    let q_hi = (chi - start_c) / spacing;
    let k_hi = {
        let t = q_hi as i64;
        let f = if q_hi < 0.0 && (t as f64) != q_hi {
            t.saturating_sub(1)
        } else {
            t
        };
        (f.min(n_scan as i64 - 1)).max(0) as usize
    };
    (k_lo, k_hi)
}

/// CSR scanline bands over one closed polygon: band `k` holds
/// `idx[off[k]..off[k+1]]` = the edge start indices that can be hit by
/// scanline `k` (see [`scanline_k_range`]). Contours with < 3 vertices get a
/// single empty band range. Two allocations per build.
pub(crate) fn build_scanline_bands_from_cvals_into(
    cvals: &[f64],
    start_c: f64,
    spacing: f64,
    n_scan: usize,
    off: &mut Vec<u32>,
    idx: &mut Vec<u32>,
) {
    off.clear();
    off.resize(n_scan + 1, 0u32);
    idx.clear();
    let n = cvals.len();
    if n < 3 {
        return;
    }
    for i in 0..n {
        let c0 = cvals[i];
        let c1 = cvals[if i + 1 == n { 0 } else { i + 1 }];
        let (k_lo, k_hi) = scanline_k_range(c0.min(c1), c0.max(c1), start_c, spacing, n_scan);
        off[k_lo + 1] = off[k_lo + 1].wrapping_add(1);
        if k_hi + 2 <= n_scan {
            off[k_hi + 2] = off[k_hi + 2].wrapping_sub(1);
        }
    }
    let mut running = 0u32;
    let mut acc = 0u32;
    for k in 0..n_scan {
        running = running.wrapping_add(off[k + 1]);
        off[k] = acc;
        acc += running;
    }
    off[n_scan] = acc;
    idx.resize(acc as usize, 0u32);
    for i in 0..n {
        let c0 = cvals[i];
        let c1 = cvals[if i + 1 == n { 0 } else { i + 1 }];
        let (k_lo, k_hi) = scanline_k_range(c0.min(c1), c0.max(c1), start_c, spacing, n_scan);
        for k in k_lo..=k_hi {
            let at = off[k] as usize;
            idx[at] = i as u32;
            off[k] = (at + 1) as u32;
        }
    }
    for k in (1..=n_scan).rev() {
        off[k] = off[k - 1];
    }
    off[0] = 0;
}

struct ScanlineSegmentNode {
    l_idx: usize,
    c: f64,
    s0: f64,
    s1: f64,
}

/// Reusable scratch buffers for parallel scanline / monotonic solid skin generation.
#[derive(Default)]
pub struct ScanlineScratch {
    parity: ScanParityIndex,
    cvals: Vec<f64>,
    all_segments: Vec<ScanlineSegmentNode>,
    line_off: Vec<usize>,
    edge_off: Vec<u32>,
    edge_idx: Vec<u32>,
    hole_bands: Vec<(Vec<u32>, Vec<u32>)>,
    hole_cvals: Vec<Vec<f64>>,
    s_hits: Vec<f64>,
    intervals: Vec<(f64, f64)>,
    hole_s_hits: Vec<f64>,
    next_intervals: Vec<(f64, f64)>,
    current_sub: Vec<(f64, f64)>,
    split: Vec<(f64, f64)>,
    line_segs: Vec<(f64, f64)>,
    visited: Vec<bool>,
    ordered_nodes: Vec<usize>,
    stack: Vec<usize>,
    candidates: Vec<(f64, usize)>,
}

/// Multi-Pattern Infill Generator.
pub struct MultiPatternInfillGenerator;

impl MultiPatternInfillGenerator {
    /// Helper that sweeps parallel scanlines at `angle_rad` across `contour`, clips them against
    /// the polygon boundaries, subtracts any inner `holes`, and yields `ExtrusionBeadComponent` toolpaths.
    pub fn generate_parallel_scanlines_with_holes(
        contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        spec: ScanlineSpec,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut scratch = ScanlineScratch::default();
        Self::generate_parallel_scanlines_with_holes_scratch(contour, holes, spec, &mut scratch, None)
    }

    pub fn generate_parallel_scanlines_with_holes_scratch(
        contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        spec: ScanlineSpec,
        scratch: &mut ScanlineScratch,
        vertex_pool: Option<&mut crate::ecs_world::BeadVertexPool>,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut parity = core::mem::take(&mut scratch.parity);
        parity.rebuild_with_holes(contour, holes);
        let beads = Self::generate_parallel_scanlines_with_holes_and_parity_scratch(
            contour, holes, spec, &parity, scratch, vertex_pool,
        );
        scratch.parity = parity;
        beads
    }

    fn generate_parallel_scanlines_with_holes_and_parity(
        contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        spec: ScanlineSpec,
        parity: &ScanParityIndex,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut scratch = ScanlineScratch::default();
        Self::generate_parallel_scanlines_with_holes_and_parity_scratch(
            contour, holes, spec, parity, &mut scratch, None,
        )
    }

    fn generate_parallel_scanlines_with_holes_and_parity_scratch(
        contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        spec: ScanlineSpec,
        parity: &ScanParityIndex,
        scratch: &mut ScanlineScratch,
        vertex_pool: Option<&mut crate::ecs_world::BeadVertexPool>,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut beads = Vec::new();
        Self::generate_parallel_scanlines_with_holes_and_parity_into(
            contour,
            holes,
            spec,
            parity,
            scratch,
            vertex_pool,
            None,
            &mut beads,
        );
        beads
    }

    #[allow(clippy::too_many_arguments)]
    fn generate_parallel_scanlines_with_holes_and_parity_into(
        contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        spec: ScanlineSpec,
        parity: &ScanParityIndex,
        scratch: &mut ScanlineScratch,
        mut vertex_pool: Option<&mut crate::ecs_world::BeadVertexPool>,
        mut styles: Option<(&mut crate::ecs_world::UniformBeadStyleTable, u32)>,
        beads: &mut Vec<ExtrusionBeadComponent>,
    ) {
        let ScanlineSpec {
            angle_rad,
            spacing_mm,
            phase_mm,
            z_mm,
            layer_height_mm,
            width_mm,
            role_tag,
            unidirectional,
        } = spec;
        let n_verts = contour.vertices.len();
        if n_verts < 3 || spacing_mm <= 0.05 {
            return;
        }

        // Unit direction vector u and normal vector n
        let ux = cos_f32(angle_rad as f32) as f64;
        let uy = sin_f32(angle_rad as f32) as f64;
        let nx = -uy;
        let ny = ux;

        // Compute coordinate bounds along the normal vector n.
        // CLAIM-338: per-vertex c-projection `v[0]*nx + v[1]*ny` computed ONCE,
        // reused by the min/max pass, the edge_bands build, and every per-scanline
        // band edge test below (identical expression -> bit-identical f64).
        let cvals = &mut scratch.cvals;
        cvals.clear();
        cvals.extend(contour.vertices.iter().map(|v| v[0] * nx + v[1] * ny));
        let mut min_c = f64::MAX;
        let mut max_c = f64::MIN;
        for &c in cvals.iter() {
            if c < min_c {
                min_c = c;
            }
            if c > max_c {
                max_c = c;
            }
        }

        if max_c <= min_c {
            return;
        }
        let phase_offset = phase_mm % spacing_mm;
        let start_c = min_c + 0.5 * spacing_mm + phase_offset;

        let all_segments = &mut scratch.all_segments;
        all_segments.clear();
        let line_off = &mut scratch.line_off;
        line_off.clear();
        let mut line_idx = 0usize;
        let mut c = start_c;

        // LEAN: per-scanline CSR edge bands. Scanline k sits at c_k = start_c + k*spacing;
        // edge i can be hit only by scanlines with c0 <= c_k <= c1, i.e. a contiguous
        // k-range computable once per edge. CSR layout uses 2 flat Vec allocations
        // instead of `n_scan` separate heap Vecs; the hit SET is identical and
        // s_hits is sorted afterwards, so output is byte-identical.
        let n_scan = ceil_f64((max_c - start_c) / spacing_mm).max(0.0) as usize + 1;
        let edge_off = &mut scratch.edge_off;
        let edge_idx = &mut scratch.edge_idx;
        build_scanline_bands_from_cvals_into(
            cvals,
            start_c,
            spacing_mm,
            n_scan,
            edge_off,
            edge_idx,
        );

        // CLAIM-328: one pad-0 Y-band parity index over contour (ci 0) + holes
        // (ci 1..), replacing the per-interval-midpoint and per-bisection-probe
        // full `point_in_polygon` scans (bit-identical: query band is a
        // superset of the predicate-true edges, exact predicate re-applied;
        // Lean `banded_parity_eq` / `any_contains_banded_eq`).

        // Reference closure was `holes.iter().zip(hole_boxes).any(|(h, b)|
        // b.is_none_or(|box| pt in box) && point_in_polygon(pt, h))` with
        // `hole_boxes` recomputed per scanline; hoisting it out of the loop is
        // bit-identical (pure function of `holes`), and the banded query keeps
        // the same per-hole bbox precheck + exact parity.
        let inside_any_hole = |pt: [f64; 2]| parity.contains_any_boxed_from(1, pt[0], pt[1]);
        // CLAIM-328: per-hole CSR scanline bands. Hole edge i can be hit by
        // scanline k only when clo <= c_k <= chi (t in [0,1] iff c in
        // [clo,chi]), a contiguous k-range computable once per edge — the same
        // argument as `edge_bands` above. Both range ends clamp into
        // [0, n_scan-1] monotonically, so the band is a superset of the
        // predicate-true scanlines and the per-edge t-test is re-applied, so
        // the hit SET is identical and the post-sort output is byte-identical.
        let hole_bands = &mut scratch.hole_bands;
        if hole_bands.len() < holes.len() {
            hole_bands.resize_with(holes.len(), Default::default);
        }
        // CLAIM-338: per-hole per-vertex c-projection hoisted once, reused by
        // both band construction and the per-scanline hole edge test (bit-identical).
        let hole_cvals = &mut scratch.hole_cvals;
        if hole_cvals.len() < holes.len() {
            hole_cvals.resize_with(holes.len(), Vec::new);
        }
        for (hi, hole) in holes.iter().enumerate() {
            let hcv = &mut hole_cvals[hi];
            hcv.clear();
            hcv.extend(hole.vertices.iter().map(|v| v[0] * nx + v[1] * ny));
            let (off, idx) = &mut hole_bands[hi];
            build_scanline_bands_from_cvals_into(
                hcv,
                start_c,
                spacing_mm,
                n_scan,
                off,
                idx,
            );
        }

        // CLAIM-341: per-scanline scratch buffers hoisted out of the loop and
        // clear()ed per iteration — same push order, so bit-identical contents,
        // but no per-scanline allocation churn.
        let s_hits = &mut scratch.s_hits;
        let intervals = &mut scratch.intervals;
        let hole_s_hits = &mut scratch.hole_s_hits;
        let next_intervals = &mut scratch.next_intervals;
        let current_sub = &mut scratch.current_sub;
        let split = &mut scratch.split;
        let line_segs = &mut scratch.line_segs;
        let mut scanline_edge_ops = 0u64;

        while c < max_c {
            // Find all intersections of line (x*nx + y*ny = c) with polygon edges
            s_hits.clear();
            intervals.clear();
            line_segs.clear();

            let k_outer = line_idx.min(n_scan - 1);
            let outer_band = &edge_idx[edge_off[k_outer] as usize..edge_off[k_outer + 1] as usize];
            scanline_edge_ops += outer_band.len() as u64;
            for &i in outer_band {
                let i = i as usize;
                let j = if i + 1 == n_verts { 0 } else { i + 1 };
                let p0 = contour.vertices[i];
                let p1 = contour.vertices[j];

                // CLAIM-338: hoisted per-vertex projection.
                let c0 = cvals[i];
                let c1 = cvals[j];

                if (c0 <= c && c <= c1) || (c1 <= c && c <= c0) {
                    let denom = c1 - c0;
                    if denom.abs() > 1e-9 {
                        let t = (c - c0) / denom;
                        if (0.0..=1.0).contains(&t) {
                            let ix = p0[0] + t * (p1[0] - p0[0]);
                            let iy = p0[1] + t * (p1[1] - p0[1]);
                            let s = ix * ux + iy * uy;
                            s_hits.push(s);
                        }
                    }
                }
            }

            s_hits.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
            // CLAIM-317 baremetal: sort-first dedup. Coincident-vertex hits
            // arrive adjacent after the sort, so one adjacent pass removes
            // them in O(k) instead of the O(k²) pre-sort `any`-scan. Same
            // sorted unique list feeds `as_chunks::<2>` below (dedup set
            // pinned by `dedup_fold_mem` in lean/SlicerInfill.lean).
            {
                let mut w = 0usize;
                for r in 0..s_hits.len() {
                    if w == 0 || (s_hits[r] - s_hits[w - 1]).abs() >= 1e-4 {
                        s_hits[w] = s_hits[r];
                        w += 1;
                    }
                }
                s_hits.truncate(w);
            }

            // Form base intervals from outer boundary
            for pair in s_hits.as_chunks::<2>().0 {
                let s0 = pair[0];
                let s1 = pair[1];
                if s1 - s0 > 0.05 {
                    let mid_s = 0.5 * (s0 + s1);
                    let mid_x = c * nx + mid_s * ux;
                    let mid_y = c * ny + mid_s * uy;
                    // CLAIM-328: banded parity, bit-identical to
                    // `point_in_polygon([mid_x, mid_y], contour)`.
                    if parity.parity_odd(0, mid_x, mid_y) {
                        intervals.push((s0, s1));
                    }
                }
            }

            // Subtract all inner holes from the intervals
            if !holes.is_empty() && !intervals.is_empty() {
                for (hole_idx, hole) in holes.iter().enumerate() {
                    let h_verts = hole.vertices.len();
                    if h_verts < 3 {
                        continue;
                    }
                    hole_s_hits.clear();
                    // CLAIM-328: only the hole edges banded into this scanline
                    // (superset of the predicate-true edges; exact t-test below).
                    let k = line_idx.min(n_scan - 1);
                    let (off, idx) = &hole_bands[hole_idx];
                    let hcv = &hole_cvals[hole_idx];
                    for &i in &idx[off[k] as usize..off[k + 1] as usize] {
                        let i = i as usize;
                        let j = if i + 1 == h_verts { 0 } else { i + 1 };
                        let hp0 = hole.vertices[i];
                        let hp1 = hole.vertices[j];
                        // CLAIM-338: hoisted per-vertex projection.
                        let hc0 = hcv[i];
                        let hc1 = hcv[j];
                        let hdenom = hc1 - hc0;
                        if hdenom.abs() > 1e-9 {
                            let ht = (c - hc0) / hdenom;
                            if (0.0..=1.0).contains(&ht) {
                                let hix = hp0[0] + ht * (hp1[0] - hp0[0]);
                                let hiy = hp0[1] + ht * (hp1[1] - hp0[1]);
                                let hs = hix * ux + hiy * uy;
                                hole_s_hits.push(hs);
                            }
                        }
                    }
                    hole_s_hits
                        .sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
                    // CLAIM-317 baremetal: same sort-first dedup as `s_hits`
                    // above — adjacent pass, same sorted unique list.
                    {
                        let mut w = 0usize;
                        for r in 0..hole_s_hits.len() {
                            if w == 0 || (hole_s_hits[r] - hole_s_hits[w - 1]).abs() >= 1e-4 {
                                hole_s_hits[w] = hole_s_hits[r];
                                w += 1;
                            }
                        }
                        hole_s_hits.truncate(w);
                    }

                    next_intervals.clear();
                    for &(int_s0, int_s1) in intervals.iter() {
                        // Subtract hole chords from [int_s0, int_s1]
                        current_sub.clear();
                        current_sub.push((int_s0, int_s1));
                        for h_pair in hole_s_hits.as_chunks::<2>().0 {
                            let hs0 = h_pair[0];
                            let hs1 = h_pair[1];
                            split.clear();
                            for &(cs0, cs1) in current_sub.iter() {
                                if hs1 <= cs0 || hs0 >= cs1 {
                                    // Disjoint
                                    split.push((cs0, cs1));
                                } else {
                                    // Overlaps hole
                                    if hs0 > cs0 + 0.05 {
                                        split.push((cs0, hs0));
                                    }
                                    if hs1 < cs1 - 0.05 {
                                        split.push((hs1, cs1));
                                    }
                                }
                            }
                            core::mem::swap(current_sub, split);
                        }
                        next_intervals.append(current_sub);
                    }
                    core::mem::swap(intervals, next_intervals);
                    next_intervals.clear();
                }
            }

            // CLAIM-332 baremetal: hole-free fast path. With no
            // holes `inside_any_hole` is constantly false (an `any`
            // over the empty hole tail; pinned by `any_empty_tail` /
            // `any_singleton_outer` in lean/SlicerInfill.lean §7), so the
            // midpoint test, both end-bisect trims (up to 48 parity
            // queries), and the margin probes are all dead. One
            // hoisted flag skips them per segment.
            let has_holes = !holes.is_empty();
            for &(s0, s1) in intervals.iter() {
                let mut chord = s1 - s0;
                if chord > 0.05 {
                    let pt_at = |s: f64| [c * nx + s * ux, c * ny + s * uy];
                    let mid_s = 0.5 * (s0 + s1);
                    let mid_x = c * nx + mid_s * ux;
                    let mid_y = c * ny + mid_s * uy;

                    let in_hole = has_holes && inside_any_hole([mid_x, mid_y]);
                    if !in_hole {
                        // Hole chords are paired per scanline; a grazing crossing can pair
                        // wrongly and leave a sliver whose endpoint dips into a void. Trim
                        // each end back to the hole boundary so no bead prints inside the
                        // engraving.
                        let mut lo = s0;
                        let mut hi = s1;
                        if has_holes && inside_any_hole(pt_at(lo)) {
                            let (mut inside_s, mut outside_s) = (lo, 0.5 * (lo + hi));
                            for _ in 0..24 {
                                let probe = 0.5 * (inside_s + outside_s);
                                if inside_any_hole(pt_at(probe)) {
                                    inside_s = probe;
                                } else {
                                    outside_s = probe;
                                }
                            }
                            lo = outside_s;
                        }
                        if has_holes && inside_any_hole(pt_at(hi)) {
                            let (mut inside_s, mut outside_s) = (hi, 0.5 * (lo + hi));
                            for _ in 0..24 {
                                let probe = 0.5 * (inside_s + outside_s);
                                if inside_any_hole(pt_at(probe)) {
                                    inside_s = probe;
                                } else {
                                    outside_s = probe;
                                }
                            }
                            hi = outside_s;
                        }
                        // Veto-safe hole margin: a hole-abutting end sits exactly on
                        // the void boundary, but the downstream generating pass first
                        // anchors every open skin bead outward by `overlap_mm`
                        // (Infill::Sparse width x ANCHOR_OVERLAP_FRACTION = 0.38,
                        // `infill_anchoring.rs`) and then drops the WHOLE bead when
                        // any endpoint/midpoint lands deeper than
                        // GENERATING_PASS_CLEARANCE_MM (0.05 mm, `pipeline.rs`
                        // `bead_inside_solid`) inside a void. The anchor therefore
                        // pushes every hole-trimmed tip back into the engraving and
                        // the veto deletes the entire line — on a hole-dense plane
                        // (benchy layer 0 stern text) bottom skin collapses to
                        // specks. Pull each hole-abutting end back by M so the
                        // anchored tip still lands in solid:
                        //   M = 0.75 x width_mm  >=  max anchor overshoot
                        //       (infill width 1.2 x inner_w x 0.38 = 0.46 x width;
                        //       measured overlap_mm = 0.38 x effective
                        //       Infill::Sparse width) + veto clearance 0.05 mm,
                        //   M - min overshoot (0.31 x width) = 0.44 x width, so the
                        //       tip stays inside the hole-wall extrusion (one wall
                        //       width, `pipeline.rs` hole-wall outset path) and keeps
                        //       bonding to the wall instead of printing in air.
                        // Detection probes 0.01 mm past the end: every segment end
                        // produced above sits either on a hole edge (probe lands in
                        // the void) or on the outer boundary (probe lands outside
                        // the part, never in a hole), so outer-wall ends are spared
                        // and keep their full anchor overlap into the walls. The
                        // 0.01 mm probe clears the 1e-4 edge-dedup noise above yet
                        // stays far from any interior hole across concave
                        // re-entries; sub-probe void slivers are simply bridged by
                        // the anchor and pass the veto in solid.
                        // CLAIM-924: skip the pull-back when it would eat the
                        // chord it protects. Pulling back each abutting end by
                        // M = 0.75 x width leaves span - n_abut x M; with a
                        // sub-width solid span between close holes (benchy L0
                        // "3|D" inter-glyph walls ~0.6 mm at 0.42 width) the
                        // remainder still fails the `width_mm * 1.5` min-chord
                        // below, so the pull-back ERASES the chord instead of
                        // protecting it. Fall back to the exact hole-trimmed
                        // ends when the post-pull-back remainder would not
                        // survive min-chord: the downstream anchor extends each
                        // tip by <= 0.5 x chord, and `bead_inside_solid`
                        // probes endpoints + midpoint, so a sub-width chord
                        // anchored symmetrically into both hole walls still
                        // passes (its tips land in wall extrusion, not void).
                        if !holes.is_empty() {
                            let hole_margin_mm = width_mm * 0.75;
                            let end_abuts_hole = |s: f64| {
                                let p = pt_at(s);
                                inside_any_hole([p[0], p[1]])
                            };
                            let lo_abuts = end_abuts_hole(lo - 0.01);
                            let hi_abuts = end_abuts_hole(hi + 0.01);
                            let min_chord_mm = width_mm * 1.5;
                            let n_abut =
                                (lo_abuts as usize + hi_abuts as usize) as f64;
                            if hi - lo - n_abut * hole_margin_mm > min_chord_mm {
                                if lo_abuts {
                                    lo += hole_margin_mm;
                                }
                                if hi_abuts {
                                    hi -= hole_margin_mm;
                                }
                            }
                        }
                        chord = hi - lo;
                        let min_chord_mm = if holes.is_empty() {
                            0.05
                        } else {
                            // (CLAIM-924: `min_chord_mm` is declared here for
                            // the pull-back guard above; same value.)
                            width_mm * 1.5
                        };
                        if chord > min_chord_mm {
                            line_segs.push((lo, hi));
                        }
                    }
                }
            }
            if !line_segs.is_empty() {
                let l_idx = line_off.len();
                line_off.push(all_segments.len());
                for &(s0, s1) in line_segs.iter() {
                    all_segments.push(ScanlineSegmentNode {
                        l_idx,
                        c,
                        s0,
                        s1,
                    });
                }
            }

            c += spacing_mm;
            line_idx += 1;
        }

        if all_segments.is_empty() {
            return;
        }
        let line_count = line_off.len();
        line_off.push(all_segments.len());

        // --- Strictly Monotonic Branch & Backtrack Ordering ---
        // Prevents wall hopping and premature diagonal crossings.
        // Queries adjacent scanline segment ranges directly in the flat CSR arrays
        // (zero per-scanline / per-node heap allocations; identical neighbor order).
        let total_nodes = all_segments.len();

        // Traverse greedily to the farthest reachable scanline in the current contiguous branch,
        // pushing alternative branches onto a backtrack stack to be resumed in LIFO order.
        let visited = &mut scratch.visited;
        visited.clear();
        visited.resize(total_nodes, false);
        let ordered_nodes = &mut scratch.ordered_nodes;
        ordered_nodes.clear();
        let stack = &mut scratch.stack;
        stack.clear();
        let candidates = &mut scratch.candidates;
        candidates.clear();

        for start_id in 0..total_nodes {
            if !visited[start_id] {
                visited[start_id] = true;
                ordered_nodes.push(start_id);

                let mut curr = start_id;
                loop {
                    // Collect unvisited candidates in the next adjacent scanline
                    candidates.clear();
                    let l_curr = all_segments[curr].l_idx;
                    if l_curr + 1 < line_count {
                        let s0_u = all_segments[curr].s0;
                        let s1_u = all_segments[curr].s1;
                        let next_start = line_off[l_curr + 1];
                        let next_end = line_off[l_curr + 2];
                        for nxt in next_start..next_end {
                            if !visited[nxt] {
                                let s0_v = all_segments[nxt].s0;
                                let s1_v = all_segments[nxt].s1;
                                let overlap = (s1_u.min(s1_v) - s0_u.max(s0_v)) + 0.60;
                                if overlap > 0.0 {
                                    let ov = (s1_u.min(s1_v) - s0_u.max(s0_v)).max(0.0);
                                    candidates.push((ov, nxt));
                                }
                            }
                        }
                    }

                    if candidates.is_empty() {
                        // Dead end reached on current contiguous branch: backtrack to last unfinished split
                        if let Some(next_branch) = stack.pop() {
                            if !visited[next_branch] {
                                visited[next_branch] = true;
                                ordered_nodes.push(next_branch);
                                curr = next_branch;
                                continue;
                            }
                        }
                        break;
                    }

                    // Sort candidates by overlap descending (best continuation first)
                    candidates.sort_by(|a, b| {
                        b.0.partial_cmp(&a.0).unwrap_or(core::cmp::Ordering::Equal)
                    });

                    let best_next = candidates[0].1;
                    // Push alternative branches to backtrack stack
                    for &(_, alt_node) in candidates.iter().skip(1).rev() {
                        stack.push(alt_node);
                    }

                    visited[best_next] = true;
                    ordered_nodes.push(best_next);
                    curr = best_next;
                }
            }
        }

        // Emit final extrusion beads. Each line is entered from whichever end is nearest to
        // where the nozzle just finished: inside a continuing run that is the same side
        // (natural serpentine, so the new line starts beside the freshest, still-molten end of
        // the previous line), and when a new branch resumes it is the closest end instead of
        // blindly the low-`s` end. `unidirectional` forces a fixed sweep direction.
        let mut last_end: Option<[f64; 2]> = None;
        beads.reserve(ordered_nodes.len());

        for &node_id in ordered_nodes.iter() {
            let seg = &all_segments[node_id];

            let p_start = [seg.c * nx + seg.s0 * ux, seg.c * ny + seg.s0 * uy];
            let p_end = [seg.c * nx + seg.s1 * ux, seg.c * ny + seg.s1 * uy];

            let reverse = match (unidirectional, last_end) {
                (false, Some(le)) => {
                    let sq = |a: [f64; 2]| {
                        (a[0] - le[0]) * (a[0] - le[0]) + (a[1] - le[1]) * (a[1] - le[1])
                    };
                    let ds = sq(p_start);
                    let de = sq(p_end);
                    de < ds
                }
                _ => false,
            };
            let (v_from, v_to) = if reverse {
                (p_end, p_start)
            } else {
                (p_start, p_end)
            };
            last_end = Some(v_to);

            let vertices = if let Some((st, sidx)) = styles.as_mut() {
                st.push_segment(v_from, v_to, *sidx)
            } else {
                let mut v = if let Some(pool) = vertex_pool.as_deref_mut() {
                    pool.pop_tiny().unwrap_or_else(|| Vec::with_capacity(2))
                } else {
                    Vec::with_capacity(2)
                };
                v.push(BeadVertex {
                    x: v_from[0],
                    y: v_from[1],
                    z: z_mm,
                    width_mm,
                    height_mm: layer_height_mm,
                });
                v.push(BeadVertex {
                    x: v_to[0],
                    y: v_to[1],
                    z: z_mm,
                    width_mm,
                    height_mm: layer_height_mm,
                });
                crate::ecs_world::BeadVertices::Varied(v)
            };
            beads.push(ExtrusionBeadComponent {
                vertices,
                is_closed_loop: false,
                role_tag,
            });
        }
        crate::perf_profile::count_work(crate::perf_profile::WorkSlot::Domain7, scanline_edge_ops);
    }

    /// Helper that sweeps parallel scanlines at `angle_rad` across `contour`, clips them against
    /// the polygon boundaries, and yields `ExtrusionBeadComponent` toolpaths.
    pub fn generate_parallel_scanlines(
        contour: &PolygonContour2D,
        spec: ScanlineSpec,
    ) -> Vec<ExtrusionBeadComponent> {
        Self::generate_parallel_scanlines_with_holes(contour, &[], spec)
    }

    /// Generates strictly monotonic $45^\circ$ / $-45^\circ$ alternating solid scanlines
    /// clipped against `contour` with `role_tag: "Skin::Monotonic"` for ridge-free top and bottom surfaces.
    pub fn generate_monotonic_solid_skin(
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        Self::generate_monotonic_solid_skin_with_role(
            contour,
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
            "Skin::Monotonic",
        )
    }

    /// Generates strictly monotonic $45^\circ$ / $-45^\circ$ alternating solid scanlines
    /// clipped against `contour` and subtracting `holes` with a specified `role_tag`.
    pub fn generate_monotonic_solid_skin_with_holes(
        contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        role_tag: &'static str,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut scratch = ScanlineScratch::default();
        Self::generate_monotonic_solid_skin_with_holes_scratch(
            contour,
            holes,
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
            role_tag,
            &mut scratch,
            None,
        )
    }

    pub fn generate_monotonic_solid_skin_with_holes_scratch(
        contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        role_tag: &'static str,
        scratch: &mut ScanlineScratch,
        vertex_pool: Option<&mut crate::ecs_world::BeadVertexPool>,
    ) -> Vec<ExtrusionBeadComponent> {
        let angle_rad = if layer_index.is_multiple_of(2) {
            core::f64::consts::FRAC_PI_4
        } else {
            -core::f64::consts::FRAC_PI_4
        };

        Self::generate_parallel_scanlines_with_holes_scratch(
            contour,
            holes,
            ScanlineSpec {
                angle_rad,
                spacing_mm: width_mm,
                phase_mm: 0.0,
                z_mm,
                layer_height_mm,
                width_mm,
                role_tag,
                unidirectional: false,
            },
            scratch,
            vertex_pool,
        )
    }

    pub fn generate_monotonic_solid_skin_with_holes_scratch_into(
        contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        role_tag: &'static str,
        scratch: &mut ScanlineScratch,
        vertex_pool: Option<&mut crate::ecs_world::BeadVertexPool>,
        out_beads: &mut Vec<ExtrusionBeadComponent>,
    ) {
        Self::generate_monotonic_solid_skin_with_holes_scratch_styled_into(
            contour,
            holes,
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
            role_tag,
            scratch,
            vertex_pool,
            None,
            out_beads,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn generate_monotonic_solid_skin_with_holes_scratch_styled_into(
        contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        role_tag: &'static str,
        scratch: &mut ScanlineScratch,
        vertex_pool: Option<&mut crate::ecs_world::BeadVertexPool>,
        styles: Option<(&mut crate::ecs_world::UniformBeadStyleTable, u32)>,
        out_beads: &mut Vec<ExtrusionBeadComponent>,
    ) {
        out_beads.clear();
        let mut parity = core::mem::take(&mut scratch.parity);
        parity.rebuild_with_holes(contour, holes);
        let angle_rad = if layer_index.is_multiple_of(2) {
            core::f64::consts::FRAC_PI_4
        } else {
            -core::f64::consts::FRAC_PI_4
        };
        Self::generate_parallel_scanlines_with_holes_and_parity_into(
            contour,
            holes,
            ScanlineSpec {
                angle_rad,
                spacing_mm: width_mm,
                phase_mm: 0.0,
                z_mm,
                layer_height_mm,
                width_mm,
                role_tag,
                unidirectional: false,
            },
            &parity,
            scratch,
            vertex_pool,
            styles,
            out_beads,
        );
        scratch.parity = parity;
    }

    /// Generates strictly monotonic $45^\circ$ / $-45^\circ$ alternating solid scanlines
    /// clipped against `contour` with a specified `role_tag` for top or bottom surfaces.
    pub fn generate_monotonic_solid_skin_with_role(
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        role_tag: &'static str,
    ) -> Vec<ExtrusionBeadComponent> {
        Self::generate_monotonic_solid_skin_with_holes(
            contour,
            &[],
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
            role_tag,
        )
    }

    /// Generates strictly monotonic unidirectional scanlines specifically for exposed top surfaces (`Skin::TopSurface`).
    pub fn generate_top_surface_monotonic(
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        Self::generate_monotonic_solid_skin_with_role(
            contour,
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
            "Skin::TopSurface",
        )
    }

    /// Generates sparse internal infill toolpaths according to `kind` (default Gyroid saddle mode).
    pub fn generate_sparse_infill(
        kind: InfillPatternKind,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        density_fraction: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        Self::generate_sparse_infill_with_mode(
            kind,
            contour,
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
            density_fraction,
            GyroidSaddleMode::Standard,
        )
    }

    /// Generates sparse internal infill toolpaths with an explicit `GyroidSaddleMode`.
    pub fn generate_sparse_infill_with_mode(
        kind: InfillPatternKind,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        density_fraction: f64,
        gyroid_saddle_mode: GyroidSaddleMode,
    ) -> Vec<ExtrusionBeadComponent> {
        Self::generate_sparse_infill_with_mode_and_parity(
            kind,
            contour,
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
            density_fraction,
            gyroid_saddle_mode,
            None,
        )
    }

    /// Variant of [`Self::generate_sparse_infill_with_mode`] that reuses a
    /// caller-supplied [`ScanParityIndex`] built over `[contour]` when supported.
    pub(crate) fn generate_sparse_infill_with_mode_and_parity(
        kind: InfillPatternKind,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        density_fraction: f64,
        gyroid_saddle_mode: GyroidSaddleMode,
        prebuilt_parity: Option<&ScanParityIndex>,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut scratch = crate::gyroid_infill::GyroidScratch::default();
        Self::generate_sparse_infill_with_mode_and_parity_scratch(
            kind,
            contour,
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
            density_fraction,
            gyroid_saddle_mode,
            prebuilt_parity,
            &mut scratch,
        )
    }

    pub(crate) fn generate_sparse_infill_with_mode_and_parity_with_scanline_scratch_into(
        kind: InfillPatternKind,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        density_fraction: f64,
        gyroid_saddle_mode: GyroidSaddleMode,
        prebuilt_parity: Option<&ScanParityIndex>,
        mut styles: Option<(&mut crate::ecs_world::UniformBeadStyleTable, u32)>,
        out_beads: &mut Vec<ExtrusionBeadComponent>,
        scanline_scratch: &mut ScanlineScratch,
        gyroid_scratch: &mut crate::gyroid_infill::GyroidScratch,
    ) {
        out_beads.clear();
        if matches!(kind, InfillPatternKind::Gyroid) {
            let density = density_fraction.clamp(0.01, 1.0);
            let cell_size = (width_mm / density.clamp(0.05, 0.8)).clamp(5.0, 25.0);
            let mut gyroid = GyroidLatticeInfillPass::new(cell_size, 0.0);
            gyroid.saddle_mode = gyroid_saddle_mode;
            gyroid.generate_infill_beads_for_contour_into(
                contour,
                z_mm,
                layer_height_mm,
                width_mm,
                styles,
                out_beads,
                gyroid_scratch,
            );
            return;
        }
        if matches!(kind, InfillPatternKind::Grid) {
            let density = density_fraction.clamp(0.01, 1.0);
            let spacing_mm = width_mm / density;
            let owned_parity;
            let parity = match prebuilt_parity {
                Some(p) => p,
                None => {
                    owned_parity = ScanParityIndex::build(core::slice::from_ref(&contour));
                    &owned_parity
                }
            };
            Self::generate_parallel_scanlines_with_holes_and_parity_into(
                contour,
                &[],
                ScanlineSpec {
                    angle_rad: core::f64::consts::FRAC_PI_4,
                    spacing_mm,
                    phase_mm: 0.0,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    role_tag: "Infill::Grid",
                    unidirectional: false,
                },
                parity,
                scanline_scratch,
                Some(&mut gyroid_scratch.vertex_pool),
                styles.as_mut().map(|(st, sidx)| (&mut **st, *sidx)),
                out_beads,
            );
            Self::generate_parallel_scanlines_with_holes_and_parity_into(
                contour,
                &[],
                ScanlineSpec {
                    angle_rad: 2.356_194_490_192_345,
                    spacing_mm,
                    phase_mm: 0.0,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    role_tag: "Infill::Grid",
                    unidirectional: false,
                },
                parity,
                scanline_scratch,
                Some(&mut gyroid_scratch.vertex_pool),
                styles,
                out_beads,
            );
            return;
        }
        if kind == InfillPatternKind::Gyroid {
            let density = density_fraction.clamp(0.01, 1.0);
            let cell_size = (width_mm / density.clamp(0.05, 0.8)).clamp(5.0, 25.0);
            let mut gyroid = GyroidLatticeInfillPass::new(cell_size, 0.0);
            gyroid.saddle_mode = gyroid_saddle_mode;
            out_beads.clear();
            gyroid.generate_infill_beads_for_contour_into(
                contour,
                z_mm,
                layer_height_mm,
                width_mm,
                None,
                out_beads,
                gyroid_scratch,
            );
            return;
        }
        *out_beads = Self::generate_sparse_infill_with_mode_and_parity_scratch(
            kind,
            contour,
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
            density_fraction,
            gyroid_saddle_mode,
            prebuilt_parity,
            gyroid_scratch,
        );
    }

    pub(crate) fn generate_sparse_infill_with_mode_and_parity_scratch(
        kind: InfillPatternKind,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        density_fraction: f64,
        gyroid_saddle_mode: GyroidSaddleMode,
        prebuilt_parity: Option<&ScanParityIndex>,
        gyroid_scratch: &mut crate::gyroid_infill::GyroidScratch,
    ) -> Vec<ExtrusionBeadComponent> {
        let density = density_fraction.clamp(0.01, 1.0);
        let spacing_mm = width_mm / density;

        match kind {
            InfillPatternKind::Gyroid => {
                let cell_size = (width_mm / density.clamp(0.05, 0.8)).clamp(5.0, 25.0);
                let mut gyroid = GyroidLatticeInfillPass::new(cell_size, 0.0);
                gyroid.saddle_mode = gyroid_saddle_mode;
                gyroid.generate_infill_beads_for_contour_with_scratch(
                    contour,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    gyroid_scratch,
                )
            }
            InfillPatternKind::MonotonicSolid => Self::generate_monotonic_solid_skin(
                contour,
                z_mm,
                layer_index,
                layer_height_mm,
                width_mm,
            ),
            InfillPatternKind::Grid => {
                // Crossed orthogonal lines at 45 deg and 135 deg — share a single
                // ScanParityIndex since contour geometry is independent of scan angle.
                let owned_parity;
                let parity = match prebuilt_parity {
                    Some(p) => p,
                    None => {
                        owned_parity = ScanParityIndex::build(core::slice::from_ref(&contour));
                        &owned_parity
                    }
                };
                let mut beads = Self::generate_parallel_scanlines_with_holes_and_parity(
                    contour,
                    &[],
                    ScanlineSpec {
                        angle_rad: core::f64::consts::FRAC_PI_4,
                        spacing_mm,
                        phase_mm: 0.0,
                        z_mm,
                        layer_height_mm,
                        width_mm,
                        role_tag: "Infill::Grid",
                        unidirectional: false,
                    },
                    parity,
                );
                let mut orthogonal = Self::generate_parallel_scanlines_with_holes_and_parity(
                    contour,
                    &[],
                    ScanlineSpec {
                        angle_rad: 2.356_194_490_192_345,
                        spacing_mm,
                        phase_mm: 0.0,
                        z_mm,
                        layer_height_mm,
                        width_mm,
                        role_tag: "Infill::Grid",
                        unidirectional: false,
                    },
                    parity,
                );
                beads.append(&mut orthogonal);
                beads
            }
            InfillPatternKind::Triangles => {
                // 3-way triangular lattice: 0 deg, 60 deg, 120 deg
                let s_tri = spacing_mm * 1.5;
                let mut beads = Self::generate_parallel_scanlines(
                    contour,
                    ScanlineSpec {
                        angle_rad: 0.0,
                        spacing_mm: s_tri,
                        phase_mm: 0.0,
                        z_mm,
                        layer_height_mm,
                        width_mm,
                        role_tag: "Infill::Triangles",
                        unidirectional: false,
                    },
                );
                let mut b60 = Self::generate_parallel_scanlines(
                    contour,
                    ScanlineSpec {
                        angle_rad: 1.047_197_551_196_597_6,
                        spacing_mm: s_tri,
                        phase_mm: 0.0,
                        z_mm,
                        layer_height_mm,
                        width_mm,
                        role_tag: "Infill::Triangles",
                        unidirectional: false,
                    },
                );
                let mut b120 = Self::generate_parallel_scanlines(
                    contour,
                    ScanlineSpec {
                        angle_rad: 2.094_395_102_393_195_3,
                        spacing_mm: s_tri,
                        phase_mm: 0.0,
                        z_mm,
                        layer_height_mm,
                        width_mm,
                        role_tag: "Infill::Triangles",
                        unidirectional: false,
                    },
                );
                beads.append(&mut b60);
                beads.append(&mut b120);
                beads
            }
            InfillPatternKind::Cubic3D => {
                // 3D tilted cube lattice with phase shifting along Z
                let phase = (z_mm * core::f64::consts::FRAC_1_SQRT_2) % spacing_mm;
                let mut beads = Self::generate_parallel_scanlines(
                    contour,
                    ScanlineSpec {
                        angle_rad: core::f64::consts::FRAC_PI_4,
                        spacing_mm,
                        phase_mm: phase,
                        z_mm,
                        layer_height_mm,
                        width_mm,
                        role_tag: "Infill::Cubic3D",
                        unidirectional: false,
                    },
                );
                let mut orthogonal = Self::generate_parallel_scanlines(
                    contour,
                    ScanlineSpec {
                        angle_rad: 2.356_194_490_192_345,
                        spacing_mm,
                        phase_mm: phase + 0.5 * spacing_mm,
                        z_mm,
                        layer_height_mm,
                        width_mm,
                        role_tag: "Infill::Cubic3D",
                        unidirectional: false,
                    },
                );
                beads.append(&mut orthogonal);
                beads
            }
            InfillPatternKind::Lightning => {
                // Perimeter-anchored branching tree structure supporting overhang roofs
                let n_verts = contour.vertices.len();
                if n_verts < 3 {
                    return Vec::new();
                }

                // Compute polygon centroid
                let mut sum_x = 0.0;
                let mut sum_y = 0.0;
                for v in &contour.vertices {
                    sum_x += v[0];
                    sum_y += v[1];
                }
                let cx = sum_x / (n_verts as f64);
                let cy = sum_y / (n_verts as f64);

                // CLAIM-328: one banded parity index for the whole loop —
                // bit-identical to `point_in_polygon` (superset band + exact
                // predicate); the centroid test is a pure call, so hoisting it
                // out of the anchor loop changes nothing observable.
                let parity = ScanParityIndex::build(&[contour]);
                let centroid_inside = parity.parity_odd(0, cx, cy);

                let mut beads = Vec::new();
                let stride = (n_verts / 6).max(1);

                for i in (0..n_verts).step_by(stride) {
                    let anchor = contour.vertices[i];
                    // Branch inward: anchor -> branch junction -> centroid
                    let jx = anchor[0] + 0.65 * (cx - anchor[0]);
                    let jy = anchor[1] + 0.65 * (cy - anchor[1]);

                    if parity.parity_odd(0, jx, jy) {
                        beads.push(ExtrusionBeadComponent {
                            vertices: crate::ecs_world::BeadVertices::Varied(vec![
                                BeadVertex {
                                    x: anchor[0],
                                    y: anchor[1],
                                    z: z_mm,
                                    width_mm,
                                    height_mm: layer_height_mm,
                                },
                                BeadVertex {
                                    x: jx,
                                    y: jy,
                                    z: z_mm,
                                    width_mm,
                                    height_mm: layer_height_mm,
                                },
                            ]),
                            is_closed_loop: false,
                            role_tag: "Infill::Lightning",
                        });

                        // Anchor junction to centroid if inside
                        if centroid_inside {
                            beads.push(ExtrusionBeadComponent {
                                vertices: crate::ecs_world::BeadVertices::Varied(vec![
                                    BeadVertex {
                                        x: jx,
                                        y: jy,
                                        z: z_mm,
                                        width_mm,
                                        height_mm: layer_height_mm,
                                    },
                                    BeadVertex {
                                        x: cx,
                                        y: cy,
                                        z: z_mm,
                                        width_mm,
                                        height_mm: layer_height_mm,
                                    },
                                ]),
                                is_closed_loop: false,
                                role_tag: "Infill::Lightning",
                            });
                        }
                    }
                }

                beads
            }
            InfillPatternKind::SchwarzDiamond => Self::generate_schwarz_diamond_infill(
                contour,
                z_mm,
                layer_height_mm,
                width_mm,
                spacing_mm,
            ),
            InfillPatternKind::AdaptiveCubic => {
                // Adaptive Cubic: base cubic lattice supplemented by high-density boundary ribs
                let phase = (z_mm * core::f64::consts::FRAC_1_SQRT_2) % spacing_mm;
                let mut beads = Self::generate_parallel_scanlines(
                    contour,
                    ScanlineSpec {
                        angle_rad: core::f64::consts::FRAC_PI_4,
                        spacing_mm,
                        phase_mm: phase,
                        z_mm,
                        layer_height_mm,
                        width_mm,
                        role_tag: "Infill::AdaptiveCubic",
                        unidirectional: false,
                    },
                );
                let mut orthogonal = Self::generate_parallel_scanlines(
                    contour,
                    ScanlineSpec {
                        angle_rad: 2.356_194_490_192_345,
                        spacing_mm,
                        phase_mm: phase + 0.5 * spacing_mm,
                        z_mm,
                        layer_height_mm,
                        width_mm,
                        role_tag: "Infill::AdaptiveCubic",
                        unidirectional: false,
                    },
                );
                // Denser perimeter reinforcement scanlines at half-spacing
                let mut boundary_reinforce = Self::generate_parallel_scanlines(
                    contour,
                    ScanlineSpec {
                        angle_rad: core::f64::consts::FRAC_PI_4,
                        spacing_mm: spacing_mm * 0.5,
                        phase_mm: phase + 0.25 * spacing_mm,
                        z_mm,
                        layer_height_mm,
                        width_mm,
                        role_tag: "Infill::AdaptiveCubic",
                        unidirectional: false,
                    },
                );
                beads.append(&mut orthogonal);
                beads.append(&mut boundary_reinforce);
                beads
            }
        }
    }

    /// Evaluates the analytical 3D TPMS scalar Schwarz Diamond potential field:
    /// $$f(x, y, z) = \cos(k x)\cos(k y)\cos(k z) - \sin(k x)\sin(k y)\sin(k z) - t$$
    #[inline(always)]
    pub fn evaluate_schwarz_diamond(
        x_mm: f64,
        y_mm: f64,
        z_mm: f64,
        cell_size_mm: f64,
        t: f64,
    ) -> f64 {
        let k = core::f64::consts::TAU / cell_size_mm;
        let kx = (k * x_mm) as f32;
        let ky = (k * y_mm) as f32;
        let kz = (k * z_mm) as f32;

        let term1 = cos_f32(kx) * cos_f32(ky) * cos_f32(kz);
        let term2 = sin_f32(kx) * sin_f32(ky) * sin_f32(kz);

        (term1 - term2) as f64 - t
    }

    /// Generates analytical 3D TPMS Schwarz Diamond infill toolpaths using 2D Marching Squares.
    pub fn generate_schwarz_diamond_infill(
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
        spacing_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        if contour.vertices.len() < 3 {
            return Vec::new();
        }

        let mut min_x = f64::MAX;
        let mut max_x = f64::MIN;
        let mut min_y = f64::MAX;
        let mut max_y = f64::MIN;
        for p in &contour.vertices {
            if p[0] < min_x {
                min_x = p[0];
            }
            if p[0] > max_x {
                max_x = p[0];
            }
            if p[1] < min_y {
                min_y = p[1];
            }
            if p[1] > max_y {
                max_y = p[1];
            }
        }

        if max_x <= min_x || max_y <= min_y {
            return Vec::new();
        }

        let step = (spacing_mm * 0.25).clamp(0.5, 2.0);
        let nx = (ceil_f64((max_x - min_x) / step) as usize + 1).clamp(2, 250);
        let ny = (ceil_f64((max_y - min_y) / step) as usize + 1).clamp(2, 250);

        // LEAN (SLC-05 field eval): the Schwarz Diamond field
        // f = cos(kx)cos(ky)cos(kz) - sin(kx)sin(ky)sin(kz) - t is separable in
        // x/y for fixed z, so per-column/per-row trig is precomputed once
        // (4 trig per row+col instead of 4 per cell — 62.5k cells -> ~1k trig).
        // Multiplication association is unchanged ((cx*cy)*cz etc.), so every
        // grid value is bit-identical to `evaluate_schwarz_diamond`.
        let k = core::f64::consts::TAU / spacing_mm;
        let cz = cos_f32((k * z_mm) as f32);
        let sz = sin_f32((k * z_mm) as f32);
        let col_c: Vec<f32> = (0..nx)
            .map(|i| cos_f32((k * (min_x + (i as f64) * step)) as f32))
            .collect();
        let col_s: Vec<f32> = (0..nx)
            .map(|i| sin_f32((k * (min_x + (i as f64) * step)) as f32))
            .collect();
        let row_c: Vec<f32> = (0..ny)
            .map(|j| cos_f32((k * (min_y + (j as f64) * step)) as f32))
            .collect();
        let row_s: Vec<f32> = (0..ny)
            .map(|j| sin_f32((k * (min_y + (j as f64) * step)) as f32))
            .collect();

        let mut grid = Vec::with_capacity(nx * ny);
        for j in 0..ny {
            for i in 0..nx {
                let term1 = col_c[i] * row_c[j] * cz;
                let term2 = col_s[i] * row_s[j] * sz;
                grid.push((term1 - term2) as f64);
            }
        }

        let get_val = |gr: &[f64], i: usize, j: usize| gr[j * nx + i];
        let interp = |pa: [f64; 2], pb: [f64; 2], va: f64, vb: f64| -> [f64; 2] {
            let diff = vb - va;
            let t = if diff.abs() < 1e-12 {
                0.5
            } else {
                (-va / diff).clamp(0.0, 1.0)
            };
            [pa[0] + t * (pb[0] - pa[0]), pa[1] + t * (pb[1] - pa[1])]
        };

        struct LineSeg {
            p0: [f64; 2],
            p1: [f64; 2],
        }

        let mut segments: Vec<LineSeg> = Vec::new();

        for j in 0..(ny - 1) {
            let y0 = min_y + (j as f64) * step;
            let y1 = y0 + step;
            for i in 0..(nx - 1) {
                let x0 = min_x + (i as f64) * step;
                let x1 = x0 + step;

                let c0 = [x0, y0];
                let c1 = [x1, y0];
                let c2 = [x1, y1];
                let c3 = [x0, y1];

                let v0 = get_val(&grid, i, j);
                let v1 = get_val(&grid, i + 1, j);
                let v2 = get_val(&grid, i + 1, j + 1);
                let v3 = get_val(&grid, i, j + 1);

                let mut case_idx = 0;
                if v0 >= 0.0 {
                    case_idx |= 1;
                }
                if v1 >= 0.0 {
                    case_idx |= 2;
                }
                if v2 >= 0.0 {
                    case_idx |= 4;
                }
                if v3 >= 0.0 {
                    case_idx |= 8;
                }

                if case_idx == 0 || case_idx == 15 {
                    continue;
                }

                match case_idx {
                    1 | 14 => segments.push(LineSeg {
                        p0: interp(c0, c3, v0, v3),
                        p1: interp(c0, c1, v0, v1),
                    }),
                    2 | 13 => segments.push(LineSeg {
                        p0: interp(c0, c1, v0, v1),
                        p1: interp(c1, c2, v1, v2),
                    }),
                    3 | 12 => segments.push(LineSeg {
                        p0: interp(c0, c3, v0, v3),
                        p1: interp(c1, c2, v1, v2),
                    }),
                    4 | 11 => segments.push(LineSeg {
                        p0: interp(c1, c2, v1, v2),
                        p1: interp(c3, c2, v3, v2),
                    }),
                    5 => {
                        let e0 = interp(c0, c1, v0, v1);
                        let e1 = interp(c1, c2, v1, v2);
                        let e2 = interp(c3, c2, v3, v2);
                        let e3 = interp(c0, c3, v0, v3);
                        if 0.25 * (v0 + v1 + v2 + v3) >= 0.0 {
                            segments.push(LineSeg { p0: e3, p1: e2 });
                            segments.push(LineSeg { p0: e0, p1: e1 });
                        } else {
                            segments.push(LineSeg { p0: e3, p1: e0 });
                            segments.push(LineSeg { p0: e1, p1: e2 });
                        }
                    }
                    6 | 9 => segments.push(LineSeg {
                        p0: interp(c0, c1, v0, v1),
                        p1: interp(c3, c2, v3, v2),
                    }),
                    7 | 8 => segments.push(LineSeg {
                        p0: interp(c0, c3, v0, v3),
                        p1: interp(c3, c2, v3, v2),
                    }),
                    10 => {
                        let e0 = interp(c0, c1, v0, v1);
                        let e1 = interp(c1, c2, v1, v2);
                        let e2 = interp(c3, c2, v3, v2);
                        let e3 = interp(c0, c3, v0, v3);
                        if 0.25 * (v0 + v1 + v2 + v3) >= 0.0 {
                            segments.push(LineSeg { p0: e3, p1: e0 });
                            segments.push(LineSeg { p0: e1, p1: e2 });
                        } else {
                            segments.push(LineSeg { p0: e0, p1: e1 });
                            segments.push(LineSeg { p0: e2, p1: e3 });
                        }
                    }
                    _ => {}
                }
            }
        }

        // CLAIM-328: banded parity for the retain filter — bit-identical to
        // `point_in_polygon(mid, contour)` per segment midpoint.
        let parity = ScanParityIndex::build(&[contour]);
        segments.retain(|seg| {
            let mid = [0.5 * (seg.p0[0] + seg.p1[0]), 0.5 * (seg.p0[1] + seg.p1[1])];
            parity.parity_odd(0, mid[0], mid[1])
        });

        if segments.is_empty() {
            // Fallback to scanlines if no zero crossings in this slice plane
            let phase_d = (z_mm * 0.866_025_4) % spacing_mm;
            let mut beads = Self::generate_parallel_scanlines(
                contour,
                ScanlineSpec {
                    angle_rad: core::f64::consts::FRAC_PI_4,
                    spacing_mm,
                    phase_mm: phase_d,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    role_tag: "Infill::SchwarzDiamond",
                    unidirectional: false,
                },
            );
            let mut orthogonal = Self::generate_parallel_scanlines(
                contour,
                ScanlineSpec {
                    angle_rad: 2.356_194_490_192_345,
                    spacing_mm,
                    phase_mm: spacing_mm - phase_d,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    role_tag: "Infill::SchwarzDiamond",
                    unidirectional: false,
                },
            );
            beads.append(&mut orthogonal);
            return beads;
        }

        // Chain segments into beads.
        // LEAN (SLC-05): the old chaining rescanned ALL segments per extension
        // (O(S^2)). Segments are now bucketed by quantized endpoint into a
        // spatial hash with cell = step; since the match tolerance is
        // 0.4*step < step, any matching endpoint lies in the 3x3 cell
        // neighborhood, and candidates are chosen by LOWEST segment index —
        // exactly the old first-match semantics, so output is byte-identical.
        let tol_sq = (step * 0.4) * (step * 0.4);
        let dist_sq = |a: [f64; 2], b: [f64; 2]| -> f64 {
            let dx = a[0] - b[0];
            let dy = a[1] - b[1];
            dx * dx + dy * dy
        };
        let cell = step; // > tol = 0.4*step
                         // floor without std f64::floor (core math has floor_f32 only)
        let fl = |x: f64| -> i64 {
            let t = x as i64;
            if x < 0.0 && (t as f64) != x {
                t.saturating_sub(1)
            } else {
                t
            }
        };
        let quant = |p: [f64; 2]| -> (i64, i64) { (fl(p[0] / cell), fl(p[1] / cell)) };
        // Flat open-addressing chained grid storing `(i64, i64)` keys and
        // `(segment idx, is_p0)` entries in insertion order (zero BTreeMap /
        // per-cell Vec allocations).
        let mut buckets = crate::polygon_clipper::SpatialCellGrid::with_entry_capacity(segments.len() * 2);
        for (j, seg) in segments.iter().enumerate() {
            buckets.push(quant(seg.p0), j, true);
            buckets.push(quant(seg.p1), j, false);
        }

        let mut used = vec![false; segments.len()];
        let mut beads = Vec::new();

        for i in 0..segments.len() {
            if used[i] {
                continue;
            }
            used[i] = true;
            let mut poly = vec![segments[i].p0, segments[i].p1];

            let mut extended = true;
            while extended {
                extended = false;
                let Some(&last) = poly.last() else { break; };
                let (cx, cy) = quant(last);
                // lowest-index match across the 3x3 neighborhood == old semantics
                let mut best: Option<(usize, bool)> = None;
                for dx in -1..=1i64 {
                    for dy in -1..=1i64 {
                        let (Some(kx), Some(ky)) = (cx.checked_add(dx), cy.checked_add(dy)) else {
                            continue;
                        };
                        let mut cur = buckets.head((kx, ky));
                        while cur != u32::MAX {
                            let entry = buckets.entries[cur as usize];
                            let j = entry.idx as usize;
                            let is_p0 = entry.flag;
                            cur = entry.next;
                            if used[j] {
                                continue;
                            }
                            let ep = if is_p0 {
                                segments[j].p0
                            } else {
                                segments[j].p1
                            };
                            if dist_sq(last, ep) <= tol_sq
                                && best.map_or(true, |(bi, _)| j < bi)
                            {
                                best = Some((j, is_p0));
                            }
                        }
                    }
                }
                if let Some((j, _)) = best {
                    used[j] = true;
                    // p0 branch preferred over p1 for the same j (old else-if order)
                    if dist_sq(last, segments[j].p0) <= tol_sq {
                        poly.push(segments[j].p1);
                    } else {
                        poly.push(segments[j].p0);
                    }
                    extended = true;
                }
            }

            if poly.len() >= 2 {
                beads.push(ExtrusionBeadComponent {
                    vertices: poly
                        .into_iter()
                        .map(|p| BeadVertex {
                            x: p[0],
                            y: p[1],
                            z: z_mm,
                            width_mm,
                            height_mm: layer_height_mm,
                        })
                        .collect::<Vec<_>>()
                        .into(),
                    is_closed_loop: false,
                    role_tag: "Infill::SchwarzDiamond",
                });
            }
        }

        if beads.is_empty() {
            let phase_d = (z_mm * 0.866_025_4) % spacing_mm;
            let fallback = Self::generate_parallel_scanlines(
                contour,
                ScanlineSpec {
                    angle_rad: core::f64::consts::FRAC_PI_4,
                    spacing_mm,
                    phase_mm: phase_d,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    role_tag: "Infill::SchwarzDiamond",
                    unidirectional: false,
                },
            );
            return fallback;
        }

        beads
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::polygon_clipper::point_in_polygon_vertices;

    /// `gyroid_infill::point_in_polygon` inlined (same delegation to
    /// `point_in_polygon_vertices`).
    fn pip(pt: [f64; 2], c: &PolygonContour2D) -> bool {
        point_in_polygon_vertices(pt[0], pt[1], &c.vertices)
    }

    fn poly(verts: &[[f64; 2]]) -> PolygonContour2D {
        PolygonContour2D {
            vertices: verts.to_vec(),
            signed_area_mm2: 0.0,
        }
    }

    /// CLAIM-328: the banded `ScanParityIndex` must be bit-identical to the
    /// full `point_in_polygon_vertices` scan per contour, and
    /// `contains_any_boxed_from` to the reference bbox-prechecked hole `any`,
    /// over a dense pseudo-random grid plus boundary and far-outside points
    /// (query points may lie outside [min_y, max_y], where the clamped band
    /// must still agree).
    #[test]
    fn test_scan_parity_index_matches_full_scan() {
        let outer = poly(&[[0.0, 0.0], [10.0, 0.0], [10.0, 8.0], [0.0, 8.0]]);
        let hole = poly(&[[3.0, 3.0], [3.0, 6.0], [6.0, 6.0], [6.0, 3.0]]);
        let tri = poly(&[[20.0, 0.0], [26.0, 1.0], [22.0, 5.0]]);
        let two = poly(&[[-5.0, -5.0], [30.0, 30.0]]); // n < 3: never contained
        let all = [&outer, &hole, &tri, &two];
        let idx = ScanParityIndex::build(&all);
        let hole_boxes: Vec<Option<[f64; 4]>> = all[1..]
            .iter()
            .map(|c| crate::polygon_clipper::contour_bbox_mm(c))
            .collect();
        let mut rng = 12345u64;
        let mut next = move || {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (rng >> 11) as f64 / (1u64 << 53) as f64
        };
        let check = |px: f64, py: f64| {
            for (ci, c) in all.iter().enumerate() {
                assert_eq!(
                    idx.parity_odd(ci, px, py),
                    point_in_polygon_vertices(px, py, &c.vertices),
                    "parity ci={ci} p=({px},{py})"
                );
            }
            let expected = all[1..].iter().zip(hole_boxes.iter()).any(|(h, b)| {
                b.is_none_or(|[x0, y0, x1, y1]| px >= x0 && px <= x1 && py >= y0 && py <= y1)
                    && point_in_polygon_vertices(px, py, &h.vertices)
            });
            assert_eq!(
                idx.contains_any_boxed_from(1, px, py),
                expected,
                "any_boxed p=({px},{py})"
            );
        };
        for _ in 0..20000 {
            check(-8.0 + next() * 44.0, -8.0 + next() * 44.0);
        }
        for &(px, py) in &[
            (0.0, 0.0),
            (10.0, 8.0),
            (3.0, 3.0),
            (6.0, 6.0),
            (5.0, 4.5),
            (22.0, 1.0),
            (-5.0, -5.0),
            (30.0, 30.0),
            (-100.0, 500.0),
            (500.0, -500.0),
            (10.0, -1.0),
        ] {
            check(px, py);
        }
    }

    /// Pre-CLAIM-328 full-scan reference: verbatim body of
    /// `generate_parallel_scanlines_with_holes` at the staked HEAD, with
    /// `point_in_polygon` inlined as `pip`.
    fn ref_scanlines_with_holes(
        contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        spec: ScanlineSpec,
    ) -> Vec<ExtrusionBeadComponent> {
        let ScanlineSpec {
            angle_rad,
            spacing_mm,
            phase_mm,
            z_mm,
            layer_height_mm,
            width_mm,
            role_tag,
            unidirectional,
        } = spec;
        let n_verts = contour.vertices.len();
        if n_verts < 3 || spacing_mm <= 0.05 {
            return Vec::new();
        }

        // Unit direction vector u and normal vector n
        let ux = cos_f32(angle_rad as f32) as f64;
        let uy = sin_f32(angle_rad as f32) as f64;
        let nx = -uy;
        let ny = ux;

        // Compute coordinate bounds along the normal vector n
        let mut min_c = f64::MAX;
        let mut max_c = f64::MIN;
        for v in &contour.vertices {
            let c = v[0] * nx + v[1] * ny;
            if c < min_c {
                min_c = c;
            }
            if c > max_c {
                max_c = c;
            }
        }

        if max_c <= min_c {
            return Vec::new();
        }

        let mut beads = Vec::new();
        let phase_offset = phase_mm % spacing_mm;
        let start_c = min_c + 0.5 * spacing_mm + phase_offset;

        let mut scanlines_data: Vec<ScanlineSamples> = Vec::new();
        let mut line_idx = 0usize;
        let mut c = start_c;

        // LEAN: per-scanline edge bands. Scanline k sits at c_k = start_c + k*spacing;
        // edge i can be hit only by scanlines with c0 <= c_k <= c1, i.e. a contiguous
        // k-range computable once per edge. Bucketing edges by that range makes each
        // scanline O(edges in band) instead of O(V); the hit SET is identical and
        // s_hits is sorted afterwards, so output is byte-identical.
        let n_scan = ceil_f64((max_c - start_c) / spacing_mm).max(0.0) as usize + 1;
        let mut edge_bands: Vec<Vec<usize>> = alloc::vec![Vec::new(); n_scan];
        for i in 0..n_verts {
            let p0 = contour.vertices[i];
            let p1 = contour.vertices[if i + 1 == n_verts { 0 } else { i + 1 }];
            let c0 = p0[0] * nx + p0[1] * ny;
            let c1 = p1[0] * nx + p1[1] * ny;
            let clo = c0.min(c1);
            let chi = c0.max(c1);
            let k_lo = ceil_f64((clo - start_c) / spacing_mm).max(0.0) as usize;
            let k_hi = {
                let t = ((chi - start_c) / spacing_mm) as i64;
                let f = if (chi - start_c) / spacing_mm < 0.0
                    && (t as f64) != (chi - start_c) / spacing_mm
                {
                    t - 1
                } else {
                    t
                };
                (f.min(n_scan as i64 - 1)).max(0) as usize
            };
            for k in k_lo..=k_hi {
                edge_bands[k].push(i);
            }
        }

        while c < max_c {
            // Find all intersections of line (x*nx + y*ny = c) with polygon edges
            let mut s_hits = Vec::new();

            for &i in &edge_bands[line_idx.min(n_scan - 1)] {
                let p0 = contour.vertices[i];
                let p1 = contour.vertices[if i + 1 == n_verts { 0 } else { i + 1 }];

                let c0 = p0[0] * nx + p0[1] * ny;
                let c1 = p1[0] * nx + p1[1] * ny;

                let denom = c1 - c0;
                if denom.abs() > 1e-9 {
                    let t = (c - c0) / denom;
                    if (0.0..=1.0).contains(&t) {
                        let ix = p0[0] + t * (p1[0] - p0[0]);
                        let iy = p0[1] + t * (p1[1] - p0[1]);
                        let s = ix * ux + iy * uy;
                        s_hits.push(s);
                    }
                }
            }

            s_hits.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
            // CLAIM-317 baremetal: sort-first dedup. Coincident-vertex hits
            // arrive adjacent after the sort, so one adjacent pass removes
            // them in O(k) instead of the O(k²) pre-sort `any`-scan. Same
            // sorted unique list feeds `as_chunks::<2>` below (dedup set
            // pinned by `dedup_fold_mem` in lean/SlicerInfill.lean).
            {
                let mut w = 0usize;
                for r in 0..s_hits.len() {
                    if w == 0 || (s_hits[r] - s_hits[w - 1]).abs() >= 1e-4 {
                        s_hits[w] = s_hits[r];
                        w += 1;
                    }
                }
                s_hits.truncate(w);
            }

            // Form base intervals from outer boundary
            let mut intervals = Vec::new();
            for pair in s_hits.as_chunks::<2>().0 {
                let s0 = pair[0];
                let s1 = pair[1];
                if s1 - s0 > 0.05 {
                    let mid_s = 0.5 * (s0 + s1);
                    let mid_x = c * nx + mid_s * ux;
                    let mid_y = c * ny + mid_s * uy;
                    if pip([mid_x, mid_y], contour) {
                        intervals.push((s0, s1));
                    }
                }
            }

            // LEAN: precomputed hole bboxes; a point outside a hole's bbox is
            // necessarily outside that hole, so the O(verts) point-in-polygon runs
            // only on bbox hits — identical decisions, byte-identical output.
            let hole_boxes: Vec<Option<[f64; 4]>> = holes
                .iter()
                .map(crate::polygon_clipper::contour_bbox_mm)
                .collect();
            let inside_any_hole = |pt: [f64; 2]| -> bool {
                holes.iter().zip(hole_boxes.iter()).any(|(h, b)| {
                    b.is_none_or(|[x0, y0, x1, y1]| {
                        pt[0] >= x0 && pt[0] <= x1 && pt[1] >= y0 && pt[1] <= y1
                    }) && pip(pt, h)
                })
            };
            // Subtract all inner holes from the intervals
            if !holes.is_empty() && !intervals.is_empty() {
                for hole in holes {
                    let h_verts = hole.vertices.len();
                    if h_verts < 3 {
                        continue;
                    }
                    let mut hole_s_hits = Vec::new();
                    for i in 0..h_verts {
                        let hp0 = hole.vertices[i];
                        let hp1 = hole.vertices[if i + 1 == h_verts { 0 } else { i + 1 }];
                        let hc0 = hp0[0] * nx + hp0[1] * ny;
                        let hc1 = hp1[0] * nx + hp1[1] * ny;
                        let hdenom = hc1 - hc0;
                        if hdenom.abs() > 1e-9 {
                            let ht = (c - hc0) / hdenom;
                            if (0.0..=1.0).contains(&ht) {
                                let hix = hp0[0] + ht * (hp1[0] - hp0[0]);
                                let hiy = hp0[1] + ht * (hp1[1] - hp0[1]);
                                let hs = hix * ux + hiy * uy;
                                hole_s_hits.push(hs);
                            }
                        }
                    }
                    hole_s_hits
                        .sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
                    // CLAIM-317 baremetal: same sort-first dedup as `s_hits`
                    // above — adjacent pass, same sorted unique list.
                    {
                        let mut w = 0usize;
                        for r in 0..hole_s_hits.len() {
                            if w == 0 || (hole_s_hits[r] - hole_s_hits[w - 1]).abs() >= 1e-4 {
                                hole_s_hits[w] = hole_s_hits[r];
                                w += 1;
                            }
                        }
                        hole_s_hits.truncate(w);
                    }

                    let mut next_intervals = Vec::new();
                    for &(int_s0, int_s1) in &intervals {
                        // Subtract hole chords from [int_s0, int_s1]
                        let mut current_sub = alloc::vec![(int_s0, int_s1)];
                        for h_pair in hole_s_hits.as_chunks::<2>().0 {
                            let hs0 = h_pair[0];
                            let hs1 = h_pair[1];
                            let mut split = Vec::new();
                            for &(cs0, cs1) in &current_sub {
                                if hs1 <= cs0 || hs0 >= cs1 {
                                    // Disjoint
                                    split.push((cs0, cs1));
                                } else {
                                    // Overlaps hole
                                    if hs0 > cs0 + 0.05 {
                                        split.push((cs0, hs0));
                                    }
                                    if hs1 < cs1 - 0.05 {
                                        split.push((hs1, cs1));
                                    }
                                }
                            }
                            current_sub = split;
                        }
                        next_intervals.extend(current_sub);
                    }
                    intervals = next_intervals;
                }
            }

            let mut line_segs = Vec::new();
            for (s0, s1) in intervals {
                let mut chord = s1 - s0;
                if chord > 0.05 {
                    let pt_at = |s: f64| [c * nx + s * ux, c * ny + s * uy];
                    let mid_s = 0.5 * (s0 + s1);
                    let mid_x = c * nx + mid_s * ux;
                    let mid_y = c * ny + mid_s * uy;

                    let in_hole = inside_any_hole([mid_x, mid_y]);
                    if !in_hole {
                        // Hole chords are paired per scanline; a grazing crossing can pair
                        // wrongly and leave a sliver whose endpoint dips into a void. Trim
                        // each end back to the hole boundary so no bead prints inside the
                        // engraving.
                        let mut lo = s0;
                        let mut hi = s1;
                        if inside_any_hole(pt_at(lo)) {
                            let (mut inside_s, mut outside_s) = (lo, 0.5 * (lo + hi));
                            for _ in 0..24 {
                                let probe = 0.5 * (inside_s + outside_s);
                                if inside_any_hole(pt_at(probe)) {
                                    inside_s = probe;
                                } else {
                                    outside_s = probe;
                                }
                            }
                            lo = outside_s;
                        }
                        if inside_any_hole(pt_at(hi)) {
                            let (mut inside_s, mut outside_s) = (hi, 0.5 * (lo + hi));
                            for _ in 0..24 {
                                let probe = 0.5 * (inside_s + outside_s);
                                if inside_any_hole(pt_at(probe)) {
                                    inside_s = probe;
                                } else {
                                    outside_s = probe;
                                }
                            }
                            hi = outside_s;
                        }
                        // Veto-safe hole margin: a hole-abutting end sits exactly on
                        // the void boundary, but the downstream generating pass first
                        // anchors every open skin bead outward by `overlap_mm`
                        // (Infill::Sparse width x ANCHOR_OVERLAP_FRACTION = 0.38,
                        // `infill_anchoring.rs`) and then drops the WHOLE bead when
                        // any endpoint/midpoint lands deeper than
                        // GENERATING_PASS_CLEARANCE_MM (0.05 mm, `pipeline.rs`
                        // `bead_inside_solid`) inside a void. The anchor therefore
                        // pushes every hole-trimmed tip back into the engraving and
                        // the veto deletes the entire line — on a hole-dense plane
                        // (benchy layer 0 stern text) bottom skin collapses to
                        // specks. Pull each hole-abutting end back by M so the
                        // anchored tip still lands in solid:
                        //   M = 0.75 x width_mm  >=  max anchor overshoot
                        //       (infill width 1.2 x inner_w x 0.38 = 0.46 x width;
                        //       measured overlap_mm = 0.38 x effective
                        //       Infill::Sparse width) + veto clearance 0.05 mm,
                        //   M - min overshoot (0.31 x width) = 0.44 x width, so the
                        //       tip stays inside the hole-wall extrusion (one wall
                        //       width, `pipeline.rs` hole-wall outset path) and keeps
                        //       bonding to the wall instead of printing in air.
                        // Detection probes 0.01 mm past the end: every segment end
                        // produced above sits either on a hole edge (probe lands in
                        // the void) or on the outer boundary (probe lands outside
                        // the part, never in a hole), so outer-wall ends are spared
                        // and keep their full anchor overlap into the walls. The
                        // 0.01 mm probe clears the 1e-4 edge-dedup noise above yet
                        // stays far from any interior hole across concave
                        // re-entries; sub-probe void slivers are simply bridged by
                        // the anchor and pass the veto in solid.
                        // CLAIM-924: skip the pull-back when it would eat the
                        // chord it protects. Pulling back each abutting end by
                        // M = 0.75 x width leaves span - n_abut x M; with a
                        // sub-width solid span between close holes (benchy L0
                        // "3|D" inter-glyph walls ~0.6 mm at 0.42 width) the
                        // remainder still fails the `width_mm * 1.5` min-chord
                        // below, so the pull-back ERASES the chord instead of
                        // protecting it. Fall back to the exact hole-trimmed
                        // ends when the post-pull-back remainder would not
                        // survive min-chord: the downstream anchor extends each
                        // tip by <= 0.5 x chord, and `bead_inside_solid`
                        // probes endpoints + midpoint, so a sub-width chord
                        // anchored symmetrically into both hole walls still
                        // passes (its tips land in wall extrusion, not void).
                        if !holes.is_empty() {
                            let hole_margin_mm = width_mm * 0.75;
                            let end_abuts_hole = |s: f64| {
                                let p = pt_at(s);
                                inside_any_hole([p[0], p[1]])
                            };
                            let lo_abuts = end_abuts_hole(lo - 0.01);
                            let hi_abuts = end_abuts_hole(hi + 0.01);
                            let min_chord_mm = width_mm * 1.5;
                            let n_abut =
                                (lo_abuts as usize + hi_abuts as usize) as f64;
                            if hi - lo - n_abut * hole_margin_mm > min_chord_mm {
                                if lo_abuts {
                                    lo += hole_margin_mm;
                                }
                                if hi_abuts {
                                    hi -= hole_margin_mm;
                                }
                            }
                        }
                        chord = hi - lo;
                        let min_chord_mm = if holes.is_empty() {
                            0.05
                        } else {
                            // (CLAIM-924: `min_chord_mm` is declared here for
                            // the pull-back guard above; same value.)
                            width_mm * 1.5
                        };
                        if chord > min_chord_mm {
                            line_segs.push((lo, hi));
                        }
                    }
                }
            }
            if !line_segs.is_empty() {
                scanlines_data.push((c, line_idx, line_segs));
            }

            c += spacing_mm;
            line_idx += 1;
        }

        if scanlines_data.is_empty() {
            return Vec::new();
        }

        // --- Strictly Monotonic Branch & Backtrack Ordering ---
        // Prevents wall hopping and premature diagonal crossings.
        // Builds an adjacency graph connecting overlapping intervals across adjacent scanlines.
        struct SegmentNode {
            l_idx: usize,
            c: f64,
            s0: f64,
            s1: f64,
        }

        let mut all_segments: Vec<SegmentNode> = Vec::new();
        let mut line_seg_indices: Vec<Vec<usize>> = Vec::new();

        for (l_idx, &(c_val, _, ref segs)) in scanlines_data.iter().enumerate() {
            let mut node_ids = Vec::with_capacity(segs.len());
            for &(s0, s1) in segs {
                let id = all_segments.len();
                all_segments.push(SegmentNode {
                    l_idx,
                    c: c_val,
                    s0,
                    s1,
                });
                node_ids.push(id);
            }
            line_seg_indices.push(node_ids);
        }

        let total_nodes = all_segments.len();
        let mut adj: Vec<Vec<usize>> = alloc::vec![Vec::new(); total_nodes];

        for u in 0..total_nodes {
            let l_curr = all_segments[u].l_idx;
            if l_curr + 1 < line_seg_indices.len() {
                let s0_u = all_segments[u].s0;
                let s1_u = all_segments[u].s1;
                for &v in &line_seg_indices[l_curr + 1] {
                    let s0_v = all_segments[v].s0;
                    let s1_v = all_segments[v].s1;
                    // Connect adjacent scanline segments if their chord intervals overlap or touch
                    let overlap = (s1_u.min(s1_v) - s0_u.max(s0_v)) + 0.60;
                    if overlap > 0.0 {
                        adj[u].push(v);
                    }
                }
            }
        }

        // Traverse greedily to the farthest reachable scanline in the current contiguous branch,
        // pushing alternative branches onto a backtrack stack to be resumed in LIFO order.
        let mut visited = alloc::vec![false; total_nodes];
        let mut ordered_nodes = Vec::with_capacity(total_nodes);
        let mut stack: Vec<usize> = Vec::new();

        for start_id in 0..total_nodes {
            if !visited[start_id] {
                visited[start_id] = true;
                ordered_nodes.push(start_id);

                let mut curr = start_id;
                loop {
                    // Collect unvisited candidates in the next adjacent scanline
                    let mut candidates = Vec::new();
                    for &nxt in &adj[curr] {
                        if !visited[nxt] {
                            let ov = (all_segments[curr].s1.min(all_segments[nxt].s1)
                                - all_segments[curr].s0.max(all_segments[nxt].s0))
                            .max(0.0);
                            candidates.push((ov, nxt));
                        }
                    }

                    if candidates.is_empty() {
                        // Dead end reached on current contiguous branch: backtrack to last unfinished split
                        if let Some(next_branch) = stack.pop() {
                            if !visited[next_branch] {
                                visited[next_branch] = true;
                                ordered_nodes.push(next_branch);
                                curr = next_branch;
                                continue;
                            }
                        }
                        break;
                    }

                    // Sort candidates by overlap descending (best continuation first)
                    candidates.sort_by(|a, b| {
                        b.0.partial_cmp(&a.0).unwrap_or(core::cmp::Ordering::Equal)
                    });

                    let best_next = candidates[0].1;
                    // Push alternative branches to backtrack stack
                    for &(_, alt_node) in candidates.iter().skip(1).rev() {
                        stack.push(alt_node);
                    }

                    visited[best_next] = true;
                    ordered_nodes.push(best_next);
                    curr = best_next;
                }
            }
        }

        // Emit final extrusion beads. Each line is entered from whichever end is nearest to
        // where the nozzle just finished: inside a continuing run that is the same side
        // (natural serpentine, so the new line starts beside the freshest, still-molten end of
        // the previous line), and when a new branch resumes it is the closest end instead of
        // blindly the low-`s` end. `unidirectional` forces a fixed sweep direction.
        let mut last_end: Option<[f64; 2]> = None;

        for &node_id in &ordered_nodes {
            let seg = &all_segments[node_id];

            let p_start = [seg.c * nx + seg.s0 * ux, seg.c * ny + seg.s0 * uy];
            let p_end = [seg.c * nx + seg.s1 * ux, seg.c * ny + seg.s1 * uy];

            let reverse = match (unidirectional, last_end) {
                (false, Some(le)) => {
                    let sq = |a: [f64; 2]| {
                        (a[0] - le[0]) * (a[0] - le[0]) + (a[1] - le[1]) * (a[1] - le[1])
                    };
                    let ds = sq(p_start);
                    let de = sq(p_end);
                    de < ds
                }
                _ => false,
            };
            let (v_from, v_to) = if reverse {
                (p_end, p_start)
            } else {
                (p_start, p_end)
            };
            last_end = Some(v_to);

            beads.push(ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: v_from[0],
                        y: v_from[1],
                        z: z_mm,
                        width_mm,
                        height_mm: layer_height_mm,
                    },
                    BeadVertex {
                        x: v_to[0],
                        y: v_to[1],
                        z: z_mm,
                        width_mm,
                        height_mm: layer_height_mm,
                    },
                ].into(),
                is_closed_loop: false,
                role_tag,
            });
        }

        beads
    }

    /// CLAIM-924: sub-width solid spans between close holes must survive
    /// the hole margin + min-chord filters. Two 4 mm square voids 1.5 mm apart
    /// (expanded +0.378 mm per side, as `pipeline.rs` does for bottom skin)
    /// leave a 0.74 mm solid span; the old unconditional 0.75 x width
    /// pull-back on both ends (0.63 mm total) plus the `width_mm * 1.5`
    /// min-chord dropped every scanline crossing it. The pull-back now
    /// applies only when the post-pull-back remainder still passes
    /// min-chord, so the span emits skin beads. A 0.9 mm gap (0.14 mm
    /// expanded span) still emits nothing — the floor is min-chord, not zero.
    #[test]
    fn test_close_holes_narrow_span_survives_margin_and_min_chord() {
        let outer = poly(&[
            [50.0, 50.0],
            [110.0, 50.0],
            [110.0, 80.0],
            [50.0, 80.0],
        ]);
        let expand = |h: PolygonContour2D| {
            crate::polygon_clipper::offset_polygon_contour(&h, 0.378, 2.5).unwrap()
        };
        let narrow_h1 = expand(poly(&[
            [70.0, 60.0],
            [74.0, 60.0],
            [74.0, 70.0],
            [70.0, 70.0],
        ]));
        let narrow_h2 = expand(poly(&[
            [75.5, 60.0],
            [79.5, 60.0],
            [79.5, 70.0],
            [75.5, 70.0],
        ]));
        let spec = ScanlineSpec {
            angle_rad: core::f64::consts::FRAC_PI_4,
            spacing_mm: 0.42,
            phase_mm: 0.0,
            z_mm: 0.23,
            layer_height_mm: 0.228,
            width_mm: 0.42,
            role_tag: "Skin::SolidBottom",
            unidirectional: false,
        };
        let narrow = MultiPatternInfillGenerator::generate_parallel_scanlines_with_holes(
            &outer,
            &[narrow_h1, narrow_h2],
            spec,
        );
        // Strip probes between the expanded holes: x = 74.5 is mid-gap
        // (expanded edges at 74.378 / 75.122); every probe row must lie
        // within half a line width of a skin bead.
        let mut uncovered = 0usize;
        let mut total = 0usize;
        let mut y = 61.0;
        while y < 69.0 {
            total += 1;
            if !covers_point(&narrow, 74.8, y, 0.21) {
                uncovered += 1;
            }
            y += 0.4;
        }
        assert!(total > 0 && uncovered == 0,
            "narrow inter-hole span must be covered: {uncovered}/{total} probes bare");

        // Control: 0.9 mm void gap -> 0.14 mm expanded span < min-chord:
        // still nothing (the floor holds, no void fill).
        let wide_h1 = expand(poly(&[
            [70.0, 60.0],
            [74.0, 60.0],
            [74.0, 70.0],
            [70.0, 70.0],
        ]));
        let wide_h2 = expand(poly(&[
            [74.9, 60.0],
            [78.9, 60.0],
            [78.9, 70.0],
            [74.9, 70.0],
        ]));
        let wide = MultiPatternInfillGenerator::generate_parallel_scanlines_with_holes(
            &outer,
            &[wide_h1, wide_h2],
            spec,
        );
        let midx = 74.45; // mid of the 74.0..74.9 void gap
        let mut crossed = 0usize;
        for b in &wide {
            let pts: alloc::vec::Vec<[f64; 2]> =
                b.vertices.iter().map(|v| [v.x, v.y]).collect();
            for w in pts.windows(2) {
                let (ax, ay) = (w[0][0], w[0][1]);
                let (bx, by) = (w[1][0], w[1][1]);
                if (ax - midx) * (bx - midx) <= 0.0 {
                    let t = if (bx - ax).abs() < 1e-12 {
                        0.0
                    } else {
                        (midx - ax) / (bx - ax)
                    };
                    let yy = ay + t * (by - ay);
                    if yy > 60.0 && yy < 70.0 {
                        crossed += 1;
                        break;
                    }
                }
            }
        }
        assert_eq!(crossed, 0,
            "sub-min-chord span must stay empty: {crossed} beads cross x={midx}");
    }

    fn covers_point(
        beads: &[ExtrusionBeadComponent],
        px: f64,
        py: f64,
        half_width: f64,
    ) -> bool {
        for b in beads {
            let pts: alloc::vec::Vec<[f64; 2]> =
                b.vertices.iter().map(|v| [v.x, v.y]).collect();
            for w in pts.windows(2) {
                let (ax, ay) = (w[0][0], w[0][1]);
                let (bx, by) = (w[1][0], w[1][1]);
                let dx = bx - ax;
                let dy = by - ay;
                let l2 = dx * dx + dy * dy;
                let t = if l2 < 1e-12 {
                    0.0
                } else {
                    ((px - ax) * dx + (py - ay) * dy) / l2
                };
                let t = t.clamp(0.0, 1.0);
                let d = ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt();
                if d <= half_width {
                    return true;
                }
            }
        }
        false
    }

    /// CLAIM-328: banded hole scanline edges + banded parity must reproduce
    /// the full-scan reference byte-for-byte (beads are `PartialEq` on exact
    /// f64 vertices) across angles, spacings, phases, holes inside the
    /// contour, and holes poking outside the contour's normal range.
    #[test]
    fn test_scanlines_with_holes_banded_matches_full_scan() {
        let outer = poly(&[[0.0, 0.0], [12.0, 0.0], [12.0, 9.0], [0.0, 9.0]]);
        let h1 = poly(&[[2.0, 2.0], [2.0, 4.0], [5.0, 4.0], [5.0, 2.0]]);
        let h2 = poly(&[[7.0, 5.0], [10.5, 5.0], [9.0, 7.5]]);
        // Pokes past the outer contour's max c at 45 deg: exercises the
        // clamped k-range in the per-hole scanline bands.
        let h3 = poly(&[[11.0, 8.0], [11.0, 12.0], [15.0, 12.0], [15.0, 8.0]]);
        let tiny = poly(&[[1.0, 1.0], [1.5, 1.5]]); // n < 3 hole: skipped
        for (holes, tag) in [
            (alloc::vec![h1.clone(), h2.clone()], "two-holes"),
            (
                alloc::vec![h1.clone(), h2.clone(), h3.clone()],
                "poking-hole",
            ),
            (alloc::vec![tiny.clone()], "tiny-hole"),
            (alloc::vec![], "no-holes"),
        ] {
            for angle in [
                core::f64::consts::FRAC_PI_4,
                -core::f64::consts::FRAC_PI_4,
                0.3,
                1.1,
                0.0,
            ] {
                for spacing in [0.4f64, 0.83, 1.7] {
                    let spec = ScanlineSpec {
                        angle_rad: angle,
                        spacing_mm: spacing,
                        phase_mm: 0.07,
                        z_mm: 0.2,
                        layer_height_mm: 0.2,
                        width_mm: spacing,
                        role_tag: "Skin::Test",
                        unidirectional: false,
                    };
                    let got = MultiPatternInfillGenerator::generate_parallel_scanlines_with_holes(
                        &outer, &holes, spec,
                    );
                    let want = ref_scanlines_with_holes(&outer, &holes, spec);
                    assert_eq!(got, want, "holes={tag} angle={angle} spacing={spacing}");
                }
            }
        }
    }

    #[test]
    fn test_scan_parity_index_contains_any_and_boxed_equivalence() {
        let outer = poly(&[[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]]);
        // Overlapping bboxes: h1 and h2 share bbox [2..10, 2..10] diagonally
        let h1 = poly(&[[2.0, 2.0], [6.0, 2.0], [2.0, 6.0]]);
        let h2 = poly(&[[4.0, 4.0], [10.0, 4.0], [10.0, 10.0], [4.0, 10.0]]);
        // Nested counter inside h2
        let counter = poly(&[[5.0, 5.0], [8.0, 5.0], [8.0, 8.0], [5.0, 8.0]]);
        // Degenerate n < 3 contours interleaved
        let empty = poly(&[]);
        let single = poly(&[[1.0, 1.0]]);
        let pair = poly(&[[1.0, 1.0], [15.0, 15.0]]);
        let all = [&outer, &empty, &h1, &single, &h2, &pair, &counter];
        let idx = ScanParityIndex::build(&all);
        let boxes: Vec<Option<[f64; 4]>> = all
            .iter()
            .map(|c| crate::polygon_clipper::contour_bbox_mm(c))
            .collect();

        let mut rng = 0xDEAD_BEEF_CAFE_1234u64;
        let mut next = || {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (rng >> 11) as f64 / (1u64 << 53) as f64
        };

        let mut pts = alloc::vec![
            [0.0, 0.0],
            [20.0, 20.0],
            [3.0, 3.0],
            [5.0, 5.0],
            [6.5, 6.5],
            [9.0, 9.0],
            [15.0, 15.0],
            [-5.0, 10.0],
            [25.0, 25.0],
        ];
        for _ in 0..5000 {
            pts.push([-2.0 + next() * 24.0, -2.0 + next() * 24.0]);
        }

        for from in [0usize, 1, 2, 4, 6, 10] {
            for &[px, py] in &pts {
                let ref_unboxed = all[from.min(all.len())..]
                    .iter()
                    .any(|c| point_in_polygon_vertices(px, py, &c.vertices));
                assert_eq!(
                    idx.contains_any_from(from, px, py),
                    ref_unboxed,
                    "unboxed from={from} p=({px},{py})"
                );

                let ref_boxed = all[from.min(all.len())..]
                    .iter()
                    .zip(boxes[from.min(all.len())..].iter())
                    .any(|(c, b)| {
                        b.is_none_or(|[x0, y0, x1, y1]| {
                            px >= x0 && px <= x1 && py >= y0 && py <= y1
                        }) && point_in_polygon_vertices(px, py, &c.vertices)
                    });
                assert_eq!(
                    idx.contains_any_boxed_from(from, px, py),
                    ref_boxed,
                    "boxed from={from} p=({px},{py})"
                );
            }
        }

        // Empty ScanParityIndex returns false for all queries
        let empty_idx = ScanParityIndex::build(&[&empty, &pair]);
        assert!(!empty_idx.contains_any_from(0, 5.0, 5.0));
        assert!(!empty_idx.contains_any_boxed_from(0, 5.0, 5.0));
    }

    /// Pre-M4 `BTreeMap`-chained Schwarz diamond reference for bit-exact equivalence.
    fn ref_schwarz_diamond_btreemap(
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
        spacing_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        use alloc::collections::BTreeMap;
        if contour.vertices.len() < 3 {
            return Vec::new();
        }
        let (mut min_x, mut max_x) = (f64::MAX, f64::MIN);
        let (mut min_y, mut max_y) = (f64::MAX, f64::MIN);
        for p in &contour.vertices {
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
        if max_x <= min_x || max_y <= min_y {
            return Vec::new();
        }
        let step = (spacing_mm * 0.25).clamp(0.5, 2.0);
        let nx = (ceil_f64((max_x - min_x) / step) as usize + 1).clamp(2, 250);
        let ny = (ceil_f64((max_y - min_y) / step) as usize + 1).clamp(2, 250);
        let k = core::f64::consts::TAU / spacing_mm;
        let cz = cos_f32((k * z_mm) as f32);
        let sz = sin_f32((k * z_mm) as f32);
        let col_c: Vec<f32> = (0..nx)
            .map(|i| cos_f32((k * (min_x + (i as f64) * step)) as f32))
            .collect();
        let col_s: Vec<f32> = (0..nx)
            .map(|i| sin_f32((k * (min_x + (i as f64) * step)) as f32))
            .collect();
        let row_c: Vec<f32> = (0..ny)
            .map(|j| cos_f32((k * (min_y + (j as f64) * step)) as f32))
            .collect();
        let row_s: Vec<f32> = (0..ny)
            .map(|j| sin_f32((k * (min_y + (j as f64) * step)) as f32))
            .collect();
        let mut grid = Vec::with_capacity(nx * ny);
        for j in 0..ny {
            for i in 0..nx {
                grid.push((col_c[i] * row_c[j] * cz - col_s[i] * row_s[j] * sz) as f64);
            }
        }
        let get_val = |gr: &[f64], i: usize, j: usize| gr[j * nx + i];
        let interp = |pa: [f64; 2], pb: [f64; 2], va: f64, vb: f64| -> [f64; 2] {
            let diff = vb - va;
            let t = if diff.abs() < 1e-12 {
                0.5
            } else {
                (-va / diff).clamp(0.0, 1.0)
            };
            [pa[0] + t * (pb[0] - pa[0]), pa[1] + t * (pb[1] - pa[1])]
        };
        struct LineSeg {
            p0: [f64; 2],
            p1: [f64; 2],
        }
        let mut segments: Vec<LineSeg> = Vec::new();
        for j in 0..(ny - 1) {
            let y0 = min_y + (j as f64) * step;
            let y1 = y0 + step;
            for i in 0..(nx - 1) {
                let x0 = min_x + (i as f64) * step;
                let x1 = x0 + step;
                let (c0, c1, c2, c3) = ([x0, y0], [x1, y0], [x1, y1], [x0, y1]);
                let (v0, v1, v2, v3) = (
                    get_val(&grid, i, j),
                    get_val(&grid, i + 1, j),
                    get_val(&grid, i + 1, j + 1),
                    get_val(&grid, i, j + 1),
                );
                let mut case_idx = 0;
                if v0 >= 0.0 { case_idx |= 1; }
                if v1 >= 0.0 { case_idx |= 2; }
                if v2 >= 0.0 { case_idx |= 4; }
                if v3 >= 0.0 { case_idx |= 8; }
                if case_idx == 0 || case_idx == 15 {
                    continue;
                }
                let e0 = interp(c0, c1, v0, v1);
                let e1 = interp(c1, c2, v1, v2);
                let e2 = interp(c3, c2, v3, v2);
                let e3 = interp(c0, c3, v0, v3);
                match case_idx {
                    1 | 14 => segments.push(LineSeg { p0: e3, p1: e0 }),
                    2 | 13 => segments.push(LineSeg { p0: e0, p1: e1 }),
                    3 | 12 => segments.push(LineSeg { p0: e3, p1: e1 }),
                    4 | 11 => segments.push(LineSeg { p0: e1, p1: e2 }),
                    5 => {
                        if 0.25 * (v0 + v1 + v2 + v3) >= 0.0 {
                            segments.push(LineSeg { p0: e3, p1: e2 });
                            segments.push(LineSeg { p0: e0, p1: e1 });
                        } else {
                            segments.push(LineSeg { p0: e3, p1: e0 });
                            segments.push(LineSeg { p0: e1, p1: e2 });
                        }
                    }
                    6 | 9 => segments.push(LineSeg { p0: e0, p1: e2 }),
                    7 | 8 => segments.push(LineSeg { p0: e3, p1: e2 }),
                    10 => {
                        if 0.25 * (v0 + v1 + v2 + v3) >= 0.0 {
                            segments.push(LineSeg { p0: e3, p1: e0 });
                            segments.push(LineSeg { p0: e1, p1: e2 });
                        } else {
                            segments.push(LineSeg { p0: e0, p1: e1 });
                            segments.push(LineSeg { p0: e2, p1: e3 });
                        }
                    }
                    _ => {}
                }
            }
        }
        segments.retain(|seg| {
            let mid = [0.5 * (seg.p0[0] + seg.p1[0]), 0.5 * (seg.p0[1] + seg.p1[1])];
            point_in_polygon_vertices(mid[0], mid[1], &contour.vertices)
        });
        if segments.is_empty() {
            return Vec::new();
        }
        let tol_sq = (step * 0.4) * (step * 0.4);
        let dist_sq = |a: [f64; 2], b: [f64; 2]| -> f64 {
            let dx = a[0] - b[0];
            let dy = a[1] - b[1];
            dx * dx + dy * dy
        };
        let fl = |x: f64| -> i64 {
            let t = x as i64;
            if x < 0.0 && (t as f64) != x {
                t.saturating_sub(1)
            } else {
                t
            }
        };
        let quant = |p: [f64; 2]| -> (i64, i64) { (fl(p[0] / step), fl(p[1] / step)) };
        let mut buckets: BTreeMap<(i64, i64), Vec<(usize, bool)>> = BTreeMap::new();
        for (j, seg) in segments.iter().enumerate() {
            buckets.entry(quant(seg.p0)).or_default().push((j, true));
            buckets.entry(quant(seg.p1)).or_default().push((j, false));
        }
        let mut used = vec![false; segments.len()];
        let mut beads = Vec::new();
        for i in 0..segments.len() {
            if used[i] {
                continue;
            }
            used[i] = true;
            let mut poly_pts = vec![segments[i].p0, segments[i].p1];
            let mut extended = true;
            while extended {
                extended = false;
                let Some(&last) = poly_pts.last() else { break; };
                let (cx, cy) = quant(last);
                let mut best: Option<(usize, bool)> = None;
                for dx in -1..=1i64 {
                    for dy in -1..=1i64 {
                        if let Some(list) = buckets.get(&(cx + dx, cy + dy)) {
                            for &(j, is_p0) in list {
                                if used[j] {
                                    continue;
                                }
                                let ep = if is_p0 { segments[j].p0 } else { segments[j].p1 };
                                if dist_sq(last, ep) <= tol_sq
                                    && best.map_or(true, |(bi, _)| j < bi)
                                {
                                    best = Some((j, is_p0));
                                }
                            }
                        }
                    }
                }
                if let Some((j, _)) = best {
                    used[j] = true;
                    if dist_sq(last, segments[j].p0) <= tol_sq {
                        poly_pts.push(segments[j].p1);
                    } else {
                        poly_pts.push(segments[j].p0);
                    }
                    extended = true;
                }
            }
            if poly_pts.len() >= 2 {
                beads.push(ExtrusionBeadComponent {
                    vertices: poly_pts
                        .into_iter()
                        .map(|p| BeadVertex {
                            x: p[0],
                            y: p[1],
                            z: z_mm,
                            width_mm,
                            height_mm: layer_height_mm,
                        })
                        .collect(),
                    is_closed_loop: false,
                    role_tag: "Infill::SchwarzDiamond",
                });
            }
        }
        beads
    }

    #[test]
    fn test_schwarz_diamond_infill_deterministic_and_timed() {
        extern crate std;
        let square = poly(&[[0.0, 0.0], [40.0, 0.0], [40.0, 40.0], [0.0, 40.0]]);
        let l_shape = poly(&[
            [0.0, 0.0],
            [30.0, 0.0],
            [30.0, 15.0],
            [15.0, 15.0],
            [15.0, 30.0],
            [0.0, 30.0],
        ]);
        let t0 = std::time::Instant::now();
        let beads = MultiPatternInfillGenerator::generate_schwarz_diamond_infill(
            &square, 1.2, 0.2, 0.42, 4.0,
        );
        let elapsed_us = t0.elapsed().as_micros();
        assert!(!beads.is_empty());
        let ref_beads = ref_schwarz_diamond_btreemap(&square, 1.2, 0.2, 0.42, 4.0);
        assert_eq!(
            beads, ref_beads,
            "FlatCellGrid Schwarz diamond must match BTreeMap reference bit-for-bit"
        );
        let l_beads = MultiPatternInfillGenerator::generate_schwarz_diamond_infill(
            &l_shape, 2.1, 0.2, 0.42, 3.2,
        );
        let l_ref = ref_schwarz_diamond_btreemap(&l_shape, 2.1, 0.2, 0.42, 3.2);
        assert_eq!(l_beads, l_ref, "L-shape Schwarz diamond must match BTreeMap reference");
        assert!(beads.iter().all(|b| b.role_tag == "Infill::SchwarzDiamond"));

        // Boundary check: extreme negative and NaN coordinates must not underflow/panic in debug mode
        assert_eq!(floor_to_isize(-1e20), isize::MIN);
        assert_eq!(floor_to_isize(isize::MIN as f64), isize::MIN);
        let _ = floor_to_isize(f64::NAN);

        // Timing check for ScanParityIndex zero-alloc queries
        let hole = poly(&[[10.0, 10.0], [30.0, 10.0], [30.0, 30.0], [10.0, 30.0]]);
        let parity = ScanParityIndex::build(&[&square, &hole]);
        assert!(!parity.contains_any_from(0, -1e20, -1e20));
        assert!(!parity.contains_any_from(0, f64::NAN, f64::NAN));
        assert!(!parity.contains_any_boxed_from(0, -1e20, f64::NAN));

        let t1 = std::time::Instant::now();
        let mut hits = 0usize;
        for i in 0..10_000 {
            let x = (i % 100) as f64 * 0.4;
            let y = (i / 100) as f64 * 0.4;
            if parity.contains_any_from(1, x, y) {
                hits += 1;
            }
        }
        let parity_us = t1.elapsed().as_micros();
        assert!(hits > 0);
        std::println!(
            "[m4-bench] schwarz_diamond={}us ({} beads), scan_parity_10k={}us (hits={})",
            elapsed_us,
            beads.len(),
            parity_us,
            hits
        );
    }

    #[test]
    fn test_schwarz_diamond_negative_quadrants_and_scan_parity_nan_bbox_ordering() {
        // Negative + (0, 0) + positive quadrant contours (exercises small cap=16 and larger grids)
        for &half in &[1.5f64, 10.0f64] {
            let centered = poly(&[[-half, -half], [half, -half], [half, half], [-half, half]]);
            for &z in &[0.2f64, 1.2] {
                let got = MultiPatternInfillGenerator::generate_schwarz_diamond_infill(
                    &centered, z, 0.2, 0.42, 4.0,
                );
                let want = ref_schwarz_diamond_btreemap(&centered, z, 0.2, 0.42, 4.0);
                assert_eq!(got, want, "centered half={half} z={z}");
            }
        }

        // ScanParityIndex: NaN/Inf queries and bbox-rejected contour ordering around odd-parity contours
        let outer = poly(&[[0.0, 0.0], [30.0, 0.0], [30.0, 30.0], [0.0, 30.0]]);
        let odd_c1 = poly(&[[2.0, 2.0], [12.0, 2.0], [12.0, 12.0], [2.0, 12.0]]);
        // Disjoint contour whose Y-span overlaps odd_c1, but X-bbox [20..28] rejects (5, 5)
        let bbox_reject_c2 = poly(&[[20.0, 2.0], [28.0, 2.0], [28.0, 12.0], [20.0, 12.0]]);
        // Final contour whose X-bbox also rejects (5, 5)
        let bbox_reject_c3 = poly(&[[22.0, 4.0], [26.0, 4.0], [26.0, 10.0], [22.0, 10.0]]);
        let contours = [&outer, &odd_c1, &bbox_reject_c2, &bbox_reject_c3];
        let boxes: Vec<Option<[f64; 4]>> = contours
            .iter()
            .map(|c| crate::polygon_clipper::contour_bbox_mm(c))
            .collect();
        let idx = ScanParityIndex::build(&contours);

        for &[px, py] in &[
            [f64::NAN, 5.0],
            [5.0, f64::NAN],
            [f64::NAN, f64::NAN],
            [f64::INFINITY, 5.0],
            [5.0, f64::NEG_INFINITY],
        ] {
            assert!(!idx.parity_odd(0, px, py));
            assert!(!idx.contains_any_from(0, px, py));
            assert!(!idx.contains_any_boxed_from(0, px, py));
        }

        let probes = [[5.0, 5.0], [15.0, 5.0], [24.0, 7.0], [21.0, 3.0], [-1.0, 5.0]];
        for from in 0..=4 {
            for &[px, py] in &probes {
                let want_unboxed = contours[from.min(contours.len())..]
                    .iter()
                    .any(|c| point_in_polygon_vertices(px, py, &c.vertices));
                assert_eq!(idx.contains_any_from(from, px, py), want_unboxed);

                let want_boxed = contours[from.min(contours.len())..]
                    .iter()
                    .zip(boxes[from.min(contours.len())..].iter())
                    .any(|(c, b)| {
                        b.is_none_or(|[x0, y0, x1, y1]| {
                            px >= x0 && px <= x1 && py >= y0 && py <= y1
                        }) && point_in_polygon_vertices(px, py, &c.vertices)
                    });
                assert_eq!(idx.contains_any_boxed_from(from, px, py), want_boxed);
            }
        }
    }
}
