//! Automated Unsupported Void Detection & Shortest-Span Bridging Engine (`bridging.rs`).
//!
//! Detects cantilever overhang spans where Layer $i$ spans across empty air between solid
//! anchor walls on Layer $i-1$. Evaluates candidate bridge orientations to strictly select
//! the shortest span axis ($\min \bar{L}_{\text{span}}$), reducing sag by up to $16\times$
//! ($\delta \propto L^4$). Emits anchored extrusion strands tagged `"Bridge::Line"` with
//! certified high-cooling, low-speed, and reduced-flow properties.

extern crate alloc;
use alloc::vec;
use alloc::vec::Vec;

use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent};
use crate::gyroid_infill::point_in_polygon;
use crate::mesh_slicer::PolygonContour2D;
use vectra_core::math::{abs_f64, cos_f32, sin_f32, sqrt_f64, PI};

#[inline]
pub fn point_in_solid_parity(pt: [f64; 2], contours: &[PolygonContour2D]) -> bool {
    let count = contours.iter().filter(|c| point_in_polygon(pt, c)).count();
    count % 2 == 1
}

/// Y-band edge index over a previous layer's contours (lean hot path).
///
/// [`point_in_solid_parity`] casts a +X ray and counts crossings, which costs
/// O(sum of contour vertices) per query with the old bbox-grid filter. The
/// bridging scan asks that question on every chord sample point (thousands per
/// island), so that inner loop dominated the slice. Edges are bucketed by their
/// Y span instead: a query only visits edges whose span covers its Y, which is
/// the exact crossing candidate set.
///
/// Behaviour is identical to [`point_in_solid_parity`]: edges are stored in the
/// same `(pts[i], pts[i-1])` order as
/// [`crate::polygon_clipper::point_in_polygon_vertices`] and evaluated with the
/// same predicate, so each contour toggles parity exactly when it would report
/// "inside". Parity over all edges therefore equals the even-odd count over
/// contours. Contours with fewer than three vertices contain no point (their
/// early return), and zero-length edges never toggle, so both are skipped.
/// `band_index_matches_brute_force_parity` pins the equivalence.
pub(crate) trait BridgeParitySource {
    fn edge_count(&self) -> usize;
    fn edge_at(&self, idx: usize) -> Option<([f64; 2], [f64; 2])>;
    fn point_in_solid_parity(&self, pt: [f64; 2]) -> bool;
    fn push_crossings_at_y(&self, py: f64, out: &mut Vec<f64>);
    /// Exact range-filtered crossing collector for `angle0` (`ux == 1.0`):
    /// pushes only crossings in `(x_lo, x_hi]` into `out`, discards crossings
    /// `<= x_lo`, and returns the parity (`0` or `1`) of crossings `> x_hi`.
    fn push_crossings_at_y_in_range(
        &self,
        py: f64,
        x_lo: f64,
        x_hi: f64,
        out: &mut Vec<f64>,
    ) -> usize;
}

impl BridgeParitySource for ContourParityIndex {
    #[inline]
    fn edge_count(&self) -> usize {
        self.edges.len()
    }
    #[inline]
    fn edge_at(&self, idx: usize) -> Option<([f64; 2], [f64; 2])> {
        self.edges.get(idx).copied()
    }
    #[inline]
    fn point_in_solid_parity(&self, pt: [f64; 2]) -> bool {
        ContourParityIndex::point_in_solid_parity(self, pt)
    }
    #[inline]
    fn push_crossings_at_y(&self, py: f64, out: &mut Vec<f64>) {
        ContourParityIndex::push_crossings_at_y(self, py, out);
    }
    #[inline]
    fn push_crossings_at_y_in_range(
        &self,
        py: f64,
        x_lo: f64,
        x_hi: f64,
        out: &mut Vec<f64>,
    ) -> usize {
        ContourParityIndex::push_crossings_at_y_in_range(self, py, x_lo, x_hi, out)
    }
}

#[derive(Default)]
pub struct ContourParityIndex {
    /// Edges as `(pts[i], pts[i - 1])`, matching the brute-force ray cast.
    edges: Vec<([f64; 2], [f64; 2])>,
    band_min_y: f64,
    band_h: f64,
    /// CSR layout: per-band `(offset, len)` into `band_edges` (flat, one
    /// allocation — better locality than per-band `Vec`s, and the build is a
    /// two-pass counting sort instead of per-band pushes).
    band_slices: Vec<(u32, u32)>,
    /// Flat edge-index array in band order (CSR values).
    band_edges: Vec<u32>,
}

impl ContourParityIndex {
    pub fn new(contours: &[PolygonContour2D]) -> Self {
        let mut idx = Self::default();
        idx.rebuild(contours);
        idx
    }

