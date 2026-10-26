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
        Self::new(3, 3)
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

    /// Evaluates `contour_current` against preceding and succeeding layer contours,
    /// generating solid monotonic skin for exposed roofs/floors and sparse infill for the core.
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
        let n_verts = contour_current.vertices.len();
        if n_verts < 3 || width_mm <= 0.05 {
            return Vec::new();
        }

        // Alternate raster angle between +45 deg and -45 deg per layer
        let angle_rad = if layer_index % 2 == 0 {
            0.785_398_163_397_448_3
        } else {
            -0.785_398_163_397_448_3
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

                    let is_bottom_zone = layer_index < self.config.solid_layers_bottom as u32;
                    let needs_bottom = is_bottom_zone
                        || contours_below.is_empty()
                        || !contours_below.iter().any(|cb| point_in_polygon(pt, cb));

                    let needs_top = contours_above.is_empty()
                        || !contours_above.iter().any(|ca| point_in_polygon(pt, ca));

                    let sample_kind = if needs_bottom
                        && layer_index < self.config.solid_layers_bottom as u32
                    {
                        InfillRegionKind::SolidBottom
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
                                let (tag, emit) = match k {
                                    InfillRegionKind::SolidTop => ("Skin::SolidTop", true),
                                    InfillRegionKind::SolidBottom => ("Skin::SolidBottom", true),
                                    InfillRegionKind::SparseInternal => {
                                        // Decimate sparse infill scanlines to match sparse_spacing_mm
                                        let sparse_stride =
                                            (sparse_spacing_mm / spacing).max(1.0) as usize;
                                        let line_idx = ((c - min_c) / spacing) as usize;
                                        ("Infill::Sparse", line_idx % sparse_stride == 0)
                                    }
                                };

                                if emit {
                                    let p_from = [c * nx + seg_start_s * ux, c * ny + seg_start_s * uy];
                                    let p_to = [c * nx + seg_end_s * ux, c * ny + seg_end_s * uy];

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
        }

        beads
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
        let has_solid_top = beads_l0.iter().any(|b| b.role_tag == "Skin::SolidTop");
        assert!(has_solid_bottom || has_solid_top);

        // Evaluate Layer 0 with layer below present, layer 1 above:
        // Region outside central 10x10 is uncovered from above -> SolidTop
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
            .any(|b| b.role_tag == "Skin::SolidTop");
        let has_sparse = beads_l0_with_base
            .iter()
            .any(|b| b.role_tag == "Infill::Sparse");

        assert!(has_solid_top_roof, "Stepped ledge must require solid top skin");
        assert!(has_sparse, "Central core covered by upper layer must receive sparse infill");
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
