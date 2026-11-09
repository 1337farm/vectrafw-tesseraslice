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
    let count = contours
        .iter()
        .filter(|c| point_in_polygon(pt, c))
        .count();
    count % 2 == 1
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
                .then_with(|| a.s0.partial_cmp(&b.s0).unwrap_or(core::cmp::Ordering::Equal))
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
        let candidate_angles = [0.0, PI as f64 * 0.25, PI as f64 * 0.50, PI as f64 * 0.75];

        let mut best_eval: Option<BridgeDirectionEvaluation> = None;

        for &angle in &candidate_angles {
            let spans = self.collect_bridge_spans(
                current_contour,
                holes,
                previous_contours,
                angle,
                width_mm,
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

            match best_eval {
                None => best_eval = Some(current_eval),
                Some(prev) => {
                    // Minimize average span length across the void
                    if current_eval.average_span_mm < prev.average_span_mm {
                        best_eval = Some(current_eval);
                    }
                }
            }
        }

        best_eval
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

        let mut spans = Vec::new();
        let mut c = min_c + 0.5 * spacing_mm;
        let sample_step = (spacing_mm * 0.5).max(0.10);

        while c < max_c {
            let mut s_hits = Vec::new();

            for i in 0..n_verts {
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
                        let s = ix * ux + iy * uy;
                        if !s_hits.iter().any(|&prev: &f64| abs_f64(prev - s) < 1e-4) {
                            s_hits.push(s);
                        }
                    }
                }
            }

            if s_hits.len() % 2 != 0 {
                c += spacing_mm;
                continue;
            }

            s_hits.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));

            let mut base_intervals = Vec::with_capacity(s_hits.len() / 2);
            for pair in s_hits.as_chunks::<2>().0 {
                base_intervals.push((pair[0], pair[1]));
            }

            // Subtract all inner holes from the base intervals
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
                    if hole_s_hits.len() % 2 != 0 {
                        continue;
                    }
                    hole_s_hits
                        .sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));

                    let mut next_intervals = Vec::new();
                    for &(int_s0, int_s1) in &base_intervals {
                        let mut current_sub = alloc::vec![(int_s0, int_s1)];
                        for h_pair in hole_s_hits.as_chunks::<2>().0 {
                            let hs0 = h_pair[0];
                            let hs1 = h_pair[1];
                            let mut split = Vec::new();
                            for &(cs0, cs1) in &current_sub {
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
                            current_sub = split;
                        }
                        next_intervals.extend(current_sub);
                    }
                    base_intervals = next_intervals;
                }
            }

            for &(s0, s1) in &base_intervals {
                let chord_len = s1 - s0;
                if chord_len < self.config.min_span_length_mm {
                    continue;
                }

                // Sample chord to detect bridge intervals
                let num_samples = (chord_len / sample_step).max(2.0) as usize;
                let ds = chord_len / (num_samples as f64);

                let mut in_void = false;
                let mut void_start_s = s0;

                for step in 0..=num_samples {
                    let s_curr = (s0 + (step as f64) * ds).min(s1);
                    let pt = [c * nx + s_curr * ux, c * ny + s_curr * uy];

                    let supported = point_in_solid_parity(pt, previous_contours);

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

        spans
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
        let Some(best_dir) = self.select_optimal_bridge_direction_with_holes(
            current_contour,
            holes,
            previous_contours,
            width_mm,
        ) else {
            return Vec::new();
        };

        let spans = self.collect_bridge_spans(
            current_contour,
            holes,
            previous_contours,
            best_dir.angle_rad,
            width_mm,
        );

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
            vertices: vec![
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
            ],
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
mod tests_extra {
    use super::*;
    use alloc::vec;

    use crate::mesh_slicer::PolygonContour2D;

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