    pub fn rebuild(&mut self, contours: &[PolygonContour2D]) {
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
            let n = c.vertices.len();
            if n < 3 {
                continue;
            }
            for i in 0..n {
                let a = c.vertices[i];
                let b = c.vertices[if i == 0 { n - 1 } else { i - 1 }];
                if a[0] == b[0] && a[1] == b[1] {
                    continue;
                }
                min_y = min_y.min(a[1]).min(b[1]);
                max_y = max_y.max(a[1]).max(b[1]);
                self.edges.push((a, b));
            }
        }
        if self.edges.is_empty() {
            self.band_min_y = 0.0;
            self.band_h = 1.0;
            self.band_slices.clear();
            self.band_edges.clear();
            return;
        }
        // Y-band granularity: span/512 keeps the registration cost low while
        // the CSR query visits only the band's edges (measured sweep
        // CLAIM-304: 512 dominates 1024/2048/4096 once the build is CSR).
        let band_h = ((max_y - min_y) / 512.0).max(0.05);
        let inv_band_h = 1.0 / band_h;
        let band_count = (((max_y - min_y) * inv_band_h) as usize).saturating_add(2);
        // Two-pass CSR build reusing warm buffers across layers.
        self.band_slices.clear();
        self.band_slices.resize(band_count, (0, 0));
        for (a, b) in self.edges.iter() {
            let lo = (((a[1].min(b[1]) - min_y) * inv_band_h) as isize).max(0) as usize;
            let hi = ((((a[1].max(b[1]) - min_y) * inv_band_h) as isize).max(0) as usize)
                .min(band_count - 1);
            for slot in self.band_slices[lo..=hi].iter_mut() {
                slot.1 += 1;
            }
        }
        let mut total = 0u32;
        for slot in self.band_slices.iter_mut() {
            slot.0 = total;
            total += slot.1;
            slot.1 = 0;
        }
        self.band_edges.clear();
        self.band_edges.resize(total as usize, 0u32);
        for (i, (a, b)) in self.edges.iter().enumerate() {
            let lo = (((a[1].min(b[1]) - min_y) * inv_band_h) as isize).max(0) as usize;
            let hi = ((((a[1].max(b[1]) - min_y) * inv_band_h) as isize).max(0) as usize)
                .min(band_count - 1);
            for slot in self.band_slices[lo..=hi].iter_mut() {
                let dst = (slot.0 + slot.1) as usize;
                self.band_edges[dst] = i as u32;
                slot.1 += 1;
            }
        }
        self.band_min_y = min_y;
        self.band_h = band_h;
    }

    #[inline]
    pub fn point_in_solid_parity(&self, pt: [f64; 2]) -> bool {
        if self.band_slices.is_empty() {
            return false;
        }
        // Above the top band or below the bottom one no edge can cross the +X
        // ray, so the point is outside (truncation toward zero is harmless here:
        // a point below every edge sees `yi > py` on both ends, never a toggle).
        let band = ((pt[1] - self.band_min_y) / self.band_h) as isize;
        if band < 0 || band as usize >= self.band_slices.len() {
            return false;
        }
        let (px, py) = (pt[0], pt[1]);
        let mut crossings = 0usize;
        let (off, len) = self.band_slices[band as usize];
        for &idx in &self.band_edges[off as usize..(off + len) as usize] {
            let (a, b) = self.edges[idx as usize];
            let (xi, yi) = (a[0], a[1]);
            let (xj, yj) = (b[0], b[1]);
            if (yi > py) != (yj > py) {
                if px >= xi.max(xj) {
                    continue;
                }
                if px < xi.min(xj) || px < (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi {
                    crossings += 1;
                }
            }
        }
        crossings % 2 == 1
    }

    /// CLAIM-309: all +X-ray crossing abscissas at height `py`, ascending.
    ///
    /// Exactly the per-edge values `point_in_solid_parity` tests against —
    /// `(xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi` for every band edge
    /// whose half-open y-span toggles at `py` (same toggle predicate, same
    /// arithmetic, same op order) — so for ANY px,
    /// `#{x_at > px} % 2 == 1` equals `point_in_solid_parity([px, py])`:
    /// the original count is over `toggle && (px < x_at)`, and the toggle
    /// set is px-independent, so it equals the count of toggling edges with
    /// `x_at > px`. Sorting is sound because parity is order-invariant
    /// (Lean: `parityGt_perm`). This is the per-chord constant that makes
    /// the angle-0 scan O(1) amortized per sample instead of one band scan
    /// per sample.
    pub fn sorted_crossings_at_y(&self, py: f64) -> Vec<f64> {
        let mut out = Vec::new();
        self.push_crossings_at_y(py, &mut out);
        out.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
        out
    }

    /// Unsorted crossing abscissas at height `py` (see
    /// [`Self::sorted_crossings_at_y`]). Reusable-buffer variant for the hot
    /// per-chord build.
    pub fn push_crossings_at_y(&self, py: f64, out: &mut Vec<f64>) {
        if self.band_slices.is_empty() {
            return;
        }
        let band = ((py - self.band_min_y) / self.band_h) as isize;
        if band < 0 || band as usize >= self.band_slices.len() {
            return;
        }
        let (off, len) = self.band_slices[band as usize];
        for &idx in &self.band_edges[off as usize..(off + len) as usize] {
            let (a, b) = self.edges[idx as usize];
            let (xi, yi) = (a[0], a[1]);
            let (xj, yj) = (b[0], b[1]);
            if (yi > py) != (yj > py) {
                out.push((xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi);
            }
        }
    }

    pub fn push_crossings_at_y_in_range(
        &self,
        py: f64,
        x_lo: f64,
        x_hi: f64,
        out: &mut Vec<f64>,
    ) -> usize {
        if self.band_slices.is_empty() {
            return 0;
        }
        let band = ((py - self.band_min_y) / self.band_h) as isize;
        if band < 0 || band as usize >= self.band_slices.len() {
            return 0;
        }
        let (off, len) = self.band_slices[band as usize];
        let mut above_parity = 0usize;
        for &idx in &self.band_edges[off as usize..(off + len) as usize] {
            let (a, b) = self.edges[idx as usize];
            let (xi, yi) = (a[0], a[1]);
            let (xj, yj) = (b[0], b[1]);
            if (yi > py) != (yj > py) {
                let dy = yj - yi;
                if abs_f64(dy) > 1e-5 {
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
}

/// CLAIM-311: per-angle c-band CSR index over a [`ContourParityIndex`]'s
/// edges — the general-angle analogue of the angle-0 fast path.
///
/// Rotating the plane by the sweep angle maps each scanline `c` (a line
/// `p = c·n + s·u`) to a constant-coordinate query: the edge crossings of
/// that line, parameterized by `s`, are a per-scanline constant list. An
/// edge with endpoints rotated to `c0`, `c1` crosses scanline `c` iff
/// `c ∈ [min(c0,c1), max(c0,c1)]` with a non-degenerate span, so registering
/// each edge in every c-band its c-span overlaps makes the per-band visit
/// set a superset of the crossing set (Lean `toggle_band_covered` — band
/// membership is monotone in the coordinate, so a scanline that toggles an
/// edge always lands inside the edge's registration range).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ScanBandEntry {
    c_lo: f32,
    c_hi: f32,
    s_lo: f32,
    s_hi: f32,
    idx: u32,
}

#[derive(Default)]
struct ScanlineCrossingIndex {
    band_min_c: f64,
    inv_band_h: f64,
    /// CSR layout, identical shape to the y-band build in
    /// [`ContourParityIndex::new`]: per-band `(offset, len)` into
    /// `band_entries`.
    band_slices: Vec<(u32, u32)>,
    /// Sequential packed band entries (CSR values) so ~95%+ rejected edges
    /// stream straight from L1 cache with zero random gathers into `edge_cs`.
    band_entries: Vec<ScanBandEntry>,
    /// Compact per-edge `[c_lo, c_hi, s_lo, s_hi]` f32 projection bounds used
    /// during CSR build. `c_lo == f32::INFINITY` marks skipped/parallel edges.
    edge_cs: Vec<[f32; 4]>,
}

impl ScanlineCrossingIndex {
    /// Builds the c-band CSR over the parity index's edges for the sweep
    /// angle whose scanline normal is `(nx, ny)` (unit) and chord axis is `(ux, uy)`.
    fn build<P: BridgeParitySource>(prev_parity: &P, nx: f64, ny: f64, ux: f64, uy: f64) -> Self {
        let mut idx = Self::default();
        idx.rebuild_from_source(prev_parity, nx, ny, ux, uy);
        idx
    }

    fn rebuild(&mut self, prev_parity: &ContourParityIndex, nx: f64, ny: f64, ux: f64, uy: f64) {
        self.rebuild_from_source(prev_parity, nx, ny, ux, uy);
    }

    fn rebuild_from_source<P: BridgeParitySource>(
        &mut self,
        src: &P,
        nx: f64,
        ny: f64,
        ux: f64,
        uy: f64,
    ) {
        let need = src.edge_count();
        self.edge_cs.clear();
        if self.edge_cs.capacity() < need {
            self.edge_cs.reserve(need - self.edge_cs.len());
        }
        let mut min_c = f64::MAX;
        let mut max_c = f64::MIN;
        let mut any_counted = false;
        for i in 0..need {
            if let Some((a, b)) = src.edge_at(i) {
                any_counted = true;
                let c0 = a[0] * nx + a[1] * ny;
                let c1 = b[0] * nx + b[1] * ny;
                let c_lo = c0.min(c1);
                let c_hi = c0.max(c1);
                min_c = min_c.min(c_lo);
                max_c = max_c.max(c_hi);
                if abs_f64(c1 - c0) <= 1e-9 {
                    self.edge_cs.push([f32::INFINITY, f32::NEG_INFINITY, 0.0, 0.0]);
                } else {
                    let s0 = a[0] * ux + a[1] * uy;
                    let s1 = b[0] * ux + b[1] * uy;
                    self.edge_cs.push([
                        c_lo as f32,
                        c_hi as f32,
                        s0.min(s1) as f32,
                        s0.max(s1) as f32,
                    ]);
                }
            } else {
                self.edge_cs.push([f32::INFINITY, f32::NEG_INFINITY, 0.0, 0.0]);
            }
        }
        if !any_counted || max_c <= min_c {
            self.band_min_c = 0.0;
            self.inv_band_h = 1.0;
            self.band_slices.clear();
            self.band_entries.clear();
            return;
        }
        let band_h = (0.05_f64).max((max_c - min_c) / 1024.0);
        let inv_band_h = 1.0 / band_h;
        let band_count = (((max_c - min_c) * inv_band_h) as usize).saturating_add(2);
        let max_band = band_count - 1;
        self.band_slices.clear();
        self.band_slices.resize(band_count, (0, 0));
        for &[c_lo_f, c_hi_f, _, _] in &self.edge_cs {
            if !c_lo_f.is_finite() {
                continue;
            }
            let lo = ((((c_lo_f as f64) - min_c) * inv_band_h) as isize).max(0) as usize;
            let hi = ((((c_hi_f as f64) - min_c) * inv_band_h) as isize).max(0).min(max_band as isize) as usize;
            for slot in self.band_slices[lo..=hi].iter_mut() {
                slot.1 += 1;
            }
        }
        let mut total = 0u32;
        for slot in self.band_slices.iter_mut() {
            slot.0 = total;
            total += slot.1;
            slot.1 = 0;
        }
        self.band_entries.clear();
        self.band_entries.resize(total as usize, ScanBandEntry::default());
        for (i, &[c_lo_f, c_hi_f, s_lo_f, s_hi_f]) in self.edge_cs.iter().enumerate() {
            if !c_lo_f.is_finite() {
                continue;
            }
            let lo = ((((c_lo_f as f64) - min_c) * inv_band_h) as isize).max(0) as usize;
            let hi = ((((c_hi_f as f64) - min_c) * inv_band_h) as isize).max(0).min(max_band as isize) as usize;
            let entry = ScanBandEntry {
                c_lo: c_lo_f,
                c_hi: c_hi_f,
                s_lo: s_lo_f,
                s_hi: s_hi_f,
                idx: i as u32,
            };
            for slot in self.band_slices[lo..=hi].iter_mut() {
                let dst = (slot.0 + slot.1) as usize;
                self.band_entries[dst] = entry;
                slot.1 += 1;
            }
        }
        self.band_min_c = min_c;
        self.inv_band_h = inv_band_h;
    }

    #[allow(clippy::too_many_arguments)]
    fn push_crossings_on_scanline_in_range<P: BridgeParitySource>(
        &self,
        prev_parity: &P,
        nx: f64,
        ny: f64,
        c: f64,
        ux: f64,
        uy: f64,
        s_lo_range: f64,
        s_hi_range: f64,
        known_above_parity: Option<usize>,
        out: &mut Vec<f64>,
    ) -> usize {
        if self.band_slices.is_empty() {
            return known_above_parity.unwrap_or(0);
        }
        let band = ((c - self.band_min_c) * self.inv_band_h) as isize;
        if band < 0 || band as usize >= self.band_slices.len() {
            return known_above_parity.unwrap_or(0);
        }
        let (off, len) = self.band_slices[band as usize];
        let mut above_parity = known_above_parity.unwrap_or(0);
        let skip_above = known_above_parity.is_some();
        let c_f = c as f32;
        let c_lo_t = c_f - 1e-3f32;
        let c_hi_t = c_f + 1e-3f32;
        let s_lo_t = s_lo_range as f32 - 1e-3f32;
        let s_hi_t = s_hi_range as f32 + 1e-3f32;
        for entry in &self.band_entries[off as usize..(off + len) as usize] {
            let (ec_lo, ec_hi, es_lo_f, es_hi_f) = (entry.c_lo, entry.c_hi, entry.s_lo, entry.s_hi);
            if c_hi_t < ec_lo || c_lo_t > ec_hi {
                continue;
            }
            if es_hi_f < s_lo_t {
                continue;
            }
            if es_lo_f > s_hi_t {
                if !skip_above && ec_lo < c_lo_t && ec_hi > c_hi_t {
                    above_parity ^= 1;
                }
                continue;
            }
            let Some((p0, p1)) = prev_parity.edge_at(entry.idx as usize) else {
                continue;
            };
            let c0 = p0[0] * nx + p0[1] * ny;
            let c1 = p1[0] * nx + p1[1] * ny;
            if (c < c0 && c < c1) || (c > c0 && c > c1) {
                continue;
            }
            let denom = c1 - c0;
            if abs_f64(denom) <= 1e-9 {
                continue;
            }
            let s0 = p0[0] * ux + p0[1] * uy;
            let s1 = p1[0] * ux + p1[1] * uy;
            let es_lo = s0.min(s1);
            let es_hi = s0.max(s1);
            if es_hi < s_lo_range - 1e-6 {
                continue;
            }
            if es_lo > s_hi_range + 1e-6 {
                if !skip_above && ((c0 < c && c < c1) || (c1 < c && c < c0)) {
                    above_parity ^= 1;
                }
                continue;
            }
            let t = (c - c0) / denom;
            if (0.0..=1.0).contains(&t) {
                let s = s0 + t * (s1 - s0);
                if s > s_hi_range {
                    if !skip_above {
                        above_parity ^= 1;
                    }
                } else if s > s_lo_range {
                    out.push(s);
                }
            }
        }
        above_parity
    }
}


#[inline]
fn sort_f64_small(v: &mut [f64]) {
    if v.len() <= 16 {
        for i in 1..v.len() {
            let x = v[i];
            let mut j = i;
            while j > 0 && v[j - 1] > x {
                v[j] = v[j - 1];
                j -= 1;
            }
            v[j] = x;
        }
    } else {
        v.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
    }
}

/// Configuration parameters for bridging detection and path generation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BridgeConfig {
    pub min_span_length_mm: f64,
    pub anchor_length_mm: f64,
    pub speed_multiplier: f32,
    pub part_fan_pwm: u8,
    pub flow_ratio: f32,
    /// Multi-pass bridge settings
    pub multi_pass: bool,
    /// First pass stride (every N lines). 2 = every other line, 3 = every third.
    pub first_pass_stride: u8,
    /// Whether to do a second pass filling gaps
    pub second_pass: bool,
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self::new_default()
    }
}

impl BridgeConfig {
    pub const fn new_default() -> Self {
        Self {
            min_span_length_mm: 1.0,
            anchor_length_mm: 1.5,
            speed_multiplier: 0.50, // 50% nominal speed
            part_fan_pwm: 255,      // 100% centrifugal blower fan
            flow_ratio: 0.85,       // 85% flow ratio
            multi_pass: true,
            first_pass_stride: 2,
            second_pass: true,
        }
    }
}

/// Analysis report of candidate bridging directions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BridgeDirectionEvaluation {
    pub angle_rad: f64,
    pub average_span_mm: f64,
    pub total_bridge_length_mm: f64,
    pub span_count: usize,
}

/// Unsupported void detection and shortest-span bridging pass.
pub struct BridgingPass {
    pub config: BridgeConfig,
}

/// Precomputed per-layer bridging index: `ContourParityIndex` plus the 3
/// non-zero-angle `ScanlineCrossingIndex` CSR structures for the fixed 4-angle
/// sweep `[0, π/4, π/2, 3π/4]`. Hoisted once per layer so every island reuses
/// the exact same indices instead of rebuilding them per island (14,367 -> 372
/// builds on the 738k-tri dragon; bit-identical output).
#[derive(Default)]
pub struct LayerBridgeIndex {
    pub prev_parity: ContourParityIndex,
    scan_xings: [ScanlineCrossingIndex; 4],
    scan_xings_active: [bool; 4],
}

impl LayerBridgeIndex {
    pub fn new(previous_contours: &[PolygonContour2D]) -> Self {
        let mut idx = Self::default();
        idx.rebuild(previous_contours);
        idx
    }

    pub fn rebuild(&mut self, previous_contours: &[PolygonContour2D]) {
        self.prev_parity.rebuild(previous_contours);
        self.rebuild_scan_xings_only();
    }

    fn rebuild_scan_xings_only(&mut self) {
        let candidate_angles = [0.0, PI as f64 * 0.25, PI as f64 * 0.50, PI as f64 * 0.75];
        for (idx, &angle_rad) in candidate_angles.iter().enumerate() {
            let ux = cos_f32(angle_rad as f32) as f64;
            let uy = sin_f32(angle_rad as f32) as f64;
            let nx = -uy;
            let ny = ux;
            if uy != 0.0 {
                self.scan_xings[idx].rebuild(&self.prev_parity, nx, ny, ux, uy);
                self.scan_xings_active[idx] = true;
            } else {
                self.scan_xings_active[idx] = false;
            }
        }
    }

    pub(crate) fn rebuild_scan_xings_from<P: BridgeParitySource>(&mut self, src: &P) {
        let candidate_angles = [0.0, PI as f64 * 0.25, PI as f64 * 0.50, PI as f64 * 0.75];
        for (idx, &angle_rad) in candidate_angles.iter().enumerate() {
            let ux = cos_f32(angle_rad as f32) as f64;
            let uy = sin_f32(angle_rad as f32) as f64;
            let nx = -uy;
            let ny = ux;
            if uy != 0.0 {
                self.scan_xings[idx].rebuild_from_source(src, nx, ny, ux, uy);
                self.scan_xings_active[idx] = true;
            } else {
                self.scan_xings_active[idx] = false;
            }
        }
    }
}

/// Reusable per-scanline scratch buffers hoisted across all 4 candidate angles
/// in `select_optimal_with_spans_indexed` (zero behavior change, bit-identical).
#[derive(Default)]
pub struct BridgeScanScratch {
    s_hits: Vec<f64>,
    base_intervals: Vec<(f64, f64)>,
    hole_s_hits: Vec<f64>,
    next_intervals: Vec<(f64, f64)>,
    current_sub: Vec<(f64, f64)>,
    split: Vec<(f64, f64)>,
    crossings: Vec<f64>,
    cvals: Vec<f64>,
    band_off: Vec<u32>,
    band_edges: Vec<u32>,
    hole_cvals: Vec<Vec<f64>>,
    hole_bands: Vec<(usize, Vec<u32>, Vec<u32>)>,
    cand_spans: Vec<BridgeSpanSegment>,
    best_spans: Vec<BridgeSpanSegment>,
    g1: Vec<BridgeSpanSegment>,
    g2: Vec<BridgeSpanSegment>,
    g3: Vec<BridgeSpanSegment>,
    ordered_spans: Vec<BridgeSpanSegment>,
}

impl BridgingPass {
    pub const fn new(config: BridgeConfig) -> Self {
        Self { config }
    }

    /// Sorts spans by the 3-group thermal schedule:
    /// 1. Initial sort by perpendicular scanline coordinate `c` (and `s0` tiebreaker).
    /// 2. Split into 3 contiguous groups by index in c-sorted order:
    ///    G1 (side-A third: lines `0..N/3`)
    ///    G2 (side-B third: lines `2N/3..N`)
    ///    G3 (middle third: lines `N/3..2N/3`)
    /// 3. Inside each group, sort lines from shortest span to longest span.
    /// 4. Output permutation: G1, then G2, then G3.
    pub fn order_spans_thermally(mut spans: Vec<BridgeSpanSegment>) -> Vec<BridgeSpanSegment> {
        let n = spans.len();
        if n <= 1 {
            return spans;
        }
        spans.sort_by(|a, b| {
            a.c.partial_cmp(&b.c)
                .unwrap_or(core::cmp::Ordering::Equal)
                .then_with(|| {
                    a.s0.partial_cmp(&b.s0)
                        .unwrap_or(core::cmp::Ordering::Equal)
                })
        });

        if n <= 2 {
            spans.sort_by(|a, b| {
                let len_a = (a.s1 - a.s0).abs();
                let len_b = (b.s1 - b.s0).abs();
                len_a
                    .partial_cmp(&len_b)
                    .unwrap_or(core::cmp::Ordering::Equal)
                    .then_with(|| a.c.partial_cmp(&b.c).unwrap_or(core::cmp::Ordering::Equal))
            });
            return spans;
        }

        let n1 = n / 3;
        let n2 = (2 * n) / 3;

        let mut g1 = spans[0..n1].to_vec();
        let mut g3 = spans[n1..n2].to_vec();
        let mut g2 = spans[n2..n].to_vec();

        let by_len_then_c = |a: &BridgeSpanSegment, b: &BridgeSpanSegment| {
            let len_a = (a.s1 - a.s0).abs();
            let len_b = (b.s1 - b.s0).abs();
            len_a
                .partial_cmp(&len_b)
                .unwrap_or(core::cmp::Ordering::Equal)
                .then_with(|| a.c.partial_cmp(&b.c).unwrap_or(core::cmp::Ordering::Equal))
        };

        g1.sort_by(by_len_then_c);
        g2.sort_by(by_len_then_c);
        g3.sort_by(by_len_then_c);

        let mut ordered = Vec::with_capacity(n);
        ordered.extend(g1);
        ordered.extend(g2);
        ordered.extend(g3);
        ordered
    }

    fn order_spans_thermally_into(
        spans: &mut [BridgeSpanSegment],
        g1: &mut Vec<BridgeSpanSegment>,
        g2: &mut Vec<BridgeSpanSegment>,
        g3: &mut Vec<BridgeSpanSegment>,
        ordered: &mut Vec<BridgeSpanSegment>,
    ) {
        ordered.clear();
        let n = spans.len();
        if n <= 1 {
            ordered.extend_from_slice(spans);
            return;
        }
        spans.sort_by(|a, b| {
            a.c.partial_cmp(&b.c)
                .unwrap_or(core::cmp::Ordering::Equal)
                .then_with(|| {
                    a.s0.partial_cmp(&b.s0)
                        .unwrap_or(core::cmp::Ordering::Equal)
                })
        });
        let by_len_then_c = |a: &BridgeSpanSegment, b: &BridgeSpanSegment| {
            let len_a = (a.s1 - a.s0).abs();
            let len_b = (b.s1 - b.s0).abs();
            len_a
                .partial_cmp(&len_b)
                .unwrap_or(core::cmp::Ordering::Equal)
                .then_with(|| a.c.partial_cmp(&b.c).unwrap_or(core::cmp::Ordering::Equal))
        };
        if n <= 2 {
            spans.sort_by(by_len_then_c);
            ordered.extend_from_slice(spans);
            return;
        }

        let n1 = n / 3;
        let n2 = (2 * n) / 3;
        g1.clear();
        g1.extend_from_slice(&spans[0..n1]);
        g3.clear();
        g3.extend_from_slice(&spans[n1..n2]);
        g2.clear();
        g2.extend_from_slice(&spans[n2..n]);

        g1.sort_by(by_len_then_c);
        g2.sort_by(by_len_then_c);
        g3.sort_by(by_len_then_c);

        ordered.reserve(n);
        ordered.extend_from_slice(g1);
        ordered.extend_from_slice(g2);
        ordered.extend_from_slice(g3);
    }

    /// Evaluates candidate raster angles across `current_contour` over `previous_contours`
    /// to determine the shortest span axis.
    pub fn select_optimal_bridge_direction(
        &self,
        current_contour: &PolygonContour2D,
        previous_contours: &[PolygonContour2D],
        width_mm: f64,
    ) -> Option<BridgeDirectionEvaluation> {
        self.select_optimal_bridge_direction_with_holes(
            current_contour,
            &[],
            previous_contours,
            width_mm,
        )
    }

    /// Evaluates candidate raster angles across `current_contour` (accounting for `holes`)
    /// over `previous_contours` to determine the shortest span axis.
    pub fn select_optimal_bridge_direction_with_holes(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        previous_contours: &[PolygonContour2D],
        width_mm: f64,
    ) -> Option<BridgeDirectionEvaluation> {
        self.select_optimal_with_spans(current_contour, holes, previous_contours, width_mm)
            .map(|(eval, _spans)| eval)
    }

    /// LEAN: like `select_optimal_bridge_direction_with_holes` but also returns
    /// the winning angle's spans, so `generate_bridge_lines_with_holes` does not
    /// recompute them (saves one full chord-sampling pass per layer).
    fn select_optimal_with_spans(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        previous_contours: &[PolygonContour2D],
        width_mm: f64,
    ) -> Option<(BridgeDirectionEvaluation, Vec<BridgeSpanSegment>)> {
        // LEAN: one Y-band parity index for all four probes. It only depends on
        // the previous layer, so rebuilding it per probe was pure waste.
        let prev_parity =
            crate::perf_profile::stage(crate::perf_profile::Stage::BridgeIndex, || {
                ContourParityIndex::new(previous_contours)
            });

        self.select_optimal_with_spans_indexed(current_contour, holes, &prev_parity, width_mm)
    }

    /// [`Self::select_optimal_with_spans_indexed`] reusing a full per-layer
    /// [`LayerBridgeIndex`] (including prebuilt `ScanlineCrossingIndex`es).
    pub fn select_optimal_with_spans_layer_indexed(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        layer_idx: &LayerBridgeIndex,
        width_mm: f64,
    ) -> Option<(BridgeDirectionEvaluation, Vec<BridgeSpanSegment>)> {
        let mut scratch = BridgeScanScratch::default();
        self.select_optimal_with_spans_layer_indexed_with_scratch(
            current_contour,
            holes,
            layer_idx,
            width_mm,
            &mut scratch,
        )
    }

    fn select_optimal_with_spans_layer_indexed_into(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        layer_idx: &LayerBridgeIndex,
        width_mm: f64,
        scratch: &mut BridgeScanScratch,
    ) -> Option<BridgeDirectionEvaluation> {
        self.select_optimal_with_spans_from_parity_into(
            current_contour,
            holes,
            &layer_idx.prev_parity,
            layer_idx,
            None,
            width_mm,
            scratch,
        )
    }

    fn select_optimal_with_spans_from_parity_into<P: BridgeParitySource>(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        prev_parity: &P,
        layer_idx: &LayerBridgeIndex,
        prev_cov: Option<&crate::solid_layers::LayerCoverage<'_>>,
        width_mm: f64,
        scratch: &mut BridgeScanScratch,
    ) -> Option<BridgeDirectionEvaluation> {
        if let Some(cov) = prev_cov {
            if !current_contour.vertices.is_empty() {
                let (mut min_x, mut min_y, mut max_x, mut max_y) =
                    (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
                for &v in &current_contour.vertices {
                    min_x = min_x.min(v[0]);
                    max_x = max_x.max(v[0]);
                    min_y = min_y.min(v[1]);
                    max_y = max_y.max(v[1]);
                }
                if cov.aabb_clear_of_boundary(min_x, min_y, max_x, max_y) {
                    scratch.best_spans.clear();
                    return None;
                }
            }
        }
        let candidate_angles = [0.0, PI as f64 * 0.25, PI as f64 * 0.50, PI as f64 * 0.75];
        let mut best: Option<BridgeDirectionEvaluation> = None;
        let mut cand_spans = core::mem::take(&mut scratch.cand_spans);
        let mut best_spans = core::mem::take(&mut scratch.best_spans);
        best_spans.clear();

        for (ai, &angle) in candidate_angles.iter().enumerate() {
            self.collect_bridge_spans_inner_with_xing_scratch_into(
                current_contour,
                holes,
                prev_parity,
                angle,
                width_mm,
                true,
                layer_idx.scan_xings_active[ai].then_some(&layer_idx.scan_xings[ai]),
                prev_cov,
                scratch,
                &mut cand_spans,
            );
            if cand_spans.is_empty() {
                continue;
            }
            let mut total_len = 0.0f64;
            for span in &cand_spans {
                let dx = span.p1[0] - span.p0[0];
                let dy = span.p1[1] - span.p0[1];
                total_len += sqrt_f64(dx * dx + dy * dy);
            }
            let avg_len = total_len / (cand_spans.len() as f64);
            let current_eval = BridgeDirectionEvaluation {
                angle_rad: angle,
                average_span_mm: avg_len,
                total_bridge_length_mm: total_len,
                span_count: cand_spans.len(),
            };
            match &best {
                None => {
                    best = Some(current_eval);
                    core::mem::swap(&mut best_spans, &mut cand_spans);
                }
                Some(prev) => {
                    if current_eval.average_span_mm < prev.average_span_mm {
                        best = Some(current_eval);
                        core::mem::swap(&mut best_spans, &mut cand_spans);
                    }
                }
            }
        }
        scratch.cand_spans = cand_spans;
        scratch.best_spans = best_spans;
        best
    }

    pub fn select_optimal_with_spans_layer_indexed_with_scratch(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        layer_idx: &LayerBridgeIndex,
        width_mm: f64,
        scratch: &mut BridgeScanScratch,
    ) -> Option<(BridgeDirectionEvaluation, Vec<BridgeSpanSegment>)> {
        let eval = self.select_optimal_with_spans_layer_indexed_into(
            current_contour,
            holes,
            layer_idx,
            width_mm,
            scratch,
        )?;
        Some((eval, core::mem::take(&mut scratch.best_spans)))
    }

    /// [`Self::select_optimal_with_spans`] reusing a caller-owned previous-layer
    /// [`ContourParityIndex`], hoisted once per layer instead of rebuilt per island.
    pub fn select_optimal_with_spans_indexed(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        prev_parity: &ContourParityIndex,
        width_mm: f64,
    ) -> Option<(BridgeDirectionEvaluation, Vec<BridgeSpanSegment>)> {
        let candidate_angles = [0.0, PI as f64 * 0.25, PI as f64 * 0.50, PI as f64 * 0.75];

        let mut best: Option<(BridgeDirectionEvaluation, Vec<BridgeSpanSegment>)> = None;
        let mut scratch = BridgeScanScratch::default();

        for &angle in &candidate_angles {
            let spans = self.collect_bridge_spans_inner_with_xing_scratch(
                current_contour,
                holes,
                prev_parity,
                angle,
                width_mm,
                true,
                None,
                &mut scratch,
            );
            if spans.is_empty() {
                continue;
            }

            let mut total_len = 0.0f64;
            for span in &spans {
                let dx = span.p1[0] - span.p0[0];
                let dy = span.p1[1] - span.p0[1];
                total_len += sqrt_f64(dx * dx + dy * dy);
            }
            let avg_len = total_len / (spans.len() as f64);

            let current_eval = BridgeDirectionEvaluation {
                angle_rad: angle,
                average_span_mm: avg_len,
                total_bridge_length_mm: total_len,
                span_count: spans.len(),
            };

            match &best {
                None => best = Some((current_eval, spans)),
                Some((prev, _)) => {
                    // Minimize average span length across the void
                    if current_eval.average_span_mm < prev.average_span_mm {
                        best = Some((current_eval, spans));
                    }
                }
            }
        }

        best
    }

    /// Scans chords at `angle_rad` across `current_contour` (subtracting `holes`) and returns all
    /// unsupported bridge spans supported by `previous_contours` under even-odd depth parity.
    pub fn collect_bridge_spans(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        previous_contours: &[PolygonContour2D],
        angle_rad: f64,
        spacing_mm: f64,
    ) -> Vec<BridgeSpanSegment> {
        let prev_parity = ContourParityIndex::new(previous_contours);
        self.collect_bridge_spans_inner(
            current_contour,
            holes,
            &prev_parity,
            angle_rad,
            spacing_mm,
            true,
        )
    }

    /// [`Self::collect_bridge_spans`] with a caller-owned previous-layer index.
    ///
    /// The angle sweep probes four directions over the same previous layer, so
    /// building the index once and reusing it removes three of four O(prev
    /// vertices) builds per island. Same span set, same order.
    pub fn collect_bridge_spans_indexed(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        prev_parity: &ContourParityIndex,
        angle_rad: f64,
        spacing_mm: f64,
    ) -> Vec<BridgeSpanSegment> {
        self.collect_bridge_spans_inner(
            current_contour,
            holes,
            prev_parity,
            angle_rad,
            spacing_mm,
            true,
        )
    }

    /// Implementation of [`Self::collect_bridge_spans_indexed`].
    ///
    /// `fast` selects the parity query strategy: `true` uses the CLAIM-309
    /// angle-0 sorted-crossing pointer walk (bit-exact equivalent — Lean
    /// `walk_parity_correct` + `parityGt_perm`); `false` forces the original
    /// per-sample `point_in_solid_parity` band scan. Production always passes
    /// `true`; the equivalence test asserts both strategies produce
    /// bit-identical spans.
    fn collect_bridge_spans_inner(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        prev_parity: &ContourParityIndex,
        angle_rad: f64,
        spacing_mm: f64,
        fast: bool,
    ) -> Vec<BridgeSpanSegment> {
        self.collect_bridge_spans_inner_with_xing(
            current_contour,
            holes,
            prev_parity,
            angle_rad,
            spacing_mm,
            fast,
            None,
        )
    }

    fn collect_bridge_spans_inner_with_xing(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        prev_parity: &ContourParityIndex,
        angle_rad: f64,
        spacing_mm: f64,
        fast: bool,
        prebuilt_scan_xing: Option<&ScanlineCrossingIndex>,
    ) -> Vec<BridgeSpanSegment> {
        let mut scratch = BridgeScanScratch::default();
        self.collect_bridge_spans_inner_with_xing_scratch(
            current_contour,
            holes,
            prev_parity,
            angle_rad,
            spacing_mm,
            fast,
            prebuilt_scan_xing,
            &mut scratch,
        )
    }

    fn collect_bridge_spans_inner_with_xing_scratch(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        prev_parity: &ContourParityIndex,
        angle_rad: f64,
        spacing_mm: f64,
        fast: bool,
        prebuilt_scan_xing: Option<&ScanlineCrossingIndex>,
        scratch: &mut BridgeScanScratch,
    ) -> Vec<BridgeSpanSegment> {
        let mut out = Vec::new();
        self.collect_bridge_spans_inner_with_xing_scratch_into(
            current_contour,
            holes,
            prev_parity,
            angle_rad,
            spacing_mm,
            fast,
            prebuilt_scan_xing,
            None,
            scratch,
            &mut out,
        );
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_bridge_spans_inner_with_xing_scratch_into<P: BridgeParitySource>(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        prev_parity: &P,
        angle_rad: f64,
        spacing_mm: f64,
        fast: bool,
        prebuilt_scan_xing: Option<&ScanlineCrossingIndex>,
        prev_cov: Option<&crate::solid_layers::LayerCoverage<'_>>,
        scratch: &mut BridgeScanScratch,
        spans: &mut Vec<BridgeSpanSegment>,
    ) {
        spans.clear();
        let n_verts = current_contour.vertices.len();
        if n_verts < 3 || spacing_mm <= 0.05 {
            return;
        }

        let ux = cos_f32(angle_rad as f32) as f64;
        let uy = sin_f32(angle_rad as f32) as f64;
        let nx = -uy;
        let ny = ux;

        // CLAIM-337: per-vertex c-projection `v[0]*nx + v[1]*ny` computed
        // ONCE, reused by the min/max pass, band registration, and every
        // scanline edge test below (identical expression -> bit-identical).
        let cvals = &mut scratch.cvals;
        cvals.clear();
        cvals.reserve(n_verts.saturating_sub(cvals.capacity()));
        let mut min_c = f64::MAX;
        let mut max_c = f64::MIN;
        for v in current_contour.vertices.iter() {
            let cv = v[0] * nx + v[1] * ny;
            cvals.push(cv);
            if cv < min_c {
                min_c = cv;
            }
            if cv > max_c {
                max_c = cv;
            }
        }

        if max_c <= min_c {
            return;
        }

        // LEAN: the caller owns the parity index; it is built once per angle
        // sweep (see `select_optimal_with_spans`) instead of per probe.
        // LEAN: flat CSR c-band edge index over the current contour (2 allocations
        // instead of `n_bands` separate heap Vecs; identical hit set and order).
        let build_c_band_csr_into =
            |cv: &[f64], min_c: f64, band_w: f64, total_bands: usize, b_off: usize, local_bands: usize, off: &mut Vec<u32>, edges: &mut Vec<u32>| {
                off.clear();
                off.resize(local_bands + 1, 0u32);
                edges.clear();
                let n = cv.len();
                if n < 3 || local_bands == 0 {
                    return;
                }
                let inv_band_w = 1.0 / band_w;
                let max_tb = total_bands - 1;
                let max_lb = local_bands - 1;
                for i in 0..n {
                    let j = if i + 1 == n { 0 } else { i + 1 };
                    let c0 = cv[i];
                    let c1 = cv[j];
                    if abs_f64(c1 - c0) <= 1e-9 {
                        continue;
                    }
                    let lo = c0.min(c1);
                    let hi = c0.max(c1);
                    let gb0 = (((lo - min_c) * inv_band_w) as usize).min(max_tb);
                    let gb1 = (((hi - min_c) * inv_band_w) as usize).min(max_tb);
                    let b0 = gb0.saturating_sub(b_off).min(max_lb);
                    let b1 = gb1.saturating_sub(b_off).min(max_lb);
                    for b in b0..=b1 {
                        off[b + 1] += 1;
                    }
                }
                let mut total = 0u32;
                for b in 0..local_bands {
                    let c = off[b + 1];
                    off[b] = total;
                    total += c;
                }
                off[local_bands] = total;
                edges.resize(total as usize, 0u32);
                for i in 0..n {
                    let j = if i + 1 == n { 0 } else { i + 1 };
                    let c0 = cv[i];
                    let c1 = cv[j];
                    if abs_f64(c1 - c0) <= 1e-9 {
                        continue;
                    }
                    let lo = c0.min(c1);
                    let hi = c0.max(c1);
                    let gb0 = (((lo - min_c) * inv_band_w) as usize).min(max_tb);
                    let gb1 = (((hi - min_c) * inv_band_w) as usize).min(max_tb);
                    let b0 = gb0.saturating_sub(b_off).min(local_bands - 1);
                    let b1 = gb1.saturating_sub(b_off).min(local_bands - 1);
                    for b in b0..=b1 {
                        let dst = off[b] as usize;
                        edges[dst] = i as u32;
                        off[b] = (dst + 1) as u32;
                    }
                }
                for b in (1..=local_bands).rev() {
                    off[b] = off[b - 1];
                }
                off[0] = 0;
            };

        let band_w = spacing_mm.max(1e-6);
        let inv_band_w = 1.0 / band_w;
        let n_bands = (((max_c - min_c) * inv_band_w) as usize) + 1;
        let band_off = &mut scratch.band_off;
        let band_edges = &mut scratch.band_edges;
        build_c_band_csr_into(cvals, min_c, band_w, n_bands, 0, n_bands, band_off, band_edges);

        // LEAN: per-hole flat CSR c-band edge indices, built once (outside the scanline loop).
        // CLAIM-337: per-hole per-vertex c-projection hoisted alongside, reused
        // by the band build and the per-scanline hole edge test (bit-identical).
        let hole_cvals = &mut scratch.hole_cvals;
        if hole_cvals.len() < holes.len() {
            hole_cvals.resize_with(holes.len(), Vec::new);
        }
        let hole_bands = &mut scratch.hole_bands;
        if hole_bands.len() < holes.len() {
            hole_bands.resize_with(holes.len(), || (0usize, Vec::new(), Vec::new()));
        }
        for (hi, hole) in holes.iter().enumerate() {
            let hcv = &mut hole_cvals[hi];
            hcv.clear();
            let mut h_min_c = f64::MAX;
            let mut h_max_c = f64::MIN;
            for v in hole.vertices.iter() {
                let cv = v[0] * nx + v[1] * ny;
                hcv.push(cv);
                if cv < h_min_c {
                    h_min_c = cv;
                }
                if cv > h_max_c {
                    h_max_c = cv;
                }
            }
            let (ref mut hb0, ref mut hoff, ref mut hedges) = hole_bands[hi];
            if h_max_c < min_c || h_min_c > max_c || hcv.len() < 3 {
                *hb0 = n_bands;
                hoff.clear();
                hedges.clear();
            } else {
                let b_lo = if h_min_c <= min_c {
                    0usize
                } else {
                    (((h_min_c - min_c) / band_w) as usize).min(n_bands - 1)
                };
                let b_hi = if h_max_c <= min_c {
                    0usize
                } else {
                    (((h_max_c - min_c) / band_w) as usize).min(n_bands - 1)
                };
                *hb0 = b_lo;
                let h_n_bands = b_hi - b_lo + 1;
                if hoff.capacity() < h_n_bands + 1 {
                    let want = (h_n_bands + 1).max(64).next_power_of_two();
                    hoff.reserve(want - hoff.len());
                }
                build_c_band_csr_into(hcv, min_c, band_w, n_bands, b_lo, h_n_bands, hoff, hedges);
            }
        }

        // CLAIM-311: general-angle sorted-crossing fast path. For non-zero
        // sweep angles the +X-ray parity query set varies per sample, but the
        // even-odd inside test is ray-direction-invariant at generic points:
        // casting the ray along the chord direction +u makes the crossing set
        // a per-scanline constant (the line c intersects each prev edge at a
        // fixed s), collected once per scanline from a c-band CSR over the
        // parity index's edges (Lean `toggle_band_covered` — the band visit
        // set is a superset of the toggling set) and answered per sample with
        // the SAME monotone pointer walk already proven correct for CLAIM-309
        // (Lean `walkLe_count_gt` / `walk_parity_correct` — strict-greater
        // parity is order-invariant, `parityGt_perm`). Angle 0 keeps its
        // dedicated path (bit-exact pinned: different crossing arithmetic);
        // `fast = false` keeps the legacy per-sample band scan verbatim.
        let owned_scan_xing = if fast && uy != 0.0 && prebuilt_scan_xing.is_none() {
            Some(ScanlineCrossingIndex::build(prev_parity, nx, ny, ux, uy))
        } else {
            None
        };
        let scan_xing = prebuilt_scan_xing.or(owned_scan_xing.as_ref());

        let mut c = min_c + 0.5 * spacing_mm;
        let sample_step = (spacing_mm * 0.5).max(0.10);

        // CLAIM-343: per-scanline scratch buffers hoisted out of the loop and
        // clear()ed per iteration — same push order, so bit-identical contents,
        // but no per-scanline allocation churn.
        let s_hits = &mut scratch.s_hits;
        let base_intervals = &mut scratch.base_intervals;
        let hole_s_hits = &mut scratch.hole_s_hits;
        let next_intervals = &mut scratch.next_intervals;
        let current_sub = &mut scratch.current_sub;
        let split = &mut scratch.split;
        let crossings = &mut scratch.crossings;
        let mut bridge_edge_ops = 0u64;

        while c < max_c {
            s_hits.clear();
            base_intervals.clear();
            hole_s_hits.clear();
            crossings.clear();

            let band = (((c - min_c) * inv_band_w) as usize).min(n_bands - 1);
            let b_slice = &band_edges[band_off[band] as usize..band_off[band + 1] as usize];
            bridge_edge_ops += b_slice.len() as u64;
            for &ei in b_slice {
                let i = ei as usize;
                let j = if i + 1 == n_verts { 0 } else { i + 1 };
                // CLAIM-337: hoisted per-vertex projection; skip before loading vertices.
                let c0 = cvals[i];
                let c1 = cvals[j];
                if (c < c0 && c < c1) || (c > c0 && c > c1) {
                    continue;
                }

                let denom = c1 - c0;
                if abs_f64(denom) > 1e-9 {
                    let t = (c - c0) / denom;
                    if (0.0..=1.0).contains(&t) {
                        let p0 = current_contour.vertices[i];
                        let p1 = current_contour.vertices[j];
                        let ix = p0[0] + t * (p1[0] - p0[0]);
                        let iy = p0[1] + t * (p1[1] - p0[1]);
                        s_hits.push(ix * ux + iy * uy);
                    }
                }
            }

            // LEAN: sort + O(k) sliding-window dedup. Exact same semantics as
            // the old `s_hits.iter().any(|prev| (prev-s).abs() < 1e-4)` filter
            // applied during collection (after sorting, prev <= s, so only
            // kept hits in (s-1e-4, s) matter). Must run BEFORE the parity
            // check, exactly like the original inline dedup did.
            sort_f64_small(s_hits);
            {
                let mut w = 0usize;
                for r in 0..s_hits.len() {
                    let s = s_hits[r];
                    if w > 0 && !(s_hits[w - 1] <= s - 1e-4) {
                        continue; // within 1e-4 of an earlier kept hit
                    }
                    s_hits[w] = s;
                    w += 1;
                }
                s_hits.truncate(w);
            }

            if s_hits.len() < 2 || s_hits.len() % 2 != 0 {
                c += spacing_mm;
                continue;
            }

            if fast && (uy == 0.0 || scan_xing.is_some()) {
                if let Some(cov) = prev_cov {
                    let s_lo = s_hits[0];
                    let s_hi = s_hits[s_hits.len() - 1];
                    let pa = [c * nx + s_lo * ux, c * ny + s_lo * uy];
                    let pb = [c * nx + s_hi * ux, c * ny + s_hi * uy];
                    if cov.segment_clear_of_boundary(pa, pb) {
                        c += spacing_mm;
                        continue;
                    }
                }
            }

            base_intervals.clear();
            for pair in s_hits.as_chunks::<2>().0 {
                base_intervals.push((pair[0], pair[1]));
            }

            // Subtract all inner holes from the base intervals
            if !holes.is_empty() && !base_intervals.is_empty() {
                for ((hole, h_bands), hcv) in holes.iter().zip(hole_bands.iter()).zip(hole_cvals.iter()) {
                    let h_verts = hole.vertices.len();
                    if h_verts < 3 {
                        continue;
                    }
                    let hb0 = h_bands.0;
                    if band < hb0 || h_bands.1.len() <= (band - hb0) + 1 {
                        continue;
                    }
                    let local_b = band - hb0;
                    let h_start = h_bands.1[local_b] as usize;
                    let h_end = h_bands.1[local_b + 1] as usize;
                    if h_start == h_end {
                        continue;
                    }
                    hole_s_hits.clear();
                    bridge_edge_ops += (h_end - h_start) as u64;
                    for &ei in &h_bands.2[h_start..h_end] {
                        let i = ei as usize;
                        let j = if i + 1 == h_verts { 0 } else { i + 1 };
                        // CLAIM-337: hoisted per-vertex projection; skip before loading vertices.
                        let hc0 = hcv[i];
                        let hc1 = hcv[j];
                        if (c < hc0 && c < hc1) || (c > hc0 && c > hc1) {
                            continue;
                        }
                        let hdenom = hc1 - hc0;
                        if abs_f64(hdenom) > 1e-9 {
                            let ht = (c - hc0) / hdenom;
                            if (0.0..=1.0).contains(&ht) {
                                let hp0 = hole.vertices[i];
                                let hp1 = hole.vertices[j];
                                let hix = hp0[0] + ht * (hp1[0] - hp0[0]);
                                let hiy = hp0[1] + ht * (hp1[1] - hp0[1]);
                                hole_s_hits.push(hix * ux + hiy * uy);
                            }
                        }
                    }
                    if hole_s_hits.len() < 2 {
                        continue;
                    }
                    sort_f64_small(hole_s_hits);
                    {
                        let mut w = 0usize;
                        for r in 0..hole_s_hits.len() {
                            let s = hole_s_hits[r];
                            if w > 0 && !(hole_s_hits[w - 1] <= s - 1e-4) {
                                continue;
                            }
                            hole_s_hits[w] = s;
                            w += 1;
                        }
                        hole_s_hits.truncate(w);
                    }
                    if hole_s_hits.len() < 2 || hole_s_hits.len() % 2 != 0 {
                        continue;
                    }
                    let hole_lo = hole_s_hits[0];
                    let hole_hi = hole_s_hits[hole_s_hits.len() - 1];
                    let base_lo = base_intervals[0].0;
                    let base_hi = base_intervals[base_intervals.len() - 1].1;
                    if hole_hi <= base_lo || hole_lo >= base_hi {
                        continue;
                    }

                    next_intervals.clear();
                    for &(int_s0, int_s1) in base_intervals.iter() {
                        if hole_hi <= int_s0 || hole_lo >= int_s1 {
                            next_intervals.push((int_s0, int_s1));
                            continue;
                        }
                        current_sub.clear();
                        current_sub.push((int_s0, int_s1));
                        for h_pair in hole_s_hits.as_chunks::<2>().0 {
                            let hs0 = h_pair[0];
                            let hs1 = h_pair[1];
                            if hs1 <= int_s0 || hs0 >= int_s1 {
                                continue;
                            }
                            split.clear();
                            for &(cs0, cs1) in current_sub.iter() {
                                if hs1 <= cs0 || hs0 >= cs1 {
                                    split.push((cs0, cs1));
                                } else {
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
                    core::mem::swap(base_intervals, next_intervals);
                    next_intervals.clear();
                }
            }

            // CLAIM-309: angle-0 sorted-crossing fast path. For `uy == 0.0`
            // (exactly the angle-0.0 candidate; `sin_f32(0.0) == 0.0` exact)
            // the query height `py = c*ny + s*uy` equals `c` bit-exactly for
            // every sample, so the even-odd crossing set is a per-chord
            // constant: build + sort it ONCE here and answer each sample with
            // an O(1) amortized pointer walk instead of a full band scan.
            // Bit-exact equivalence: the crossing values are the same
            // expressions `point_in_solid_parity` evaluates, parity is
            // order-invariant (Lean `parityGt_perm`), and on the ascending
            // list `(m - ptr) % 2` is exactly the strict-greater count
            // (Lean `walk_parity_correct`). Other angles keep the original
            // per-sample band scan (`py` varies along the chord there).
            let min_span = self.config.min_span_length_mm;
            base_intervals.retain(|&(s0, s1)| (s1 - s0) >= min_span);
            if base_intervals.is_empty() {
                c += spacing_mm;
                continue;
            }
            let angle0 = fast && uy == 0.0;
            let general_fast = fast && uy != 0.0;
            let can_skip_interval = general_fast || (angle0 && ux == 1.0 && c.is_finite());
            crossings.clear();
            let mut m_cross = 0usize;
            let mut above_parity = 0usize;
            if angle0 {
                if can_skip_interval {
                    let base_lo = base_intervals[0].0;
                    let base_hi = base_intervals[base_intervals.len() - 1].1;
                    above_parity =
                        prev_parity.push_crossings_at_y_in_range(c, base_lo, base_hi, crossings);
                } else {
                    prev_parity.push_crossings_at_y(c, crossings);
                }
                m_cross = crossings.len();
                if m_cross >= 2 {
                    sort_f64_small(crossings);
                }
            } else if general_fast {
                if let Some(sx) = scan_xing {
                    let base_lo = base_intervals[0].0;
                    let base_hi = base_intervals[base_intervals.len() - 1].1;
                    let known_above = prev_cov.and_then(|cov| {
                        let p_hi = [c * nx + base_hi * ux, c * ny + base_hi * uy];
                        match cov.classify_point(p_hi) {
                            crate::solid_layers::COV_ORACLE_SOLID => Some(1usize),
                            crate::solid_layers::COV_ORACLE_EMPTY => Some(0usize),
                            _ => None,
                        }
                    });
                    above_parity = sx.push_crossings_on_scanline_in_range(
                        prev_parity,
                        nx,
                        ny,
                        c,
                        ux,
                        uy,
                        base_lo,
                        base_hi,
                        known_above,
                        crossings,
                    );
                    m_cross = crossings.len();
                    if m_cross >= 2 {
                        sort_f64_small(crossings);
                    }
                }
            }

            if (angle0 || general_fast) && m_cross < 2 {
                c += spacing_mm;
                continue;
            }

            for &(s0, s1) in base_intervals.iter() {
                let chord_len = s1 - s0;
                if chord_len < self.config.min_span_length_mm {
                    continue;
                }

                // Pointer into the sorted crossing list; reset per interval
                // (intervals are disjoint, so the reset costs O(m) and makes
                // the walk's monotonicity requirement local and trivial).
                let mut ptr = 0usize;
                if can_skip_interval {
                    // Emitting a bridge span requires a supported->void->supported
                    // transition with void_start_s > s0 + 0.05, which needs >= 2
                    // crossings inside (s0, s1]. If fewer than 2 crossings fall in
                    // (s0, s1], zero spans can be emitted — skip the sample loop.
                    while ptr < m_cross && crossings[ptr] <= s0 {
                        ptr += 1;
                    }
                    if ptr + 1 >= m_cross || crossings[ptr + 1] > s1 {
                        continue;
                    }
                }

                // Sample chord to detect bridge intervals.
                // CLAIM-304 (design-doc Q5 fallback): the sample step is
                // DOUBLED from `spacing_mm * 0.5` to `spacing_mm`. A coarser
                // lattice detects each solid-to-air transition at most one
                // step late per side, so spans overestimate by <= 2*step and
                // stay anchored deeper in solid; the sag penalty
                // (delta proportional to L^4) is bounded by that
                // overestimate. Halves the ~8.9M parity queries per benchy
                // slice. Output change is documented (CLAIMS_LEDGER CLAIM-304);
                // the canonical md5 has since moved on (CLAIM-924, 5b1323c7…) —
                // md5-note: benchy
                // see the benchy slice identity note in docs/README.md.
                let sample_step = sample_step * 2.0;
                let num_samples = (chord_len / sample_step).max(2.0) as usize;
                let ds = chord_len / (num_samples as f64);

                let mut in_void = false;
                let mut void_start_s = s0;

                for step in 0..=num_samples {
                    let s_curr = (s0 + (step as f64) * ds).min(s1);

                    let supported = if general_fast {
                        // CLAIM-311: ray along +u from the sample — crossings
                        // of the scanline with s' > s_curr decide the even-odd
                        // verdict (generic points; Lean `walk_parity_correct`
                        // on the sorted s-parameterized list).
                        while ptr < m_cross && crossings[ptr] <= s_curr {
                            ptr += 1;
                        }
                        ((m_cross - ptr) ^ above_parity) & 1 == 1
                    } else if angle0 {
                        // Same px the parity path would use; along angle-0
                        // chords py == c bit-exactly, so the crossing list
                        // built above at height c is the exact candidate set.
                        let px = c * nx + s_curr * ux;
                        while ptr < m_cross && crossings[ptr] <= px {
                            ptr += 1;
                        }
                        ((m_cross - ptr) ^ above_parity) & 1 == 1
                    } else {
                        let pt = [c * nx + s_curr * ux, c * ny + s_curr * uy];
                        prev_parity.point_in_solid_parity(pt)
                    };

                    if !supported && !in_void {
                        in_void = true;
                        void_start_s = s_curr;
                    } else if supported && in_void {
                        in_void = false;
                        let span_len = s_curr - void_start_s;
                        if span_len >= self.config.min_span_length_mm
                            && void_start_s > s0 + 0.05
                            && s_curr < s1 - 0.05
                        {
                            let p_start = [c * nx + void_start_s * ux, c * ny + void_start_s * uy];
                            let p_end = [c * nx + s_curr * ux, c * ny + s_curr * uy];
                            spans.push(BridgeSpanSegment {
                                p0: p_start,
                                p1: p_end,
                                s0: void_start_s,
                                s1: s_curr,
                                chord_s0: s0,
                                chord_s1: s1,
                                c,
                                ux,
                                uy,
                                nx,
                                ny,
                            });
                        }
                    }
                }
            }

            c += spacing_mm;
        }
        crate::perf_profile::count_work(crate::perf_profile::WorkSlot::Domain6, bridge_edge_ops);
    }

    /// Detects unsupported bridge spans, chooses the shortest span axis, and emits
    /// anchored bridge lines tagged `"Bridge::Line"`.
    pub fn generate_bridge_lines(
        &self,
        current_contour: &PolygonContour2D,
        previous_contours: &[PolygonContour2D],
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        self.generate_bridge_lines_with_holes(
            current_contour,
            &[],
            previous_contours,
            z_mm,
            layer_height_mm,
            width_mm,
        )
    }

    /// Detects unsupported bridge spans subtracting `holes`, chooses the shortest span axis,
    /// orders spans thermally (shortest-to-longest in 3 groups: Side A, Side B, Middle),
    /// and emits anchored bridge lines tagged `"Bridge::Line"` with serpentine direction alternation.
    pub fn generate_bridge_lines_with_holes(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        previous_contours: &[PolygonContour2D],
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let prev_parity =
            crate::perf_profile::stage(crate::perf_profile::Stage::BridgeIndex, || {
                ContourParityIndex::new(previous_contours)
            });
        self.generate_bridge_lines_with_holes_indexed(
            current_contour,
            holes,
            &prev_parity,
            z_mm,
            layer_height_mm,
            width_mm,
        )
    }

    /// [`Self::generate_bridge_lines_with_holes_indexed`] reusing a full
    /// per-layer [`LayerBridgeIndex`] (parity + prebuilt scanline CSR indices).
    pub fn generate_bridge_lines_with_holes_layer_indexed(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        layer_idx: &LayerBridgeIndex,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut scratch = BridgeScanScratch::default();
        self.generate_bridge_lines_with_holes_layer_indexed_with_scratch(
            current_contour,
            holes,
            layer_idx,
            z_mm,
            layer_height_mm,
            width_mm,
            &mut scratch,
        )
    }

    pub fn generate_bridge_lines_with_holes_layer_indexed_into(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        layer_idx: &LayerBridgeIndex,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
        scratch: &mut BridgeScanScratch,
        out_beads: &mut Vec<ExtrusionBeadComponent>,
    ) {
        out_beads.clear();
        let Some(_best_dir) = self.select_optimal_with_spans_layer_indexed_into(
            current_contour,
            holes,
            layer_idx,
            width_mm,
            scratch,
        ) else {
            return;
        };

        Self::order_spans_thermally_into(
            &mut scratch.best_spans,
            &mut scratch.g1,
            &mut scratch.g2,
            &mut scratch.g3,
            &mut scratch.ordered_spans,
        );

        out_beads.reserve(scratch.ordered_spans.len());
        let anchor = self.config.anchor_length_mm;
        let bridge_width = width_mm * (self.config.flow_ratio as f64);

        for (idx, span) in scratch.ordered_spans.iter().enumerate() {
            let reversed = idx % 2 == 1;
            out_beads.push(self.create_bridge_bead(
                span,
                anchor,
                z_mm,
                layer_height_mm,
                bridge_width,
                reversed,
            ));
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn generate_bridge_lines_with_holes_layer_indexed_pooled_into(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        layer_idx: &LayerBridgeIndex,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
        scratch: &mut BridgeScanScratch,
        vertex_pool: &mut crate::ecs_world::BeadVertexPool,
        styles: Option<&mut crate::ecs_world::UniformBeadStyleTable>,
        out_beads: &mut Vec<ExtrusionBeadComponent>,
    ) {
        self.generate_bridge_lines_with_holes_from_parity_pooled_into(
            current_contour,
            holes,
            &layer_idx.prev_parity,
            layer_idx,
            None,
            z_mm,
            layer_height_mm,
            width_mm,
            scratch,
            vertex_pool,
            styles,
            out_beads,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn generate_bridge_lines_with_holes_from_parity_pooled_into<P: BridgeParitySource>(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        prev_parity: &P,
        layer_idx: &LayerBridgeIndex,
        prev_cov: Option<&crate::solid_layers::LayerCoverage<'_>>,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
        scratch: &mut BridgeScanScratch,
        vertex_pool: &mut crate::ecs_world::BeadVertexPool,
        mut styles: Option<&mut crate::ecs_world::UniformBeadStyleTable>,
        out_beads: &mut Vec<ExtrusionBeadComponent>,
    ) {
        out_beads.clear();
        let Some(_best_dir) = self.select_optimal_with_spans_from_parity_into(
            current_contour,
            holes,
            prev_parity,
            layer_idx,
            prev_cov,
            width_mm,
            scratch,
        ) else {
            return;
        };

        Self::order_spans_thermally_into(
            &mut scratch.best_spans,
            &mut scratch.g1,
            &mut scratch.g2,
            &mut scratch.g3,
            &mut scratch.ordered_spans,
        );

        out_beads.reserve(scratch.ordered_spans.len());
        let anchor = self.config.anchor_length_mm;
        let bridge_width = width_mm * (self.config.flow_ratio as f64);
        let z_lift = z_mm + 0.05;
        let style_idx = styles.as_mut().map(|st| {
            st.intern(crate::ecs_world::UniformBeadStyle::plain(
                z_lift,
                bridge_width,
                layer_height_mm,
            ))
        });

        for (idx, span) in scratch.ordered_spans.iter().enumerate() {
            let reversed = idx % 2 == 1;
            let s_start_anchored = (span.s0 - anchor).max(span.chord_s0);
            let s_end_anchored = (span.s1 + anchor).min(span.chord_s1);
            let p_start = [
                span.c * span.nx + s_start_anchored * span.ux,
                span.c * span.ny + s_start_anchored * span.uy,
            ];
            let p_end = [
                span.c * span.nx + s_end_anchored * span.ux,
                span.c * span.ny + s_end_anchored * span.uy,
            ];
            let (v0, v1) = if reversed {
                (p_end, p_start)
            } else {
                (p_start, p_end)
            };
            let vertices = if let (Some(st), Some(sidx)) = (styles.as_mut(), style_idx) {
                st.push_segment(v0, v1, sidx)
            } else {
                let mut v = vertex_pool
                    .pop_tiny()
                    .unwrap_or_else(|| Vec::with_capacity(2));
                v.push(BeadVertex {
                    x: v0[0],
                    y: v0[1],
                    z: z_lift,
                    width_mm: bridge_width,
                    height_mm: layer_height_mm,
                });
                v.push(BeadVertex {
                    x: v1[0],
                    y: v1[1],
                    z: z_lift,
                    width_mm: bridge_width,
                    height_mm: layer_height_mm,
                });
                crate::ecs_world::BeadVertices::Varied(v)
            };
            out_beads.push(ExtrusionBeadComponent {
                vertices,
                is_closed_loop: false,
                role_tag: "Bridge::Line",
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn generate_bridge_lines_with_holes_layer_indexed_with_scratch(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        layer_idx: &LayerBridgeIndex,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
        scratch: &mut BridgeScanScratch,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut beads = Vec::new();
        self.generate_bridge_lines_with_holes_layer_indexed_into(
            current_contour,
            holes,
            layer_idx,
            z_mm,
            layer_height_mm,
            width_mm,
            scratch,
            &mut beads,
        );
        beads
    }

    /// [`Self::generate_bridge_lines_with_holes`] reusing a caller-owned
    /// previous-layer [`ContourParityIndex`] built once per layer.
    pub fn generate_bridge_lines_with_holes_indexed(
        &self,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        prev_parity: &ContourParityIndex,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let Some((_best_dir, spans)) =
            self.select_optimal_with_spans_indexed(current_contour, holes, prev_parity, width_mm)
        else {
            return Vec::new();
        };

        let ordered_spans = Self::order_spans_thermally(spans);

        let mut beads = Vec::with_capacity(ordered_spans.len());
        let anchor = self.config.anchor_length_mm;
        let bridge_width = width_mm * (self.config.flow_ratio as f64);

        for (idx, span) in ordered_spans.iter().enumerate() {
            let reversed = idx % 2 == 1; // Serpentine alternation
            beads.push(self.create_bridge_bead(
                span,
                anchor,
                z_mm,
                layer_height_mm,
                bridge_width,
                reversed,
            ));
        }

        beads
    }

    /// Helper to create a single bridge bead from a span
    fn create_bridge_bead(
        &self,
        span: &BridgeSpanSegment,
        anchor: f64,
        z_mm: f64,
        layer_height_mm: f64,
        bridge_width: f64,
        reversed: bool,
    ) -> ExtrusionBeadComponent {
        let s_start_anchored = (span.s0 - anchor).max(span.chord_s0);
        let s_end_anchored = (span.s1 + anchor).min(span.chord_s1);

        let p_start = [
            span.c * span.nx + s_start_anchored * span.ux,
            span.c * span.ny + s_start_anchored * span.uy,
        ];
        let p_end = [
            span.c * span.nx + s_end_anchored * span.ux,
            span.c * span.ny + s_end_anchored * span.uy,
        ];

        let (v0, v1) = if reversed {
            (p_end, p_start)
        } else {
            (p_start, p_end)
        };

        // Apply slight nozzle lift (+0.05 mm) along bridge lines to prevent filament droop
        let z_lift = z_mm + 0.05;

        ExtrusionBeadComponent {
            vertices: crate::ecs_world::BeadVertices::Varied(vec![
                BeadVertex {
                    x: v0[0],
                    y: v0[1],
                    z: z_lift,
                    width_mm: bridge_width,
                    height_mm: layer_height_mm,
                },
                BeadVertex {
                    x: v1[0],
                    y: v1[1],
                    z: z_lift,
                    width_mm: bridge_width,
                    height_mm: layer_height_mm,
                },
            ]),
            is_closed_loop: false,
            role_tag: "Bridge::Line",
        }
    }
}

#[derive(Clone, Debug)]
pub struct BridgeSpanSegment {
    pub p0: [f64; 2],
    pub p1: [f64; 2],
    pub s0: f64,
    pub s1: f64,
    pub chord_s0: f64,
    pub chord_s1: f64,
    pub c: f64,
    pub ux: f64,
    pub uy: f64,
    pub nx: f64,
    pub ny: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PolygonContour2D {
        PolygonContour2D {
            vertices: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
            signed_area_mm2: (x1 - x0) * (y1 - y0),
        }
    }

    /// LEAN pin: the Y-band parity index answers exactly like the brute-force
    /// even-odd ray cast on every sample point of a dense grid covering the
    /// island, its inner void, a second island, and the empty margins.
    #[test]
    fn band_index_matches_brute_force_parity() {
        let outer = make_rect(0.0, 0.0, 30.0, 20.0);
        let hole = make_rect(8.0, 6.0, 22.0, 14.0);
        let island2 = make_rect(40.0, 4.0, 48.0, 12.0);
        let prev = alloc::vec![outer, hole, island2];
        let index = ContourParityIndex::new(&prev);

        let (mut inside, mut outside) = (0usize, 0usize);
        for iy in 0..=240 {
            for ix in 0..=360 {
                let pt = [-2.0 + ix as f64 * 0.1, -2.0 + iy as f64 * 0.1];
                let expect = point_in_solid_parity(pt, &prev);
                assert_eq!(
                    index.point_in_solid_parity(pt),
                    expect,
                    "parity mismatch at {pt:?}"
                );
                if expect {
                    inside += 1;
                } else {
                    outside += 1;
                }
            }
        }
        assert!(
            inside > 100 && outside > 100,
            "grid must exercise both states: inside={inside} outside={outside}"
        );

        // Degenerate inputs answer "outside", like the brute force.
        assert!(!ContourParityIndex::new(&[]).point_in_solid_parity([0.0, 0.0]));
        let two_vert = PolygonContour2D {
            vertices: alloc::vec![[0.0, 0.0], [1.0, 0.0]],
            signed_area_mm2: 0.0,
        };
        assert!(!ContourParityIndex::new(&[two_vert]).point_in_solid_parity([0.5, 0.0]));
    }

    /// LEAN pin: reusing one index across the angle sweep yields the same spans,
    /// in the same order, as the public per-call entry point.
    #[test]
    fn indexed_spans_match_public_collect() {
        let pillar1 = make_rect(80.0, 80.0, 100.0, 120.0);
        let pillar2 = make_rect(110.0, 80.0, 130.0, 120.0);
        let roof = make_rect(80.0, 80.0, 130.0, 120.0);
        let prev = alloc::vec![pillar1, pillar2];
        let index = ContourParityIndex::new(&prev);
        let pass = BridgingPass::new(BridgeConfig::new_default());
        for angle in [
            0.0,
            core::f64::consts::FRAC_PI_4,
            core::f64::consts::FRAC_PI_2,
        ] {
            let direct = pass.collect_bridge_spans(&roof, &[], &prev, angle, 0.56);
            let reused = pass.collect_bridge_spans_indexed(&roof, &[], &index, angle, 0.56);
            assert_eq!(direct.len(), reused.len(), "span count at angle {angle}");
            for (a, b) in direct.iter().zip(reused.iter()) {
                assert_eq!((a.p0, a.p1, a.s0, a.s1, a.c), (b.p0, b.p1, b.s0, b.s1, b.c));
            }
        }
    }

    /// CLAIM-309: the angle-0 sorted-crossing pointer walk must produce
    /// BIT-IDENTICAL spans to the original per-sample parity band scan —
    /// same crossing arithmetic (same op order), order-invariant parity
    /// (Lean `parityGt_perm`), walk = strict-greater count on ascending
    /// lists (Lean `walkLe_count_gt` / `walk_parity_correct`). Randomized
    /// deterministic geometry across all four sweep angles (angle 0.0
    /// exercises the fast path; the others pin that the fallback is
    /// untouched), including lattice-aligned samples that land exactly on
    /// crossings and collinear/horizontal edges.
    #[test]
    fn angle0_sorted_crossings_bit_exact_equivalence() {
        // deterministic xorshift64
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let pass = BridgingPass::new(BridgeConfig::new_default());

        let mut total_spans = 0usize;
        for case in 0..96 {
            // Current contour: a LARGE rect or L-shape on a 0.25 grid.
            let cx0 = (rnd() % 40) as f64 * 0.25;
            let cy0 = (rnd() % 40) as f64 * 0.25;
            let cx1 = cx0 + 8.0 + (rnd() % 80) as f64 * 0.25;
            let cy1 = cy0 + 8.0 + (rnd() % 80) as f64 * 0.25;
            // Prev supports: SMALL rects INSIDE the current contour, leaving
            // most of it unsupported (interior voids => real spans). Some are
            // split into collinear halves to exercise shared vertices.
            let mut prev = Vec::new();
            for _ in 0..(1 + rnd() % 3) {
                let x0 = cx0 + (rnd() % 20) as f64 * 0.25;
                let y0 = cy0 + (rnd() % 20) as f64 * 0.25;
                let x1 = (x0 + 1.0 + (rnd() % 16) as f64 * 0.25).min(cx1 - 0.25);
                let y1 = (y0 + 1.0 + (rnd() % 16) as f64 * 0.25).min(cy1 - 0.25);
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                prev.push(make_rect(x0, y0, x1, y1));
                if rnd() % 2 == 0 {
                    // collinear split: same outline, extra vertices on edges
                    let xm = (x0 + x1) / 2.0;
                    prev.push(PolygonContour2D {
                        vertices: alloc::vec![
                            [x0, y0],
                            [xm, y0],
                            [x1, y0],
                            [x1, y1],
                            [xm, y1],
                            [x0, y1]
                        ],
                        signed_area_mm2: (x1 - x0) * (y1 - y0),
                    });
                }
            }
            let cur = if rnd() % 2 == 0 {
                make_rect(cx0, cy0, cx1, cy1)
            } else {
                PolygonContour2D {
                    vertices: alloc::vec![
                        [cx0, cy0],
                        [cx1, cy0],
                        [cx1, (cy0 + cy1) / 2.0],
                        [(cx0 + cx1) / 2.0, (cy0 + cy1) / 2.0],
                        [(cx0 + cx1) / 2.0, cy1],
                        [cx0, cy1],
                    ],
                    signed_area_mm2: 0.0,
                }
            };
            let holes = if rnd() % 3 == 0 {
                alloc::vec![make_rect(cx0 + 1.0, cy0 + 1.0, cx0 + 2.0, cy0 + 2.0)]
            } else {
                Vec::new()
            };
            let index = ContourParityIndex::new(&prev);
            let spacing = [0.4, 0.56, 0.75][case % 3];
            for &angle in &[
                0.0_f64,
                core::f64::consts::FRAC_PI_4,
                core::f64::consts::FRAC_PI_2,
                core::f64::consts::PI * 0.75,
            ] {
                let fast_spans =
                    pass.collect_bridge_spans_inner(&cur, &holes, &index, angle, spacing, true);
                let slow_spans =
                    pass.collect_bridge_spans_inner(&cur, &holes, &index, angle, spacing, false);
                assert_eq!(
                    fast_spans.len(),
                    slow_spans.len(),
                    "case {case} angle {angle}: span count"
                );
                for (a, b) in fast_spans.iter().zip(slow_spans.iter()) {
                    assert_eq!(
                        (
                            a.p0.map(|v| v.to_bits()),
                            a.p1.map(|v| v.to_bits()),
                            a.s0.to_bits(),
                            a.s1.to_bits(),
                            a.chord_s0.to_bits(),
                            a.chord_s1.to_bits(),
                            a.c.to_bits(),
                        ),
                        (
                            b.p0.map(|v| v.to_bits()),
                            b.p1.map(|v| v.to_bits()),
                            b.s0.to_bits(),
                            b.s1.to_bits(),
                            b.chord_s0.to_bits(),
                            b.chord_s1.to_bits(),
                            b.c.to_bits(),
                        ),
                        "case {case} angle {angle}: span bits differ"
                    );
                }
                total_spans += fast_spans.len();
            }
        }
        assert!(
            total_spans > 150,
            "battery must exercise real spans: total_spans={total_spans}"
        );

        // Targeted: samples EXACTLY on crossings (prev rect [0,10]\u{d7}[0,10],
        // chord at y=5, ds = 1.0 \u{2192} samples at x=0..10 coincide with the
        // vertical edges' crossing abscissas 0 and 10).
        let prev = alloc::vec![make_rect(0.0, 0.0, 10.0, 10.0)];
        let index = ContourParityIndex::new(&prev);
        let cur = make_rect(-1.0, 4.0, 11.0, 6.0);
        for spacing in [0.5_f64, 1.0, 2.0] {
            let fast_spans = pass.collect_bridge_spans_inner(&cur, &[], &index, 0.0, spacing, true);
            let slow_spans =
                pass.collect_bridge_spans_inner(&cur, &[], &index, 0.0, spacing, false);
            assert_eq!(
                fast_spans.len(),
                slow_spans.len(),
                "on-crossing case {spacing}"
            );
            for (a, b) in fast_spans.iter().zip(slow_spans.iter()) {
                assert_eq!(a.s0.to_bits(), b.s0.to_bits());
                assert_eq!(a.s1.to_bits(), b.s1.to_bits());
            }
        }
    }

    /// CLAIM-311: general-angle sorted-crossing fast path. For the three
    /// non-zero sweep angles the fast path casts the parity ray along the
    /// chord direction (+u) instead of +X: the per-scanline crossing-s list
    /// (collected from the c-band CSR over the parity index's edges, Lean
    /// `toggle_band_covered`) is sorted once and answered per sample by the
    /// monotone pointer walk (Lean `walkLe_count_gt` / `walk_parity_correct`,
    /// reused from CLAIM-309). At generic points the ray-direction choice
    /// cannot change the even-odd verdict, so spans must be bit-identical to
    /// the legacy per-sample `point_in_solid_parity` band scan (`fast =
    /// false`, kept verbatim behind the test seam). Angle 0.0 exercises the
    /// CLAIM-309 path (unchanged); lattice-aligned samples that land exactly
    /// on crossings and collinear-split rectangles pin the degenerate cases.
    #[test]
    fn general_angle_sorted_crossings_equivalence() {
        // deterministic xorshift64 (different seed than the CLAIM-309 battery)
        let mut seed: u64 = 0xC0FF_EE11_2233_4455;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let pass = BridgingPass::new(BridgeConfig::new_default());

        let mut total_spans = 0usize;
        for case in 0..96u64 {
            let cx0 = (rnd() % 40) as f64 * 0.25;
            let cy0 = (rnd() % 40) as f64 * 0.25;
            let cx1 = cx0 + 8.0 + (rnd() % 80) as f64 * 0.25;
            let cy1 = cy0 + 8.0 + (rnd() % 80) as f64 * 0.25;
            let mut prev = Vec::new();
            for _ in 0..(1 + rnd() % 3) {
                let x0 = cx0 + (rnd() % 20) as f64 * 0.25;
                let y0 = cy0 + (rnd() % 20) as f64 * 0.25;
                let x1 = (x0 + 1.0 + (rnd() % 16) as f64 * 0.25).min(cx1 - 0.25);
                let y1 = (y0 + 1.0 + (rnd() % 16) as f64 * 0.25).min(cy1 - 0.25);
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                prev.push(make_rect(x0, y0, x1, y1));
                if rnd() % 2 == 0 {
                    let xm = (x0 + x1) / 2.0;
                    prev.push(PolygonContour2D {
                        vertices: alloc::vec![
                            [x0, y0],
                            [xm, y0],
                            [x1, y0],
                            [x1, y1],
                            [xm, y1],
                            [x0, y1]
                        ],
                        signed_area_mm2: (x1 - x0) * (y1 - y0),
                    });
                }
            }
            let cur = if rnd() % 2 == 0 {
                make_rect(cx0, cy0, cx1, cy1)
            } else {
                PolygonContour2D {
                    vertices: alloc::vec![
                        [cx0, cy0],
                        [cx1, cy0],
                        [cx1, (cy0 + cy1) / 2.0],
                        [(cx0 + cx1) / 2.0, (cy0 + cy1) / 2.0],
                        [(cx0 + cx1) / 2.0, cy1],
                        [cx0, cy1],
                    ],
                    signed_area_mm2: 0.0,
                }
            };
            let holes = if rnd() % 3 == 0 {
                alloc::vec![make_rect(cx0 + 1.0, cy0 + 1.0, cx0 + 2.0, cy0 + 2.0)]
            } else {
                Vec::new()
            };
            let index = ContourParityIndex::new(&prev);
            let spacing = [0.4, 0.56, 0.75][(case % 3) as usize];
            for &angle in &[
                core::f64::consts::FRAC_PI_4,
                core::f64::consts::FRAC_PI_2,
                core::f64::consts::PI * 0.75,
            ] {
                let fast_spans =
                    pass.collect_bridge_spans_inner(&cur, &holes, &index, angle, spacing, true);
                let slow_spans =
                    pass.collect_bridge_spans_inner(&cur, &holes, &index, angle, spacing, false);
                assert_eq!(
                    fast_spans.len(),
                    slow_spans.len(),
                    "case {case} angle {angle}: span count"
                );
                for (a, b) in fast_spans.iter().zip(slow_spans.iter()) {
                    assert_eq!(
                        (
                            a.p0.map(|v| v.to_bits()),
                            a.p1.map(|v| v.to_bits()),
                            a.s0.to_bits(),
                            a.s1.to_bits(),
                            a.chord_s0.to_bits(),
                            a.chord_s1.to_bits(),
                            a.c.to_bits(),
                        ),
                        (
                            b.p0.map(|v| v.to_bits()),
                            b.p1.map(|v| v.to_bits()),
                            b.s0.to_bits(),
                            b.s1.to_bits(),
                            b.chord_s0.to_bits(),
                            b.chord_s1.to_bits(),
                            b.c.to_bits(),
                        ),
                        "case {case} angle {angle}: span bits differ"
                    );
                }
                total_spans += fast_spans.len();
            }
        }
        assert!(
            total_spans > 150,
            "battery must exercise real spans: total_spans={total_spans}"
        );

        // Targeted 45° case: current contour 20×20, prev = two pillars
        // leaving a diagonal-bridged void; the chord direction is not axis
        // aligned, so every sample takes the c-band walk.
        let prev = alloc::vec![
            make_rect(0.0, 0.0, 5.0, 20.0),
            make_rect(15.0, 0.0, 20.0, 20.0),
        ];
        let index = ContourParityIndex::new(&prev);
        let cur = make_rect(0.0, 0.0, 20.0, 20.0);
        for &angle in &[
            core::f64::consts::FRAC_PI_4,
            core::f64::consts::PI * 0.75,
            core::f64::consts::FRAC_PI_2,
        ] {
            let fast_spans = pass.collect_bridge_spans_inner(&cur, &[], &index, angle, 0.5, true);
            let slow_spans = pass.collect_bridge_spans_inner(&cur, &[], &index, angle, 0.5, false);
            assert_eq!(fast_spans.len(), slow_spans.len(), "targeted angle {angle}");
            for (a, b) in fast_spans.iter().zip(slow_spans.iter()) {
                assert_eq!(a.s0.to_bits(), b.s0.to_bits(), "targeted angle {angle}: s0");
                assert_eq!(a.s1.to_bits(), b.s1.to_bits(), "targeted angle {angle}: s1");
            }
        }
    }

    #[test]
    fn test_shortest_span_axis_selection_over_slot() {
        // Two support pillars on layer i-1 separated by a 10 mm X gap (100 to 110 mm)
        // spanning 40 mm in Y (80 to 120 mm)
        let pillar1 = make_rect(80.0, 80.0, 100.0, 120.0);
        let pillar2 = make_rect(110.0, 80.0, 130.0, 120.0);

        // Current layer is a continuous roof spanning across both pillars
        let roof = make_rect(80.0, 80.0, 130.0, 120.0);

        let pass = BridgingPass::new(BridgeConfig::new_default());
        let best_dir = pass
            .select_optimal_bridge_direction(&roof, &[pillar1, pillar2], 0.40)
            .expect("Bridge direction must be found");

        // The bridge gap is 10 mm along X (angle 0.0 rad) vs 40 mm along Y (angle PI/2 rad).
        // Best direction MUST choose angle 0.0 (X axis) to minimize span length!
        assert_eq!(best_dir.angle_rad, 0.0);
        assert!((best_dir.average_span_mm - 10.0).abs() < 1.0);
    }

    #[test]
    fn test_bridge_lines_emission_and_anchors() {
        let pillar1 = make_rect(80.0, 80.0, 100.0, 120.0);
        let pillar2 = make_rect(110.0, 80.0, 130.0, 120.0);
        let roof = make_rect(80.0, 80.0, 130.0, 120.0);

        let pass = BridgingPass::new(BridgeConfig::new_default());
        let bridge_lines = pass.generate_bridge_lines(&roof, &[pillar1, pillar2], 0.40, 0.20, 0.40);

        assert!(!bridge_lines.is_empty());
        for line in &bridge_lines {
            assert_eq!(line.role_tag, "Bridge::Line");
            assert_eq!(line.vertices.len(), 2);
            // Verify anchor: one endpoint is < 100.0 (anchored into pillar 1)
            // and the other is > 110.0 (anchored into pillar 2), supporting serpentine direction
            let x0 = line.vertices[0].x;
            let x1 = line.vertices[1].x;
            let (min_x, max_x) = if x0 < x1 { (x0, x1) } else { (x1, x0) };
            assert!(min_x < 100.0, "Endpoint must be anchored into pillar 1");
            assert!(max_x > 110.0, "Endpoint must be anchored into pillar 2");
        }
    }
}

#[cfg(test)]
mod claim337_ref {
    use super::*;
    use alloc::vec::Vec;

    // CLAIM-337 reference oracle: pre-change ScanlineCrossingIndex +
    // collect_bridge_spans_inner verbatim from git HEAD (pre-CLAIM-337), which
    // recompute the c-projection `p[0]*nx + p[1]*ny` per edge in every pass.
    // The hoisted version must produce bit-identical spans.
    struct ScanlineCrossingIndexRef {
        band_min_c: f64,
        band_h: f64,
        /// CSR layout, identical shape to the y-band build in
        /// [`ContourParityIndex::new`]: per-band `(offset, len)` into
        /// `band_edges`.
        band_slices: Vec<(u32, u32)>,
        /// Flat edge-index array in band order (CSR values).
        band_edges: Vec<u32>,
    }

    impl ScanlineCrossingIndexRef {
        /// Builds the c-band CSR over the parity index's edges for the sweep
        /// angle whose scanline normal is `(nx, ny)` (unit). Edges parallel to
        /// the scanline (`|c1 - c0| <= 1e-9`) are skipped — the same guard the
        /// current-contour scan uses, and the same reason: they never cross a
        /// scanline at a unique point.
        fn build(prev_parity: &ContourParityIndex, nx: f64, ny: f64) -> Self {
            let mut min_c = f64::MAX;
            let mut max_c = f64::MIN;
            for (a, b) in prev_parity.edges.iter() {
                let c0 = a[0] * nx + a[1] * ny;
                let c1 = b[0] * nx + b[1] * ny;
                min_c = min_c.min(c0).min(c1);
                max_c = max_c.max(c0).max(c1);
            }
            if prev_parity.edges.is_empty() || max_c <= min_c {
                return Self {
                    band_min_c: 0.0,
                    band_h: 1.0,
                    band_slices: Vec::new(),
                    band_edges: Vec::new(),
                };
            }
            // Band height: span/4096 with a 0.10 mm floor. The floor keeps the
            // registration cost bounded for dense geometry while the CSR query
            // visits only the band's edges (measured sweep CLAIM-304 for the
            // y-band analogue; the c-band query is visited once per scanline,
            // so a narrow floor is cheap here).
            let band_h = (0.10_f64).max((max_c - min_c) / 4096.0);
            let band_count = (((max_c - min_c) / band_h) as usize).saturating_add(2);
            // Two-pass CSR build (counting sort), same as the y-band build.
            let mut counts = alloc::vec![0u32; band_count + 1];
            let mut spans_reg: Vec<(usize, usize)> = Vec::with_capacity(prev_parity.edges.len());
            for (a, b) in prev_parity.edges.iter() {
                let c0 = a[0] * nx + a[1] * ny;
                let c1 = b[0] * nx + b[1] * ny;
                if abs_f64(c1 - c0) <= 1e-9 {
                    spans_reg.push((usize::MAX, usize::MAX)); // skipped edge
                    continue;
                }
                let lo = (((c0.min(c1) - min_c) / band_h) as isize).max(0) as usize;
                let hi = ((((c0.max(c1) - min_c) / band_h) as isize).max(0) as usize)
                    .min(band_count - 1);
                spans_reg.push((lo, hi));
                for cnt in counts[lo..=hi].iter_mut() {
                    *cnt += 1;
                }
            }
            let mut band_slices: Vec<(u32, u32)> = alloc::vec![(0, 0); band_count];
            let mut total = 0u32;
            for (band, slot) in band_slices.iter_mut().enumerate() {
                *slot = (total, counts[band]);
                total += counts[band];
            }
            let mut band_edges: Vec<u32> = alloc::vec![0u32; total as usize];
            let mut cursor: Vec<u32> = band_slices.iter().map(|(o, _)| *o).collect();
            for (i, &(lo, hi)) in spans_reg.iter().enumerate() {
                if lo == usize::MAX {
                    continue; // parallel edge, never registered
                }
                for band in lo..=hi {
                    band_edges[cursor[band] as usize] = i as u32;
                    cursor[band] += 1;
                }
            }
            Self {
                band_min_c: min_c,
                band_h,
                band_slices,
                band_edges,
            }
        }

        /// Pushes the (unsorted) crossing s-values of scanline `c` with the
        /// parity index's edges: for every band edge whose c-span covers `c`,
        /// intersect and evaluate `s = ix·ux + iy·uy` — the same guarded linear
        /// form the current-contour scan uses, so the crossing values are the
        /// chord parameters of the exact line–edge intersections.
        fn push_crossings_on_scanline(
            &self,
            prev_parity: &ContourParityIndex,
            nx: f64,
            ny: f64,
            c: f64,
            ux: f64,
            uy: f64,
            out: &mut Vec<f64>,
        ) {
            if self.band_slices.is_empty() {
                return;
            }
            let band = ((c - self.band_min_c) / self.band_h) as isize;
            if band < 0 || band as usize >= self.band_slices.len() {
                return;
            }
            let (off, len) = self.band_slices[band as usize];
            for &idx in &self.band_edges[off as usize..(off + len) as usize] {
                let (p0, p1) = prev_parity.edges[idx as usize];
                let c0 = p0[0] * nx + p0[1] * ny;
                let c1 = p1[0] * nx + p1[1] * ny;
                let denom = c1 - c0;
                if abs_f64(denom) > 1e-9 {
                    let t = (c - c0) / denom;
                    if (0.0..=1.0).contains(&t) {
                        let ix = p0[0] + t * (p1[0] - p0[0]);
                        let iy = p0[1] + t * (p1[1] - p0[1]);
                        out.push(ix * ux + iy * uy);
                    }
                }
            }
        }
    }

    fn collect_bridge_spans_inner_ref(
        min_span_length_mm: f64,
        current_contour: &PolygonContour2D,
        holes: &[PolygonContour2D],
        prev_parity: &ContourParityIndex,
        angle_rad: f64,
        spacing_mm: f64,
        fast: bool,
    ) -> Vec<BridgeSpanSegment> {
        let n_verts = current_contour.vertices.len();
        if n_verts < 3 || spacing_mm <= 0.05 {
            return Vec::new();
        }

        let ux = cos_f32(angle_rad as f32) as f64;
        let uy = sin_f32(angle_rad as f32) as f64;
        let nx = -uy;
        let ny = ux;

        let mut min_c = f64::MAX;
        let mut max_c = f64::MIN;
        for v in &current_contour.vertices {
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

        // LEAN: the caller owns the parity index; it is built once per angle
        // sweep (see `select_optimal_with_spans`) instead of per probe.
        // LEAN: c-band edge index over the current contour — each scanline only
        // tests edges whose [c0,c1] span covers c, instead of all n_verts edges.
        // Band width = spacing_mm; an edge is registered in every band it overlaps.
        let band_w = spacing_mm.max(1e-6);
        let n_bands = (((max_c - min_c) / band_w) as usize) + 1;
        let mut bands: Vec<Vec<u32>> = alloc::vec![Vec::new(); n_bands];
        for i in 0..n_verts {
            let p0 = current_contour.vertices[i];
            let p1 = current_contour.vertices[if i + 1 == n_verts { 0 } else { i + 1 }];
            let c0 = p0[0] * nx + p0[1] * ny;
            let c1 = p1[0] * nx + p1[1] * ny;
            if abs_f64(c1 - c0) <= 1e-9 {
                continue; // parallel to scanline: never crosses (same guard as before)
            }
            let lo = c0.min(c1);
            let hi = c0.max(c1);
            let b0 = (((lo - min_c) / band_w) as usize).min(n_bands - 1);
            let b1 = (((hi - min_c) / band_w) as usize).min(n_bands - 1);
            for b in b0..=b1 {
                bands[b].push(i as u32);
            }
        }

        // LEAN: per-hole c-band edge indices, built once (outside the scanline loop).
        let hole_bands: Vec<Vec<Vec<u32>>> = holes
            .iter()
            .map(|hole| {
                let h_verts = hole.vertices.len();
                let mut hb: Vec<Vec<u32>> = alloc::vec![Vec::new(); n_bands];
                if h_verts >= 3 {
                    for i in 0..h_verts {
                        let hp0 = hole.vertices[i];
                        let hp1 = hole.vertices[if i + 1 == h_verts { 0 } else { i + 1 }];
                        let hc0 = hp0[0] * nx + hp0[1] * ny;
                        let hc1 = hp1[0] * nx + hp1[1] * ny;
                        if abs_f64(hc1 - hc0) <= 1e-9 {
                            continue;
                        }
                        let lo = hc0.min(hc1);
                        let hi = hc0.max(hc1);
                        let b0 = (((lo - min_c) / band_w) as usize).min(n_bands - 1);
                        let b1 = (((hi - min_c) / band_w) as usize).min(n_bands - 1);
                        for b in b0..=b1 {
                            hb[b].push(i as u32);
                        }
                    }
                }
                hb
            })
            .collect();

        // CLAIM-311: general-angle sorted-crossing fast path. For non-zero
        // sweep angles the +X-ray parity query set varies per sample, but the
        // even-odd inside test is ray-direction-invariant at generic points:
        // casting the ray along the chord direction +u makes the crossing set
        // a per-scanline constant (the line c intersects each prev edge at a
        // fixed s), collected once per scanline from a c-band CSR over the
        // parity index's edges (Lean `toggle_band_covered` — the band visit
        // set is a superset of the toggling set) and answered per sample with
        // the SAME monotone pointer walk already proven correct for CLAIM-309
        // (Lean `walkLe_count_gt` / `walk_parity_correct` — strict-greater
        // parity is order-invariant, `parityGt_perm`). Angle 0 keeps its
        // dedicated path (bit-exact pinned: different crossing arithmetic);
        // `fast = false` keeps the legacy per-sample band scan verbatim.
        let scan_xing = if fast && uy != 0.0 {
            Some(ScanlineCrossingIndexRef::build(prev_parity, nx, ny))
        } else {
            None
        };

        let mut spans = Vec::new();
        let mut s_hits: Vec<f64> = Vec::new();
        let mut kept_buf: Vec<f64> = Vec::new();
        let mut base_intervals: Vec<(f64, f64)> = Vec::new();
        let mut hole_s_hits: Vec<f64> = Vec::new();
        let mut next_intervals: Vec<(f64, f64)> = Vec::new();
        let mut current_sub: Vec<(f64, f64)> = Vec::new();
        let mut split_buf: Vec<(f64, f64)> = Vec::new();
        let mut crossings: Vec<f64> = Vec::new();
        let mut c = min_c + 0.5 * spacing_mm;
        let sample_step = (spacing_mm * 0.5).max(0.10);

        while c < max_c {
            s_hits.clear();

            let band = (((c - min_c) / band_w) as usize).min(n_bands - 1);
            for &ei in &bands[band] {
                let i = ei as usize;
                let p0 = current_contour.vertices[i];
                let p1 = current_contour.vertices[if i + 1 == n_verts { 0 } else { i + 1 }];

                let c0 = p0[0] * nx + p0[1] * ny;
                let c1 = p1[0] * nx + p1[1] * ny;

                let denom = c1 - c0;
                if abs_f64(denom) > 1e-9 {
                    let t = (c - c0) / denom;
                    if (0.0..=1.0).contains(&t) {
                        let ix = p0[0] + t * (p1[0] - p0[0]);
                        let iy = p0[1] + t * (p1[1] - p0[1]);
                        s_hits.push(ix * ux + iy * uy);
                    }
                }
            }

            // LEAN: sort + O(k) sliding-window dedup. Exact same semantics as
            // the old `s_hits.iter().any(|prev| (prev-s).abs() < 1e-4)` filter
            // applied during collection (after sorting, prev <= s, so only
            // kept hits in (s-1e-4, s) matter). Must run BEFORE the parity
            // check, exactly like the original inline dedup did.
            s_hits.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
            {
                kept_buf.clear();
                let mut w0 = 0usize;
                for &s in s_hits.iter() {
                    while w0 < kept_buf.len() && kept_buf[w0] <= s - 1e-4 {
                        w0 += 1;
                    }
                    if w0 < kept_buf.len() {
                        continue; // within 1e-4 of an earlier kept hit
                    }
                    kept_buf.push(s);
                }
                core::mem::swap(&mut s_hits, &mut kept_buf);
            }

            if s_hits.len() % 2 != 0 {
                c += spacing_mm;
                continue;
            }

            base_intervals.clear();
            for pair in s_hits.as_chunks::<2>().0 {
                base_intervals.push((pair[0], pair[1]));
            }

            // Subtract all inner holes from the base intervals
            if !holes.is_empty() && !base_intervals.is_empty() {
                for (hole, h_bands) in holes.iter().zip(&hole_bands) {
                    let h_verts = hole.vertices.len();
                    if h_verts < 3 {
                        continue;
                    }
                    hole_s_hits.clear();
                    let hband = (((c - min_c) / band_w) as usize).min(n_bands - 1);
                    for &ei in &h_bands[hband] {
                        let i = ei as usize;
                        let hp0 = hole.vertices[i];
                        let hp1 = hole.vertices[if i + 1 == h_verts { 0 } else { i + 1 }];
                        let hc0 = hp0[0] * nx + hp0[1] * ny;
                        let hc1 = hp1[0] * nx + hp1[1] * ny;
                        let hdenom = hc1 - hc0;
                        if abs_f64(hdenom) > 1e-9 {
                            let ht = (c - hc0) / hdenom;
                            if (0.0..=1.0).contains(&ht) {
                                let hix = hp0[0] + ht * (hp1[0] - hp0[0]);
                                let hiy = hp0[1] + ht * (hp1[1] - hp0[1]);
                                hole_s_hits.push(hix * ux + hiy * uy);
                            }
                        }
                    }
                    hole_s_hits
                        .sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
                    {
                        kept_buf.clear();
                        let mut w0 = 0usize;
                        for &s in hole_s_hits.iter() {
                            while w0 < kept_buf.len() && kept_buf[w0] <= s - 1e-4 {
                                w0 += 1;
                            }
                            if w0 < kept_buf.len() {
                                continue;
                            }
                            kept_buf.push(s);
                        }
                        core::mem::swap(&mut hole_s_hits, &mut kept_buf);
                    }
                    if hole_s_hits.len() % 2 != 0 {
                        continue;
                    }

                    next_intervals.clear();
                    for &(int_s0, int_s1) in base_intervals.iter() {
                        current_sub.clear();
                        current_sub.push((int_s0, int_s1));
                        for h_pair in hole_s_hits.as_chunks::<2>().0 {
                            let hs0 = h_pair[0];
                            let hs1 = h_pair[1];
                            split_buf.clear();
                            for &(cs0, cs1) in current_sub.iter() {
                                if hs1 <= cs0 || hs0 >= cs1 {
                                    split_buf.push((cs0, cs1));
                                } else {
                                    if hs0 > cs0 + 0.05 {
                                        split_buf.push((cs0, hs0));
                                    }
                                    if hs1 < cs1 - 0.05 {
                                        split_buf.push((hs1, cs1));
                                    }
                                }
                            }
                            core::mem::swap(&mut current_sub, &mut split_buf);
                        }
                        next_intervals.extend_from_slice(&current_sub);
                    }
                    core::mem::swap(&mut base_intervals, &mut next_intervals);
                }
            }

            // CLAIM-309: angle-0 sorted-crossing fast path. For `uy == 0.0`
            // (exactly the angle-0.0 candidate; `sin_f32(0.0) == 0.0` exact)
            // the query height `py = c*ny + s*uy` equals `c` bit-exactly for
            // every sample, so the even-odd crossing set is a per-chord
            // constant: build + sort it ONCE here and answer each sample with
            // an O(1) amortized pointer walk instead of a full band scan.
            // Bit-exact equivalence: the crossing values are the same
            // expressions `point_in_solid_parity` evaluates, parity is
            // order-invariant (Lean `parityGt_perm`), and on the ascending
            // list `(m - ptr) % 2` is exactly the strict-greater count
            // (Lean `walk_parity_correct`). Other angles keep the original
            // per-sample band scan (`py` varies along the chord there).
            let angle0 = fast && uy == 0.0 && !base_intervals.is_empty();
            let general_fast = fast && uy != 0.0 && !base_intervals.is_empty();
            crossings.clear();
            let mut m_cross = 0usize;
            if angle0 {
                prev_parity.push_crossings_at_y(c, &mut crossings);
                crossings.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
                m_cross = crossings.len();
            } else if general_fast {
                if let Some(ref sx) = scan_xing {
                    sx.push_crossings_on_scanline(prev_parity, nx, ny, c, ux, uy, &mut crossings);
                    crossings.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
                    m_cross = crossings.len();
                }
            }

            for &(s0, s1) in base_intervals.iter() {
                let chord_len = s1 - s0;
                if chord_len < min_span_length_mm {
                    continue;
                }

                // Sample chord to detect bridge intervals.
                // CLAIM-304 (design-doc Q5 fallback): the sample step is
                // DOUBLED from `spacing_mm * 0.5` to `spacing_mm`. A coarser
                // lattice detects each solid-to-air transition at most one
                // step late per side, so spans overestimate by <= 2*step and
                // stay anchored deeper in solid; the sag penalty
                // (delta proportional to L^4) is bounded by that
                // overestimate. Halves the ~8.9M parity queries per benchy
                // slice. Output change is documented + re-pinned (new md5 in
                // CLAIMS_LEDGER CLAIM-304).
                let sample_step = sample_step * 2.0;
                let num_samples = (chord_len / sample_step).max(2.0) as usize;
                let ds = chord_len / (num_samples as f64);

                let mut in_void = false;
                let mut void_start_s = s0;
                // Pointer into the sorted crossing list; reset per interval
                // (intervals are disjoint, so the reset costs O(m) and makes
                // the walk's monotonicity requirement local and trivial).
                let mut ptr = 0usize;

                for step in 0..=num_samples {
                    let s_curr = (s0 + (step as f64) * ds).min(s1);
                    let pt = [c * nx + s_curr * ux, c * ny + s_curr * uy];

                    let supported = if angle0 {
                        // Same px the parity path would use; along angle-0
                        // chords py == c bit-exactly, so the crossing list
                        // built above at height c is the exact candidate set.
                        let px = pt[0];
                        while ptr < m_cross && crossings[ptr] <= px {
                            ptr += 1;
                        }
                        (m_cross - ptr) % 2 == 1
                    } else if general_fast {
                        // CLAIM-311: ray along +u from the sample — crossings
                        // of the scanline with s' > s_curr decide the even-odd
                        // verdict (generic points; Lean `walk_parity_correct`
                        // on the sorted s-parameterized list).
                        while ptr < m_cross && crossings[ptr] <= s_curr {
                            ptr += 1;
                        }
                        (m_cross - ptr) % 2 == 1
                    } else {
                        prev_parity.point_in_solid_parity(pt)
                    };

                    if !supported && !in_void {
                        in_void = true;
                        void_start_s = s_curr;
                    } else if supported && in_void {
                        in_void = false;
                        let span_len = s_curr - void_start_s;
                        if span_len >= min_span_length_mm
                            && void_start_s > s0 + 0.05
                            && s_curr < s1 - 0.05
                        {
                            let p_start = [c * nx + void_start_s * ux, c * ny + void_start_s * uy];
                            let p_end = [c * nx + s_curr * ux, c * ny + s_curr * uy];
                            spans.push(BridgeSpanSegment {
                                p0: p_start,
                                p1: p_end,
                                s0: void_start_s,
                                s1: s_curr,
                                chord_s0: s0,
                                chord_s1: s1,
                                c,
                                ux,
                                uy,
                                nx,
                                ny,
                            });
                        }
                    }
                }
            }

            c += spacing_mm;
        }

        spans
    }

    fn spans_bits(
        spans: &[BridgeSpanSegment],
    ) -> Vec<(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64)> {
        spans
            .iter()
            .map(|s| {
                (
                    s.p0[0].to_bits(),
                    s.p0[1].to_bits(),
                    s.p1[0].to_bits(),
                    s.p1[1].to_bits(),
                    s.s0.to_bits(),
                    s.s1.to_bits(),
                    s.chord_s0.to_bits(),
                    s.chord_s1.to_bits(),
                    s.c.to_bits(),
                    s.ux.to_bits(),
                    s.uy.to_bits(),
                    0u64 ^ (s.nx.to_bits() as u64) ^ (s.ny.to_bits() as u64),
                )
            })
            .collect()
    }

    #[test]
    fn test_bridge_choist_matches_reference() {
        let mut seed: u64 = 0xDEAD_BEEF_CAFE_F00D;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let rect = |x0: f64, y0: f64, x1: f64, y1: f64| PolygonContour2D {
            vertices: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
            signed_area_mm2: (x1 - x0) * (y1 - y0),
        };
        let pass = BridgingPass::new(BridgeConfig::new_default());
        let angles = [
            0.0,
            core::f64::consts::PI * 0.25,
            core::f64::consts::PI * 0.5,
            core::f64::consts::PI * 0.75,
        ];

        // hand-built: square with a hole over a solid previous layer (bridge void)
        let current = rect(2.0, 2.0, 12.0, 12.0);
        let hole = rect(5.0, 5.0, 9.0, 9.0);
        let prev_solid = vec![rect(0.0, 0.0, 14.0, 4.0)]; // support only below y=4
        let mut cases: Vec<(
            PolygonContour2D,
            Vec<PolygonContour2D>,
            Vec<PolygonContour2D>,
        )> = vec![
            (current.clone(), vec![hole.clone()], prev_solid.clone()),
            (rect(0.0, 0.0, 20.0, 3.0), vec![], prev_solid.clone()),
            (
                rect(0.0, 0.0, 20.0, 20.0),
                vec![rect(4.0, 4.0, 16.0, 16.0), rect(6.0, 6.0, 8.0, 8.0)],
                vec![rect(0.0, 0.0, 20.0, 20.0)],
            ),
        ];
        // randomized: jagged current contour, random holes, random prev layer
        for _case in 0..20 {
            let cx0 = (rnd() % 40) as f64 * 0.25;
            let cy0 = (rnd() % 40) as f64 * 0.25;
            let n = 6 + (rnd() % 10) as usize;
            let mut verts = Vec::new();
            for k in 0..n {
                let a = 2.0 * core::f64::consts::PI * (k as f64) / (n as f64);
                let r = 4.0 + (rnd() % 40) as f64 * 0.1;
                verts.push([cx0 + r * a.cos(), cy0 + r * a.sin()]);
            }
            let area = PolygonContour2D::compute_signed_area(&verts);
            let cur = PolygonContour2D {
                vertices: verts,
                signed_area_mm2: area,
            };
            let mut holes = Vec::new();
            for _ in 0..(rnd() % 3) {
                let hx = cx0 + (rnd() % 30) as f64 * 0.1;
                let hy = cy0 + (rnd() % 30) as f64 * 0.1;
                holes.push(rect(
                    hx,
                    hy,
                    hx + 1.0 + (rnd() % 20) as f64 * 0.1,
                    hy + 1.0 + (rnd() % 20) as f64 * 0.1,
                ));
            }
            let mut prev = Vec::new();
            for _ in 0..(1 + rnd() % 2) {
                let px = (rnd() % 40) as f64 * 0.25;
                let py = (rnd() % 40) as f64 * 0.25;
                prev.push(rect(
                    px,
                    py,
                    px + 3.0 + (rnd() % 40) as f64 * 0.25,
                    py + 3.0 + (rnd() % 40) as f64 * 0.25,
                ));
            }
            cases.push((cur, holes, prev));
        }

        for (ci, (cur, holes, prev)) in cases.iter().enumerate() {
            let prev_parity = ContourParityIndex::new(prev);
            for &angle in &angles {
                for fast in [true, false] {
                    let spacing = 0.4;
                    let new = pass.collect_bridge_spans_inner(
                        cur,
                        holes,
                        &prev_parity,
                        angle,
                        spacing,
                        fast,
                    );
                    let old = collect_bridge_spans_inner_ref(
                        pass.config.min_span_length_mm,
                        cur,
                        holes,
                        &prev_parity,
                        angle,
                        spacing,
                        fast,
                    );
                    assert_eq!(
                        spans_bits(&new),
                        spans_bits(&old),
                        "case {ci} angle {angle} fast {fast}: span divergence (new {} vs ref {})",
                        new.len(),
                        old.len()
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests_extra {
    use alloc::vec;
    use crate::mesh_slicer::PolygonContour2D;
    use super::{BridgeConfig, BridgingPass};

    #[test]
    fn test_default() {
        let b = BridgeConfig::default();
        assert_eq!(b, BridgeConfig::new_default());
    }

    #[test]
    fn test_select_optimal_no_spans_small() {
        let small = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [1.0, 0.0]],
            signed_area_mm2: 0.0,
        };
        let prev = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };
        let pass = BridgingPass::new(BridgeConfig::new_default());
        let eval = pass.select_optimal_bridge_direction(&small, &[prev], 0.4);
        assert!(eval.is_none());
    }

    #[test]
    fn test_select_optimal_degenerate() {
        let degenerate = PolygonContour2D {
            vertices: vec![[5.0, 5.0], [5.0, 5.0], [5.0, 5.0]],
            signed_area_mm2: 0.0,
        };
        let prev = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };
        let pass = BridgingPass::new(BridgeConfig::new_default());
        let eval = pass.select_optimal_bridge_direction(&degenerate, &[prev], 0.4);
        let _ = eval;
    }

    #[test]
    fn test_select_optimal_real() {
        let current = PolygonContour2D {
            vertices: vec![[2.0, 2.0], [8.0, 2.0], [8.0, 8.0], [2.0, 8.0]],
            signed_area_mm2: 36.0,
        };
        let prev = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };
        let pass = BridgingPass::new(BridgeConfig::new_default());
        let eval = pass.select_optimal_bridge_direction(&current, &[prev], 0.4);
        let _ = eval;
    }

    #[test]
    fn test_generate_bridge_lines_empty_voids() {
        let pass = BridgingPass::new(BridgeConfig::new_default());
        let contour = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };
        let prev = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };
        let beads = pass.generate_bridge_lines(&contour, &[prev], 0.5, 0.2, 0.4);
        let _ = beads;
    }
}

#[cfg(test)]
mod parity_index_tests {
    use super::*;
    use alloc::vec;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PolygonContour2D {
        PolygonContour2D {
            vertices: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
            signed_area_mm2: (x1 - x0) * (y1 - y0),
        }
    }

    /// The indexed parity must equal the brute-force parity on a point grid,
    /// including points on bbox edges and inside nested/hole contours.
    #[test]
    fn parity_index_matches_brute_force() {
        let outer = rect(0.0, 0.0, 40.0, 40.0);
        let hole = rect(10.0, 10.0, 20.0, 20.0);
        let island = rect(12.0, 12.0, 18.0, 18.0);
        let far = rect(100.0, 100.0, 110.0, 110.0);
        let contours = [outer, hole, island, far];
        let idx = ContourParityIndex::new(&contours);
        let mut x = -2.0;
        while x <= 115.0 {
            let mut y = -2.0;
            while y <= 115.0 {
                let pt = [x, y];
                assert_eq!(
                    idx.point_in_solid_parity(pt),
                    point_in_solid_parity(pt, &contours),
                    "mismatch at {pt:?}"
                );
                y += 1.7;
            }
            x += 2.3;
        }
    }
}
