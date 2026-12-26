//! Cross-Layer Top/Bottom Solid Skin Detection & Region Decomposition (`solid_layers.rs`).
//!
//! Evaluates vertical layer stacks to identify areas requiring solid monotonic skin:
//! - Top Solid Skin: Region of Layer $i$ not covered by Layer $i+k$ for all $k \in 1..=N_{\text{top}}$ (roofs, upward slopes).
//! - Bottom Solid Skin: Region of Layer $i$ not supported by Layer $i-k$ for all $k \in 1..=N_{\text{bottom}}$ (floors, downward overhangs).
//!
//! Implementation & Approximations:
//! Uses scanline-based interval decomposition across the active infill contour. Chords are sampled
//! at sub-millimeter intervals $ds \le w / 2$, and classified against above/below polygon sets.
//! Contiguous solid segments are emitted as monotonic solid skin (`Skin::SolidTop` / `Skin::SolidBottom`).
//! Internal core segments are classified as `SparseInternal` but emit nothing here: the configured
//! infill pattern generator owns sparse fill and only needs the classifier to know where not to go.
//! This avoids structural pillowing without requiring complex non-manifold CSG booleans.

extern crate alloc;
use alloc::vec::Vec;

use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent};
use crate::gyroid_infill::point_in_polygon;
use crate::infill_patterns::{build_scanline_bands_from_cvals_into, ScanParityIndex};
use crate::mesh_slicer::PolygonContour2D;
use vectra_core::math::{abs_f64, ceil_f64, cos_f32, sin_f32, sqrt_f64};

/// Classification of a subsegment along an infill scanline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfillRegionKind {
    TopSurface,
    SolidTop,
    SolidBottom,
    SparseInternal,
}

/// Configuration parameters for cross-layer solid skin detection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolidLayersConfig {
    pub solid_layers_top: usize,
    pub solid_layers_bottom: usize,
    pub sample_step_mm: f64,
}

impl Default for SolidLayersConfig {
    fn default() -> Self {
        Self::new_default()
    }
}

impl SolidLayersConfig {
    pub const fn new(solid_layers_top: usize, solid_layers_bottom: usize) -> Self {
        Self {
            solid_layers_top,
            solid_layers_bottom,
            sample_step_mm: 0.20,
        }
    }

    pub const fn new_default() -> Self {
        Self::new(4, 3)
    }
}

/// `floor` for `f64` (this crate is `no_std`, so `f64::floor` is unavailable).
#[inline(always)]
fn sort_f64_small(slice: &mut [f64]) {
    let n = slice.len();
    if n <= 16 {
        for i in 1..n {
            let key = slice[i];
            let mut j = i;
            while j > 0 && slice[j - 1] > key {
                slice[j] = slice[j - 1];
                j -= 1;
            }
            slice[j] = key;
        }
    } else {
        slice.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
    }
}

fn floor_to_i64(x: f64) -> i64 {
    let i = x as i64;
    if x < (i as f64) {
        i - 1
    } else {
        i
    }
}

