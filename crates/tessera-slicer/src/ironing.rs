//! Top-Surface Micro-Planarization & Heated Ironing Engine (`ironing.rs`).
//!
//! Applies ultra-fine, tight-spacing ($0.10\text{ mm}$), low-flow ($\sim 10\%$) smoothing passes
//! across topmost solid layers. The flat heated nozzle tip melts microscopic ridges and fills
//! micro-valleys without accumulating excess molten polymer, yielding an injection-molded
//! specular finish. Toolpath beads are tagged `"Ironing::Pass"`.

extern crate alloc;
use alloc::vec;
use alloc::vec::Vec;

use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent};
use crate::gyroid_infill::point_in_polygon;
use crate::mesh_slicer::PolygonContour2D;
use vectra_core::math::{abs_f64, cos_f32, sin_f32, PI};

/// Configuration parameters for top-surface ironing passes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IroningConfig {
    pub line_spacing_mm: f64,
    pub flow_ratio: f64,
    pub speed_mm_s: f32,
    pub raster_angle_rad: f64,
}

impl Default for IroningConfig {
    fn default() -> Self {
        Self::new_default()
    }
}

impl IroningConfig {
    pub const fn new_default() -> Self {
        Self {
            line_spacing_mm: 0.10,              // 0.10 mm tight pass spacing
            flow_ratio: 0.10,                   // 10% low-flow extrusion
            speed_mm_s: 20.0,                   // 20 mm/s ironing feedrate
            raster_angle_rad: PI as f64 * 0.25, // 45 degrees
        }
    }
}

/// Ironing pass generator for planarizing top surfaces.
pub struct IroningPass {
    pub config: IroningConfig,
}

impl IroningPass {
    pub const fn new(config: IroningConfig) -> Self {
        Self { config }
    }

    /// Returns `true` if `layer_index` corresponds to the terminal top layer.
    #[inline(always)]
    pub fn is_top_layer(layer_index: u32, total_layers: u32) -> bool {
        total_layers > 0 && (layer_index + 1) >= total_layers
    }

    /// Generates tight-pitch low-flow ironing passes across `top_contour`.
    pub fn generate_ironing_passes(
        &self,
        top_contour: &PolygonContour2D,
        z_mm: f64,
        layer_height_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let n_verts = top_contour.vertices.len();
        if n_verts < 3 || self.config.line_spacing_mm <= 0.01 {
            return Vec::new();
        }

        let angle = self.config.raster_angle_rad;
        let ux = cos_f32(angle as f32) as f64;
        let uy = sin_f32(angle as f32) as f64;
        let nx = -uy;
        let ny = ux;

        let mut min_c = f64::MAX;
        let mut max_c = f64::MIN;
        for v in &top_contour.vertices {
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
        let spacing = self.config.line_spacing_mm;
        let mut c = min_c + 0.5 * spacing;
        let mut flip = false;

        while c < max_c {
            let mut s_hits = Vec::new();

            for i in 0..n_verts {
                let p0 = top_contour.vertices[i];
                let p1 = top_contour.vertices[if i + 1 == n_verts { 0 } else { i + 1 }];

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

            for pair in s_hits.as_chunks::<2>().0 {
                let s0 = pair[0];
                let s1 = pair[1];
                if (s1 - s0) <= 0.05 {
                    continue;
                }

                let mid_s = 0.5 * (s0 + s1);
                let mid_pt = [c * nx + mid_s * ux, c * ny + mid_s * uy];
                if !point_in_polygon(mid_pt, top_contour) {
                    continue;
                }

                let p_start = [c * nx + s0 * ux, c * ny + s0 * uy];
                let p_end = [c * nx + s1 * ux, c * ny + s1 * uy];

                let (from, to) = if flip {
                    (p_end, p_start)
                } else {
                    (p_start, p_end)
                };

                beads.push(ExtrusionBeadComponent {
                    vertices: vec![
                        BeadVertex {
                            x: from[0],
                            y: from[1],
                            z: z_mm,
                            width_mm: spacing,
                            height_mm: layer_height_mm * self.config.flow_ratio,
                        },
                        BeadVertex {
                            x: to[0],
                            y: to[1],
                            z: z_mm,
                            width_mm: spacing,
                            height_mm: layer_height_mm * self.config.flow_ratio,
                        },
                    ],
                    is_closed_loop: false,
                    role_tag: "Ironing::Pass",
                });
            }

            c += spacing;
            flip = !flip;
        }

        beads
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_square() -> PolygonContour2D {
        PolygonContour2D {
            vertices: vec![
                [100.0, 100.0],
                [110.0, 100.0],
                [110.0, 110.0],
                [100.0, 110.0],
            ],
            signed_area_mm2: 100.0,
        }
    }

    #[test]
    fn test_ironing_passes_tight_spacing_and_role_tag() {
        let square = make_test_square();
        let pass = IroningPass::new(IroningConfig::new_default());

        let beads = pass.generate_ironing_passes(&square, 10.0, 0.20);
        assert!(!beads.is_empty());

        // For a 10 mm span at 0.1 mm spacing, expecting ~100-140 diagonal passes
        assert!(
            beads.len() >= 80,
            "Tight 0.1mm spacing must yield high pass count, got {}",
            beads.len()
        );

        for bead in &beads {
            assert_eq!(bead.role_tag, "Ironing::Pass");
            assert_eq!(bead.vertices.len(), 2);
            assert!(
                (bead.vertices[0].height_mm - 0.02).abs() < 1e-4,
                "Height must reflect 10% flow ratio"
            );
            assert_eq!(bead.vertices[0].width_mm, 0.10);
        }
    }

    #[test]
    fn test_top_layer_identification() {
        assert!(!IroningPass::is_top_layer(0, 10));
        assert!(!IroningPass::is_top_layer(8, 10));
        assert!(IroningPass::is_top_layer(9, 10));
        assert!(IroningPass::is_top_layer(0, 1));
    }

    #[test]
    fn test_default() {
        let c = IroningConfig::default();
        assert_eq!(c, IroningConfig::new_default());
        let p = IroningPass::new(IroningConfig::default());
        assert_eq!(p.config.line_spacing_mm, 0.10);
    }

    #[test]
    fn test_generate_ironing_passes_too_few_vertices() {
        let contour = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [1.0, 0.0]],
            signed_area_mm2: 0.0,
        };
        let pass = IroningPass::new(IroningConfig::new_default());
        let beads = pass.generate_ironing_passes(&contour, 0.0, 0.2);
        assert!(beads.is_empty());
    }

    #[test]
    fn test_generate_ironing_passes_zero_spacing() {
        let square = make_test_square();
        let mut cfg = IroningConfig::new_default();
        cfg.line_spacing_mm = 0.005;
        let pass = IroningPass::new(cfg);
        let beads = pass.generate_ironing_passes(&square, 0.0, 0.2);
        assert!(beads.is_empty());
    }

    #[test]
    fn test_generate_ironing_passes_degenerate_contour() {
        let contour = PolygonContour2D {
            vertices: vec![[5.0, 5.0], [5.0, 5.0], [5.0, 5.0]],
            signed_area_mm2: 0.0,
        };
        let pass = IroningPass::new(IroningConfig::new_default());
        let beads = pass.generate_ironing_passes(&contour, 0.0, 0.2);
        assert!(beads.is_empty());
    }

    #[test]
    fn test_is_top_layer_zero_total() {
        assert!(!IroningPass::is_top_layer(0, 0));
    }
}
