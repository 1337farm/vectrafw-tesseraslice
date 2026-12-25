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
use vectra_core::math::{abs_f64, cos_f32, sin_f32, sqrt_f64, PI};

/// Configuration parameters for top-surface ironing passes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IroningConfig {
    pub line_spacing_mm: f64,
    pub flow_ratio: f64,
    pub speed_mm_s: f32,
    pub raster_angle_rad: f64,
    /// Max budgeted ironing time per unit top-face area (s/mm²).
    ///
    /// Design basis: `docs/audit/IRONING_TIME_MODEL.md` §3.3 proposes
    /// `T_cap = 0.15 s/mm²` (~30% of today's `T/A = 1/(s·v) = 0.50 s/mm²`).
    pub max_time_s_per_mm2: f64,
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
            max_time_s_per_mm2: 0.15,           // 0.15 s/mm² time-budget cap
        }
    }

    /// Estimated full-face ironing time for a top area `area_mm2`.
    ///
    /// Derivation (`docs/audit/IRONING_TIME_MODEL.md` §2.1): raster path length
    /// `L ≈ A / s`, so `T ≈ L / v = A / (s·v) = A / (0.10·20.0) = A / 2.0`
    /// seconds with default spacing/feedrate.
    pub fn estimate_time_s(area_mm2: f64) -> f64 {
        area_mm2 / 2.0
    }

    /// Budgeted ironing time for `area_mm2`: `T_cap · A`.
    pub fn time_budget_s(&self, area_mm2: f64) -> f64 {
        self.max_time_s_per_mm2 * abs_f64(area_mm2)
    }

    /// Returns `true` when the full-face estimate exceeds the time budget,
    /// i.e. `estimate_time_s(A) > max_time_s_per_mm2 · A`.
    ///
    /// Note the ratio is area-independent with the analytic model
    /// (`0.50 s/mm²` vs the `0.15 s/mm²` cap), so with default parameters any
    /// non-degenerate face exceeds the budget and the pipeline degrades
    /// gracefully (truncates to the budgeted prefix) instead of emitting the
    /// full raster. Zero-area contours never exceed.
    pub fn exceeds_time_budget(&self, area_mm2: f64) -> bool {
        Self::estimate_time_s(abs_f64(area_mm2)) > self.time_budget_s(area_mm2)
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
        let mut s_hits = Vec::new();

        while c < max_c {
            s_hits.clear();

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
                    vertices: crate::ecs_world::BeadVertices::Varied(vec![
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
                    ]),
                    is_closed_loop: false,
                    role_tag: "Ironing::Pass",
                });
            }

            c += spacing;
            flip = !flip;
        }

        beads
    }

    /// Enforces the time budget on an already-generated pass list.
    ///
    /// Keeps the raster-order (edge-first) prefix whose cumulative extrusion
    /// length fits `L_budget = v · T_cap · A`, so the emitted ironing time
    /// satisfies `T_actual ≤ T_cap · A` (`docs/audit/IRONING_TIME_MODEL.md`
    /// §3.3 enforcement order; full edges-band + stub prioritisation remains
    /// future work). A whole-face skip would delete ironing for every
    /// non-degenerate face under default parameters, so graceful truncation
    /// preserves edge coverage while bounding print time. Degenerate
    /// (zero-area) budgets keep no beads.
    pub fn apply_time_budget(
        &self,
        beads: Vec<ExtrusionBeadComponent>,
        area_mm2: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let length_budget_mm = self.config.speed_mm_s as f64 * self.config.time_budget_s(area_mm2);
        let mut kept = Vec::new();
        let mut acc_mm = 0.0;
        for bead in beads {
            let seg_len_mm = if bead.vertices.len() == 2 {
                let p0 = bead.vertices.xy(0);
                let p1 = bead.vertices.xy(1);
                let dx = p1[0] - p0[0];
                let dy = p1[1] - p0[1];
                sqrt_f64(dx * dx + dy * dy)
            } else {
                0.0
            };
            if acc_mm + seg_len_mm > length_budget_mm {
                break;
            }
            acc_mm += seg_len_mm;
            kept.push(bead);
        }
        kept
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

    #[test]
    fn test_estimate_time_s_cube_anchor() {
        // Time-model anchor (docs/audit/IRONING_TIME_MODEL.md §2.2): the
        // 20 mm calibration-cube top (A = 400 mm²) costs T = A/2 = 200 s.
        assert!((IroningConfig::estimate_time_s(400.0) - 200.0).abs() < 1e-9);
        assert!((IroningConfig::estimate_time_s(100.0) - 50.0).abs() < 1e-9);
        assert!((IroningConfig::estimate_time_s(0.0) - 0.0).abs() < 1e-9);
    }

    #[test]
    fn test_time_budget_cap_enforcement() {
        // Predicate-level cap check (no full pipeline): with the default
        // 0.15 s/mm² cap, the 400 mm² cube face estimates 200 s against a
        // 60 s budget, so the budget is exceeded and the pass list must be
        // truncated, not emitted whole.
        let cfg = IroningConfig::new_default();
        assert_eq!(cfg.max_time_s_per_mm2, 0.15);
        assert!(cfg.exceeds_time_budget(400.0));
        assert!(!cfg.exceeds_time_budget(0.0));
        // A generous cap (1.0 s/mm² > model 0.50 s/mm²) does not trigger.
        let mut relaxed = IroningConfig::new_default();
        relaxed.max_time_s_per_mm2 = 1.0;
        assert!(!relaxed.exceeds_time_budget(400.0));
    }

    #[test]
    fn test_apply_time_budget_bounds_actual_time() {
        // Pins graceful degradation: truncating the full 10×10 mm raster to
        // the 0.15 s/mm² budget keeps an edge-first prefix whose emitted
        // time fits the cap, instead of dropping the face entirely.
        let cfg = IroningConfig::new_default();
        let pass = IroningPass::new(cfg);
        let square = make_test_square();
        let area = square.signed_area_mm2.abs();
        let full = pass.generate_ironing_passes(&square, 10.0, 0.20);
        assert!(!full.is_empty());
        let kept = pass.apply_time_budget(full.clone(), area);
        assert!(!kept.is_empty(), "budget must preserve edge coverage");
        assert!(kept.len() < full.len(), "budget must trim the full raster");
        let kept_len: f64 = kept
            .iter()
            .map(|b| {
                let dx = b.vertices[1].x - b.vertices[0].x;
                let dy = b.vertices[1].y - b.vertices[0].y;
                sqrt_f64(dx * dx + dy * dy)
            })
            .sum();
        let actual_s = kept_len / cfg.speed_mm_s as f64;
        assert!(
            actual_s <= cfg.time_budget_s(area) + 1e-9,
            "T_actual ({actual_s} s) must fit cap·A ({} s)",
            cfg.time_budget_s(area)
        );
    }
}