/// Axis-aligned bounds of a planar contour, used to reject containment tests with four
/// comparisons before paying for the full ray cast.
#[derive(Clone, Copy, Debug)]
struct PolyBbox {
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl PolyBbox {
    #[inline]
    fn of(poly: &PolygonContour2D) -> Self {
        Self::of_verts(&poly.vertices)
    }

    fn of_verts(verts: &[[f64; 2]]) -> Self {
        let mut b = Self {
            min_x: f64::MAX,
            min_y: f64::MAX,
            max_x: f64::MIN,
            max_y: f64::MIN,
        };
        for v in verts {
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

    /// Necessary (not sufficient) condition for `point_in_polygon` to hold.
    #[inline(always)]
    fn may_contain(&self, pt: [f64; 2]) -> bool {
        pt[0] >= self.min_x && pt[0] <= self.max_x && pt[1] >= self.min_y && pt[1] <= self.max_y
    }
}

/// Horizontal ray-cast containment over a contour whose edges are bucketed by
/// 1 mm `y` bands. Every edge the full scan would test but reject is absent from
/// the bucket, so the surviving edges produce the same parity as a full ray cast.
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct PolyBandEdge {
    x_lo: f32,
    x_hi: f32,
    edge: u32,
}

#[derive(Clone, Copy)]
struct EdgeIndex {
    /// `y` coordinate of bucket 0 (`floor` of the contour's minimum `y`).
    origin_y: f64,
    /// Number of 1 mm bands.
    band_count: usize,
    /// Base offset into `LayerCoverageIndex::all_band_off` (length `band_count + 1`).
    off_base: u32,
    /// Base offset into `LayerCoverageIndex::all_band_edges`.
    edges_base: u32,
}

impl EdgeIndex {
    fn push_into(
        poly: &PolygonContour2D,
        all_band_off: &mut Vec<u32>,
        all_band_edges: &mut Vec<PolyBandEdge>,
    ) -> Self {
        Self::push_into_verts(&poly.vertices, all_band_off, all_band_edges)
    }

    fn push_into_verts(
        verts: &[[f64; 2]],
        all_band_off: &mut Vec<u32>,
        all_band_edges: &mut Vec<PolyBandEdge>,
    ) -> Self {
        let n = verts.len();
        if n < 3 {
            return Self {
                origin_y: 0.0,
                band_count: 0,
                off_base: 0,
                edges_base: 0,
            };
        }
        let mut min_y = f64::MAX;
        let mut max_y = f64::MIN;
        for v in verts {
            if v[1] < min_y {
                min_y = v[1];
            }
            if v[1] > max_y {
                max_y = v[1];
            }
        }

        let origin_y = floor_to_i64(min_y) as f64;
        let band_count = (floor_to_i64(max_y - origin_y) as usize).saturating_add(1);
        let last_band = band_count - 1;
        let off_base = all_band_off.len();
        let edges_base = all_band_edges.len();
        all_band_off.resize(off_base + band_count + 1, 0);
        {
            let band_off = &mut all_band_off[off_base..off_base + band_count + 1];
            for i in 0..n {
                let a = verts[if i == 0 { n - 1 } else { i - 1 }][1];
                let b = verts[i][1];
                let first = floor_to_i64(a.min(b) - origin_y).max(0) as usize;
                let last = (floor_to_i64(a.max(b) - origin_y).max(0) as usize).min(last_band);
                if first <= last {
                    for c in &mut band_off[first + 1..=last + 1] {
                        *c += 1;
                    }
                }
            }
            let mut total = 0u32;
            for i in 0..band_count {
                let c = band_off[i + 1];
                band_off[i] = total;
                total += c;
            }
            band_off[band_count] = total;
            all_band_edges.resize(edges_base + total as usize, PolyBandEdge::default());
            let band_edges = &mut all_band_edges[edges_base..edges_base + total as usize];
            for i in 0..n {
                // Edge `i` joins vertex `i - 1` to vertex `i`, matching the ray-cast pairing below.
                let va = verts[if i == 0 { n - 1 } else { i - 1 }];
                let vb = verts[i];
                let a = va[1];
                let b = vb[1];
                let first = floor_to_i64(a.min(b) - origin_y).max(0) as usize;
                let last = (floor_to_i64(a.max(b) - origin_y).max(0) as usize).min(last_band);
                if first <= last {
                    let entry = PolyBandEdge {
                        x_lo: va[0].min(vb[0]) as f32,
                        x_hi: va[0].max(vb[0]) as f32,
                        edge: i as u32,
                    };
                    for c in &mut band_off[first..=last] {
                        band_edges[*c as usize] = entry;
                        *c += 1;
                    }
                }
            }
            for i in (1..=band_count).rev() {
                band_off[i] = band_off[i - 1];
            }
            band_off[0] = 0;
            for b in 0..band_count {
                let lo = band_off[b] as usize;
                let hi = band_off[b + 1] as usize;
                let slice = &mut band_edges[lo..hi];
                if slice.len() > 1 {
                    if slice.len() <= 24 {
                        for k in 1..slice.len() {
                            let key = slice[k];
                            let mut m = k;
                            while m > 0 && slice[m - 1].x_lo > key.x_lo {
                                slice[m] = slice[m - 1];
                                m -= 1;
                            }
                            slice[m] = key;
                        }
                    } else {
                        slice.sort_unstable_by(|a, b| a.x_lo.total_cmp(&b.x_lo));
                    }
                }
            }
        }

        Self {
            origin_y,
            band_count,
            off_base: off_base as u32,
            edges_base: edges_base as u32,
        }
    }

    #[inline]
    fn contains(
        &self,
        pt: [f64; 2],
        verts: &[[f64; 2]],
        all_band_off: &[u32],
        all_band_edges: &[PolyBandEdge],
    ) -> bool {
        let n = verts.len();
        if n < 3 || self.band_count == 0 {
            return false;
        }
        let band = floor_to_i64(pt[1] - self.origin_y).max(0) as usize;
        if band >= self.band_count {
            return false;
        }
        let off_base = self.off_base as usize;
        let edges_base = self.edges_base as usize;
        let start = edges_base + all_band_off[off_base + band] as usize;
        let end = edges_base + all_band_off[off_base + band + 1] as usize;

        let (px, py) = (pt[0], pt[1]);
        let px_lo_f = (px - 1e-3) as f32;
        let mut inside = false;
        for &entry in &all_band_edges[start..end] {
            crate::perf_profile::count_work(crate::perf_profile::WorkSlot::Domain0, 1);
            if entry.x_hi < px_lo_f {
                continue;
            }
            let i = entry.edge as usize;
            let j = if i == 0 { n - 1 } else { i - 1 };
            let (xi, yi) = (verts[i][0], verts[i][1]);
            let (xj, yj) = (verts[j][0], verts[j][1]);
            if (yi > py) != (yj > py) {
                if px >= xi.max(xj) {
                    continue;
                }
                if px < xi.min(xj) {
                    inside = !inside;
                } else {
                    crate::perf_profile::count_work(crate::perf_profile::WorkSlot::FpTrans, 1);
                    if px < (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi {
                        inside = !inside;
                    }
                }
            }
        }
        inside
    }

    /// Bit-identical 3-column variant of `contains` for a shared `py` row.
    /// Evaluates `(x0, py)`, `(x1, py)`, `(x2, py)` in a single Y-band edge scan,
    /// computing each Y-straddling edge's X crossing at most once.
    #[inline]
    fn contains3(
        &self,
        xs: [f64; 3],
        py: f64,
        verts: &[[f64; 2]],
        all_band_off: &[u32],
        all_band_edges: &[PolyBandEdge],
    ) -> [bool; 3] {
        let n = verts.len();
        if n < 3 || self.band_count == 0 {
            return [false; 3];
        }
        let band = floor_to_i64(py - self.origin_y).max(0) as usize;
        if band >= self.band_count {
            return [false; 3];
        }
        let off_base = self.off_base as usize;
        let edges_base = self.edges_base as usize;
        let start = edges_base + all_band_off[off_base + band] as usize;
        let end = edges_base + all_band_off[off_base + band + 1] as usize;

        let x_lo_q = xs[0].min(xs[1]).min(xs[2]);
        let x_hi_q = xs[0].max(xs[1]).max(xs[2]);
        let x_lo_q_f = (x_lo_q - 1e-3) as f32;
        let mut inside = [false; 3];
        for &entry in &all_band_edges[start..end] {
            crate::perf_profile::count_work(crate::perf_profile::WorkSlot::Domain0, 1);
            if entry.x_hi < x_lo_q_f {
                continue;
            }
            let i = entry.edge as usize;
            let j = if i == 0 { n - 1 } else { i - 1 };
            let (xi, yi) = (verts[i][0], verts[i][1]);
            let (xj, yj) = (verts[j][0], verts[j][1]);
            if (yi > py) != (yj > py) {
                let e_max_x = xi.max(xj);
                if x_lo_q >= e_max_x {
                    continue;
                }
                let e_min_x = xi.min(xj);
                if x_hi_q < e_min_x {
                    inside[0] = !inside[0];
                    inside[1] = !inside[1];
                    inside[2] = !inside[2];
                } else {
                    crate::perf_profile::count_work(crate::perf_profile::WorkSlot::FpTrans, 1);
                    let x_hit = (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi;
                    if xs[0] < x_hit {
                        inside[0] = !inside[0];
                    }
                    if xs[1] < x_hit {
                        inside[1] = !inside[1];
                    }
                    if xs[2] < x_hit {
                        inside[2] = !inside[2];
                    }
                }
            }
        }
        inside
    }

    /// Adds exact intersection parameters for polygon edges crossing `a`–`b`.
    /// The y buckets restrict the work to edges whose vertical range overlaps the
    /// segment; duplicate candidates from multiple buckets are removed before testing.
    /// Returns `true` iff no edge crossed, touched an endpoint, or was collinear
    /// with `[a, b]` (enables sound Jordan-curve hint propagation across
    /// contiguous polyline segments).
    fn add_segment_intersections_checked(
        &self,
        a: [f64; 2],
        b: [f64; 2],
        verts: &[[f64; 2]],
        all_band_off: &[u32],
        all_band_edges: &[PolyBandEdge],
        out: &mut Vec<f64>,
        _candidates: &mut Vec<u32>,
    ) -> bool {
        let n = verts.len();
        if n < 3 || self.band_count == 0 {
            return true;
        }

        let path_min_y = a[1].min(b[1]);
        let path_max_y = a[1].max(b[1]);
        if path_max_y < self.origin_y {
            return true;
        }
        let first_band = floor_to_i64(path_min_y - self.origin_y).max(0) as usize;
        if first_band >= self.band_count {
            return true;
        }
        let last_band =
            (floor_to_i64(path_max_y - self.origin_y).max(0) as usize).min(self.band_count - 1);

        let rx = b[0] - a[0];
        let ry = b[1] - a[1];
        let path_min_x = a[0].min(b[0]);
        let path_max_x = a[0].max(b[0]);
        let path_len_sq = rx * rx + ry * ry;
        if path_len_sq <= 1e-24 {
            return false;
        }

        let mut clean = true;
        let off_base = self.off_base as usize;
        let edges_base = self.edges_base as usize;
        let use_slab = (last_band - first_band) >= 3 && ry.abs() > 1e-12;
        let inv_ry = if use_slab { 1.0 / ry } else { 0.0 };
        for band in first_band..=last_band {
            let (b_min_x, b_max_x) = if use_slab {
                let y0 = self.origin_y + band as f64;
                let y1 = y0 + 1.0;
                let t0 = ((y0 - a[1]) * inv_ry).clamp(0.0, 1.0);
                let t1 = ((y1 - a[1]) * inv_ry).clamp(0.0, 1.0);
                let x0 = a[0] + t0 * rx;
                let x1 = a[0] + t1 * rx;
                (x0.min(x1) - 1e-5, x0.max(x1) + 1e-5)
            } else {
                (path_min_x, path_max_x)
            };
            let b_min_x_f = (b_min_x - 1e-3) as f32;
            let b_max_x_f = (b_max_x + 1e-3) as f32;
            let slice_start = edges_base + all_band_off[off_base + band] as usize;
            let slice_end = edges_base + all_band_off[off_base + band + 1] as usize;
            for &entry in &all_band_edges[slice_start..slice_end] {
                if entry.x_lo > b_max_x_f {
                    break;
                }
                if entry.x_hi < b_min_x_f {
                    continue;
                }
                let i = entry.edge as usize;
                let j = if i == 0 { n - 1 } else { i - 1 };
                let p = verts[j];
                let q = verts[i];
                if p[0].min(q[0]) > b_max_x
                    || p[0].max(q[0]) < b_min_x
                    || p[1].min(q[1]) > path_max_y
                    || p[1].max(q[1]) < path_min_y
                {
                    continue;
                }

                let sx = q[0] - p[0];
                let sy = q[1] - p[1];
                let pax = p[0] - a[0];
                let pay = p[1] - a[1];
                let denom = rx * sy - ry * sx;
                if denom.abs() > 1e-12 {
                    let t_num = pax * sy - pay * sx;
                    let u_num = pax * ry - pay * rx;
                    let (tn, un, d) = if denom > 0.0 {
                        (t_num, u_num, denom)
                    } else {
                        (-t_num, -u_num, -denom)
                    };
                    let lo = -1e-9 * d;
                    let hi = (1.0 + 1e-9) * d;
                    if tn >= lo && tn <= hi && un >= lo && un <= hi {
                        clean = false;
                    }
                    if un < 0.0 || un > d || tn <= 0.0 || tn >= d {
                        continue;
                    }
                    let t = tn / d;
                    if t > 1e-12 && t < 1.0 - 1e-12 {
                        out.push(t);
                    }
                } else if (pax * ry - pay * rx).abs() <= 1e-12 {
                    clean = false;
                    // Collinear overlap can begin or end at either polygon-edge endpoint.
                    for vertex in [p, q] {
                        let t = ((vertex[0] - a[0]) * rx + (vertex[1] - a[1]) * ry) / path_len_sq;
                        if t > 1e-12 && t < 1.0 - 1e-12 {
                            out.push(t);
                        }
                    }
                }
            }
        }
        clean
    }
}

/// A lookahead layer's contours paired with their bounds, so a point can be checked
/// for coverage without a ray cast against every contour on that layer.
const POLY_BAND_INV: f64 = 0.5; // 2.0 mm Y bands for LayerCoverage CSR
const POLY_BAND_MIN_POLYS: usize = 16;

const COV_ORACLE_DIM: usize = 256;
const COV_ORACLE_WORDS_PER_ROW: usize = COV_ORACLE_DIM / 32; // 4 u64s/row = 128 2-bit cells
pub(crate) const COV_ORACLE_EMPTY: u8 = 0;
pub(crate) const COV_ORACLE_SOLID: u8 = 1;
pub(crate) const COV_ORACLE_BOUNDARY: u8 = 2;

/// Exact 2-bit conservative spatial cell oracle (`4 KiB` inline, zero heap allocs)
/// for `LayerCoverageIndex`: non-boundary cells are provably constant (`ALL_SOLID`
/// or `ALL_EMPTY`), while `BOUNDARY` cells fall back to exact `EdgeIndex` scans.
struct CoverageCellOracle {
    bits: [u64; COV_ORACLE_DIM * COV_ORACLE_WORDS_PER_ROW],
    gx_min: f64,
    gy_min: f64,
    gx_max: f64,
    gy_max: f64,
    inv_cell: f64,
    valid: bool,
}

impl CoverageCellOracle {
    const fn empty() -> Self {
        Self {
            bits: [0u64; COV_ORACLE_DIM * COV_ORACLE_WORDS_PER_ROW],
            gx_min: 0.0,
            gy_min: 0.0,
            gx_max: 0.0,
            gy_max: 0.0,
            inv_cell: 0.0,
            valid: false,
        }
    }

    #[inline(always)]
    fn get(&self, cx: usize, cy: usize) -> u8 {
        let w = cy * COV_ORACLE_WORDS_PER_ROW + (cx >> 5);
        let sh = (cx & 31) << 1;
        ((self.bits[w] >> sh) & 3) as u8
    }


    #[inline(always)]
    fn classify_point(&self, p: [f64; 2]) -> u8 {
        if !self.valid {
            return COV_ORACLE_BOUNDARY;
        }
        if p[0] < self.gx_min || p[0] >= self.gx_max || p[1] < self.gy_min || p[1] >= self.gy_max {
            return COV_ORACLE_EMPTY;
        }
        let cx = (((p[0] - self.gx_min) * self.inv_cell) as usize).min(COV_ORACLE_DIM - 1);
        let cy = (((p[1] - self.gy_min) * self.inv_cell) as usize).min(COV_ORACLE_DIM - 1);
        self.get(cx, cy)
    }

    /// Tri-state segment classification:
    /// - `0` (`COV_ORACLE_EMPTY`): all touched cells are non-boundary and `a` is EMPTY (wholly air).
    /// - `1` (`COV_ORACLE_SOLID`): all touched cells are non-boundary and `a` is SOLID (wholly solid).
    /// - `2` (`COV_ORACLE_BOUNDARY`): at least one touched cell is BOUNDARY (or oracle invalid).
    #[inline]
    fn classify_segment(&self, a: [f64; 2], b: [f64; 2]) -> u8 {
        if !self.segment_clear_of_boundary(a, b) {
            return COV_ORACLE_BOUNDARY;
        }
        if self.classify_point(a) == COV_ORACLE_SOLID {
            COV_ORACLE_SOLID
        } else {
            COV_ORACLE_EMPTY
        }
    }

    /// Tri-state AABB classification:
    /// - `COV_ORACLE_EMPTY`: completely outside grid, or wholly inside grid with zero boundary cells and EMPTY.
    /// - `COV_ORACLE_SOLID`: wholly inside grid with zero boundary cells and SOLID.
    /// - `COV_ORACLE_BOUNDARY`: intersects a boundary cell, straddles grid edge, or oracle invalid.
    #[inline]
    fn classify_aabb(&self, min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> u8 {
        if !self.valid {
            return COV_ORACLE_BOUNDARY;
        }
        if max_x < self.gx_min || min_x >= self.gx_max || max_y < self.gy_min || min_y >= self.gy_max {
            return COV_ORACLE_EMPTY;
        }
        if !self.aabb_clear_of_boundary(min_x, min_y, max_x, max_y) {
            return COV_ORACLE_BOUNDARY;
        }
        if min_x < self.gx_min || max_x >= self.gx_max || min_y < self.gy_min || max_y >= self.gy_max {
            return COV_ORACLE_BOUNDARY;
        }
        if self.classify_point([min_x, min_y]) == COV_ORACLE_SOLID {
            COV_ORACLE_SOLID
        } else {
            COV_ORACLE_EMPTY
        }
    }

    #[inline]
    fn aabb_clear_of_boundary(&self, min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> bool {
        if !self.valid {
            return false;
        }
        if max_x < self.gx_min || min_x >= self.gx_max || max_y < self.gy_min || min_y >= self.gy_max {
            return true;
        }
        let max_idx = (COV_ORACLE_DIM - 1) as i64;
        let cx0 = floor_to_i64((min_x - self.gx_min) * self.inv_cell).clamp(0, max_idx) as usize;
        let cx1 = floor_to_i64((max_x - self.gx_min) * self.inv_cell).clamp(0, max_idx) as usize;
        let cy0 = floor_to_i64((min_y - self.gy_min) * self.inv_cell).clamp(0, max_idx) as usize;
        let cy1 = floor_to_i64((max_y - self.gy_min) * self.inv_cell).clamp(0, max_idx) as usize;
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
                if (self.bits[cy * COV_ORACLE_WORDS_PER_ROW + w0] & mask) != 0 {
                    return false;
                }
            }
        } else {
            let lo_mask = 0xAAAA_AAAA_AAAA_AAAAu64 << ((cx0 & 31) << 1);
            let hi_cnt = (cx1 & 31) + 1;
            let hi_mask = if hi_cnt == 32 {
                0xAAAA_AAAA_AAAA_AAAAu64
            } else {
                ((1u64 << (hi_cnt << 1)) - 1) & 0xAAAA_AAAA_AAAA_AAAAu64
            };
            for cy in cy0..=cy1 {
                let row_base = cy * COV_ORACLE_WORDS_PER_ROW;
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
        }
        true
    }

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
        let max_idx = (COV_ORACLE_DIM - 1) as i64;
        let cx0 = floor_to_i64((ax0 - self.gx_min) * self.inv_cell).clamp(0, max_idx) as usize;
        let cx1 = floor_to_i64((ax1 - self.gx_min) * self.inv_cell).clamp(0, max_idx) as usize;
        let cy0 = floor_to_i64((ay0 - self.gy_min) * self.inv_cell).clamp(0, max_idx) as usize;
        let cy1 = floor_to_i64((ay1 - self.gy_min) * self.inv_cell).clamp(0, max_idx) as usize;
        // Wave-197: Exact per-row line-strip bitmask traversal for diagonal segments.
        // Instead of testing the entire 2D AABB [cx0..=cx1] x [cy0..=cy1], clip the
        // segment to each grid row [cy, cy+1] and check only the touched columns.
        if cy1 > cy0 + 1 && cx1 > cx0 + 1 {
            let u0 = (a[0] - self.gx_min) * self.inv_cell;
            let v0 = (a[1] - self.gy_min) * self.inv_cell;
            let du = (b[0] - a[0]) * self.inv_cell;
            let dv = (b[1] - a[1]) * self.inv_cell;
            if dv.abs() > 1e-12 {
                let inv_dv = 1.0 / dv;
                let cx0_i = cx0 as i64;
                let cx1_i = cx1 as i64;
                for cy in cy0..=cy1 {
                    let y0 = cy as f64;
                    let y1 = (cy + 1) as f64;
                    let ta = ((y0 - v0) * inv_dv).clamp(0.0, 1.0);
                    let tb = ((y1 - v0) * inv_dv).clamp(0.0, 1.0);
                    let ua = u0 + ta * du;
                    let ub = u0 + tb * du;
                    let rx0 = floor_to_i64(ua.min(ub) - 1e-9).clamp(cx0_i, cx1_i) as usize;
                    let rx1 = floor_to_i64(ua.max(ub) + 1e-9).clamp(cx0_i, cx1_i) as usize;
                    let rw0 = rx0 >> 5;
                    let rw1 = rx1 >> 5;
                    let row_base = cy * COV_ORACLE_WORDS_PER_ROW;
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
                if (self.bits[cy * COV_ORACLE_WORDS_PER_ROW + w0] & mask) != 0 {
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
                let row_base = cy * COV_ORACLE_WORDS_PER_ROW;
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

/// Owned, lifetime-free spatial coverage index for one layer's contours.
pub struct LayerCoverageIndex {
    bounds: Vec<PolyBbox>,
    edges: Vec<EdgeIndex>,
    all_band_off: Vec<u32>,
    all_band_edges: Vec<PolyBandEdge>,
    poly_origin_y: f64,
    poly_band_count: usize,
    poly_band_off: Vec<u32>,
    poly_band_ids: Vec<u32>,
    cell_oracle: CoverageCellOracle,
}

impl LayerCoverageIndex {
    pub const fn empty() -> Self {
        Self {
            bounds: Vec::new(),
            edges: Vec::new(),
            all_band_off: Vec::new(),
            all_band_edges: Vec::new(),
            poly_origin_y: 0.0,
            poly_band_count: 0,
            poly_band_off: Vec::new(),
            poly_band_ids: Vec::new(),
            cell_oracle: CoverageCellOracle::empty(),
        }
    }

    pub fn build(polys: &[PolygonContour2D]) -> Self {
        let mut idx = Self::empty();
        idx.rebuild_from_polys(polys);
        idx
    }

    pub fn rebuild_from_polys(&mut self, polys: &[PolygonContour2D]) {
        self.bounds.clear();
        self.bounds.reserve(polys.len());
        self.bounds.extend(polys.iter().map(PolyBbox::of));
        let mut total_bands = 0usize;
        let mut total_edges = 0usize;
        for (poly, b) in polys.iter().zip(&self.bounds) {
            let n = poly.vertices.len();
            if n >= 3 && b.min_y.is_finite() && b.max_y.is_finite() && b.min_y <= b.max_y {
                let oy = floor_to_i64(b.min_y) as f64;
                let bc = (floor_to_i64(b.max_y - oy) as usize).saturating_add(1);
                let last_band = bc - 1;
                total_bands += bc + 1;
                for i in 0..n {
                    let a = poly.vertices[if i == 0 { n - 1 } else { i - 1 }][1];
                    let bv = poly.vertices[i][1];
                    let first = floor_to_i64(a.min(bv) - oy).max(0) as usize;
                    let last = (floor_to_i64(a.max(bv) - oy).max(0) as usize).min(last_band);
                    if first <= last {
                        total_edges += last - first + 1;
                    }
                }
            }
        }
        self.all_band_off.clear();
        self.all_band_off.reserve(total_bands);
        self.all_band_edges.clear();
        self.all_band_edges.reserve(total_edges);
        self.edges.clear();
        self.edges.reserve(polys.len());
        for poly in polys {
            self.edges.push(EdgeIndex::push_into(
                poly,
                &mut self.all_band_off,
                &mut self.all_band_edges,
            ));
        }
        self.rebuild_poly_bands(polys.len());
        self.rebuild_cell_oracle(LayerPolysRef::Polys(polys));
    }

    /// Rebuilds the coverage index directly from a flat [`crate::mesh_slicer::ContourSlab`]
    /// without allocating per-contour `Vec<[f64; 2]>` buffers.
    pub fn rebuild_from_slab(&mut self, slab: &crate::mesh_slicer::ContourSlab) {
        self.bounds.clear();
        self.bounds.reserve(slab.len());
        self.bounds
            .extend(slab.iter().map(|(verts, _)| PolyBbox::of_verts(verts)));
        let mut total_bands = 0usize;
        let mut total_edges = 0usize;
        for ((verts, _), b) in slab.iter().zip(&self.bounds) {
            let n = verts.len();
            if n >= 3 && b.min_y.is_finite() && b.max_y.is_finite() && b.min_y <= b.max_y {
                let oy = floor_to_i64(b.min_y) as f64;
                let bc = (floor_to_i64(b.max_y - oy) as usize).saturating_add(1);
                let last_band = bc - 1;
                total_bands += bc + 1;
                for i in 0..n {
                    let a = verts[if i == 0 { n - 1 } else { i - 1 }][1];
                    let bv = verts[i][1];
                    let first = floor_to_i64(a.min(bv) - oy).max(0) as usize;
                    let last = (floor_to_i64(a.max(bv) - oy).max(0) as usize).min(last_band);
                    if first <= last {
                        total_edges += last - first + 1;
                    }
                }
            }
        }
        self.all_band_off.clear();
        self.all_band_off.reserve(total_bands);
        self.all_band_edges.clear();
        self.all_band_edges.reserve(total_edges);
        self.edges.clear();
        self.edges.reserve(slab.len());
        for (verts, _) in slab.iter() {
            self.edges.push(EdgeIndex::push_into_verts(
                verts,
                &mut self.all_band_off,
                &mut self.all_band_edges,
            ));
        }
        self.rebuild_poly_bands(slab.len());
        self.rebuild_cell_oracle(LayerPolysRef::Slab(slab));
    }

    fn rebuild_poly_bands(&mut self, poly_count: usize) {
        if poly_count < POLY_BAND_MIN_POLYS {
            self.poly_origin_y = 0.0;
            self.poly_band_count = 0;
            self.poly_band_off.clear();
            self.poly_band_ids.clear();
            return;
        }
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for b in &self.bounds {
            if b.min_y.is_finite() && b.max_y.is_finite() && b.min_y <= b.max_y {
                min_y = min_y.min(b.min_y);
                max_y = max_y.max(b.max_y);
            }
        }
        if !min_y.is_finite() || !max_y.is_finite() {
            self.poly_origin_y = 0.0;
            self.poly_band_count = 0;
            self.poly_band_off.clear();
            self.poly_band_ids.clear();
            return;
        }
        let poly_origin_y = min_y;
        let raw_bands = (floor_to_i64((max_y - poly_origin_y) * POLY_BAND_INV) + 1).max(1) as usize;
        if raw_bands > 512 {
            self.poly_origin_y = 0.0;
            self.poly_band_count = 0;
            self.poly_band_off.clear();
            self.poly_band_ids.clear();
            return;
        }
        let last_band = raw_bands - 1;
        self.poly_band_off.clear();
        self.poly_band_off.resize(raw_bands + 1, 0);
        for b in &self.bounds {
            if !b.min_y.is_finite() || !b.max_y.is_finite() || b.min_y > b.max_y {
                continue;
            }
            let first = floor_to_i64((b.min_y - poly_origin_y) * POLY_BAND_INV).max(0) as usize;
            let last = (floor_to_i64((b.max_y - poly_origin_y) * POLY_BAND_INV).max(0) as usize)
                .min(last_band);
            if first <= last {
                for c in &mut self.poly_band_off[first + 1..=last + 1] {
                    *c += 1;
                }
            }
        }
        let mut total = 0u32;
        for i in 0..raw_bands {
            let c = self.poly_band_off[i + 1];
            self.poly_band_off[i] = total;
            total += c;
        }
        self.poly_band_off[raw_bands] = total;
        self.poly_band_ids.clear();
        self.poly_band_ids.resize(total as usize, 0);
        for (idx, b) in self.bounds.iter().enumerate() {
            if !b.min_y.is_finite() || !b.max_y.is_finite() || b.min_y > b.max_y {
                continue;
            }
            let first = floor_to_i64((b.min_y - poly_origin_y) * POLY_BAND_INV).max(0) as usize;
            let last = (floor_to_i64((b.max_y - poly_origin_y) * POLY_BAND_INV).max(0) as usize)
                .min(last_band);
            if first <= last {
                let id = idx as u32;
                for c in &mut self.poly_band_off[first..=last] {
                    self.poly_band_ids[*c as usize] = id;
                    *c += 1;
                }
            }
        }
        for i in (1..=raw_bands).rev() {
            self.poly_band_off[i] = self.poly_band_off[i - 1];
        }
        self.poly_band_off[0] = 0;
        self.poly_origin_y = poly_origin_y;
        self.poly_band_count = raw_bands;
    }

    fn rebuild_cell_oracle(&mut self, polys: LayerPolysRef<'_>) {
        self.cell_oracle.bits.fill(0);
        if polys.is_empty() || self.bounds.is_empty() {
            self.cell_oracle.valid = false;
            return;
        }
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for b in &self.bounds {
            if b.min_x.is_finite() && b.max_x.is_finite() && b.min_y.is_finite() && b.max_y.is_finite()
                && b.min_x <= b.max_x && b.min_y <= b.max_y
            {
                min_x = min_x.min(b.min_x);
                max_x = max_x.max(b.max_x);
                min_y = min_y.min(b.min_y);
                max_y = max_y.max(b.max_y);
            }
        }
        if !min_x.is_finite() || !max_x.is_finite() || !min_y.is_finite() || !max_y.is_finite() {
            self.cell_oracle.valid = false;
            return;
        }
        let margin = 1e-3;
        let gx_min = min_x - (margin + 0.05);
        let gy_min = min_y - (margin + 0.05);
        let span_x = (max_x + (margin + 0.05)) - gx_min;
        let span_y = (max_y + (margin + 0.05)) - gy_min;
        let cell = (span_x.max(span_y) / (COV_ORACLE_DIM as f64)).max(0.125);
        let inv_cell = 1.0 / cell;
        self.cell_oracle.gx_min = gx_min;
        self.cell_oracle.gy_min = gy_min;
        self.cell_oracle.gx_max = gx_min + cell * (COV_ORACLE_DIM as f64);
        self.cell_oracle.gy_max = gy_min + cell * (COV_ORACLE_DIM as f64);
        self.cell_oracle.inv_cell = inv_cell;
        self.cell_oracle.valid = true;

        // Wave-204: Fused single-pass O(E) boundary raster + prefix-XOR parity fill.
        // Zero poly_band/EdgeIndex lookups, zero crossing sorts, zero heap allocations.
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

        const TOGGLE_WORDS_PER_ROW: usize = COV_ORACLE_DIM / 64;
        let mut toggle = [0u64; COV_ORACLE_DIM * TOGGLE_WORDS_PER_ROW];
        let max_idx = (COV_ORACLE_DIM - 1) as i64;
        for pi in 0..polys.len() {
            let verts = polys.verts(pi);
            let n = verts.len();
            if n < 3 {
                continue;
            }
            for i in 0..n {
                let p = verts[if i == 0 { n - 1 } else { i - 1 }];
                let q = verts[i];
                let (xi, yi) = (q[0], q[1]);
                let (xj, yj) = (p[0], p[1]);
                let cx0 = floor_to_i64((xi.min(xj) - margin - gx_min) * inv_cell).clamp(0, max_idx) as usize;
                let cx1 = floor_to_i64((xi.max(xj) + margin - gx_min) * inv_cell).clamp(0, max_idx) as usize;
                let cy0 = floor_to_i64((yi.min(yj) - margin - gy_min) * inv_cell).clamp(0, max_idx) as usize;
                let cy1 = floor_to_i64((yi.max(yj) + margin - gy_min) * inv_cell).clamp(0, max_idx) as usize;
                for cy in cy0..=cy1 {
                    let row_base = cy * COV_ORACLE_WORDS_PER_ROW;
                    let w0 = cx0 >> 5;
                    let w1 = cx1 >> 5;
                    if w0 == w1 {
                        let count = cx1 - cx0 + 1;
                        let mask = if count == 32 {
                            0xAAAA_AAAA_AAAA_AAAAu64
                        } else {
                            (((1u64 << (count << 1)) - 1) & 0xAAAA_AAAA_AAAA_AAAAu64) << ((cx0 & 31) << 1)
                        };
                        self.cell_oracle.bits[row_base + w0] |= mask;
                    } else {
                        let lo_sh = (cx0 & 31) << 1;
                        self.cell_oracle.bits[row_base + w0] |= 0xAAAA_AAAA_AAAA_AAAAu64 << lo_sh;
                        for w in (w0 + 1)..w1 {
                            self.cell_oracle.bits[row_base + w] |= 0xAAAA_AAAA_AAAA_AAAAu64;
                        }
                        let hi_cnt = (cx1 & 31) + 1;
                        let hi_mask = if hi_cnt == 32 {
                            0xAAAA_AAAA_AAAA_AAAAu64
                        } else {
                            ((1u64 << (hi_cnt << 1)) - 1) & 0xAAAA_AAAA_AAAA_AAAAu64
                        };
                        self.cell_oracle.bits[row_base + w1] |= hi_mask;
                    }
                }
                if yi != yj {
                    let inv_dy = 1.0 / (yj - yi + 1e-12);
                    let dx = xj - xi;
                    for cy in cy0..=cy1 {
                        let y_mid = gy_min + (cy as f64 + 0.5) * cell;
                        if (yi > y_mid) != (yj > y_mid) {
                            let x = dx * (y_mid - yi) * inv_dy + xi;
                            let cx_tog = floor_to_i64((x - gx_min) * inv_cell + 0.5);
                            if cx_tog <= 0 {
                                toggle[cy * TOGGLE_WORDS_PER_ROW] ^= 1u64;
                            } else if (cx_tog as usize) < COV_ORACLE_DIM {
                                let c = cx_tog as usize;
                                toggle[cy * TOGGLE_WORDS_PER_ROW + (c >> 6)] ^= 1u64 << (c & 63);
                            }
                        }
                    }
                }
            }
        }

        // Pass 2: branchless 64-bit prefix-XOR per row, setting COV_ORACLE_SOLID
        // (even bit) on every non-boundary cell with odd crossing parity.
        for cy in 0..COV_ORACLE_DIM {
            let t_base = cy * TOGGLE_WORDS_PER_ROW;
            let row_base = cy * COV_ORACLE_WORDS_PER_ROW;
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
                    let b = self.cell_oracle.bits[row_base + (tw << 1)];
                    let non_bnd = !((b >> 1) & 0x5555_5555_5555_5555u64);
                    self.cell_oracle.bits[row_base + (tw << 1)] = b | (lo_bits & non_bnd);
                }
                let hi_bits = spread_32_to_64((t >> 32) as u32);
                if hi_bits != 0 {
                    let b = self.cell_oracle.bits[row_base + (tw << 1) + 1];
                    let non_bnd = !((b >> 1) & 0x5555_5555_5555_5555u64);
                    self.cell_oracle.bits[row_base + (tw << 1) + 1] = b | (hi_bits & non_bnd);
                }
            }
        }
    }


}

enum CoverageIndexRef<'a> {
    Owned(LayerCoverageIndex),
    Borrowed(&'a LayerCoverageIndex),
}

impl<'a> core::ops::Deref for CoverageIndexRef<'a> {
    type Target = LayerCoverageIndex;
    #[inline]
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Owned(idx) => idx,
            Self::Borrowed(idx) => idx,
        }
    }
}

#[derive(Clone, Copy)]
enum LayerPolysRef<'a> {
    Polys(&'a [PolygonContour2D]),
    Slab(&'a crate::mesh_slicer::ContourSlab),
}

impl<'a> LayerPolysRef<'a> {
    #[inline]
    fn len(self) -> usize {
        match self {
            Self::Polys(p) => p.len(),
            Self::Slab(s) => s.len(),
        }
    }

    #[inline]
    fn is_empty(self) -> bool {
        self.len() == 0
    }

    #[inline]
    fn verts(self, i: usize) -> &'a [[f64; 2]] {
        match self {
            Self::Polys(p) => &p[i].vertices,
            Self::Slab(s) => s.vertices(i),
        }
    }
}

pub(crate) struct LayerCoverage<'a> {
    polys: LayerPolysRef<'a>,
    index: CoverageIndexRef<'a>,
}

impl<'a> LayerCoverage<'a> {
    pub(crate) fn new(polys: &'a [PolygonContour2D]) -> Self {
        Self {
            polys: LayerPolysRef::Polys(polys),
            index: CoverageIndexRef::Owned(LayerCoverageIndex::build(polys)),
        }
    }

    pub(crate) fn from_borrowed(
        polys: &'a [PolygonContour2D],
        index: &'a LayerCoverageIndex,
    ) -> Self {
        Self {
            polys: LayerPolysRef::Polys(polys),
            index: CoverageIndexRef::Borrowed(index),
        }
    }

    pub(crate) fn from_slab(
        slab: &'a crate::mesh_slicer::ContourSlab,
        index: &'a LayerCoverageIndex,
    ) -> Self {
        Self {
            polys: LayerPolysRef::Slab(slab),
            index: CoverageIndexRef::Borrowed(index),
        }
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.polys.is_empty()
    }

    #[cfg(test)]
    #[inline]
    fn contains(&self, pt: [f64; 2]) -> bool {
        (0..self.polys.len()).any(|i| {
            let b = &self.index.bounds[i];
            b.may_contain(pt)
                && self.index.edges[i].contains(
                    pt,
                    self.polys.verts(i),
                    &self.index.all_band_off,
                    &self.index.all_band_edges,
                )
        })
    }

    /// Depth-aware coverage: `true` iff `pt` lies in solid material on this
    /// plane (inside an odd number of nested contours). Holes/voids (even
    /// depth) are subtracted, so a deck point under the cabin outer hull but
    /// inside the open cockpit void reads as air. An empty plane has depth 0
    /// and returns `false` (air), preserving `contains` empty semantics.
    #[inline(always)]
    pub(crate) fn is_provably_solid(&self, pt: [f64; 2]) -> bool {
        self.index.cell_oracle.classify_point(pt) == COV_ORACLE_SOLID
    }

    #[inline(always)]
    pub(crate) fn classify_point(&self, pt: [f64; 2]) -> u8 {
        if self.is_empty() {
            return COV_ORACLE_EMPTY;
        }
        self.index.cell_oracle.classify_point(pt)
    }

    #[inline(always)]
    pub(crate) fn segment_clear_of_boundary(&self, a: [f64; 2], b: [f64; 2]) -> bool {
        self.index.cell_oracle.segment_clear_of_boundary(a, b)
    }

    #[inline(always)]
    pub(crate) fn aabb_clear_of_boundary(&self, min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> bool {
        self.index.cell_oracle.aabb_clear_of_boundary(min_x, min_y, max_x, max_y)
    }

    #[inline(always)]
    pub(crate) fn classify_aabb(&self, min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> u8 {
        if self.is_empty() {
            return COV_ORACLE_EMPTY;
        }
        self.index.cell_oracle.classify_aabb(min_x, min_y, max_x, max_y)
    }

    #[inline]
    fn contains_solid(&self, pt: [f64; 2]) -> bool {
        match self.index.cell_oracle.classify_point(pt) {
            COV_ORACLE_SOLID => return true,
            COV_ORACLE_EMPTY => return false,
            _ => {}
        }
        if self.index.poly_band_count != 0 {
            let raw = floor_to_i64((pt[1] - self.index.poly_origin_y) * POLY_BAND_INV);
            if raw < 0 || raw as usize >= self.index.poly_band_count {
                return false;
            }
            let band = raw as usize;
            let start = self.index.poly_band_off[band] as usize;
            let end = self.index.poly_band_off[band + 1] as usize;
            let mut depth = 0usize;
            for &id in &self.index.poly_band_ids[start..end] {
                let i = id as usize;
                let b = &self.index.bounds[i];
                if b.may_contain(pt)
                    && self.index.edges[i].contains(
                        pt,
                        self.polys.verts(i),
                        &self.index.all_band_off,
                        &self.index.all_band_edges,
                    )
                {
                    depth += 1;
                }
            }
            return depth % 2 == 1;
        }
        let mut depth = 0usize;
        for i in 0..self.polys.len() {
            let b = &self.index.bounds[i];
            if b.may_contain(pt)
                && self.index.edges[i].contains(
                    pt,
                    self.polys.verts(i),
                    &self.index.all_band_off,
                    &self.index.all_band_edges,
                )
            {
                depth += 1;
            }
        }
        depth % 2 == 1
    }

    /// Returns `true` iff any of `(xs[0], py)`, `(xs[1], py)`, `(xs[2], py)`
    /// lies in solid material (odd contour nesting depth). Bit-identical to
    /// `contains_solid([xs[0], py]) || contains_solid([xs[1], py]) || contains_solid([xs[2], py])`
    /// while scanning the Y-band and polygon edges once per row.
    #[inline]
    fn contains_solid3_any(&self, xs: [f64; 3], py: f64) -> bool {
        let c0 = self.index.cell_oracle.classify_point([xs[0], py]);
        if c0 == COV_ORACLE_SOLID {
            return true;
        }
        let c1 = self.index.cell_oracle.classify_point([xs[1], py]);
        if c1 == COV_ORACLE_SOLID {
            return true;
        }
        let c2 = self.index.cell_oracle.classify_point([xs[2], py]);
        if c2 == COV_ORACLE_SOLID {
            return true;
        }
        if c0 == COV_ORACLE_EMPTY && c1 == COV_ORACLE_EMPTY && c2 == COV_ORACLE_EMPTY {
            return false;
        }
        let mut depth = [0usize; 3];
        if self.index.poly_band_count != 0 {
            let raw = floor_to_i64((py - self.index.poly_origin_y) * POLY_BAND_INV);
            if raw < 0 || raw as usize >= self.index.poly_band_count {
                return false;
            }
            let band = raw as usize;
            let start = self.index.poly_band_off[band] as usize;
            let end = self.index.poly_band_off[band + 1] as usize;
            for &id in &self.index.poly_band_ids[start..end] {
                let i = id as usize;
                let b = &self.index.bounds[i];
                let m0 = b.may_contain([xs[0], py]);
                let m1 = b.may_contain([xs[1], py]);
                let m2 = b.may_contain([xs[2], py]);
                if m0 || m1 || m2 {
                    let hit = self.index.edges[i].contains3(
                        xs,
                        py,
                        self.polys.verts(i),
                        &self.index.all_band_off,
                        &self.index.all_band_edges,
                    );
                    if m0 && hit[0] { depth[0] += 1; }
                    if m1 && hit[1] { depth[1] += 1; }
                    if m2 && hit[2] { depth[2] += 1; }
                }
            }
            return (depth[0] & 1 == 1) || (depth[1] & 1 == 1) || (depth[2] & 1 == 1);
        }
        for i in 0..self.polys.len() {
            let b = &self.index.bounds[i];
            let m0 = b.may_contain([xs[0], py]);
            let m1 = b.may_contain([xs[1], py]);
            let m2 = b.may_contain([xs[2], py]);
            if m0 || m1 || m2 {
                let hit = self.index.edges[i].contains3(
                    xs,
                    py,
                    self.polys.verts(i),
                    &self.index.all_band_off,
                    &self.index.all_band_edges,
                );
                if m0 && hit[0] { depth[0] += 1; }
                if m1 && hit[1] { depth[1] += 1; }
                if m2 && hit[2] { depth[2] += 1; }
            }
        }
        (depth[0] & 1 == 1) || (depth[1] & 1 == 1) || (depth[2] & 1 == 1)
    }

    /// Returns:
    /// - `Some(false)` when `cell_oracle` proves zero crossings AND wholly EMPTY (air)
    /// - `Some(true)` when `cell_oracle` proves zero crossings AND wholly SOLID
    /// - `None` when exact edge scan ran; `clean_out` is set to `true` iff no collinear/endpoint edge.
    #[inline]
    fn add_segment_intersections_oracle(
        &self,
        a: [f64; 2],
        b: [f64; 2],
        out: &mut Vec<f64>,
        candidates: &mut Vec<u32>,
    ) -> (bool, Option<bool>) {
        match self.index.cell_oracle.classify_segment(a, b) {
            COV_ORACLE_EMPTY => return (true, Some(false)),
            COV_ORACLE_SOLID => return (true, Some(true)),
            _ => {}
        }
        (self.add_segment_intersections_scan(a, b, out, candidates), None)
    }

    fn add_segment_intersections_checked(
        &self,
        a: [f64; 2],
        b: [f64; 2],
        out: &mut Vec<f64>,
        candidates: &mut Vec<u32>,
    ) -> bool {
        if self.index.cell_oracle.segment_clear_of_boundary(a, b) {
            return true;
        }
        self.add_segment_intersections_scan(a, b, out, candidates)
    }

    fn add_segment_intersections_scan(
        &self,
        a: [f64; 2],
        b: [f64; 2],
        out: &mut Vec<f64>,
        candidates: &mut Vec<u32>,
    ) -> bool {
        let min_x = a[0].min(b[0]);
        let max_x = a[0].max(b[0]);
        let min_y = a[1].min(b[1]);
        let max_y = a[1].max(b[1]);
        // Wave-197: Separating Axis Theorem (SAT) half-plane rejection along segment
        // normal n = (-ry, rx). Rejects polygons whose entire bbox lies strictly on
        // one side of the infinite line through a->b (huge win on 45-deg infill chords).
        let rx = b[0] - a[0];
        let ry = b[1] - a[1];
        let nx = -ry;
        let ny = rx;
        let sat_eps = 1e-8 * (rx.abs() + ry.abs()) + 1e-11;
        let sat_disjoint = |bounds: &PolyBbox| -> bool {
            let (xmin, xmax) = if nx >= 0.0 {
                (bounds.min_x, bounds.max_x)
            } else {
                (bounds.max_x, bounds.min_x)
            };
            let (ymin, ymax) = if ny >= 0.0 {
                (bounds.min_y, bounds.max_y)
            } else {
                (bounds.max_y, bounds.min_y)
            };
            let d_min = (xmin - a[0]) * nx + (ymin - a[1]) * ny;
            if d_min > sat_eps {
                return true;
            }
            let d_max = (xmax - a[0]) * nx + (ymax - a[1]) * ny;
            d_max < -sat_eps
        };
        let mut clean = true;
        if self.index.poly_band_count != 0 {
            let first_raw = floor_to_i64((min_y - self.index.poly_origin_y) * POLY_BAND_INV);
            let last_raw = floor_to_i64((max_y - self.index.poly_origin_y) * POLY_BAND_INV);
            if last_raw < 0 || first_raw >= self.index.poly_band_count as i64 {
                return true;
            }
            let first_band = first_raw.max(0) as usize;
            let last_band = (last_raw.max(0) as usize).min(self.index.poly_band_count - 1);
            for band in first_band..=last_band {
                let start = self.index.poly_band_off[band] as usize;
                let end = self.index.poly_band_off[band + 1] as usize;
                for &id in &self.index.poly_band_ids[start..end] {
                    let i = id as usize;
                    let bounds = &self.index.bounds[i];
                    if bounds.max_x < min_x
                        || bounds.min_x > max_x
                        || bounds.max_y < min_y
                        || bounds.min_y > max_y
                        || sat_disjoint(bounds)
                    {
                        continue;
                    }
                    if band > first_band {
                        let p_first = floor_to_i64((bounds.min_y - self.index.poly_origin_y) * POLY_BAND_INV)
                            .max(0) as usize;
                        if p_first != band {
                            continue;
                        }
                    }
                    clean &= self.index.edges[i].add_segment_intersections_checked(
                        a,
                        b,
                        self.polys.verts(i),
                        &self.index.all_band_off,
                        &self.index.all_band_edges,
                        out,
                        candidates,
                    );
                }
            }
            return clean;
        }
        for i in 0..self.polys.len() {
            let bounds = &self.index.bounds[i];
            if bounds.max_x < min_x
                || bounds.min_x > max_x
                || bounds.max_y < min_y
                || bounds.min_y > max_y
                || sat_disjoint(bounds)
            {
                continue;
            }
            clean &= self.index.edges[i].add_segment_intersections_checked(
                a,
                b,
                self.polys.verts(i),
                &self.index.all_band_off,
                &self.index.all_band_edges,
                out,
                candidates,
            );
        }
        clean
    }
}

/// Point-in-solid classification against the cross-layer stacks.
///
/// The coverage indexes are built once so a caller can ask about many points: the skin
/// scanlines first, then the pattern infill that fills the remaining core. `kind_at` is the
/// single source of truth for the region classification both paths use.
enum CoverageList<'a> {
    Owned(Vec<LayerCoverage<'a>>),
    BorrowedInline {
        slots: [Option<&'a LayerCoverage<'a>>; 16],
        len: usize,
    },
    BorrowedVec(Vec<&'a LayerCoverage<'a>>),
}

impl<'a> CoverageList<'a> {
    #[inline]
    fn from_borrowed(slice: &[&'a LayerCoverage<'a>]) -> Self {
        if slice.len() <= 16 {
            let mut slots = [None; 16];
            for (i, &c) in slice.iter().enumerate() {
                slots[i] = Some(c);
            }
            Self::BorrowedInline {
                slots,
                len: slice.len(),
            }
        } else {
            Self::BorrowedVec(slice.to_vec())
        }
    }

    #[inline]
    fn len(&self) -> usize {
        match self {
            Self::Owned(v) => v.len(),
            Self::BorrowedInline { len, .. } => *len,
            Self::BorrowedVec(v) => v.len(),
        }
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    fn first(&self) -> Option<&LayerCoverage<'a>> {
        if self.is_empty() {
            None
        } else {
            Some(&self[0])
        }
    }

}

impl<'a> core::ops::Index<usize> for CoverageList<'a> {
    type Output = LayerCoverage<'a>;

    #[inline]
    fn index(&self, idx: usize) -> &Self::Output {
        match self {
            Self::Owned(v) => &v[idx],
            Self::BorrowedInline { slots, .. } => slots[idx].unwrap(),
            Self::BorrowedVec(v) => v[idx],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IslandClassifierScope {
    Uniform(InfillRegionKind),
    Mixed {
        active_above: u32,
        active_below: u32,
        const_solid_top: bool,
        const_solid_bottom: bool,
    },
    Fallback,
}

pub struct SolidRegionClassifier<'a> {
    above: CoverageList<'a>,
    below: CoverageList<'a>,
    solid_layers_top: usize,
    solid_layers_bottom: usize,
    is_bottom_zone: bool,
}

impl<'a> SolidRegionClassifier<'a> {
    pub fn new(
        layers_above: &'a [Vec<PolygonContour2D>],
        layers_below: &'a [Vec<PolygonContour2D>],
        solid_layers_top: usize,
        solid_layers_bottom: usize,
        layer_index: u32,
    ) -> Self {
        Self {
            above: CoverageList::Owned(layers_above.iter().map(|l| LayerCoverage::new(l)).collect()),
            below: CoverageList::Owned(layers_below.iter().map(|l| LayerCoverage::new(l)).collect()),
            solid_layers_top,
            solid_layers_bottom,
            is_bottom_zone: layer_index < solid_layers_bottom as u32,
        }
    }

    /// Zero-allocation constructor borrowing lookahead slices directly from the
    /// contour pipeline without cloning vectors of polygons.
    pub fn new_from_slices(
        layers_above: &[&'a [PolygonContour2D]],
        layers_below: &[&'a [PolygonContour2D]],
        solid_layers_top: usize,
        solid_layers_bottom: usize,
        layer_index: u32,
    ) -> Self {
        Self {
            above: CoverageList::Owned(layers_above.iter().map(|&l| LayerCoverage::new(l)).collect()),
            below: CoverageList::Owned(layers_below.iter().map(|&l| LayerCoverage::new(l)).collect()),
            solid_layers_top,
            solid_layers_bottom,
            is_bottom_zone: layer_index < solid_layers_bottom as u32,
        }
    }

    /// Borrows pre-built per-layer [`LayerCoverage`] indexes so each layer's
    /// edge index is built once per print instead of `N_top + N_bottom` times.
    pub(crate) fn new_from_coverages(
        layers_above: &[&'a LayerCoverage<'a>],
        layers_below: &[&'a LayerCoverage<'a>],
        solid_layers_top: usize,
        solid_layers_bottom: usize,
        layer_index: u32,
    ) -> Self {
        Self {
            above: CoverageList::from_borrowed(layers_above),
            below: CoverageList::from_borrowed(layers_below),
            solid_layers_top,
            solid_layers_bottom,
            is_bottom_zone: layer_index < solid_layers_bottom as u32,
        }
    }

    /// Classifies a point with the same lookahead rules the scanline pass uses.
    pub fn kind_at(&self, pt: [f64; 2]) -> InfillRegionKind {
        // 1. Direct exposed top surface check (air at layer i+1). A roof point has
        // air at i+1: above[0] empty OR non-containing. LayerCoverage::contains_solid on an
        // empty plane is `false`, so `!above[0].contains_solid(pt)` already covers the
        // empty-plane case — do NOT guard with !above[0].is_empty() (the old code did,
        // which misclassified "air at i+1, geometry at i+2..i+N" as SparseInternal,
        // because gate 2 below starts at k=1 and skips above[0]).
        // An entirely empty `above` slice (caller supplied no lookahead) classifies
        // sparse — symmetric with the floor side's empty-`below` — instead of the old
        // vacuous all-solid edge. above[k] must be layer i+1+k (empties preserved);
        // filtering empties shifts k and hides air gaps. Gated by N_top>0 so
        // solid_layers_top=0 never yields solid.
        if self.solid_layers_top > 0 && !self.above.is_empty() {
            if !self.above[0].contains_solid(pt) {
                return InfillRegionKind::TopSurface;
            }
            // 2. Multi-layer roof lookahead (layers i+2 .. i+N_top; k=0 is gate 1 above).
            // above[k] empty == air == contains_solid()==false, so the predicate is !contains_solid.
            for k in 1..self.solid_layers_top {
                if k < self.above.len() && !self.above[k].contains_solid(pt) {
                    return InfillRegionKind::SolidTop;
                }
            }
        }

        // 3. Multi-layer floor lookbehind (layers i-1 .. i-N_bottom)
        if self.is_bottom_zone {
            return InfillRegionKind::SolidBottom;
        }
        for k in 0..self.solid_layers_bottom {
            if k < self.below.len()
                && (self.below[k].is_empty() || !self.below[k].contains_solid(pt))
            {
                return InfillRegionKind::SolidBottom;
            }
        }
        InfillRegionKind::SparseInternal
    }

    /// `true` when every point in this layer classifies solid due to bottom-layer count.
    pub fn is_bottom_zone(&self) -> bool {
        self.is_bottom_zone
    }

    /// Pre-classifies an entire island AABB against `above[0..n_top]` and `below[0..n_bot]`
    /// using the conservative 2-bit `CoverageCellOracle`.
    /// Bit-exact with per-point `kind_at` / `solid_intervals_with_kind`.
    pub(crate) fn classify_island_aabb(
        &self,
        min_x: f64,
        min_y: f64,
        max_x: f64,
        max_y: f64,
    ) -> IslandClassifierScope {
        if self.is_bottom_zone {
            return IslandClassifierScope::Fallback;
        }
        let n_top = self.solid_layers_top.min(self.above.len());
        let n_bot = self.solid_layers_bottom.min(self.below.len());
        if n_top > 32 || n_bot > 32 {
            return IslandClassifierScope::Fallback;
        }
        let mut active_above = 0u32;
        let mut active_below = 0u32;
        let mut const_solid_top = false;
        let mut const_solid_bottom = false;

        if n_top > 0 {
            match self.above[0].classify_aabb(min_x, min_y, max_x, max_y) {
                COV_ORACLE_EMPTY => {
                    return IslandClassifierScope::Uniform(InfillRegionKind::TopSurface);
                }
                COV_ORACLE_SOLID => {}
                _ => {
                    active_above |= 1u32;
                }
            }
            for k in 1..n_top {
                match self.above[k].classify_aabb(min_x, min_y, max_x, max_y) {
                    COV_ORACLE_EMPTY => {
                        if active_above == 0 {
                            return IslandClassifierScope::Uniform(InfillRegionKind::SolidTop);
                        }
                        const_solid_top = true;
                        break;
                    }
                    COV_ORACLE_SOLID => {}
                    _ => {
                        active_above |= 1u32 << k;
                    }
                }
            }
        }
        if const_solid_top {
            return IslandClassifierScope::Mixed {
                active_above,
                active_below: 0,
                const_solid_top: true,
                const_solid_bottom: false,
            };
        }
        if self.is_bottom_zone {
            if active_above == 0 {
                return IslandClassifierScope::Uniform(InfillRegionKind::SolidBottom);
            }
            return IslandClassifierScope::Mixed {
                active_above,
                active_below: 0,
                const_solid_top: false,
                const_solid_bottom: true,
            };
        }
        for k in 0..n_bot {
            match self.below[k].classify_aabb(min_x, min_y, max_x, max_y) {
                COV_ORACLE_EMPTY => {
                    if active_above == 0 {
                        return IslandClassifierScope::Uniform(InfillRegionKind::SolidBottom);
                    }
                    const_solid_bottom = true;
                    break;
                }
                COV_ORACLE_SOLID => {}
                _ => {
                    active_below |= 1u32 << k;
                }
            }
        }
        if active_above == 0 && active_below == 0 && !const_solid_bottom {
            return IslandClassifierScope::Uniform(InfillRegionKind::SparseInternal);
        }
        IslandClassifierScope::Mixed {
            active_above,
            active_below,
            const_solid_top: false,
            const_solid_bottom,
        }
    }

    /// Scoped variant of [`Self::solid_intervals_with_kind`] that skips all `above`/`below`
    /// layers proven wholly solid over the island's AABB.
    pub(crate) fn solid_intervals_with_kind_scoped(
        &self,
        a: [f64; 2],
        b: [f64; 2],
        scope_above: u32,
        scope_below: u32,
        scope_const_top: bool,
        scope_const_bottom: bool,
        breakpoints: &mut Vec<f64>,
        intervals: &mut Vec<(f64, f64, InfillRegionKind)>,
        candidates: &mut Vec<u32>,
    ) {
        breakpoints.clear();
        intervals.clear();
        breakpoints.push(0.0);
        breakpoints.push(1.0);
        let midpoint = [a[0] + (b[0] - a[0]) * 0.5, a[1] + (b[1] - a[1]) * 0.5];
        let mut active_above = 0u32;
        let mut active_below = 0u32;
        let mut const_solid_top = scope_const_top;
        let mut const_solid_bottom = scope_const_bottom;

        if (scope_above & 1) != 0 {
            let above0 = &self.above[0];
            let (_, oracle_solid) =
                above0.add_segment_intersections_oracle(a, b, breakpoints, candidates);
            if breakpoints.len() == 2 {
                let is_solid = match oracle_solid {
                    Some(s) => s,
                    None => above0.contains_solid(midpoint),
                };
                if !is_solid {
                    intervals.push((0.0, 1.0, InfillRegionKind::TopSurface));
                    return;
                }
            } else {
                active_above |= 1u32;
            }
        }
        if !const_solid_top {
            let mut ma = scope_above >> 1;
            while ma != 0 {
                let bit = ma.trailing_zeros() as usize;
                ma &= ma - 1;
                let k = bit + 1;
                let layer = &self.above[k];
                let before = breakpoints.len();
                let (_, oracle_solid) =
                    layer.add_segment_intersections_oracle(a, b, breakpoints, candidates);
                if breakpoints.len() == before {
                    let is_solid = match oracle_solid {
                        Some(s) => s,
                        None => layer.contains_solid(midpoint),
                    };
                    if !is_solid {
                        if breakpoints.len() == 2 {
                            intervals.push((0.0, 1.0, InfillRegionKind::SolidTop));
                            return;
                        }
                        const_solid_top = true;
                        break;
                    }
                } else {
                    active_above |= 1u32 << k;
                }
            }
        }
        if const_solid_top {
            if (active_above & 1) == 0 {
                intervals.push((0.0, 1.0, InfillRegionKind::SolidTop));
                return;
            }
        } else if !const_solid_bottom {
            let mut mb = scope_below;
            while mb != 0 {
                let k = mb.trailing_zeros() as usize;
                mb &= mb - 1;
                let layer = &self.below[k];
                let before = breakpoints.len();
                let (_, oracle_solid) =
                    layer.add_segment_intersections_oracle(a, b, breakpoints, candidates);
                if breakpoints.len() == before {
                    let is_solid = match oracle_solid {
                        Some(s) => s,
                        None => layer.contains_solid(midpoint),
                    };
                    if !is_solid {
                        if breakpoints.len() == 2 {
                            intervals.push((0.0, 1.0, InfillRegionKind::SolidBottom));
                            return;
                        }
                        const_solid_bottom = true;
                        break;
                    }
                } else {
                    active_below |= 1u32 << k;
                }
            }
        } else if breakpoints.len() == 2 {
            // const_solid_bottom is true and active_above produced 0 breakpoints
            intervals.push((0.0, 1.0, InfillRegionKind::SolidBottom));
            return;
        }
        if breakpoints.len() == 2 {
            return;
        }
        sort_f64_small(breakpoints);
        breakpoints.dedup_by(|x, y| (*x - *y).abs() <= 1e-10);

        for pair in breakpoints.windows(2) {
            let (t0, t1) = (pair[0], pair[1]);
            if t1 - t0 <= 1e-12 {
                continue;
            }
            let t_mid = 0.5 * (t0 + t1);
            let pt = [a[0] + (b[0] - a[0]) * t_mid, a[1] + (b[1] - a[1]) * t_mid];
            let k = if (active_above & 1) != 0 && !self.above[0].contains_solid(pt) {
                InfillRegionKind::TopSurface
            } else if const_solid_top {
                InfillRegionKind::SolidTop
            } else {
                let mut res = InfillRegionKind::SparseInternal;
                let mut ma = active_above >> 1;
                while ma != 0 {
                    let bit = ma.trailing_zeros() as usize;
                    ma &= ma - 1;
                    if !self.above[bit + 1].contains_solid(pt) {
                        res = InfillRegionKind::SolidTop;
                        break;
                    }
                }
                if res == InfillRegionKind::SparseInternal {
                    if const_solid_bottom {
                        res = InfillRegionKind::SolidBottom;
                    } else {
                        let mut mb = active_below;
                        while mb != 0 {
                            let bit = mb.trailing_zeros() as usize;
                            mb &= mb - 1;
                            if !self.below[bit].contains_solid(pt) {
                                res = InfillRegionKind::SolidBottom;
                                break;
                            }
                        }
                    }
                }
                res
            };
            if k != InfillRegionKind::SparseInternal {
                intervals.push((t0, t1, k));
            }
        }
    }

    /// `true` where the point belongs to a roof, floor or top surface rather than the sparse core.
    pub fn is_solid(&self, pt: [f64; 2]) -> bool {
        if self.is_bottom_zone {
            return true;
        }
        self.kind_at(pt) != InfillRegionKind::SparseInternal
    }

    /// Returns true if `pt` is supported by solid material in the layer below
    /// (or by the build plate if on layer 0).
    pub fn is_supported(&self, pt: [f64; 2]) -> bool {
        if self.is_bottom_zone && self.below.is_empty() {
            return true;
        }
        if let Some(first_below) = self.below.first() {
            let eps = 0.08;
            let xs = [pt[0], pt[0] + eps, pt[0] - eps];
            first_below.contains_solid3_any(xs, pt[1])
                || first_below.contains_solid3_any(xs, pt[1] + eps)
                || first_below.contains_solid3_any(xs, pt[1] - eps)
        } else {
            self.is_bottom_zone
        }
    }

    /// Appends the sparse intervals of a segment after splitting it at every
    /// relevant contour boundary. Classification is constant between consecutive
    /// edge intersections, so midpoint classification of those intervals cannot
    /// skip a narrow solid feature.
    fn sparse_intervals(
        &self,
        a: [f64; 2],
        b: [f64; 2],
        breakpoints: &mut Vec<f64>,
        intervals: &mut Vec<(f64, f64)>,
        candidates: &mut Vec<u32>,
    ) {
        self.classified_intervals(a, b, false, breakpoints, intervals, candidates);
    }

    /// Appends the SOLID intervals of a segment — the exact dual of
    /// [`Self::sparse_intervals`]: same breakpoint splitting at every above/below
    /// contour edge, but keeps sub-intervals whose midpoint is solid. Emitting
    /// skin from these (instead of sample-quantized runs) makes the skin pass
    /// consistent with `kind_at` at every point of the emitted segment, which is
    /// what the per-bead midpoint proof in `layer_proof_audit` checks.
    pub fn solid_intervals(
        &self,
        a: [f64; 2],
        b: [f64; 2],
        breakpoints: &mut Vec<f64>,
        intervals: &mut Vec<(f64, f64)>,
        candidates: &mut Vec<u32>,
    ) {
        self.classified_intervals(a, b, true, breakpoints, intervals, candidates);
    }

    /// Dual of [`Self::solid_intervals`] that also yields each sub-interval's
    /// [`InfillRegionKind`] from the single midpoint classification pass so
    /// callers do not invoke `kind_at` a second time.
    pub fn solid_intervals_with_kind(
        &self,
        a: [f64; 2],
        b: [f64; 2],
        breakpoints: &mut Vec<f64>,
        intervals: &mut Vec<(f64, f64, InfillRegionKind)>,
        candidates: &mut Vec<u32>,
    ) {
        breakpoints.clear();
        intervals.clear();
        if self.is_bottom_zone {
            if ((b[0] - a[0]) * (b[0] - a[0]) + (b[1] - a[1]) * (b[1] - a[1])) > 0.0 {
                let midpoint = [a[0] + (b[0] - a[0]) * 0.5, a[1] + (b[1] - a[1]) * 0.5];
                intervals.push((0.0, 1.0, self.kind_at(midpoint)));
            }
            return;
        }
        breakpoints.push(0.0);
        breakpoints.push(1.0);
        let midpoint = [a[0] + (b[0] - a[0]) * 0.5, a[1] + (b[1] - a[1]) * 0.5];
        let n_top = self.solid_layers_top.min(self.above.len());
        let n_bot = self.solid_layers_bottom.min(self.below.len());
        let use_mask = n_top <= 32 && n_bot <= 32;
        let mut active_above = 0u32;
        let mut active_below = 0u32;
        let mut const_solid_top = false;
        let mut const_solid_bottom = false;

        if n_top > 0 {
            let above0 = &self.above[0];
            let (_, oracle_solid) =
                above0.add_segment_intersections_oracle(a, b, breakpoints, candidates);
            if breakpoints.len() == 2 {
                let is_solid = match oracle_solid {
                    Some(s) => s,
                    None => above0.contains_solid(midpoint),
                };
                if !is_solid {
                    intervals.push((0.0, 1.0, InfillRegionKind::TopSurface));
                    return;
                }
            } else if use_mask {
                active_above |= 1u32;
            }
            for k in 1..n_top {
                let layer = &self.above[k];
                let before = breakpoints.len();
                let (_, oracle_solid) =
                    layer.add_segment_intersections_oracle(a, b, breakpoints, candidates);
                if breakpoints.len() == before {
                    if !const_solid_top {
                        let is_solid = match oracle_solid {
                            Some(s) => s,
                            None => layer.contains_solid(midpoint),
                        };
                        if !is_solid {
                            if breakpoints.len() == 2 {
                                intervals.push((0.0, 1.0, InfillRegionKind::SolidTop));
                                return;
                            }
                            const_solid_top = true;
                            if use_mask {
                                break;
                            }
                        }
                    }
                } else if use_mask {
                    active_above |= 1u32 << k;
                }
            }
        }
        if use_mask && const_solid_top {
            if (active_above & 1) == 0 {
                intervals.push((0.0, 1.0, InfillRegionKind::SolidTop));
                return;
            }
        } else {
            for k in 0..n_bot {
                let layer = &self.below[k];
                let before = breakpoints.len();
                let (_, oracle_solid) =
                    layer.add_segment_intersections_oracle(a, b, breakpoints, candidates);
                if breakpoints.len() == before {
                    if !const_solid_top && !const_solid_bottom {
                        let is_solid = match oracle_solid {
                            Some(s) => s,
                            None => layer.contains_solid(midpoint),
                        };
                        if !is_solid {
                            if breakpoints.len() == 2 {
                                intervals.push((0.0, 1.0, InfillRegionKind::SolidBottom));
                                return;
                            }
                            const_solid_bottom = true;
                            if use_mask {
                                break;
                            }
                        }
                    }
                } else if use_mask {
                    active_below |= 1u32 << k;
                }
            }
        }
        if breakpoints.len() == 2 {
            // Every layer had 0 intersections and was already verified solid above.
            return;
        }
        sort_f64_small(breakpoints);
        breakpoints.dedup_by(|x, y| (*x - *y).abs() <= 1e-10);

        for pair in breakpoints.windows(2) {
            let (t0, t1) = (pair[0], pair[1]);
            if t1 - t0 <= 1e-12 {
                continue;
            }
            let t_mid = 0.5 * (t0 + t1);
            let pt = [a[0] + (b[0] - a[0]) * t_mid, a[1] + (b[1] - a[1]) * t_mid];
            let k = if use_mask {
                if (active_above & 1) != 0 && !self.above[0].contains_solid(pt) {
                    InfillRegionKind::TopSurface
                } else if const_solid_top {
                    InfillRegionKind::SolidTop
                } else {
                    let mut res = InfillRegionKind::SparseInternal;
                    let mut ma = active_above >> 1;
                    while ma != 0 {
                        let bit = ma.trailing_zeros() as usize;
                        ma &= ma - 1;
                        if !self.above[bit + 1].contains_solid(pt) {
                            res = InfillRegionKind::SolidTop;
                            break;
                        }
                    }
                    if res == InfillRegionKind::SparseInternal {
                        if const_solid_bottom {
                            res = InfillRegionKind::SolidBottom;
                        } else {
                            let mut mb = active_below;
                            while mb != 0 {
                                let bit = mb.trailing_zeros() as usize;
                                mb &= mb - 1;
                                if !self.below[bit].contains_solid(pt) {
                                    res = InfillRegionKind::SolidBottom;
                                    break;
                                }
                            }
                        }
                    }
                    res
                }
            } else {
                self.kind_at(pt)
            };
            if k != InfillRegionKind::SparseInternal {
                intervals.push((t0, t1, k));
            }
        }
    }

    /// Shared breakpoint machinery: split `a->b` at every above/below contour
    /// edge intersection, then keep sub-intervals whose midpoint classifies
    /// solid (`want_solid == true`) or sparse (`false`).
    fn classified_intervals(
        &self,
        a: [f64; 2],
        b: [f64; 2],
        want_solid: bool,
        breakpoints: &mut Vec<f64>,
        intervals: &mut Vec<(f64, f64)>,
        candidates: &mut Vec<u32>,
    ) {
        let mut prev_sparse = false;
        let mut prev_air = None;
        self.classified_intervals_with_hint(
            a,
            b,
            want_solid,
            &mut prev_sparse,
            &mut prev_air,
            breakpoints,
            intervals,
            candidates,
        );
    }

    #[inline]
    fn classified_intervals_with_hint(
        &self,
        a: [f64; 2],
        b: [f64; 2],
        want_solid: bool,
        prev_clean_sparse: &mut bool,
        prev_air_layer: &mut Option<(bool, usize)>,
        breakpoints: &mut Vec<f64>,
        intervals: &mut Vec<(f64, f64)>,
        candidates: &mut Vec<u32>,
    ) {
        breakpoints.clear();
        intervals.clear();
        if self.is_bottom_zone {
            *prev_clean_sparse = false;
            *prev_air_layer = None;
            if want_solid && ((b[0] - a[0]) * (b[0] - a[0]) + (b[1] - a[1]) * (b[1] - a[1])) > 0.0 {
                intervals.push((0.0, 1.0));
            }
            return;
        }
        breakpoints.push(0.0);
        breakpoints.push(1.0);
        let known_sparse = *prev_clean_sparse;
        // Fast reject: if the previous contiguous segment was wholly in air on a
        // specific layer with 0 intersections, test that same layer first.
        if let Some((is_above, hint_k)) = *prev_air_layer {
            let layer = if is_above {
                &self.above[hint_k]
            } else {
                &self.below[hint_k]
            };
            let clean = layer.add_segment_intersections_checked(a, b, breakpoints, candidates);
            if clean && breakpoints.len() == 2 {
                if want_solid {
                    intervals.push((0.0, 1.0));
                }
                return;
            }
            *prev_air_layer = None;
            breakpoints.truncate(2);
        }
        *prev_clean_sparse = false;
        let midpoint = [a[0] + (b[0] - a[0]) * 0.5, a[1] + (b[1] - a[1]) * 0.5];
        let n_top = self.solid_layers_top.min(self.above.len());
        let n_bot = self.solid_layers_bottom.min(self.below.len());
        let use_mask = n_top <= 32 && n_bot <= 32;
        let mut active_above = 0u32;
        let mut active_below = 0u32;
        let mut all_clean = true;
        for k in 0..n_top {
            let layer = &self.above[k];
            let before = breakpoints.len();
            let (clean, oracle_solid) =
                layer.add_segment_intersections_oracle(a, b, breakpoints, candidates);
            all_clean &= clean;
            if breakpoints.len() == before {
                let is_air = match oracle_solid {
                    Some(true) => false,
                    Some(false) => true,
                    None => !(known_sparse && clean) && !layer.contains_solid(midpoint),
                };
                if is_air {
                    if clean && before == 2 {
                        *prev_air_layer = Some((true, k));
                    }
                    if want_solid {
                        intervals.push((0.0, 1.0));
                    }
                    return;
                }
            } else if use_mask {
                active_above |= 1u32 << k;
            }
        }
        for k in 0..n_bot {
            let layer = &self.below[k];
            let before = breakpoints.len();
            let (clean, oracle_solid) =
                layer.add_segment_intersections_oracle(a, b, breakpoints, candidates);
            all_clean &= clean;
            if breakpoints.len() == before {
                let is_air = match oracle_solid {
                    Some(true) => false,
                    Some(false) => true,
                    None => !(known_sparse && clean) && !layer.contains_solid(midpoint),
                };
                if is_air {
                    if clean && before == 2 {
                        *prev_air_layer = Some((false, k));
                    }
                    if want_solid {
                        intervals.push((0.0, 1.0));
                    }
                    return;
                }
            } else if use_mask {
                active_below |= 1u32 << k;
            }
        }
        if breakpoints.len() == 2 {
            // Every layer had 0 intersections and was verified solid -> point is sparse.
            *prev_clean_sparse = all_clean;
            if !want_solid {
                intervals.push((0.0, 1.0));
            }
            return;
        }
        sort_f64_small(breakpoints);
        breakpoints.dedup_by(|x, y| (*x - *y).abs() <= 1e-10);

        for pair in breakpoints.windows(2) {
            let (t0, t1) = (pair[0], pair[1]);
            if t1 - t0 <= 1e-12 {
                continue;
            }
            let t_mid = 0.5 * (t0 + t1);
            let pt = [a[0] + (b[0] - a[0]) * t_mid, a[1] + (b[1] - a[1]) * t_mid];
            let solid = if use_mask {
                let mut is_s = false;
                let mut ma = active_above;
                while ma != 0 {
                    let bit = ma.trailing_zeros() as usize;
                    ma &= ma - 1;
                    if !self.above[bit].contains_solid(pt) {
                        is_s = true;
                        break;
                    }
                }
                if !is_s {
                    let mut mb = active_below;
                    while mb != 0 {
                        let bit = mb.trailing_zeros() as usize;
                        mb &= mb - 1;
                        if !self.below[bit].contains_solid(pt) {
                            is_s = true;
                            break;
                        }
                    }
                }
                is_s
            } else {
                self.is_solid(pt)
            };
            if solid == want_solid {
                intervals.push((t0, t1));
            }
        }
    }
}

/// Trait for querying layer-underneath depth parity / support.
pub trait LayerParityClassifier {
    /// Returns true if the point (x, y) is supported by solid material in the layer below
    /// (or by the build plate if on layer 0).
    fn is_supported(&self, pt: [f64; 2]) -> bool;
}

impl<'a> LayerParityClassifier for SolidRegionClassifier<'a> {
    fn is_supported(&self, pt: [f64; 2]) -> bool {
        self.is_supported(pt)
    }
}

impl<F: Fn([f64; 2]) -> bool> LayerParityClassifier for F {
    fn is_supported(&self, pt: [f64; 2]) -> bool {
        self(pt)
    }
}

/// A classifier based on depth parity across a set of polygon contours (e.g. layer i-1).
pub struct ContourParityClassifier<'a> {
    pub contours: &'a [PolygonContour2D],
}

impl<'a> ContourParityClassifier<'a> {
    pub fn new(contours: &'a [PolygonContour2D]) -> Self {
        Self { contours }
    }
}

impl<'a> LayerParityClassifier for ContourParityClassifier<'a> {
    fn is_supported(&self, pt: [f64; 2]) -> bool {
        let mut depth = 0usize;
        for c in self.contours {
            if point_in_polygon(pt, c) {
                depth += 1;
            }
        }
        if depth % 2 == 1 {
            return true;
        }
        // Also check if pt is on or within tolerance of a solid contour boundary
        let eps = 0.08;
        let neighbors = [
            [pt[0] + eps, pt[1]],
            [pt[0] - eps, pt[1]],
            [pt[0], pt[1] + eps],
            [pt[0], pt[1] - eps],
            [pt[0] + eps, pt[1] + eps],
            [pt[0] - eps, pt[1] - eps],
            [pt[0] + eps, pt[1] - eps],
            [pt[0] - eps, pt[1] + eps],
        ];
        neighbors.iter().any(|&p| {
            let mut d = 0usize;
            for c in self.contours {
                if point_in_polygon(p, c) {
                    d += 1;
                }
            }
            d % 2 == 1
        })
    }
}

/// Returns the number of beads that violate the Anchored-Span Invariant (Invariant L6):
/// Any extrusion run containing an unsupported span over layer i-1 parity must lie
/// strictly inside the run, meaning both endpoints must land in supported material
/// (or on the inner wall boundary). Any floating stub (< 1.0 mm) with an unsupported
/// endpoint is also a violation.
pub fn unsupported_run_violations(
    beads: &[ExtrusionBeadComponent],
    classifier: &impl LayerParityClassifier,
) -> usize {
    let mut violations = 0usize;

    for bead in beads {
        if bead.is_closed_loop || bead.vertices.len() < 2 {
            continue;
        }

        let n = bead.vertices.len();
        let mut has_unsupported_span = false;

        for i in 0..n.saturating_sub(1) {
            let p0 = bead.vertices.xy(i);
            let p1 = bead.vertices.xy(i + 1);
            let dx = p1[0] - p0[0];
            let dy = p1[1] - p0[1];
            let len = sqrt_f64(dx * dx + dy * dy);

            // Sample interior points strictly between endpoints
            let steps = ((len / 0.1) as usize).max(3);
            for s in 1..steps {
                let t = s as f64 / steps as f64;
                let pt = [p0[0] + t * dx, p0[1] + t * dy];
                if !classifier.is_supported(pt) {
                    has_unsupported_span = true;
                    break;
                }
            }
            if has_unsupported_span {
                break;
            }
        }

        if !has_unsupported_span {
            continue;
        }

        let start_pt = bead.vertices.xy(0);
        let end_pt = bead.vertices.xy(n - 1);

        let start_ok = classifier.is_supported(start_pt);
        let end_ok = classifier.is_supported(end_pt);

        if !start_ok || !end_ok {
            violations += 1;
        }
    }

    violations
}

/// Removes the parts of `beads` that fall inside solid skin, splitting paths at
/// exact intersections with the classifier's polygon boundaries.
///
/// This keeps the pattern generator authoritative for the sparse core: skin paths
/// own solid regions, and sparse paths survive only in the classified core.
/// Reusable per-layer scratch buffers for [`mask_solid_regions_into`] and
/// [`combine_skin_and_sparse_infill_scratch`].
#[derive(Default)]
pub(crate) struct MaskSolidScratch {
    runs: Vec<Vec<BeadVertex>>,
    current: Vec<BeadVertex>,
    breakpoints: Vec<f64>,
    intervals: Vec<(f64, f64)>,
    candidate_edges: Vec<u32>,
}

pub fn mask_solid_regions(
    beads: Vec<ExtrusionBeadComponent>,
    classifier: &SolidRegionClassifier<'_>,
) -> Vec<ExtrusionBeadComponent> {
    let mut kept = Vec::with_capacity(beads.len());
    let mut scratch = MaskSolidScratch::default();
    mask_solid_regions_into(beads, classifier, &mut kept, &mut scratch);
    kept
}

pub(crate) fn mask_solid_regions_into(
    beads: Vec<ExtrusionBeadComponent>,
    classifier: &SolidRegionClassifier<'_>,
    kept: &mut Vec<ExtrusionBeadComponent>,
    scratch: &mut MaskSolidScratch,
) {
    mask_solid_regions_iter_into(beads.into_iter(), classifier, kept, scratch);
}

pub(crate) fn mask_solid_regions_iter_into(
    beads: impl ExactSizeIterator<Item = ExtrusionBeadComponent>,
    classifier: &SolidRegionClassifier<'_>,
    kept: &mut Vec<ExtrusionBeadComponent>,
    scratch: &mut MaskSolidScratch,
) {
    let mut local_pool = crate::ecs_world::BeadVertexPool::default();
    let mut empty_styles = crate::ecs_world::UniformBeadStyleTable::default();
    mask_solid_regions_iter_with_pool_into(
        beads,
        classifier,
        &mut empty_styles,
        kept,
        scratch,
        &mut local_pool,
    );
}

pub(crate) fn mask_solid_regions_iter_with_pool_into(
    beads: impl ExactSizeIterator<Item = ExtrusionBeadComponent>,
    classifier: &SolidRegionClassifier<'_>,
    styles: &mut crate::ecs_world::UniformBeadStyleTable,
    kept: &mut Vec<ExtrusionBeadComponent>,
    scratch: &mut MaskSolidScratch,
    vertex_pool: &mut crate::ecs_world::BeadVertexPool,
) {
    if beads.len() == 0 {
        return;
    }
    kept.reserve(beads.len());
    let runs = &mut scratch.runs;
    let current = &mut scratch.current;
    let breakpoints = &mut scratch.breakpoints;
    let intervals = &mut scratch.intervals;
    let candidate_edges = &mut scratch.candidate_edges;

    for bead in beads {
        // Zero-allocation fast path for 2-vertex Span beads.
        if !bead.is_closed_loop {
            if let crate::ecs_world::BeadVertices::Span { start, len: 2, style_idx } = bead.vertices {
                let slice = styles.span_slice(start, 2);
                let p0 = slice[0];
                let p1 = slice[1];
                classifier.sparse_intervals(
                    p0,
                    p1,
                    breakpoints,
                    intervals,
                    candidate_edges,
                );
                let sparse_len: f64 = intervals.iter().map(|(t0, t1)| t1 - t0).sum();
                if sparse_len >= 1.0 - 1e-9 {
                    kept.push(bead);
                    continue;
                }
                if intervals.is_empty() {
                    continue;
                }
                current.clear();
                let s = styles.get(style_idx);
                let a = BeadVertex {
                    x: p0[0],
                    y: p0[1],
                    z: s.z,
                    width_mm: s.width_at(0, 2),
                    height_mm: s.height_mm,
                };
                let b = BeadVertex {
                    x: p1[0],
                    y: p1[1],
                    z: s.z,
                    width_mm: s.width_at(1, 2),
                    height_mm: s.height_mm,
                };
                for &(t0, t1) in intervals.iter() {
                    let start_v = interpolate_vertex(a, b, t0);
                    let end_v = interpolate_vertex(a, b, t1);
                    let joins = current.last().is_some_and(|last| {
                        let dx = last.x - start_v.x;
                        let dy = last.y - start_v.y;
                        dx * dx + dy * dy <= 1e-16
                    });
                    if !current.is_empty() && !joins {
                        if current.len() == 2 {
                            let bv = styles.push_segment(
                                [current[0].x, current[0].y],
                                [current[1].x, current[1].y],
                                style_idx,
                            );
                            kept.push(ExtrusionBeadComponent {
                                vertices: bv,
                                is_closed_loop: false,
                                role_tag: bead.role_tag,
                            });
                        } else if current.len() >= 3 {
                            let mut out = vertex_pool.pop_fit_or_alloc(current.len());
                            out.extend_from_slice(current);
                            kept.push(ExtrusionBeadComponent {
                                vertices: crate::ecs_world::BeadVertices::Varied(out),
                                is_closed_loop: false,
                                role_tag: bead.role_tag,
                            });
                        }
                        current.clear();
                    }
                    if current.is_empty() {
                        current.push(start_v);
                    }
                    let last = *current.last().expect("just initialized sparse run");
                    let dx = last.x - end_v.x;
                    let dy = last.y - end_v.y;
                    if dx * dx + dy * dy > 1e-16 {
                        current.push(end_v);
                    }
                }
                if current.len() == 2 {
                    let bv = styles.push_segment(
                        [current[0].x, current[0].y],
                        [current[1].x, current[1].y],
                        style_idx,
                    );
                    kept.push(ExtrusionBeadComponent {
                        vertices: bv,
                        is_closed_loop: false,
                        role_tag: bead.role_tag,
                    });
                } else if current.len() >= 3 {
                    let mut out = vertex_pool.pop_fit_or_alloc(current.len());
                    out.extend_from_slice(current);
                    kept.push(ExtrusionBeadComponent {
                        vertices: crate::ecs_world::BeadVertices::Varied(out),
                        is_closed_loop: false,
                        role_tag: bead.role_tag,
                    });
                }
                current.clear();
                continue;
            }
        }
        if bead.vertices.len() < 2 {
            if let crate::ecs_world::BeadVertices::Varied(v) = bead.vertices {
                vertex_pool.push(v);
            }
            continue;
        }
        runs.clear();
        current.clear();

        let n = bead.vertices.len();
        let segment_count = if bead.is_closed_loop { n } else { n - 1 };
        let mut changed = false;
        let mut prev_clean_sparse = false;
        let mut prev_air_layer = None;

        for i in 0..segment_count {
            let next_i = if i + 1 == n { 0 } else { i + 1 };
            let a_xy = bead.vertices.xy_styled(i, styles);
            let b_xy = bead.vertices.xy_styled(next_i, styles);
            classifier.classified_intervals_with_hint(
                a_xy,
                b_xy,
                false,
                &mut prev_clean_sparse,
                &mut prev_air_layer,
                breakpoints,
                intervals,
                candidate_edges,
            );
            // `intervals` may be split by an above/below contour boundary without
            // any of the pieces being solid. Only a missing portion means the bead
            // must be rebuilt.
            let sparse_len: f64 = intervals.iter().map(|(t0, t1)| t1 - t0).sum();
            if !changed {
                if sparse_len >= 1.0 - 1e-9 {
                    continue;
                }
                // First clipped segment: backfill preceding full segments `0..i`.
                changed = true;
                for prev_i in 0..i {
                    let prev_next = if prev_i + 1 == n { 0 } else { prev_i + 1 };
                    let start = bead.vertices.vertex(prev_i, styles);
                    let end = bead.vertices.vertex(prev_next, styles);
                    let joins = current.last().is_some_and(|last| {
                        let dx = last.x - start.x;
                        let dy = last.y - start.y;
                        dx * dx + dy * dy <= 1e-16
                    });
                    if !current.is_empty() && !joins {
                        if current.len() >= 2 {
                            let len = current.len();
                            let mut out = if len == 2 {
                                vertex_pool.pop_tiny().unwrap_or_else(|| Vec::with_capacity(2))
                            } else {
                                vertex_pool.pop_fit_or_alloc(len)
                            };
                            out.extend_from_slice(current);
                            runs.push(out);
                        }
                        current.clear();
                    }
                    if current.is_empty() {
                        current.push(start);
                    }
                    let last = *current.last().expect("just initialized sparse run");
                    let dx = last.x - end.x;
                    let dy = last.y - end.y;
                    if dx * dx + dy * dy > 1e-16 {
                        current.push(end);
                    }
                }
            }

            if intervals.is_empty() {
                if current.len() >= 2 {
                    let len = current.len();
                    let mut out = if len == 2 {
                        vertex_pool.pop_tiny().unwrap_or_else(|| Vec::with_capacity(2))
                    } else {
                        vertex_pool.pop_fit_or_alloc(len)
                    };
                    out.extend_from_slice(current);
                    runs.push(out);
                }
                current.clear();
                continue;
            }

            let a = bead.vertices.vertex(i, styles);
            let b = bead.vertices.vertex(next_i, styles);
            for &(t0, t1) in intervals.iter() {
                let start = interpolate_vertex(a, b, t0);
                let end = interpolate_vertex(a, b, t1);
                let joins = current.last().is_some_and(|last| {
                    let dx = last.x - start.x;
                    let dy = last.y - start.y;
                    dx * dx + dy * dy <= 1e-16
                });
                if !current.is_empty() && !joins {
                    if current.len() >= 2 {
                        let len = current.len();
                        let mut out = if len == 2 {
                            vertex_pool.pop_tiny().unwrap_or_else(|| Vec::with_capacity(2))
                        } else {
                            vertex_pool.pop_fit_or_alloc(len)
                        };
                        out.extend_from_slice(current);
                        runs.push(out);
                    }
                    current.clear();
                }
                if current.is_empty() {
                    current.push(start);
                }
                if let Some(&last) = current.last() {
                    let dx = last.x - end.x;
                    let dy = last.y - end.y;
                    if dx * dx + dy * dy > 1e-16 {
                        current.push(end);
                    }
                }
            }
        }

        if !changed {
            for recycled in runs.drain(..) {
                vertex_pool.push(recycled);
            }
            kept.push(bead);
            continue;
        }
        if current.len() >= 2 {
            let len = current.len();
            let mut out = if len == 2 {
                vertex_pool.pop_tiny().unwrap_or_else(|| Vec::with_capacity(2))
            } else {
                vertex_pool.pop_fit_or_alloc(len)
            };
            out.extend_from_slice(current);
            runs.push(out);
            current.clear();
        }

        // A closed loop can still reach the rebuild path with a single full-loop
        // run, for example when its closing vertex is repeated and that degenerate
        // segment classifies solid. Drop the duplicate closing point and keep the
        // loop closed instead of demoting it to an open path with a zero-length
        // final segment.
        let mut keep_closed = false;
        if bead.is_closed_loop {
            if let [run] = runs.as_mut_slice() {
                if run.len() >= 3 {
                    let first_point = bead.vertices.xy_styled(0, styles);
                    let near_start = |v: &BeadVertex| {
                        let dx = v.x - first_point[0];
                        let dy = v.y - first_point[1];
                        dx * dx + dy * dy <= 1e-16
                    };
                    let starts_at_seam = run.first().is_some_and(near_start);
                    let ends_at_seam = run.last().is_some_and(near_start);
                    if starts_at_seam && ends_at_seam {
                        run.pop();
                        keep_closed = true;
                    }
                }
            }
        }

        // A closed path may have a sparse fragment on each side of its start vertex.
        // Join those fragments so the seam itself does not create an artificial break.
        if bead.is_closed_loop && !keep_closed && runs.len() > 1 {
            let first_point = bead.vertices.xy_styled(0, styles);
            let joins_at_seam = runs.first().and_then(|run| run.first()).is_some_and(|v| {
                let dx = v.x - first_point[0];
                let dy = v.y - first_point[1];
                dx * dx + dy * dy <= 1e-16
            }) && runs.last().and_then(|run| run.last()).is_some_and(|v| {
                let dx = v.x - first_point[0];
                let dy = v.y - first_point[1];
                dx * dx + dy * dy <= 1e-16
            });
            if joins_at_seam {
                if let Some(mut tail) = runs.pop() {
                    let head = runs.remove(0);
                    tail.extend(head.iter().skip(1).copied());
                    vertex_pool.push(head);
                    runs.insert(0, tail);
                }
            }
        }

        if let crate::ecs_world::BeadVertices::Varied(v) = bead.vertices {
            vertex_pool.push(v);
        }
        for vertices in runs.drain(..) {
            if vertices.len() >= 2 {
                kept.push(ExtrusionBeadComponent {
                    vertices: crate::ecs_world::BeadVertices::Varied(vertices),
                    is_closed_loop: keep_closed,
                    role_tag: bead.role_tag,
                });
            } else {
                vertex_pool.push(vertices);
            }
        }
    }

}

/// Combines generated skin beads with sparse pattern beads clipped to the region
/// classifier. The mask is applied even when the skin scanline pass emitted none:
/// sparse infill must never fill a classified solid region simply because a narrow
/// solid patch fell between skin scanlines.
pub fn combine_skin_and_sparse_infill(
    mut skin_beads: Vec<ExtrusionBeadComponent>,
    sparse_beads: Vec<ExtrusionBeadComponent>,
    classifier: &SolidRegionClassifier<'_>,
) -> Vec<ExtrusionBeadComponent> {
    let mut scratch = MaskSolidScratch::default();
    mask_solid_regions_into(sparse_beads, classifier, &mut skin_beads, &mut scratch);
    skin_beads
}



use crate::polygon_clipper::interpolate_bead_vertex as interpolate_vertex;

#[derive(Clone, Copy, Debug)]
struct SolidSegment {
    c: f64,
    s_start: f64,
    s_end: f64,
    kind: InfillRegionKind,
    tag: &'static str,
    is_unidirectional: bool,
    chord_lo: f64,
    chord_hi: f64,
}

/// Reusable per-layer scratch buffers for
/// [`SolidLayersPass::generate_classified_infill_multilayer_with_holes_and_parity_scratch`].
#[derive(Default)]
pub(crate) struct ClassifiedInfillScratch {
    cvals: Vec<f64>,
    outer_band_off: Vec<u32>,
    outer_band_edges: Vec<u32>,
    breakpoints: Vec<f64>,
    intervals_kind: Vec<(f64, f64, InfillRegionKind)>,
    candidate_edges: Vec<u32>,
    hole_bands: Vec<(Vec<u32>, Vec<u32>)>,
    hole_cvals: Vec<Vec<f64>>,
    scanline_segs: Vec<SolidSegment>,
    scanline_offs: Vec<usize>,
    s_hits: Vec<f64>,
    base_intervals: Vec<(f64, f64)>,
    hole_s_hits: Vec<f64>,
    next_intervals: Vec<(f64, f64)>,
    current_sub: Vec<(f64, f64)>,
    split: Vec<(f64, f64)>,
    surviving_chords: Vec<(f64, f64)>,
    line_segments: Vec<SolidSegment>,
    current_polyline: Vec<[f64; 2]>,
    merged: Vec<SolidSegment>,
    anchored_segments: Vec<SolidSegment>,
    pub(crate) vertex_pool: crate::ecs_world::BeadVertexPool,
}

impl ClassifiedInfillScratch {
}

/// Cross-layer solid skin detection pass.
pub struct SolidLayersPass {
    pub config: SolidLayersConfig,
}

/// Layer position and bead geometry for a classified-infill evaluation.
#[derive(Clone, Copy, Debug)]
pub struct ClassifiedInfillSpec {
    pub z_mm: f64,
    pub layer_index: u32,
    pub layer_height_mm: f64,
    pub width_mm: f64,
}

impl SolidLayersPass {
    pub const fn new(config: SolidLayersConfig) -> Self {
        Self { config }
    }

    /// Builds the region classifier for a layer, so the skin pass and the pattern mask share
    /// one set of coverage indexes.
    pub fn build_classifier<'a>(
        &self,
        layers_above: &'a [Vec<PolygonContour2D>],
        layers_below: &'a [Vec<PolygonContour2D>],
        layer_index: u32,
    ) -> SolidRegionClassifier<'a> {
        SolidRegionClassifier::new(
            layers_above,
            layers_below,
            self.config.solid_layers_top,
            self.config.solid_layers_bottom,
            layer_index,
        )
    }

    /// Builds the region classifier borrowing lookahead slices directly.
    pub fn build_classifier_from_slices<'a>(
        &self,
        layers_above: &[&'a [PolygonContour2D]],
        layers_below: &[&'a [PolygonContour2D]],
        layer_index: u32,
    ) -> SolidRegionClassifier<'a> {
        SolidRegionClassifier::new_from_slices(
            layers_above,
            layers_below,
            self.config.solid_layers_top,
            self.config.solid_layers_bottom,
            layer_index,
        )
    }

    /// Evaluates `contour_current` against multi-layer stacks of preceding and succeeding layer contours,
    /// generating solid monotonic skin for exposed roofs/floors and monotonic top surface finish.
    /// The sparse core is classified but not filled — the pattern generator owns it.
    pub fn generate_classified_infill_multilayer(
        &self,
        contour_current: &PolygonContour2D,
        layers_above: &[Vec<PolygonContour2D>],
        layers_below: &[Vec<PolygonContour2D>],
        spec: ClassifiedInfillSpec,
    ) -> Vec<ExtrusionBeadComponent> {
        let ClassifiedInfillSpec {
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
        } = spec;
        let classifier = self.build_classifier(layers_above, layers_below, layer_index);
        self.generate_classified_infill_multilayer_with(
            &classifier,
            contour_current,
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
        )
    }

    /// As [`Self::generate_classified_infill_multilayer`], reusing a classifier from
    /// [`Self::build_classifier`] so the same regions can also mask pattern infill.
    pub fn generate_classified_infill_multilayer_with(
        &self,
        classifier: &SolidRegionClassifier<'_>,
        contour_current: &PolygonContour2D,
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        self.generate_classified_infill_multilayer_with_holes(
            classifier,
            contour_current,
            &[],
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
        )
    }

    /// As [`Self::generate_classified_infill_multilayer_with`], but subtracting holes
    /// from the active chords before running classification.
    pub fn generate_classified_infill_multilayer_with_holes(
        &self,
        classifier: &SolidRegionClassifier<'_>,
        contour_current: &PolygonContour2D,
        holes: &[PolygonContour2D],
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut all_contours: Vec<&PolygonContour2D> = Vec::with_capacity(1 + holes.len());
        all_contours.push(contour_current);
        all_contours.extend(holes.iter());
        let parity = ScanParityIndex::build(&all_contours);
        self.generate_classified_infill_multilayer_with_holes_and_parity(
            classifier,
            contour_current,
            holes,
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
            &parity,
        )
    }

    /// Variant of [`Self::generate_classified_infill_multilayer_with_holes`] that
    /// reuses a caller-supplied [`ScanParityIndex`] built over `[contour_current, holes...]`.
    pub(crate) fn generate_classified_infill_multilayer_with_holes_and_parity(
        &self,
        classifier: &SolidRegionClassifier<'_>,
        contour_current: &PolygonContour2D,
        holes: &[PolygonContour2D],
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        parity: &ScanParityIndex,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut scratch = ClassifiedInfillScratch::default();
        self.generate_classified_infill_multilayer_with_holes_and_parity_scratch(
            classifier,
            contour_current,
            holes,
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
            parity,
            &mut scratch,
        )
    }

    pub(crate) fn generate_classified_infill_multilayer_with_holes_and_parity_scratch(
        &self,
        classifier: &SolidRegionClassifier<'_>,
        contour_current: &PolygonContour2D,
        holes: &[PolygonContour2D],
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        parity: &ScanParityIndex,
        scratch: &mut ClassifiedInfillScratch,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut beads = Vec::new();
        self.generate_classified_infill_multilayer_with_holes_and_parity_into(
            classifier,
            contour_current,
            holes,
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
            parity,
            None,
            &mut beads,
            scratch,
        );
        beads
    }

    pub(crate) fn generate_classified_infill_multilayer_with_holes_and_parity_into(
        &self,
        classifier: &SolidRegionClassifier<'_>,
        contour_current: &PolygonContour2D,
        holes: &[PolygonContour2D],
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        parity: &ScanParityIndex,
        mut styles: Option<(&mut crate::ecs_world::UniformBeadStyleTable, u32)>,
        beads: &mut Vec<ExtrusionBeadComponent>,
        scratch: &mut ClassifiedInfillScratch,
    ) {        beads.clear();

        let n_verts = contour_current.vertices.len();
        if n_verts < 3 || width_mm <= 0.05 {
            return;
        }

        // Wave-208: Per-island AABB pre-classification against above/below cell oracles.
        let (mut bb_min_x, mut bb_min_y, mut bb_max_x, mut bb_max_y) = (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        );
        for v in contour_current.vertices.iter() {
            if v[0] < bb_min_x { bb_min_x = v[0]; }
            if v[0] > bb_max_x { bb_max_x = v[0]; }
            if v[1] < bb_min_y { bb_min_y = v[1]; }
            if v[1] > bb_max_y { bb_max_y = v[1]; }
        }
        let island_scope = classifier.classify_island_aabb(bb_min_x, bb_min_y, bb_max_x, bb_max_y);
        if island_scope == IslandClassifierScope::Uniform(InfillRegionKind::SparseInternal) {
            return;
        }

        // Alternate raster angle between +45 deg and -45 deg per layer
        let angle_rad = if layer_index.is_multiple_of(2) {
            core::f64::consts::FRAC_PI_4
        } else {
            -core::f64::consts::FRAC_PI_4
        };

        let ux = cos_f32(angle_rad as f32) as f64;
        let uy = sin_f32(angle_rad as f32) as f64;
        let nx = -uy;
        let ny = ux;

        // Compute coordinate span along normal n.
        // CLAIM-340: per-vertex c-projection `v[0]*nx + v[1]*ny` computed ONCE,
        // reused by the min/max pass, the edge_bands build, and every per-scanline
        // band edge test below (identical expression -> bit-identical f64).
        scratch.cvals.clear();
        scratch.cvals.extend(
            contour_current
                .vertices
                .iter()
                .map(|v| v[0] * nx + v[1] * ny),
        );
        let cvals = &scratch.cvals;
        let mut min_c = f64::MAX;
        let mut max_c = f64::MIN;
        for &c in cvals {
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

        // Collect all solid segments per scanline, then chain into polylines
        let spacing = width_mm;
        // CLAIM-329: per-scanline edge bands for the outer contour (same
        // construction as `edge_bands` in `infill_patterns.rs`): edge i can be
        // hit by scanline k only when clo <= c_k <= chi (t in [0,1] iff c in
        // [clo,chi]) — a contiguous k-range via `scanline_k_range`. The band
        // preserves ascending edge order, so the hit list (and the pre-sort
        // greedy dedup below, which depends on insertion order) is identical.
        let start_c = min_c + 0.5 * spacing;
        let n_scan = ceil_f64((max_c - start_c) / spacing).max(0.0) as usize + 1;
        build_scanline_bands_from_cvals_into(
            cvals,
            start_c,
            spacing,
            n_scan,
            &mut scratch.outer_band_off,
            &mut scratch.outer_band_edges,
        );
        let outer_band_off = &scratch.outer_band_off;
        let outer_band_edges = &scratch.outer_band_edges;
        // CLAIM-329: per-hole CSR scanline bands + one pad-0 banded parity
        // index over contour (ci 0) + holes (ci 1..), replacing the full
        // O(V) edge scans per scanline and the full `point_in_polygon` probes.
        if scratch.hole_bands.len() < holes.len() {
            scratch.hole_bands.resize_with(holes.len(), Default::default);
        }
        if scratch.hole_cvals.len() < holes.len() {
            scratch.hole_cvals.resize_with(holes.len(), Vec::new);
        }
        for (hi, h) in holes.iter().enumerate() {
            // CLAIM-340: per-hole per-vertex c-projection hoisted once, reused by
            // both band construction and the per-scanline hole edge test (bit-identical).
            let cv = &mut scratch.hole_cvals[hi];
            cv.clear();
            cv.extend(h.vertices.iter().map(|v| v[0] * nx + v[1] * ny));
            let (ref mut off, ref mut idx) = scratch.hole_bands[hi];
            build_scanline_bands_from_cvals_into(cv, start_c, spacing, n_scan, off, idx);
        }
        let hole_bands = &scratch.hole_bands;
        let hole_cvals = &scratch.hole_cvals;

        // This call site has NO bbox precheck: `holes.iter().any(|h|
        // point_in_polygon(pt, h))` — hence the unboxed `contains_any_from`.
        let inside_any_hole = |pt: [f64; 2]| parity.contains_any_from(1, pt[0], pt[1]);
        // Scratch buffers reused across all islands in the layer.
        let breakpoints = &mut scratch.breakpoints;
        let intervals = &mut scratch.intervals_kind;
        let candidate_edges = &mut scratch.candidate_edges;
        let scanline_segs = &mut scratch.scanline_segs;
        let scanline_offs = &mut scratch.scanline_offs;
        scanline_segs.clear();
        scanline_offs.clear();
        scanline_offs.push(0usize);
        let mut c = start_c;
        let mut line_idx = 0usize;

        let s_hits = &mut scratch.s_hits;
        let base_intervals = &mut scratch.base_intervals;
        let hole_s_hits = &mut scratch.hole_s_hits;
        let next_intervals = &mut scratch.next_intervals;
        let current_sub = &mut scratch.current_sub;
        let split = &mut scratch.split;
        let surviving_chords = &mut scratch.surviving_chords;
        let line_segments = &mut scratch.line_segments;
        let mut scanline_edge_ops = 0u64;

        while c < max_c {
            s_hits.clear();
            base_intervals.clear();
            surviving_chords.clear();
            line_segments.clear();

            // CLAIM-329: only the outer edges banded into this scanline (CSR).
            let bk = line_idx.min(n_scan - 1);
            let b_start = outer_band_off[bk] as usize;
            let b_end = outer_band_off[bk + 1] as usize;
            scanline_edge_ops += (b_end - b_start) as u64;
            for &i_u32 in &outer_band_edges[b_start..b_end] {
                let i = i_u32 as usize;
                let j = if i + 1 == n_verts { 0 } else { i + 1 };
                let p0 = contour_current.vertices[i];
                let p1 = contour_current.vertices[j];

                // CLAIM-340: hoisted per-vertex projection.
                let c0 = cvals[i];
                let c1 = cvals[j];

                if (c0 <= c && c <= c1) || (c1 <= c && c <= c0) {
                    let denom = c1 - c0;
                    if abs_f64(denom) > 1e-9 {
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

            sort_f64_small(s_hits);
            {
                let mut w = 0usize;
                for r in 0..s_hits.len() {
                    if w == 0 || abs_f64(s_hits[r] - s_hits[w - 1]) >= 1e-4 {
                        s_hits[w] = s_hits[r];
                        w += 1;
                    }
                }
                s_hits.truncate(w);
            }

            for pair in s_hits.as_chunks::<2>().0 {
                let s0 = pair[0];
                let s1 = pair[1];
                if s1 - s0 <= 0.05 {
                    continue;
                }
                let mid_s = 0.5 * (s0 + s1);
                let mid_pt = [c * nx + mid_s * ux, c * ny + mid_s * uy];
                // CLAIM-329: banded parity, bit-identical to
                // `point_in_polygon(mid_pt, contour_current)`.
                if parity.parity_odd(0, mid_pt[0], mid_pt[1]) {
                    base_intervals.push((s0, s1));
                }
            }

            // Subtract all inner holes from the intervals
            if !holes.is_empty() && !base_intervals.is_empty() {
                for (hole_idx, hole) in holes.iter().enumerate() {
                    let h_verts = hole.vertices.len();
                    if h_verts < 3 {
                        continue;
                    }
                    // CLAIM-329: only the hole edges banded into this scanline.
                    let k = line_idx.min(n_scan - 1);
                    let (off, idx) = &hole_bands[hole_idx];
                    if off[k] == off[k + 1] {
                        continue;
                    }
                    hole_s_hits.clear();
                    let hcv = &hole_cvals[hole_idx];
                    for &i in &idx[off[k] as usize..off[k + 1] as usize] {
                        let i = i as usize;
                        let j = if i + 1 == h_verts { 0 } else { i + 1 };
                        let hp0 = hole.vertices[i];
                        let hp1 = hole.vertices[j];
                        // CLAIM-340: hoisted per-vertex projection.
                        let hc0 = hcv[i];
                        let hc1 = hcv[j];
                        if (hc0 <= c && c <= hc1) || (hc1 <= c && c <= hc0) {
                            let hdenom = hc1 - hc0;
                            if abs_f64(hdenom) > 1e-9 {
                                let ht = (c - hc0) / hdenom;
                                if (0.0..=1.0).contains(&ht) {
                                    let hix = hp0[0] + ht * (hp1[0] - hp0[0]);
                                    let hiy = hp0[1] + ht * (hp1[1] - hp0[1]);
                                    let hs = hix * ux + hiy * uy;
                                    hole_s_hits.push(hs);
                                }
                            }
                        }
                    }
                    sort_f64_small(hole_s_hits);
                    {
                        let mut w = 0usize;
                        for r in 0..hole_s_hits.len() {
                            if w == 0 || abs_f64(hole_s_hits[r] - hole_s_hits[w - 1]) >= 1e-4 {
                                hole_s_hits[w] = hole_s_hits[r];
                                w += 1;
                            }
                        }
                        hole_s_hits.truncate(w);
                    }
                    if hole_s_hits.len() < 2 {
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
                        // Subtract hole chords from [int_s0, int_s1]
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
                    core::mem::swap(base_intervals, next_intervals);
                    next_intervals.clear();
                }
            }

            let pt_at = |s: f64| [c * nx + s * ux, c * ny + s * uy];
            for &(s0, s1) in base_intervals.iter() {
                let mut chord = s1 - s0;
                if chord > 0.05 {
                    if holes.is_empty() {
                        surviving_chords.push((s0, s1));
                        continue;
                    }
                    let mid_s = 0.5 * (s0 + s1);
                    let mid_pt = pt_at(mid_s);

                    // CLAIM-329: banded any-parity probes, bit-identical to
                    // `holes.iter().any(|h| point_in_polygon(pt, h))`.
                    if !inside_any_hole(mid_pt) {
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

                        let hole_margin_mm = width_mm * 0.75;
                        let end_abuts_hole = |s: f64| inside_any_hole(pt_at(s));
                        if end_abuts_hole(lo - 0.01) {
                            let cand = lo + hole_margin_mm;
                            if classifier.is_supported(pt_at(cand))
                                || !classifier.is_supported(pt_at(lo))
                            {
                                lo = cand;
                            }
                        }
                        if end_abuts_hole(hi + 0.01) {
                            let cand = hi - hole_margin_mm;
                            if classifier.is_supported(pt_at(cand))
                                || !classifier.is_supported(pt_at(hi))
                            {
                                hi = cand;
                            }
                        }
                        chord = hi - lo;
                        if chord > width_mm * 1.5 {
                            surviving_chords.push((lo, hi));
                        }
                    }
                }
            }

            for &(lo, hi) in surviving_chords.iter() {
                // Exact solid intervals along the chord: split at every above/below
                // contour edge (classifier.solid_intervals, the dual of the sparse
                // mask's sparse_intervals) and classify each sub-interval midpoint.
                // This emits skin only where kind_at says solid at EVERY point of
                // the segment — sample-quantized emission overshot by up to one
                // sample step into sparse bands at narrow hull edges (BROKEN-004 E1).
                match island_scope {
                    IslandClassifierScope::Uniform(k) => {
                        intervals.clear();
                        intervals.push((0.0, 1.0, k));
                    }
                    IslandClassifierScope::Mixed {
                        active_above,
                        active_below,
                        const_solid_top,
                        const_solid_bottom,
                    } => {
                        let a_pt = pt_at(lo);
                        let b_pt = pt_at(hi);
                        classifier.solid_intervals_with_kind_scoped(
                            a_pt,
                            b_pt,
                            active_above,
                            active_below,
                            const_solid_top,
                            const_solid_bottom,
                            breakpoints,
                            intervals,
                            candidate_edges,
                        );
                    }
                    IslandClassifierScope::Fallback => {
                        let a_pt = pt_at(lo);
                        let b_pt = pt_at(hi);
                        classifier.solid_intervals_with_kind(
                            a_pt,
                            b_pt,
                            breakpoints,
                            intervals,
                            candidate_edges,
                        );
                    }
                }

                for &(t0, t1, k) in intervals.iter() {
                    let seg_start_s = lo + (hi - lo) * t0;
                    let seg_end_s = lo + (hi - lo) * t1;
                    if seg_end_s - seg_start_s <= 1e-6 {
                        continue;
                    }
                    let skin = match k {
                        InfillRegionKind::TopSurface => {
                            Some((InfillRegionKind::TopSurface, "Skin::TopSurface", true))
                        }
                        InfillRegionKind::SolidTop => {
                            Some((InfillRegionKind::SolidTop, "Skin::SolidTop", false))
                        }
                        InfillRegionKind::SolidBottom => {
                            Some((InfillRegionKind::SolidBottom, "Skin::SolidBottom", false))
                        }
                        InfillRegionKind::SparseInternal => None,
                    };
                    if let Some((kind, tag, is_unidirectional)) = skin {
                        line_segments.push(SolidSegment {
                            c,
                            s_start: seg_start_s,
                            s_end: seg_end_s,
                            kind,
                            tag,
                            is_unidirectional,
                            chord_lo: lo,
                            chord_hi: hi,
                        });
                    }
                }
            }

            if !line_segments.is_empty() {
                scanline_segs.extend_from_slice(&line_segments);
                scanline_offs.push(scanline_segs.len());
            }

            c += spacing;
            line_idx += 1;
        }

        // Now chain segments into polylines.
        // Strategy: within each scanline, merge adjacent segments of same kind.
        // Then connect scanlines in serpentine order: end of scanline i connects to
        // start of scanline i+1 if their s-ranges overlap and kind matches.
        let current_polyline = &mut scratch.current_polyline;
        current_polyline.clear();
        let mut current_kind: Option<InfillRegionKind> = None;
        let mut current_tag: Option<&'static str> = None;
        let mut _current_is_unidirectional = false;

        #[allow(clippy::too_many_arguments)]
        fn emit_polyline(
            polyline: &mut Vec<[f64; 2]>,
            tag: &'static str,
            z_mm: f64,
            width_mm: f64,
            layer_height_mm: f64,
            styles: &mut Option<(&mut crate::ecs_world::UniformBeadStyleTable, u32)>,
            vertex_pool: &mut crate::ecs_world::BeadVertexPool,
            beads: &mut Vec<ExtrusionBeadComponent>,
        ) {
            if polyline.len() < 2 {
                polyline.clear();
                return;
            }
            if let Some((st, sidx)) = styles.as_mut() {
                let vertices = st.push_span(polyline, *sidx);
                polyline.clear();
                beads.push(ExtrusionBeadComponent {
                    vertices,
                    is_closed_loop: false,
                    role_tag: tag,
                });
                return;
            }
            let need = polyline.len();
            let mut vertices = if need == 2 {
                vertex_pool
                    .pop_tiny()
                    .unwrap_or_else(|| Vec::with_capacity(2))
            } else {
                vertex_pool
                    .pop_fit(need)
                    .unwrap_or_else(|| Vec::with_capacity(need.max(16).next_power_of_two()))
            };
            for &pt in polyline.iter() {
                vertices.push(BeadVertex {
                    x: pt[0],
                    y: pt[1],
                    z: z_mm,
                    width_mm,
                    height_mm: layer_height_mm,
                });
            }
            polyline.clear();
            beads.push(ExtrusionBeadComponent {
                vertices: crate::ecs_world::BeadVertices::Varied(vertices),
                is_closed_loop: false,
                role_tag: tag,
            });
        }

        let merged = &mut scratch.merged;
        let anchored_segments = &mut scratch.anchored_segments;
        let vertex_pool = &mut scratch.vertex_pool;
        for (line_idx, seg_win) in scanline_offs.windows(2).enumerate() {
            let segments = &scanline_segs[seg_win[0]..seg_win[1]];
            // Merge adjacent solid segments on this scanline across kind boundaries into continuous runs
            merged.clear();
            for &seg in segments {
                if let Some(last) = merged.last_mut() {
                    // Contiguous if gap <= 1e-4
                    if (seg.s_start - last.s_end).abs() <= 1e-4 {
                        last.s_end = seg.s_end;
                        last.chord_hi = seg.chord_hi;
                        // Unified role precedence:
                        // 1. TopSurface (prints last on top shell)
                        // 2. SolidBottom (if any portion is over air in layer below)
                        // 3. Otherwise SolidTop
                        if seg.kind == InfillRegionKind::TopSurface
                            || last.kind == InfillRegionKind::TopSurface
                        {
                            last.kind = InfillRegionKind::TopSurface;
                            last.tag = "Skin::TopSurface";
                            last.is_unidirectional = true;
                        } else if seg.kind == InfillRegionKind::SolidBottom
                            || last.kind == InfillRegionKind::SolidBottom
                        {
                            last.kind = InfillRegionKind::SolidBottom;
                            last.tag = "Skin::SolidBottom";
                            last.is_unidirectional = false;
                        } else {
                            last.kind = InfillRegionKind::SolidTop;
                            last.tag = "Skin::SolidTop";
                            last.is_unidirectional = false;
                        }
                        continue;
                    }
                }
                merged.push(seg);
            }

            // Enforce Anchored-span Invariant (Invariant L6):
            anchored_segments.clear();
            for mut seg in merged.drain(..) {
                let seg_len = seg.s_end - seg.s_start;
                if seg_len < 0.05 {
                    continue;
                }

                let p_start = [seg.c * nx + seg.s_start * ux, seg.c * ny + seg.s_start * uy];
                let p_end = [seg.c * nx + seg.s_end * ux, seg.c * ny + seg.s_end * uy];

                // Check whether this run contains any unsupported span over layer i-1
                let mut start_sup: Option<bool> = None;
                let mut end_sup: Option<bool> = None;
                let has_unsupported = seg.kind == InfillRegionKind::SolidBottom
                    || {
                        let s = classifier.is_supported(p_start);
                        start_sup = Some(s);
                        !s
                    }
                    || {
                        let e = classifier.is_supported(p_end);
                        end_sup = Some(e);
                        !e
                    }
                    || !classifier.is_supported([
                        seg.c * nx + 0.5 * (seg.s_start + seg.s_end) * ux,
                        seg.c * ny + 0.5 * (seg.s_start + seg.s_end) * uy,
                    ]);

                if has_unsupported {
                    // First ensure the run spans end-to-end to the chord boundaries if ends were over air
                    if seg.s_start > seg.chord_lo
                        && !start_sup.unwrap_or_else(|| classifier.is_supported(p_start))
                    {
                        seg.s_start = seg.chord_lo;
                    }
                    if seg.s_end < seg.chord_hi
                        && !end_sup.unwrap_or_else(|| classifier.is_supported(p_end))
                    {
                        seg.s_end = seg.chord_hi;
                    }

                    // If still over air, step into the wall boundary up to width_mm to reach solid support
                    let max_ext = width_mm;
                    let step = 0.05;
                    while !classifier.is_supported([
                        seg.c * nx + seg.s_start * ux,
                        seg.c * ny + seg.s_start * uy,
                    ]) && seg.s_start >= seg.chord_lo - max_ext
                    {
                        seg.s_start -= step;
                    }
                    while !classifier
                        .is_supported([seg.c * nx + seg.s_end * ux, seg.c * ny + seg.s_end * uy])
                        && seg.s_end <= seg.chord_hi + max_ext
                    {
                        seg.s_end += step;
                    }

                    // If a floating stub (< 1.0 mm) has an unsupported span, drop it
                    let new_len = seg.s_end - seg.s_start;
                    if new_len < 1.0 {
                        continue;
                    }
                }

                anchored_segments.push(seg);
            }

            // Determine serpentine direction: even lines forward, odd lines backward
            let forward = line_idx % 2 == 0;
            if !forward {
                anchored_segments.reverse();
            }

            for seg in anchored_segments.drain(..) {
                let p_start = [seg.c * nx + seg.s_start * ux, seg.c * ny + seg.s_start * uy];
                let p_end = [seg.c * nx + seg.s_end * ux, seg.c * ny + seg.s_end * uy];

                let (from, to) = if forward {
                    (p_start, p_end)
                } else {
                    (p_end, p_start)
                };

                // Check if we can extend the current polyline
                let can_extend = !current_polyline.is_empty()
                    && current_kind == Some(seg.kind)
                    && current_tag == Some(seg.tag);

                if can_extend {
                    if let Some(last_pt) = current_polyline.last() {
                        // Check if the new segment starts where the polyline ended
                        let dx = last_pt[0] - from[0];
                        let dy = last_pt[1] - from[1];
                        let dist_sq = dx * dx + dy * dy;

                        if dist_sq <= 1e-8 {
                            // Connect: add the new segment's points (skip first if it duplicates)
                            current_polyline.push(from);
                            if (to[0] - from[0]).abs() > 1e-9 || (to[1] - from[1]).abs() > 1e-9 {
                                current_polyline.push(to);
                            }
                            continue;
                        }
                    }
                }

                // Cannot extend: emit current polyline and start new
                if !current_polyline.is_empty() {
                    if let Some(tag) = current_tag {
                        emit_polyline(
                            current_polyline,
                            tag,
                            z_mm,
                            width_mm,
                            layer_height_mm,
                            &mut styles,
                            vertex_pool,
                            beads,
                        );
                    }
                }

                // Start new polyline
                current_polyline.push(from);
                current_polyline.push(to);
                current_kind = Some(seg.kind);
                current_tag = Some(seg.tag);
                _current_is_unidirectional = seg.is_unidirectional;
            }
        }

        // Emit final polyline
        if !current_polyline.is_empty() {
            if let Some(tag) = current_tag {
                emit_polyline(
                    current_polyline,
                    tag,
                    z_mm,
                    width_mm,
                    layer_height_mm,
                    &mut styles,
                    vertex_pool,
                    beads,
                );
            }
        }

        crate::perf_profile::count_work(crate::perf_profile::WorkSlot::Domain7, scanline_edge_ops);
    }

    /// Backward-compatible single-slice entry point delegating to `generate_classified_infill_multilayer`.
    pub fn generate_classified_infill(
        &self,
        contour_current: &PolygonContour2D,
        contours_above: &[PolygonContour2D],
        contours_below: &[PolygonContour2D],
        spec: ClassifiedInfillSpec,
    ) -> Vec<ExtrusionBeadComponent> {
        let ClassifiedInfillSpec {
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
        } = spec;
        let above_stack = if contours_above.is_empty() {
            alloc::vec![]
        } else {
            alloc::vec![contours_above.to_vec()]
        };
        let below_stack = if contours_below.is_empty() {
            alloc::vec![]
        } else {
            alloc::vec![contours_below.to_vec()]
        };
        self.generate_classified_infill_multilayer(
            contour_current,
            &above_stack,
            &below_stack,
            ClassifiedInfillSpec {
                z_mm,
                layer_index,
                layer_height_mm,
                width_mm,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn edge_index_degenerate_polygons_do_not_panic() {
        // Wraparound indexing is now branch-based (`if i == 0 { n - 1 } …`); pin
        // that empty / degenerate contours stay safe and classify as air.
        for verts in [vec![], vec![[0.0, 0.0]], vec![[0.0, 0.0], [1.0, 1.0]]] {
            let poly = PolygonContour2D {
                vertices: verts,
                signed_area_mm2: 0.0,
            };
            let mut all_off = Vec::new();
            let mut all_edges = Vec::new();
            let index = EdgeIndex::push_into(&poly, &mut all_off, &mut all_edges);
            assert_eq!(index.band_count, 0);
            assert!(!index.contains([0.5, 0.5], &poly.vertices, &all_off, &all_edges));
        }
    }

    fn make_square(center_x: f64, center_y: f64, half_size: f64) -> PolygonContour2D {
        PolygonContour2D {
            vertices: vec![
                [center_x - half_size, center_y - half_size],
                [center_x + half_size, center_y - half_size],
                [center_x + half_size, center_y + half_size],
                [center_x - half_size, center_y + half_size],
            ],
            signed_area_mm2: (2.0 * half_size) * (2.0 * half_size),
        }
    }

    #[test]
    fn test_edge_index_matches_full_ray_cast() {
        // L-shaped contour: long vertical span, a concave notch and edges that start
        // and end outside the query bands.
        let poly = PolygonContour2D {
            vertices: vec![
                [0.0, 0.0],
                [10.0, 0.0],
                [10.0, 4.0],
                [4.0, 4.0],
                [4.0, 10.0],
                [0.0, 10.0],
            ],
            signed_area_mm2: 64.0,
        };
        let mut all_off = Vec::new();
        let mut all_edges = Vec::new();
        let index = EdgeIndex::push_into(&poly, &mut all_off, &mut all_edges);

        for iy in 0..=110 {
            for ix in 0..=110 {
                let pt = [ix as f64 * 0.1 - 0.5, iy as f64 * 0.1 - 0.5];
                assert_eq!(
                    index.contains(pt, &poly.vertices, &all_off, &all_edges),
                    point_in_polygon(pt, &poly),
                    "bucketed ray cast disagreed at {pt:?}"
                );
            }
        }
    }

    #[test]
    fn test_classifier_matches_emitted_skin_beads() {
        let layer0 = make_square(100.0, 100.0, 10.0);
        let layer1 = make_square(100.0, 100.0, 5.0);
        let pass = SolidLayersPass::new(SolidLayersConfig::new(1, 1));
        let above = vec![vec![layer1]];
        let below = vec![vec![layer0.clone()]];

        let beads = pass.generate_classified_infill_multilayer(
            &layer0,
            &above,
            &below,
            ClassifiedInfillSpec {
                z_mm: 0.40,
                layer_index: 1,
                layer_height_mm: 0.20,
                width_mm: 0.40,
            },
        );
        let classifier = pass.build_classifier(&above, &below, 1);
        assert!(!beads.is_empty());

        for bead in &beads {
            let a = bead.vertices[0];
            let b = bead.vertices[1];
            let mid = [0.5 * (a.x + b.x), 0.5 * (a.y + b.y)];
            match bead.role_tag {
                "Skin::SolidTop" | "Skin::TopSurface" | "Skin::SolidBottom" => assert!(
                    classifier.is_solid(mid),
                    "{} bead midpoint {mid:?} must classify solid",
                    bead.role_tag
                ),
                other => panic!("the skin pass must emit only skin beads, got {other}"),
            }
        }
    }

    #[test]
    fn test_mask_solid_regions_splits_crossing_bead() {
        // Layer +1 covers two separate bands, so the gap between them is exposed roof.
        let above = vec![vec![
            make_square(90.0, 100.0, 4.0),
            make_square(110.0, 100.0, 4.0),
        ]];
        let below = vec![vec![make_square(100.0, 100.0, 30.0)]];
        let pass = SolidLayersPass::new(SolidLayersConfig::new(1, 1));
        let classifier = pass.build_classifier(&above, &below, 5);

        // A path straight across both covered bands and the roofed gap between them.
        let bead = ExtrusionBeadComponent {
            vertices: (85..=115)
                .step_by(2)
                .map(|x| BeadVertex {
                    x: x as f64,
                    y: 100.0,
                    z: 0.4,
                    width_mm: 0.45,
                    height_mm: 0.2,
                })
                .collect(),
            is_closed_loop: false,
            role_tag: "Infill::Gyroid",
        };

        let kept = mask_solid_regions(vec![bead], &classifier);
        assert_eq!(
            kept.len(),
            2,
            "the exposed gap must split the bead, not be bridged"
        );
        for run in &kept {
            assert!(run.vertices.len() >= 2);
            assert_eq!(run.role_tag, "Infill::Gyroid");
            for v in &run.vertices {
                let covered = (86.0..=94.0).contains(&v.x) || (106.0..=114.0).contains(&v.x);
                assert!(
                    covered,
                    "masked run must stay inside the covered bands, found x={}",
                    v.x
                );
            }
        }
    }

    #[test]
    fn test_mask_solid_regions_single_split_across_many_bands() {
        // A contour 60 mm tall puts each crossing edge into many 1 mm y-bands, so the
        // edge index hands the same edge to a segment several times. The sparse run
        // must still come out once, ordered, with no duplicated breakpoint.
        let tall = PolygonContour2D {
            vertices: vec![[95.0, 70.0], [105.0, 70.0], [105.0, 130.0], [95.0, 130.0]],
            signed_area_mm2: 600.0,
        };
        let above = vec![vec![tall.clone()]];
        let below = vec![vec![tall]];
        let pass = SolidLayersPass::new(SolidLayersConfig::new(1, 1));
        let classifier = pass.build_classifier(&above, &below, 5);

        let bead = ExtrusionBeadComponent {
            vertices: (85..=115)
                .step_by(2)
                .map(|x| BeadVertex {
                    x: x as f64,
                    y: x as f64,
                    z: 0.4,
                    width_mm: 0.45,
                    height_mm: 0.2,
                })
                .collect(),
            is_closed_loop: false,
            role_tag: "Infill::Gyroid",
        };

        let kept = mask_solid_regions(vec![bead], &classifier);
        assert_eq!(
            kept.len(),
            1,
            "the sparse span must be one run, not several"
        );
        let xs: Vec<f64> = kept[0].vertices.iter().map(|v| v.x).collect();
        assert_eq!(
            xs,
            vec![95.0, 97.0, 99.0, 101.0, 103.0, 105.0],
            "run {xs:?} must be exactly the samples inside the contour"
        );
        for pair in kept[0].vertices.windows(2) {
            assert!(
                pair[1].x > pair[0].x,
                "breakpoints must stay ordered and unique"
            );
        }
    }

    #[test]
    fn test_mask_solid_regions_detects_narrow_crossing_between_samples() {
        let upper_with_notch = PolygonContour2D {
            vertices: vec![
                [95.0, 95.0],
                [99.2, 95.0],
                [99.2, 100.1],
                [99.4, 100.1],
                [99.4, 95.0],
                [105.0, 95.0],
                [105.0, 105.0],
                [95.0, 105.0],
            ],
            signed_area_mm2: 0.0,
        };
        let above = [vec![make_square(100.0, 100.0, 5.0)], vec![upper_with_notch]];
        let below = [vec![make_square(100.0, 100.0, 10.0)]];
        let pass = SolidLayersPass::new(SolidLayersConfig::new(2, 1));
        let classifier = pass.build_classifier(&above, &below, 5);
        assert!(classifier.is_solid([99.3, 100.0]));
        assert!(!classifier.is_solid([99.0, 100.0]));
        assert!(!classifier.is_solid([99.6, 100.0]));
        assert!(classifier.is_solid([99.2, 100.0]));
        assert!(!classifier.is_solid([99.5, 100.0]));
        assert!(!classifier.is_solid([99.7, 100.0]));
        let bead = ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 98.0,
                    y: 100.0,
                    z: 1.0,
                    width_mm: 0.4,
                    height_mm: 0.2,
                },
                BeadVertex {
                    x: 102.0,
                    y: 100.0,
                    z: 1.0,
                    width_mm: 0.4,
                    height_mm: 0.2,
                },
            ].into(),
            is_closed_loop: false,
            role_tag: "Infill::Grid",
        };

        let kept = mask_solid_regions(vec![bead], &classifier);
        assert_eq!(
            kept.len(),
            2,
            "the narrow roof must split the long infill segment"
        );
        for run in &kept {
            assert_eq!(run.vertices.len(), 2);
            for segment in run.vertices.windows(2) {
                for step in 0..=16 {
                    let t = step as f64 / 16.0;
                    let x = segment[0].x + (segment[1].x - segment[0].x) * t;
                    let y = segment[0].y + (segment[1].y - segment[0].y) * t;
                    if step > 0 && step < 16 {
                        assert_eq!(
                            classifier.kind_at([x, y]),
                            InfillRegionKind::SparseInternal,
                            "masked output crosses solid at ({x}, {y})"
                        );
                    }
                }
            }
        }
        assert!(kept[0].vertices[1].x <= 99.2 + 1e-8);
        assert!(kept[1].vertices[0].x >= 99.4 - 1e-8);
    }

    #[test]
    fn test_mask_solid_regions_keeps_fully_sparse_closed_loop_unchanged() {
        // `above[0]` covers the loop, so every point is sparse. The second,
        // disjoint contour only exercises multi-contour coverage; it must not
        // split or reopen a loop that crosses no solid region.
        // NOTE: a contour nested inside the big square would be a HOLE under
        // even-odd coverage (all slicer contours arrive CCW-normalized, so
        // nesting depth — not winding sign — is the hole signal, matching
        // pipeline `classify_contour_nesting` / `bead_inside_solid` parity).
        // Such a hole crossed by the loop would correctly read as exposed roof,
        // so the overlap case keeps the second contour disjoint instead.
        let above = vec![vec![
            make_square(100.0, 100.0, 20.0),
            make_square(140.0, 100.0, 1.5),
        ]];
        let below = vec![vec![make_square(100.0, 100.0, 20.0)]];
        let pass = SolidLayersPass::new(SolidLayersConfig::new(1, 1));
        let classifier = pass.build_classifier(&above, &below, 5);

        let bead = ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 98.0,
                    y: 98.0,
                    z: 1.0,
                    width_mm: 0.4,
                    height_mm: 0.2,
                },
                BeadVertex {
                    x: 102.0,
                    y: 98.0,
                    z: 1.0,
                    width_mm: 0.4,
                    height_mm: 0.2,
                },
                BeadVertex {
                    x: 102.0,
                    y: 102.0,
                    z: 1.0,
                    width_mm: 0.4,
                    height_mm: 0.2,
                },
                BeadVertex {
                    x: 98.0,
                    y: 102.0,
                    z: 1.0,
                    width_mm: 0.4,
                    height_mm: 0.2,
                },
            ].into(),
            is_closed_loop: true,
            role_tag: "Infill::Gyroid",
        };
        let original_vertices = bead.vertices.clone();

        let kept = mask_solid_regions(vec![bead], &classifier);
        assert_eq!(kept.len(), 1);
        assert!(
            kept[0].is_closed_loop,
            "a loop with no solid interval must stay closed"
        );
        assert_eq!(
            kept[0].vertices.len(),
            original_vertices.len(),
            "breakpoints that do not remove material must not resample the loop"
        );
    }

    #[test]
    fn test_skin_sparse_combination_masks_even_without_skin_beads() {
        let upper_with_notch = PolygonContour2D {
            vertices: vec![
                [95.0, 95.0],
                [99.2, 95.0],
                [99.2, 100.1],
                [99.4, 100.1],
                [99.4, 95.0],
                [105.0, 95.0],
                [105.0, 105.0],
                [95.0, 105.0],
            ],
            signed_area_mm2: 0.0,
        };
        let above = [vec![make_square(100.0, 100.0, 5.0)], vec![upper_with_notch]];
        let below = [vec![make_square(100.0, 100.0, 10.0)]];
        let pass = SolidLayersPass::new(SolidLayersConfig::new(2, 1));
        let classifier = pass.build_classifier(&above, &below, 5);
        let sparse = ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 98.0,
                    y: 100.0,
                    z: 1.0,
                    width_mm: 0.4,
                    height_mm: 0.2,
                },
                BeadVertex {
                    x: 102.0,
                    y: 100.0,
                    z: 1.0,
                    width_mm: 0.4,
                    height_mm: 0.2,
                },
            ].into(),
            is_closed_loop: false,
            role_tag: "Infill::Grid",
        };

        let beads = combine_skin_and_sparse_infill(Vec::new(), vec![sparse], &classifier);
        assert_eq!(
            beads.len(),
            2,
            "sparse infill must be masked even if skin scanlines emitted no bead"
        );
        for run in &beads {
            for segment in run.vertices.windows(2) {
                for step in 0..=16 {
                    let t = step as f64 / 16.0;
                    let x = segment[0].x + (segment[1].x - segment[0].x) * t;
                    let y = segment[0].y + (segment[1].y - segment[0].y) * t;
                    if step > 0 && step < 16 {
                        assert_eq!(
                            classifier.kind_at([x, y]),
                            InfillRegionKind::SparseInternal,
                            "masked output crosses solid at ({x}, {y})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn test_default() {
        let c = SolidLayersConfig::default();
        assert_eq!(c, SolidLayersConfig::new_default());
        let p = SolidLayersPass::new(SolidLayersConfig::default());
        assert_eq!(p.config.solid_layers_top, 4);
    }

    #[test]
    fn test_kind_at_empty_plane_above_is_roof() {
        // above = one EMPTY plane (air at i+1): the point is an exposed top surface.
        // Regression: the old gate 1 required !above[0].is_empty() and gate 2 skipped
        // k=0, so this classified SparseInternal.
        let cur = make_square(100.0, 100.0, 10.0);
        let above: Vec<Vec<PolygonContour2D>> = vec![Vec::new()];
        let below: Vec<Vec<PolygonContour2D>> = vec![vec![cur.clone()]];
        let c = SolidRegionClassifier::new(&above, &below, 4, 3, 5);
        assert_eq!(c.kind_at([100.0, 100.0]), InfillRegionKind::TopSurface);
    }

    #[test]
    fn test_kind_at_air_at_i1_with_cover_at_i2_is_roof() {
        // BROKEN-004: air at i+1 + geometry at i+2..N => TopSurface (exposed at i+1),
        // never SparseInternal. Old gate 1 required `!above[0].is_empty()` and gate 2
        // scanned `1..N_top` (skipping above[0]), so [AIR, geom, geom] fell through
        // to SparseInternal. Gate 1 is now `!above.is_empty() && !above[0].contains(pt)`
        // so an empty above[0] counts as exposed.
        let cur = make_square(100.0, 100.0, 10.0);
        let above: Vec<Vec<PolygonContour2D>> =
            vec![Vec::new(), vec![cur.clone()], vec![cur.clone()]];
        let below: Vec<Vec<PolygonContour2D>> = vec![vec![cur.clone()]];
        let c = SolidRegionClassifier::new(&above, &below, 4, 3, 5);
        assert_eq!(c.kind_at([100.0, 100.0]), InfillRegionKind::TopSurface);
    }

    #[test]
    fn test_kind_at_fallback_above_current_stays_sparse() {
        // Pinned contract for `test_pipeline_solid_skin_detection_cross_layer`:
        // pipeline fallback above=[current] contains the interior point, so layer 5
        // (outside the bottom zone, no below lookahead) stays SparseInternal.
        let cur = make_square(100.0, 100.0, 10.0);
        let above: Vec<Vec<PolygonContour2D>> = vec![vec![cur.clone()]];
        let below: Vec<Vec<PolygonContour2D>> = Vec::new();
        let c = SolidRegionClassifier::new(&above, &below, 4, 3, 5);
        assert_eq!(c.kind_at([100.0, 100.0]), InfillRegionKind::SparseInternal);
    }

    #[test]
    fn test_kind_at_air_gap_behind_geometry_is_solid_top() {
        // above = [geom, AIR, geom, geom]: a point covered at i+1 but with air at i+2
        // is SolidTop (within N_top of a roof); a point NOT covered at i+1 is TopSurface.
        let cur = make_square(100.0, 100.0, 10.0);
        let small = make_square(100.0, 100.0, 5.0);
        let above: Vec<Vec<PolygonContour2D>> = vec![
            vec![small.clone()],
            Vec::new(),
            vec![small.clone()],
            vec![small.clone()],
        ];
        let below: Vec<Vec<PolygonContour2D>> = vec![vec![cur.clone()]];
        let c = SolidRegionClassifier::new(&above, &below, 4, 3, 5);
        assert_eq!(c.kind_at([100.0, 100.0]), InfillRegionKind::SolidTop); // covered at i+1, air at i+2
        assert_eq!(c.kind_at([115.0, 115.0]), InfillRegionKind::TopSurface); // air at i+1
    }

    #[test]
    fn test_kind_at_deck_interior_exposed_is_solid_top() {
        // Synthetic 3-layer deck (BENCHY_DECK_ROOT_CAUSE §6 #1): below = hull
        // 20x20, current = deck 20x20, above = [deck 20x20, cabin 6x6, air, air]
        // with N_top=4. A deck-interior point outside the cabin walls is covered
        // at i+1 but sees air at i+2, so it must be SolidTop — never Sparse.
        let hull = make_square(100.0, 100.0, 10.0);
        let deck = make_square(100.0, 100.0, 10.0);
        let cabin = make_square(100.0, 100.0, 3.0);
        let above: Vec<Vec<PolygonContour2D>> =
            vec![vec![deck], vec![cabin], Vec::new(), Vec::new()];
        let below: Vec<Vec<PolygonContour2D>> = vec![vec![hull]];
        let c = SolidRegionClassifier::new(&above, &below, 4, 3, 5);
        // Deck edge outside the cabin (inside deck, outside 6x6 cabin).
        assert_eq!(c.kind_at([108.0, 100.0]), InfillRegionKind::SolidTop);
    }

    #[test]
    fn test_kind_at_cabin_void_hole_subtracted_is_top_surface() {
        // Core blindness regression: the cabin opening is a hole nested in the
        // deck plane, i.e. above[0] = [deck outer 20x20, cabin hole 6x6].
        // A point inside the hole has even nesting depth (2) so it is air, even
        // though the outer-contour `contains` (any-contour ray cast) reports
        // covered. The old gate read it as Sparse; depth-aware coverage must
        // read it as TopSurface.
        let hull = make_square(100.0, 100.0, 10.0);
        let deck_outer = make_square(100.0, 100.0, 10.0);
        let cabin_hole = make_square(100.0, 100.0, 3.0);
        let plane = vec![deck_outer, cabin_hole];
        // Document the divergence directly on the coverage primitive.
        let cov = LayerCoverage::new(&plane);
        assert!(
            cov.contains([100.0, 100.0]),
            "outer-contour contains must stay true inside the hole (the bug)"
        );
        assert!(
            !cov.contains_solid([100.0, 100.0]),
            "depth-aware coverage must subtract the hole"
        );
        assert!(
            cov.contains_solid([108.0, 100.0]),
            "solid ring outside the hole stays solid"
        );
        // Single-layer lookahead isolates gate 1: missing k>=1 layers count as
        // covered, so only the hole decides.
        let above: Vec<Vec<PolygonContour2D>> = vec![plane];
        let below: Vec<Vec<PolygonContour2D>> = vec![vec![hull]];
        let c = SolidRegionClassifier::new(&above, &below, 4, 3, 5);
        assert_eq!(
            c.kind_at([100.0, 100.0]),
            InfillRegionKind::TopSurface,
            "cabin-void point under the outer hull must be exposed"
        );
        assert_eq!(
            c.kind_at([108.0, 100.0]),
            InfillRegionKind::SparseInternal,
            "solid ring covered above and below stays sparse (no over-trigger)"
        );
    }

    #[test]
    fn test_kind_at_deck_hole_stack_ring_stays_sparse() {
        // Enclosed solid stays Sparse: every lookahead plane carries the same
        // [deck outer, cabin hole] nesting and the probe point sits on the
        // solid ring (odd depth on all planes), supported below by the hull.
        let hull = make_square(100.0, 100.0, 10.0);
        let plane = || {
            vec![
                make_square(100.0, 100.0, 10.0),
                make_square(100.0, 100.0, 3.0),
            ]
        };
        let above: Vec<Vec<PolygonContour2D>> = vec![plane(), plane(), plane(), plane()];
        let below: Vec<Vec<PolygonContour2D>> = vec![vec![hull]];
        let c = SolidRegionClassifier::new(&above, &below, 4, 3, 5);
        assert_eq!(c.kind_at([108.0, 100.0]), InfillRegionKind::SparseInternal);
    }

    #[test]
    fn test_kind_at_deck_fallback_above_current_stays_sparse() {
        // Pinned contract (deck-flavoured duplicate of
        // `test_kind_at_fallback_above_current_stays_sparse`): pipeline fallback
        // above=[current] assumes covered, so a deck-interior point with no
        // below lookahead (outside the bottom zone) stays Sparse.
        let deck = make_square(100.0, 100.0, 10.0);
        let above: Vec<Vec<PolygonContour2D>> = vec![vec![deck]];
        let below: Vec<Vec<PolygonContour2D>> = Vec::new();
        let c = SolidRegionClassifier::new(&above, &below, 4, 3, 5);
        assert_eq!(c.kind_at([100.0, 100.0]), InfillRegionKind::SparseInternal);
        assert_eq!(c.kind_at([108.0, 100.0]), InfillRegionKind::SparseInternal);
    }

    #[test]
    fn test_kind_at_fully_covered_is_sparse() {
        let cur = make_square(100.0, 100.0, 10.0);
        let above: Vec<Vec<PolygonContour2D>> = vec![vec![cur.clone()], vec![cur.clone()]];
        let below: Vec<Vec<PolygonContour2D>> = vec![vec![cur.clone()]];
        let c = SolidRegionClassifier::new(&above, &below, 4, 3, 5);
        assert_eq!(c.kind_at([100.0, 100.0]), InfillRegionKind::SparseInternal);
    }

    #[test]
    fn test_kind_at_empty_above_slice_is_sparse_not_vacuous_solid() {
        // Caller supplied NO lookahead (above = &[]): unknown ⇒ sparse, symmetric with
        // empty below. The old code's `above.is_empty()` vacuous-true made everything solid.
        let cur = make_square(100.0, 100.0, 10.0);
        let above: Vec<Vec<PolygonContour2D>> = Vec::new();
        let below: Vec<Vec<PolygonContour2D>> = vec![vec![cur.clone()]];
        let c = SolidRegionClassifier::new(&above, &below, 4, 3, 5);
        assert_eq!(c.kind_at([100.0, 100.0]), InfillRegionKind::SparseInternal);
    }

    #[test]
    fn test_empty_contour() {
        let pass = SolidLayersPass::new(SolidLayersConfig::new(1, 1));
        let beads = pass.generate_classified_infill(
            &PolygonContour2D {
                vertices: vec![],
                signed_area_mm2: 0.0,
            },
            &[],
            &[],
            ClassifiedInfillSpec {
                z_mm: 0.2,
                layer_index: 0,
                layer_height_mm: 0.2,
                width_mm: 0.4,
            },
        );
        assert!(beads.is_empty());
    }

    #[test]
    fn test_degenerate_contour() {
        let pass = SolidLayersPass::new(SolidLayersConfig::new(1, 1));
        let beads = pass.generate_classified_infill(
            &PolygonContour2D {
                vertices: vec![[5.0, 5.0], [5.0, 5.0], [5.0, 5.0]],
                signed_area_mm2: 0.0,
            },
            &[],
            &[],
            ClassifiedInfillSpec {
                z_mm: 0.2,
                layer_index: 0,
                layer_height_mm: 0.2,
                width_mm: 0.4,
            },
        );
        assert!(beads.is_empty());
    }

    #[test]
    fn test_solid_skin_detection_stepped_pyramid() {
        // Layer 0 is 20x20 mm
        let layer0 = make_square(100.0, 100.0, 10.0);
        // Layer 1 is 10x10 mm (centered on Layer 0)
        let layer1 = make_square(100.0, 100.0, 5.0);

        let pass = SolidLayersPass::new(SolidLayersConfig::new(1, 1));

        // Evaluate Layer 0 with Layer 1 above it, and nothing below it:
        // The entire base has nothing below -> SolidBottom everywhere
        let beads_l0 = pass.generate_classified_infill(
            &layer0,
            core::slice::from_ref(&layer1),
            &[],
            ClassifiedInfillSpec {
                z_mm: 0.20,
                layer_index: 0,
                layer_height_mm: 0.20,
                width_mm: 0.40,
            },
        );

        assert!(!beads_l0.is_empty());
        // Layer 0 with no layers below must have solid bottom or solid top
        let has_solid_bottom = beads_l0.iter().any(|b| b.role_tag == "Skin::SolidBottom");
        let has_solid_top = beads_l0
            .iter()
            .any(|b| b.role_tag == "Skin::SolidTop" || b.role_tag == "Skin::TopSurface");
        assert!(has_solid_bottom || has_solid_top);

        // Evaluate Layer 0 with layer below present, layer 1 above:
        // Region outside central 10x10 is uncovered from above -> SolidTop / TopSurface
        // Region inside central 10x10 is covered from above -> SparseInternal
        let beads_l0_with_base = pass.generate_classified_infill(
            &layer0,
            core::slice::from_ref(&layer1),
            core::slice::from_ref(&layer0),
            ClassifiedInfillSpec {
        z_mm: // Fully supported below
            0.40,
        layer_index: 1,
        layer_height_mm: 0.20,
        width_mm: 0.40,
    },
        );

        let has_solid_top_roof = beads_l0_with_base
            .iter()
            .any(|b| b.role_tag == "Skin::SolidTop" || b.role_tag == "Skin::TopSurface");

        assert!(
            has_solid_top_roof,
            "Stepped ledge must require solid top skin"
        );

        // The covered core is classified sparse, and the pass contributes no beads to it.
        let above = [vec![layer1]];
        let below = [vec![layer0.clone()]];
        let classifier = pass.build_classifier(&above, &below, 1);
        assert_eq!(
            classifier.kind_at([100.0, 100.0]),
            InfillRegionKind::SparseInternal
        );
        assert!(
            beads_l0_with_base
                .iter()
                .all(|b| !b.role_tag.starts_with("Infill::")),
            "the sparse core is left to the pattern generator"
        );
    }

    #[test]
    fn test_multilayer_top_skin_propagation() {
        // Multi-layer stack test:
        // Layer 0 is 20x20 mm
        let layer0 = make_square(100.0, 100.0, 10.0);
        // Layer 1 is 20x20 mm (covers layer 0 completely)
        let layer1 = make_square(100.0, 100.0, 10.0);
        // Layer 2 is 10x10 mm (stepped down roof above layer 1)
        let layer2 = make_square(100.0, 100.0, 5.0);

        // Configure 2 solid top layers
        let pass = SolidLayersPass::new(SolidLayersConfig::new(2, 1));

        // Evaluate Layer 0 with layers above: [layer1, layer2]
        // Even though layer 1 fully covers layer 0, layer 2 does NOT cover the outer margin!
        // Because solid_layers_top = 2, Layer 0 must generate solid top skin for that outer margin!
        let layers_above = vec![vec![layer1], vec![layer2]];
        let layers_below = vec![vec![layer0.clone()]];

        let beads = pass.generate_classified_infill_multilayer(
            &layer0,
            &layers_above,
            &layers_below,
            ClassifiedInfillSpec {
                z_mm: 0.20,
                layer_index: 1,
                layer_height_mm: 0.20,
                width_mm: 0.40,
            },
        );

        let has_subsurface_solid_top = beads.iter().any(|b| b.role_tag == "Skin::SolidTop");

        assert!(
            has_subsurface_solid_top,
            "Multi-layer lookahead must propagate solid skin down through solid_layers_top substrate"
        );
        assert!(
            beads.iter().all(|b| !b.role_tag.starts_with("Infill::")),
            "the skin pass must not emit infill beads"
        );

        let classifier = pass.build_classifier(&layers_above, &layers_below, 1);
        assert_eq!(
            classifier.kind_at([100.0, 100.0]),
            InfillRegionKind::SparseInternal,
            "the center core covered by layer 2 is sparse"
        );
    }

    #[test]
    fn test_pure_vertical_prism_emits_no_skin() {
        // When all above and below layers match current layer, no roofs or floors exist
        let square = make_square(100.0, 100.0, 10.0);
        let pass = SolidLayersPass::new(SolidLayersConfig::new(1, 1));

        let beads = pass.generate_classified_infill(
            &square,
            core::slice::from_ref(&square),
            core::slice::from_ref(&square),
            ClassifiedInfillSpec {
                z_mm: 0.60,
                layer_index: 2,
                layer_height_mm: 0.20,
                width_mm: 0.40,
            },
        );

        assert!(
            beads.is_empty(),
            "a fully covered prism needs no skin; the pattern generator fills its core"
        );
    }

    /// Pre-CLAIM-329 full-scan reference: verbatim body of
    /// `SolidLayersConfig::generate_classified_infill_multilayer_with_holes` at
    /// the staked HEAD (method body doesn't touch `self`), as a free function.
    fn ref_classified_infill_holes(
        classifier: &SolidRegionClassifier<'_>,
        contour_current: &PolygonContour2D,
        holes: &[PolygonContour2D],
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let n_verts = contour_current.vertices.len();
        if n_verts < 3 || width_mm <= 0.05 {
            return Vec::new();
        }

        // Alternate raster angle between +45 deg and -45 deg per layer
        let angle_rad = if layer_index.is_multiple_of(2) {
            core::f64::consts::FRAC_PI_4
        } else {
            -core::f64::consts::FRAC_PI_4
        };

        let ux = cos_f32(angle_rad as f32) as f64;
        let uy = sin_f32(angle_rad as f32) as f64;
        let nx = -uy;
        let ny = ux;

        // Compute coordinate span along normal n
        let mut min_c = f64::MAX;
        let mut max_c = f64::MIN;
        for v in &contour_current.vertices {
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

        // Collect all solid segments per scanline, then chain into polylines
        let spacing = width_mm;
        // Scratch buffers reused across all chords: exact breakpoint splitting
        // (same machinery as the sparse mask) — no sample quantization.
        let mut breakpoints: Vec<f64> = Vec::new();
        let mut intervals: Vec<(f64, f64)> = Vec::new();
        let mut candidate_edges: Vec<u32> = Vec::new();

        // Each solid segment: (c_coord, s_start, s_end, kind, tag, is_unidirectional, chord_lo, chord_hi)
        #[derive(Clone, Copy, Debug)]
        struct SolidSegment {
            c: f64,
            s_start: f64,
            s_end: f64,
            kind: InfillRegionKind,
            tag: &'static str,
            is_unidirectional: bool,
            chord_lo: f64,
            chord_hi: f64,
        }

        let mut scanline_segs: Vec<SolidSegment> = Vec::new();
        let mut scanline_offs: Vec<usize> = alloc::vec![0usize];
        let mut c = min_c + 0.5 * spacing;

        while c < max_c {
            let mut s_hits = Vec::new();

            for i in 0..n_verts {
                let p0 = contour_current.vertices[i];
                let p1 = contour_current.vertices[if i + 1 == n_verts { 0 } else { i + 1 }];

                let c0 = p0[0] * nx + p0[1] * ny;
                let c1 = p1[0] * nx + p1[1] * ny;

                let denom = c1 - c0;
                if abs_f64(denom) > 1e-9 {
                    let t = (c - c0) / denom;
                    if (0.0..=1.0).contains(&t) {
                        let ix = p0[0] + t * (p1[0] - p0[0]);
                        let iy = p0[1] + t * (p1[1] - p0[1]);
                        let s = ix * ux + iy * uy;
                        if !s_hits.iter().any(|&prev: &f64| abs_f64(prev - s) < 1e-4) {
                            s_hits.push(s);
                        }
                    }
                }
            }

            s_hits.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));

            let mut base_intervals: Vec<(f64, f64)> = Vec::new();
            for pair in s_hits.as_chunks::<2>().0 {
                let s0 = pair[0];
                let s1 = pair[1];
                if s1 - s0 <= 0.05 {
                    continue;
                }
                let mid_s = 0.5 * (s0 + s1);
                let mid_pt = [c * nx + mid_s * ux, c * ny + mid_s * uy];
                if point_in_polygon(mid_pt, contour_current) {
                    base_intervals.push((s0, s1));
                }
            }

            // Subtract all inner holes from the intervals
            if !holes.is_empty() && !base_intervals.is_empty() {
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
                        if abs_f64(hdenom) > 1e-9 {
                            let ht = (c - hc0) / hdenom;
                            if (0.0..=1.0).contains(&ht) {
                                let hix = hp0[0] + ht * (hp1[0] - hp0[0]);
                                let hiy = hp0[1] + ht * (hp1[1] - hp0[1]);
                                let hs = hix * ux + hiy * uy;
                                if !hole_s_hits
                                    .iter()
                                    .any(|&prev: &f64| abs_f64(prev - hs) < 1e-4)
                                {
                                    hole_s_hits.push(hs);
                                }
                            }
                        }
                    }
                    hole_s_hits
                        .sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));

                    let mut next_intervals = Vec::new();
                    for &(int_s0, int_s1) in &base_intervals {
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
                    base_intervals = next_intervals;
                }
            }

            let pt_at = |s: f64| [c * nx + s * ux, c * ny + s * uy];
            let mut surviving_chords = Vec::new();
            for (s0, s1) in base_intervals {
                let mut chord = s1 - s0;
                if chord > 0.05 {
                    let mid_s = 0.5 * (s0 + s1);
                    let mid_pt = pt_at(mid_s);

                    let inside_any_hole = holes.iter().any(|h| point_in_polygon(mid_pt, h));
                    if !inside_any_hole {
                        let mut lo = s0;
                        let mut hi = s1;
                        if holes.iter().any(|h| point_in_polygon(pt_at(lo), h)) {
                            let (mut inside_s, mut outside_s) = (lo, 0.5 * (lo + hi));
                            for _ in 0..24 {
                                let probe = 0.5 * (inside_s + outside_s);
                                if holes.iter().any(|h| point_in_polygon(pt_at(probe), h)) {
                                    inside_s = probe;
                                } else {
                                    outside_s = probe;
                                }
                            }
                            lo = outside_s;
                        }
                        if holes.iter().any(|h| point_in_polygon(pt_at(hi), h)) {
                            let (mut inside_s, mut outside_s) = (hi, 0.5 * (lo + hi));
                            for _ in 0..24 {
                                let probe = 0.5 * (inside_s + outside_s);
                                if holes.iter().any(|h| point_in_polygon(pt_at(probe), h)) {
                                    inside_s = probe;
                                } else {
                                    outside_s = probe;
                                }
                            }
                            hi = outside_s;
                        }

                        if !holes.is_empty() {
                            let hole_margin_mm = width_mm * 0.75;
                            let end_abuts_hole = |s: f64| {
                                let p = pt_at(s);
                                holes.iter().any(|h| point_in_polygon(p, h))
                            };
                            if end_abuts_hole(lo - 0.01) {
                                let cand = lo + hole_margin_mm;
                                if classifier.is_supported(pt_at(cand))
                                    || !classifier.is_supported(pt_at(lo))
                                {
                                    lo = cand;
                                }
                            }
                            if end_abuts_hole(hi + 0.01) {
                                let cand = hi - hole_margin_mm;
                                if classifier.is_supported(pt_at(cand))
                                    || !classifier.is_supported(pt_at(hi))
                                {
                                    hi = cand;
                                }
                            }
                        }
                        chord = hi - lo;
                        let min_chord_mm = if holes.is_empty() {
                            0.05
                        } else {
                            width_mm * 1.5
                        };
                        if chord > min_chord_mm {
                            surviving_chords.push((lo, hi));
                        }
                    }
                }
            }

            let mut line_segments = Vec::new();
            for (lo, hi) in surviving_chords {
                // Exact solid intervals along the chord: split at every above/below
                // contour edge (classifier.solid_intervals, the dual of the sparse
                // mask's sparse_intervals) and classify each sub-interval midpoint.
                // This emits skin only where kind_at says solid at EVERY point of
                // the segment — sample-quantized emission overshot by up to one
                // sample step into sparse bands at narrow hull edges (BROKEN-004 E1).
                let a_pt = pt_at(lo);
                let b_pt = pt_at(hi);
                classifier.solid_intervals(
                    a_pt,
                    b_pt,
                    &mut breakpoints,
                    &mut intervals,
                    &mut candidate_edges,
                );

                for &(t0, t1) in &intervals {
                    let seg_start_s = lo + (hi - lo) * t0;
                    let seg_end_s = lo + (hi - lo) * t1;
                    if seg_end_s - seg_start_s <= 1e-6 {
                        continue;
                    }
                    let mid_s = 0.5 * (seg_start_s + seg_end_s);
                    let mid_pt2 = [c * nx + mid_s * ux, c * ny + mid_s * uy];
                    let k = classifier.kind_at(mid_pt2);
                    let skin = match k {
                        InfillRegionKind::TopSurface => {
                            Some((InfillRegionKind::TopSurface, "Skin::TopSurface", true))
                        }
                        InfillRegionKind::SolidTop => {
                            Some((InfillRegionKind::SolidTop, "Skin::SolidTop", false))
                        }
                        InfillRegionKind::SolidBottom => {
                            Some((InfillRegionKind::SolidBottom, "Skin::SolidBottom", false))
                        }
                        InfillRegionKind::SparseInternal => None,
                    };
                    if let Some((kind, tag, is_unidirectional)) = skin {
                        line_segments.push(SolidSegment {
                            c,
                            s_start: seg_start_s,
                            s_end: seg_end_s,
                            kind,
                            tag,
                            is_unidirectional,
                            chord_lo: lo,
                            chord_hi: hi,
                        });
                    }
                }
            }

            if !line_segments.is_empty() {
                scanline_segs.extend_from_slice(&line_segments);
                scanline_offs.push(scanline_segs.len());
            }

            c += spacing;
        }

        // Now chain segments into polylines.
        // Strategy: within each scanline, merge adjacent segments of same kind.
        // Then connect scanlines in serpentine order: end of scanline i connects to
        // start of scanline i+1 if their s-ranges overlap and kind matches.
        let mut beads = Vec::new();
        let mut current_polyline: Option<Vec<[f64; 2]>> = None;
        let mut current_kind: Option<InfillRegionKind> = None;
        let mut current_tag: Option<&'static str> = None;
        let mut _current_is_unidirectional = false;

        fn emit_polyline(
            polyline: Vec<[f64; 2]>,
            tag: &'static str,
            z_mm: f64,
            width_mm: f64,
            layer_height_mm: f64,
            beads: &mut Vec<ExtrusionBeadComponent>,
        ) {
            if polyline.len() < 2 {
                return;
            }
            let mut vertices = Vec::with_capacity(polyline.len());
            for pt in polyline {
                vertices.push(BeadVertex {
                    x: pt[0],
                    y: pt[1],
                    z: z_mm,
                    width_mm,
                    height_mm: layer_height_mm,
                });
            }
            beads.push(ExtrusionBeadComponent {
                vertices: crate::ecs_world::BeadVertices::Varied(vertices),
                is_closed_loop: false,
                role_tag: tag,
            });
        }

        let mut merged: Vec<SolidSegment> = Vec::new();
        let mut anchored_segments: Vec<SolidSegment> = Vec::new();
        for (line_idx, seg_win) in scanline_offs.windows(2).enumerate() {
            let segments = &scanline_segs[seg_win[0]..seg_win[1]];
            // Merge adjacent solid segments on this scanline across kind boundaries into continuous runs
            merged.clear();
            for &seg in segments {
                if let Some(last) = merged.last_mut() {
                    // Contiguous if gap <= 1e-4
                    if (seg.s_start - last.s_end).abs() <= 1e-4 {
                        last.s_end = seg.s_end;
                        last.chord_hi = seg.chord_hi;
                        // Unified role precedence:
                        // 1. TopSurface (prints last on top shell)
                        // 2. SolidBottom (if any portion is over air in layer below)
                        // 3. Otherwise SolidTop
                        if seg.kind == InfillRegionKind::TopSurface
                            || last.kind == InfillRegionKind::TopSurface
                        {
                            last.kind = InfillRegionKind::TopSurface;
                            last.tag = "Skin::TopSurface";
                            last.is_unidirectional = true;
                        } else if seg.kind == InfillRegionKind::SolidBottom
                            || last.kind == InfillRegionKind::SolidBottom
                        {
                            last.kind = InfillRegionKind::SolidBottom;
                            last.tag = "Skin::SolidBottom";
                            last.is_unidirectional = false;
                        } else {
                            last.kind = InfillRegionKind::SolidTop;
                            last.tag = "Skin::SolidTop";
                            last.is_unidirectional = false;
                        }
                        continue;
                    }
                }
                merged.push(seg);
            }

            // Enforce Anchored-span Invariant (Invariant L6):
            anchored_segments.clear();
            for mut seg in merged.drain(..) {
                let seg_len = seg.s_end - seg.s_start;
                if seg_len < 0.05 {
                    continue;
                }

                let p_start = [seg.c * nx + seg.s_start * ux, seg.c * ny + seg.s_start * uy];
                let p_end = [seg.c * nx + seg.s_end * ux, seg.c * ny + seg.s_end * uy];

                // Check whether this run contains any unsupported span over layer i-1
                let mut start_sup: Option<bool> = None;
                let mut end_sup: Option<bool> = None;
                let has_unsupported = seg.kind == InfillRegionKind::SolidBottom
                    || {
                        let s = classifier.is_supported(p_start);
                        start_sup = Some(s);
                        !s
                    }
                    || {
                        let e = classifier.is_supported(p_end);
                        end_sup = Some(e);
                        !e
                    }
                    || !classifier.is_supported([
                        seg.c * nx + 0.5 * (seg.s_start + seg.s_end) * ux,
                        seg.c * ny + 0.5 * (seg.s_start + seg.s_end) * uy,
                    ]);

                if has_unsupported {
                    // First ensure the run spans end-to-end to the chord boundaries if ends were over air
                    if seg.s_start > seg.chord_lo
                        && !start_sup.unwrap_or_else(|| classifier.is_supported(p_start))
                    {
                        seg.s_start = seg.chord_lo;
                    }
                    if seg.s_end < seg.chord_hi
                        && !end_sup.unwrap_or_else(|| classifier.is_supported(p_end))
                    {
                        seg.s_end = seg.chord_hi;
                    }

                    // If still over air, step into the wall boundary up to width_mm to reach solid support
                    let max_ext = width_mm;
                    let step = 0.05;
                    while !classifier.is_supported([
                        seg.c * nx + seg.s_start * ux,
                        seg.c * ny + seg.s_start * uy,
                    ]) && seg.s_start >= seg.chord_lo - max_ext
                    {
                        seg.s_start -= step;
                    }
                    while !classifier
                        .is_supported([seg.c * nx + seg.s_end * ux, seg.c * ny + seg.s_end * uy])
                        && seg.s_end <= seg.chord_hi + max_ext
                    {
                        seg.s_end += step;
                    }

                    // If a floating stub (< 1.0 mm) has an unsupported span, drop it
                    let new_len = seg.s_end - seg.s_start;
                    if new_len < 1.0 {
                        continue;
                    }
                }

                anchored_segments.push(seg);
            }

            // Determine serpentine direction: even lines forward, odd lines backward
            let forward = line_idx % 2 == 0;
            if !forward {
                anchored_segments.reverse();
            }

            for seg in anchored_segments.drain(..) {
                let p_start = [seg.c * nx + seg.s_start * ux, seg.c * ny + seg.s_start * uy];
                let p_end = [seg.c * nx + seg.s_end * ux, seg.c * ny + seg.s_end * uy];

                let (from, to) = if forward {
                    (p_start, p_end)
                } else {
                    (p_end, p_start)
                };

                // Check if we can extend the current polyline
                let can_extend = current_polyline.is_some()
                    && current_kind == Some(seg.kind)
                    && current_tag == Some(seg.tag);

                if can_extend {
                    // Check if the new segment starts where the polyline ended
                    let poly = current_polyline.as_ref().unwrap();
                    let last_pt = poly.last().unwrap();
                    let dx = last_pt[0] - from[0];
                    let dy = last_pt[1] - from[1];
                    let dist_sq = dx * dx + dy * dy;

                    if dist_sq <= 1e-8 {
                        // Connect: add the new segment's points (skip first if it duplicates)
                        let mut poly = current_polyline.take().unwrap();
                        poly.push(from);
                        if (to[0] - from[0]).abs() > 1e-9 || (to[1] - from[1]).abs() > 1e-9 {
                            poly.push(to);
                        }
                        current_polyline = Some(poly);
                        continue;
                    }
                }

                // Cannot extend: emit current polyline and start new
                if let Some(poly) = current_polyline.take() {
                    emit_polyline(
                        poly,
                        current_tag.unwrap(),
                        z_mm,
                        width_mm,
                        layer_height_mm,
                        &mut beads,
                    );
                }

                // Start new polyline
                current_polyline = Some(vec![from, to]);
                current_kind = Some(seg.kind);
                current_tag = Some(seg.tag);
                _current_is_unidirectional = seg.is_unidirectional;
            }
        }

        // Emit final polyline
        if let Some(poly) = current_polyline {
            emit_polyline(
                poly,
                current_tag.unwrap(),
                z_mm,
                width_mm,
                layer_height_mm,
                &mut beads,
            );
        }

        beads
    }

    /// CLAIM-329: the banded rewrite (per-scanline edge_bands + per-hole CSR
    /// scanline bands + banded `ScanParityIndex` probes) must reproduce the
    /// pre-change full-scan reference byte-for-byte (beads are `PartialEq` on
    /// exact f64 vertices) across both raster angles, several widths, and hole
    /// sets including poking and degenerate (n<3) holes.
    #[test]
    fn test_classified_infill_holes_banded_matches_full_scan() {
        let outer = make_square(6.0, 4.5, 5.5);
        let h1 = make_square(3.0, 3.0, 1.2);
        let h2 = PolygonContour2D {
            vertices: vec![[7.0, 5.0], [10.5, 5.0], [9.0, 7.5]],
            signed_area_mm2: 0.0,
        };
        // Pokes past the outer contour at 45 deg: exercises the clamped
        // scanline band ranges.
        let h3 = make_square(10.5, 8.5, 1.5);
        let tiny = PolygonContour2D {
            vertices: vec![[1.0, 1.0], [1.5, 1.5]],
            signed_area_mm2: 0.0,
        };
        let above: Vec<Vec<PolygonContour2D>> = vec![vec![make_square(6.0, 4.5, 4.0)]];
        let below: Vec<Vec<PolygonContour2D>> = vec![vec![make_square(6.0, 4.5, 6.0)]];
        let pass = SolidLayersPass::new(SolidLayersConfig::new(2, 2));
        for layer_index in [0u32, 1, 4] {
            let classifier = SolidRegionClassifier::new(&above, &below, 2, 2, layer_index);
            for (holes, tag) in [
                (vec![h1.clone(), h2.clone()], "two-holes"),
                (vec![h1.clone(), h2.clone(), h3.clone()], "poking-hole"),
                (vec![tiny.clone()], "tiny-hole"),
                (vec![], "no-holes"),
            ] {
                for width in [0.4f64, 0.83, 1.7] {
                    let got = pass.generate_classified_infill_multilayer_with_holes(
                        &classifier,
                        &outer,
                        &holes,
                        0.2,
                        layer_index,
                        0.2,
                        width,
                    );
                    let want = ref_classified_infill_holes(
                        &classifier,
                        &outer,
                        &holes,
                        0.2,
                        layer_index,
                        0.2,
                        width,
                    );
                    assert_eq!(got, want, "holes={tag} layer={layer_index} width={width}");
                }
            }
        }
    }
}
