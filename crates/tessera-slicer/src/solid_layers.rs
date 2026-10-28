//! Cross-Layer Top/Bottom Solid Skin Detection & Region Decomposition (`solid_layers.rs`).
//!
//! Evaluates vertical layer stacks to identify areas requiring solid monotonic skin:
//! - Top Solid Skin: Region of Layer $i$ not covered by Layer $i+k$ for all $k \in 1..=N_{\text{top}}$ (roofs, upward slopes).
//! - Bottom Solid Skin: Region of Layer $i$ not supported by Layer $i-k$ for all $k \in 1..=N_{\text{bottom}}$ (floors, downward overhangs).
//!
//! Implementation & Approximations:
//! Uses scanline-based interval decomposition across the active infill contour. Chords are sampled
//! at sub-millimeter intervals $ds \le w / 2$, and classified against above/below polygon sets.
//! Contiguous solid segments are emitted as monotonic solid skin (`Skin::SolidTop` / `Skin::SolidBottom`),
//! while internal core segments are emitted as sparse infill (`Infill::Sparse`), preventing structural
//! pillowing and maximizing material economy without requiring complex non-manifold CSG booleans.

extern crate alloc;
use alloc::vec;
use alloc::vec::Vec;

use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent};
use crate::gyroid_infill::point_in_polygon;
use crate::mesh_slicer::PolygonContour2D;
use vectra_core::math::{abs_f64, cos_f32, sin_f32};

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
        let mut b = Self {
            min_x: f64::MAX,
            min_y: f64::MAX,
            max_x: f64::MIN,
            max_y: f64::MIN,
        };
        for v in &poly.vertices {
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
struct EdgeIndex {
    /// `y` coordinate of bucket 0 (`floor` of the contour's minimum `y`).
    origin_y: f64,
    /// Vertex indices of the edges spanning each 1 mm band.
    buckets: Vec<Vec<u32>>,
}

impl EdgeIndex {
    fn of(poly: &PolygonContour2D) -> Self {
        let n = poly.vertices.len();
        let mut min_y = f64::MAX;
        let mut max_y = f64::MIN;
        for v in &poly.vertices {
            if v[1] < min_y {
                min_y = v[1];
            }
            if v[1] > max_y {
                max_y = v[1];
            }
        }
        if n < 3 {
            return Self {
                origin_y: 0.0,
                buckets: Vec::new(),
            };
        }

        let origin_y = floor_to_i64(min_y) as f64;
        let band_count = (floor_to_i64(max_y - origin_y) as usize).saturating_add(1);
        let mut buckets: Vec<Vec<u32>> = (0..band_count).map(|_| Vec::new()).collect();

        for i in 0..n {
            // Edge `i` joins vertex `i - 1` to vertex `i`, matching the ray-cast pairing below.
            let a = poly.vertices[(i + n - 1) % n][1];
            let b = poly.vertices[i][1];
            let lo = a.min(b);
            let hi = a.max(b);
            let first = floor_to_i64(lo - origin_y).max(0) as usize;
            let last = (floor_to_i64(hi - origin_y).max(0) as usize).min(band_count - 1);
            if first <= last {
                for band in &mut buckets[first..=last] {
                    band.push(i as u32);
                }
            }
        }

        Self { origin_y, buckets }
    }

    #[inline]
    fn contains(&self, pt: [f64; 2], poly: &PolygonContour2D) -> bool {
        let n = poly.vertices.len();
        if n < 3 || self.buckets.is_empty() {
            return false;
        }
        let band = floor_to_i64(pt[1] - self.origin_y).max(0) as usize;
        let Some(edges) = self.buckets.get(band) else {
            return false;
        };

        let (px, py) = (pt[0], pt[1]);
        let mut inside = false;
        for &edge in edges {
            let i = edge as usize;
            let j = (i + n - 1) % n;
            let (xi, yi) = (poly.vertices[i][0], poly.vertices[i][1]);
            let (xj, yj) = (poly.vertices[j][0], poly.vertices[j][1]);
            let intersect = ((yi > py) != (yj > py))
                && (px < (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi);
            if intersect {
                inside = !inside;
            }
        }
        inside
    }
}

/// A lookahead layer's contours paired with their bounds, so a point can be checked
/// for coverage without a ray cast against every contour on that layer.
struct LayerCoverage<'a> {
    polys: &'a [PolygonContour2D],
    bounds: Vec<PolyBbox>,
    edges: Vec<EdgeIndex>,
}

impl<'a> LayerCoverage<'a> {
    fn new(polys: &'a [PolygonContour2D]) -> Self {
        Self {
            polys,
            bounds: polys.iter().map(PolyBbox::of).collect(),
            edges: polys.iter().map(EdgeIndex::of).collect(),
        }
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.polys.is_empty()
    }

    #[inline]
    fn contains(&self, pt: [f64; 2]) -> bool {
        self.polys
            .iter()
            .zip(self.bounds.iter())
            .zip(self.edges.iter())
            .any(|((poly, b), index)| b.may_contain(pt) && index.contains(pt, poly))
    }
}

/// Cross-layer solid skin detection pass.
pub struct SolidLayersPass {
    pub config: SolidLayersConfig,
}

impl SolidLayersPass {
    pub const fn new(config: SolidLayersConfig) -> Self {
        Self { config }
    }

    /// Evaluates `contour_current` against multi-layer stacks of preceding and succeeding layer contours,
    /// generating solid monotonic skin for exposed roofs/floors, monotonic top surface finish, and sparse infill for the core.
    pub fn generate_classified_infill_multilayer(
        &self,
        contour_current: &PolygonContour2D,
        layers_above: &[Vec<PolygonContour2D>],
        layers_below: &[Vec<PolygonContour2D>],
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        sparse_spacing_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let n_verts = contour_current.vertices.len();
        if n_verts < 3 || width_mm <= 0.05 {
            return Vec::new();
        }

        // Alternate raster angle between +45 deg and -45 deg per layer
        let angle_rad = if layer_index % 2 == 0 {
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

        let mut beads = Vec::new();
        let spacing = width_mm;
        let mut c = min_c + 0.5 * spacing;
        let sample_step = (width_mm * 0.5).min(self.config.sample_step_mm).max(0.05);

        let mut line_counter = 0usize;
        let mut last_end_pt: Option<[f64; 2]> = None;

        // Bounds are computed once per call: the sample loop below runs hundreds of
        // thousands of containment tests against the same lookahead contours.
        let above: Vec<LayerCoverage> = layers_above.iter().map(|l| LayerCoverage::new(l)).collect();
        let below: Vec<LayerCoverage> = layers_below.iter().map(|l| LayerCoverage::new(l)).collect();
        let is_bottom_zone = layer_index < self.config.solid_layers_bottom as u32;

        while c < max_c {
            let mut s_hits = Vec::new();

            for i in 0..n_verts {
                let p0 = contour_current.vertices[i];
                let p1 = contour_current.vertices[(i + 1) % n_verts];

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

            s_hits.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));

            for pair in s_hits.chunks_exact(2) {
                let s0 = pair[0];
                let s1 = pair[1];
                let chord_len = s1 - s0;
                if chord_len <= 0.05 {
                    continue;
                }

                // Check midpoint containment in contour
                let mid_s = 0.5 * (s0 + s1);
                let mid_pt = [c * nx + mid_s * ux, c * ny + mid_s * uy];
                if !point_in_polygon(mid_pt, contour_current) {
                    continue;
                }

                // Sample points along chord to classify into solid or sparse
                let num_samples = (chord_len / sample_step).max(1.0) as usize;
                let ds = chord_len / (num_samples as f64);

                let mut current_kind: Option<InfillRegionKind> = None;
                let mut seg_start_s = s0;

                for step in 0..=num_samples {
                    let s_curr = (s0 + (step as f64) * ds).min(s1);
                    let pt = [c * nx + s_curr * ux, c * ny + s_curr * uy];

                    // 1. Direct exposed top surface check (immediately above, layer i+1)
                    let is_top_surface = above.is_empty()
                        || (!above[0].is_empty() && !above[0].contains(pt));

                    // 2. Multi-layer roof lookahead (layers i+1 .. i+N_top)
                    let needs_top = if is_top_surface {
                        true
                    } else {
                        let n_check = self.config.solid_layers_top;
                        (1..n_check).any(|k| {
                            if k < above.len() {
                                above[k].is_empty() || !above[k].contains(pt)
                            } else {
                                false
                            }
                        })
                    };

                    // 3. Multi-layer floor lookbehind (layers i-1 .. i-N_bottom)
                    let needs_bottom = if is_bottom_zone {
                        true
                    } else {
                        let n_check = self.config.solid_layers_bottom;
                        (0..n_check).any(|k| {
                            if k < below.len() {
                                below[k].is_empty() || !below[k].contains(pt)
                            } else {
                                false
                            }
                        })
                    };

                    let sample_kind = if is_top_surface {
                        InfillRegionKind::TopSurface
                    } else if needs_top {
                        InfillRegionKind::SolidTop
                    } else if needs_bottom {
                        InfillRegionKind::SolidBottom
                    } else {
                        InfillRegionKind::SparseInternal
                    };

                    match current_kind {
                        None => {
                            current_kind = Some(sample_kind);
                            seg_start_s = s_curr;
                        }
                        Some(k) if k == sample_kind && step < num_samples => {
                            // Continue segment
                        }
                        Some(k) => {
                            let seg_end_s = s_curr;
                            let sub_chord = seg_end_s - seg_start_s;

                            if sub_chord >= 0.05 {
                                let (tag, emit, is_unidirectional) = match k {
                                    InfillRegionKind::TopSurface => ("Skin::TopSurface", true, true),
                                    InfillRegionKind::SolidTop => ("Skin::SolidTop", true, false),
                                    InfillRegionKind::SolidBottom => ("Skin::SolidBottom", true, false),
                                    InfillRegionKind::SparseInternal => {
                                        // Decimate sparse infill scanlines to match sparse_spacing_mm
                                        let sparse_stride =
                                            (sparse_spacing_mm / spacing).max(1.0) as usize;
                                        ("Infill::Sparse", line_counter % sparse_stride == 0, false)
                                    }
                                };

                                if emit {
                                    let p_start = [c * nx + seg_start_s * ux, c * ny + seg_start_s * uy];
                                    let p_end = [c * nx + seg_end_s * ux, c * ny + seg_end_s * uy];

                                    let (p_from, p_to) = if !is_unidirectional {
                                        if let Some(prev) = last_end_pt {
                                            let d_start_sq = (p_start[0] - prev[0]) * (p_start[0] - prev[0]) + (p_start[1] - prev[1]) * (p_start[1] - prev[1]);
                                            let d_end_sq = (p_end[0] - prev[0]) * (p_end[0] - prev[0]) + (p_end[1] - prev[1]) * (p_end[1] - prev[1]);
                                            if d_end_sq < d_start_sq {
                                                (p_end, p_start)
                                            } else {
                                                (p_start, p_end)
                                            }
                                        } else if line_counter % 2 == 1 {
                                            (p_end, p_start)
                                        } else {
                                            (p_start, p_end)
                                        }
                                    } else {
                                        (p_start, p_end) // Strictly monotonic forward direction for top surface
                                    };
                                    last_end_pt = Some(p_to);

                                    beads.push(ExtrusionBeadComponent {
                                        vertices: vec![
                                            BeadVertex {
                                                x: p_from[0],
                                                y: p_from[1],
                                                z: z_mm,
                                                width_mm,
                                                height_mm: layer_height_mm,
                                            },
                                            BeadVertex {
                                                x: p_to[0],
                                                y: p_to[1],
                                                z: z_mm,
                                                width_mm,
                                                height_mm: layer_height_mm,
                                            },
                                        ],
                                        is_closed_loop: false,
                                        role_tag: tag,
                                    });
                                }
                            }

                            current_kind = Some(sample_kind);
                            seg_start_s = s_curr;
                        }
                    }
                }
            }

            c += spacing;
            line_counter += 1;
        }

        beads
    }

    /// Backward-compatible single-slice entry point delegating to `generate_classified_infill_multilayer`.
    pub fn generate_classified_infill(
        &self,
        contour_current: &PolygonContour2D,
        contours_above: &[PolygonContour2D],
        contours_below: &[PolygonContour2D],
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        sparse_spacing_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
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
            z_mm,
            layer_index,
            layer_height_mm,
            width_mm,
            sparse_spacing_mm,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let index = EdgeIndex::of(&poly);

        for iy in 0..=110 {
            for ix in 0..=110 {
                let pt = [ix as f64 * 0.1 - 0.5, iy as f64 * 0.1 - 0.5];
                assert_eq!(
                    index.contains(pt, &poly),
                    point_in_polygon(pt, &poly),
                    "bucketed ray cast disagreed at {pt:?}"
                );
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
    fn test_empty_contour() {
        let pass = SolidLayersPass::new(SolidLayersConfig::new(1, 1));
        let beads = pass.generate_classified_infill(
            &PolygonContour2D { vertices: vec![], signed_area_mm2: 0.0 },
            &[], &[], 0.2, 0, 0.2, 0.4, 2.0,
        );
        assert!(beads.is_empty());
    }

    #[test]
    fn test_degenerate_contour() {
        let pass = SolidLayersPass::new(SolidLayersConfig::new(1, 1));
        let beads = pass.generate_classified_infill(
            &PolygonContour2D { vertices: vec![[5.0, 5.0], [5.0, 5.0], [5.0, 5.0]], signed_area_mm2: 0.0 },
            &[], &[], 0.2, 0, 0.2, 0.4, 2.0,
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
            &[layer1.clone()],
            &[],
            0.20,
            0,
            0.20,
            0.40,
            2.00,
        );

        assert!(!beads_l0.is_empty());
        // Layer 0 with no layers below must have solid bottom or solid top
        let has_solid_bottom = beads_l0.iter().any(|b| b.role_tag == "Skin::SolidBottom");
        let has_solid_top = beads_l0.iter().any(|b| b.role_tag == "Skin::SolidTop" || b.role_tag == "Skin::TopSurface");
        assert!(has_solid_bottom || has_solid_top);

        // Evaluate Layer 0 with layer below present, layer 1 above:
        // Region outside central 10x10 is uncovered from above -> SolidTop / TopSurface
        // Region inside central 10x10 is covered from above -> SparseInternal
        let beads_l0_with_base = pass.generate_classified_infill(
            &layer0,
            &[layer1],
            &[layer0.clone()], // Fully supported below
            0.40,
            1,
            0.20,
            0.40,
            2.00,
        );

        let has_solid_top_roof = beads_l0_with_base
            .iter()
            .any(|b| b.role_tag == "Skin::SolidTop" || b.role_tag == "Skin::TopSurface");
        let has_sparse = beads_l0_with_base
            .iter()
            .any(|b| b.role_tag == "Infill::Sparse");

        assert!(has_solid_top_roof, "Stepped ledge must require solid top skin");
        assert!(has_sparse, "Central core covered by upper layer must receive sparse infill");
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
            0.20,
            1,
            0.20,
            0.40,
            2.00,
        );

        let has_subsurface_solid_top = beads.iter().any(|b| b.role_tag == "Skin::SolidTop");
        let has_sparse = beads.iter().any(|b| b.role_tag == "Infill::Sparse");

        assert!(
            has_subsurface_solid_top,
            "Multi-layer lookahead must propagate solid skin down through solid_layers_top substrate"
        );
        assert!(has_sparse, "Center core covered by layer 2 must receive sparse infill");
    }

    #[test]
    fn test_pure_vertical_prism_interior_is_sparse() {
        // When all above and below layers match current layer, no roofs or floors exist
        let square = make_square(100.0, 100.0, 10.0);
        let pass = SolidLayersPass::new(SolidLayersConfig::new(1, 1));

        let beads = pass.generate_classified_infill(
            &square,
            &[square.clone()],
            &[square.clone()],
            0.60,
            2,
            0.20,
            0.40,
            2.00,
        );

        assert!(!beads.is_empty());
        // All beads in a fully supported/covered vertical prism core should be sparse infill
        for bead in &beads {
            assert_eq!(bead.role_tag, "Infill::Sparse");
        }
    }
}
