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
pub struct ContourParityIndex<'a> {
    contours: &'a [PolygonContour2D],
    /// Edges as `(pts[i], pts[i - 1])`, matching the brute-force ray cast.
    edges: Vec<([f64; 2], [f64; 2])>,
    band_min_y: f64,
    band_h: f64,
    /// Edge indices per Y band.
    bands: Vec<Vec<u32>>,
}

impl<'a> ContourParityIndex<'a> {
    pub fn new(contours: &'a [PolygonContour2D]) -> Self {
        let mut edges: Vec<([f64; 2], [f64; 2])> = Vec::new();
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
                edges.push((a, b));
            }
        }
        if edges.is_empty() {
            return Self {
                contours,
                edges,
                band_min_y: 0.0,
                band_h: 1.0,
                bands: Vec::new(),
            };
        }
        let band_h = (1.0_f64).max((max_y - min_y) / 512.0);
        let band_count = (((max_y - min_y) / band_h) as usize).saturating_add(2);
        let mut bands: Vec<Vec<u32>> = alloc::vec![Vec::new(); band_count];
        for (i, (a, b)) in edges.iter().enumerate() {
            let lo = (((a[1].min(b[1]) - min_y) / band_h) as isize).max(0) as usize;
            let hi = (((a[1].max(b[1]) - min_y) / band_h) as isize).max(0) as usize;
            for band in bands.iter_mut().take(hi.min(band_count - 1) + 1).skip(lo) {
                band.push(i as u32);
            }
        }
        Self {
            contours,
            edges,
            band_min_y: min_y,
            band_h,
            bands,
        }
    }

    /// Contours this index was built over.
    pub fn contours(&self) -> &'a [PolygonContour2D] {
        self.contours
    }

    #[inline]
    pub fn point_in_solid_parity(&self, pt: [f64; 2]) -> bool {
        if self.bands.is_empty() {
            return false;
        }
        // Above the top band or below the bottom one no edge can cross the +X
        // ray, so the point is outside (truncation toward zero is harmless here:
        // a point below every edge sees `yi > py` on both ends, never a toggle).
        let band = ((pt[1] - self.band_min_y) / self.band_h) as isize;
        if band < 0 || band as usize >= self.bands.len() {
            return false;
        }
        let (px, py) = (pt[0], pt[1]);
        let mut crossings = 0usize;
        for &idx in &self.bands[band as usize] {
            let (a, b) = self.edges[idx as usize];
            let (xi, yi) = (a[0], a[1]);
            let (xj, yj) = (b[0], b[1]);
            if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi) {
                crossings += 1;
            }
        }
        crossings % 2 == 1
    }

    /// D1 (CLAIM-293): constant-parity chord decision.
    ///
    /// Returns `Some(parity)` when the segment `p0 -> p1` provably never
    /// crosses or touches any indexed edge, which means every point of the
    /// chord (endpoints included) sees the same even-odd parity, namely the
    /// midpoint's parity. Returns `None` when an edge crosses the chord or
    /// comes numerically too close to it, so the caller must fall back to the
    /// per-sample scan.
    ///
    /// Soundness: the even-odd parity is constant on each connected component
    /// of the plane minus the union of contour edges (the half-open
    /// `(yi > py) != (yj > py)` rule changes the crossing count exactly when
    /// the query point crosses an edge). A chord that no edge crosses or
    /// touches stays inside one component, so the midpoint's parity is the
    /// whole chord's parity. `chord_skip_matches_brute_force` pins this
    /// against dense sampling. Candidate edges come from the chord's Y bands
    /// padded by one on each side, which is a superset of every edge a sample
    /// point on the chord could see.
    pub fn chord_parity_is_constant(&self, p0: [f64; 2], p1: [f64; 2]) -> Option<bool> {
        if self.bands.is_empty() {
            return Some(false);
        }
        const EPS_BRIDGE_CHORD: f64 = 1e-9;
        let (ax, ay) = (p0[0], p0[1]);
        let (bx, by) = (p1[0], p1[1]);
        let band_lo = ((((ay.min(by) - self.band_min_y) / self.band_h) as isize) - 1).max(0);
        let band_hi = ((((ay.max(by) - self.band_min_y) / self.band_h) as isize) + 1)
            .min(self.bands.len() as isize - 1);
        if band_lo > band_hi {
            // The chord lies entirely outside the indexed Y range, where no
            // edge exists: parity is false everywhere on it.
            return Some(false);
        }
        let (cdx, cdy) = (bx - ax, by - ay);
        let len2 = cdx * cdx + cdy * cdy;
        let eps2 = EPS_BRIDGE_CHORD * EPS_BRIDGE_CHORD;
        for band in band_lo..=band_hi {
            for &idx in &self.bands[band as usize] {
                let (e0, e1) = self.edges[idx as usize];
                let (ex, ey) = (e1[0] - e0[0], e1[1] - e0[1]);
                let e_len2 = ex * ex + ey * ey;
                // Orientation of each endpoint against the other segment's line.
                let d1 = cdx * (e0[1] - ay) - cdy * (e0[0] - ax);
                let d2 = cdx * (e1[1] - ay) - cdy * (e1[0] - ax);
                let d3 = ex * (ay - e0[1]) - ey * (ax - e0[0]);
                let d4 = ex * (by - e0[1]) - ey * (bx - e0[0]);
                let proper = ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
                    && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0));
                if proper {
                    return None;
                }
                // Near-degenerate contact bails to the sample scan rather
                // than argue about the ray cast's behaviour there.
                // |d| < eps * len is exactly endpoint-to-line distance < eps.
                //
                // Edge-endpoint contact (d1/d2) only matters when the
                // endpoint's projection falls WITHIN the chord's segment
                // extent: a point on the chord's line beyond the slab cannot
                // touch the chord, and every true intersection is still
                // caught — proper crossing above; edge endpoint inside the
                // slab here; chord endpoint on the edge line via d3/d4
                // (unconditional); collinear overlap via d3 = d4 = 0.
                // Restricting the slab kills spurious bails from edges that
                // merely lie collinear with the chord's infinite line far
                // away (e.g. a wall endpoint exactly behind the probe).
                if d1 * d1 < eps2 * len2 {
                    let t0 = ((e0[0] - ax) * cdx + (e0[1] - ay) * cdy) / len2;
                    if (0.0..=1.0).contains(&t0) {
                        return None;
                    }
                }
                if d2 * d2 < eps2 * len2 {
                    let t1 = ((e1[0] - ax) * cdx + (e1[1] - ay) * cdy) / len2;
                    if (0.0..=1.0).contains(&t1) {
                        return None;
                    }
                }
                if d3 * d3 < eps2 * e_len2 || d4 * d4 < eps2 * e_len2 {
                    return None;
                }
            }
        }
        Some(self.point_in_solid_parity([(ax + bx) * 0.5, (ay + by) * 0.5]))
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
        let candidate_angles = [0.0, PI as f64 * 0.25, PI as f64 * 0.50, PI as f64 * 0.75];

        let mut best: Option<(BridgeDirectionEvaluation, Vec<BridgeSpanSegment>)> = None;

        // LEAN: one Y-band parity index for all four probes. It only depends on
        // the previous layer, so rebuilding it per probe was pure waste.
        let prev_parity = crate::lean_profile::stage(
            crate::lean_profile::Stage::BridgeIndex,
            || ContourParityIndex::new(previous_contours),
        );

        for &angle in &candidate_angles {
            let spans = self.collect_bridge_spans_indexed(
                current_contour,
                holes,
                &prev_parity,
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
        self.collect_bridge_spans_indexed(current_contour, holes, &prev_parity, angle_rad, spacing_mm)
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
        prev_parity: &ContourParityIndex<'_>,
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

        let mut spans = Vec::new();
        let mut c = min_c + 0.5 * spacing_mm;
        let sample_step = (spacing_mm * 0.5).max(0.10);

        while c < max_c {
            let mut s_hits = Vec::new();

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
                let mut kept: Vec<f64> = Vec::with_capacity(s_hits.len());
                let mut w0 = 0usize;
                for &s in &s_hits {
                    while w0 < kept.len() && kept[w0] <= s - 1e-4 {
                        w0 += 1;
                    }
                    if w0 < kept.len() {
                        continue; // within 1e-4 of an earlier kept hit
                    }
                    kept.push(s);
                }
                s_hits = kept;
            }

            if s_hits.len() % 2 != 0 {
                c += spacing_mm;
                continue;
            }

            let mut base_intervals = Vec::with_capacity(s_hits.len() / 2);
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
                    let mut hole_s_hits = Vec::new();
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
                        let mut kept: Vec<f64> = Vec::with_capacity(hole_s_hits.len());
                        let mut w0 = 0usize;
                        for &s in &hole_s_hits {
                            while w0 < kept.len() && kept[w0] <= s - 1e-4 {
                                w0 += 1;
                            }
                            if w0 < kept.len() {
                                continue;
                            }
                            kept.push(s);
                        }
                        hole_s_hits = kept;
                    }
                    if hole_s_hits.len() % 2 != 0 {
                        continue;
                    }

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

                // D1 (CLAIM-293): a chord that provably never crosses a
                // previous-layer edge has constant supported parity, and the
                // state machine below emits nothing for a constant chord
                // (constant supported never enters a span; constant
                // unsupported never leaves the void), so the whole per-sample
                // lattice is skipped for it.
                let chord_p0 = [c * nx + s0 * ux, c * ny + s0 * uy];
                let chord_p1 = [c * nx + s1 * ux, c * ny + s1 * uy];
                if let Some(constant) = prev_parity.chord_parity_is_constant(chord_p0, chord_p1) {
                    // CLAIM-278 pattern: in debug builds, re-run the full
                    // sample lattice and confirm every sample agrees with the
                    // claimed constant parity (the state machine emits nothing
                    // for a constant chord, so skipping is byte-identical).
                    #[cfg(debug_assertions)]
                    {
                        let n_dbg = (chord_len / sample_step).max(2.0) as usize;
                        let ds_dbg = chord_len / (n_dbg as f64);
                        for step in 0..=n_dbg {
                            let s_dbg = (s0 + (step as f64) * ds_dbg).min(s1);
                            let pt_dbg = [c * nx + s_dbg * ux, c * ny + s_dbg * uy];
                            debug_assert_eq!(
                                prev_parity.point_in_solid_parity(pt_dbg),
                                constant,
                                "D1 chord skip: lattice parity drifted from the claimed constant"
                            );
                        }
                    }
                    let _ = chord_len;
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

                    let supported = prev_parity.point_in_solid_parity(pt);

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
        // LEAN: reuse the winning angle's spans from the selection pass
        // instead of recomputing them (identical spans, one less pass).
        let Some((_best_dir, spans)) = self.select_optimal_with_spans(
            current_contour,
            holes,
            previous_contours,
            width_mm,
        ) else {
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
        for angle in [0.0, core::f64::consts::FRAC_PI_4, core::f64::consts::FRAC_PI_2] {
            let direct = pass.collect_bridge_spans(&roof, &[], &prev, angle, 0.56);
            let reused = pass.collect_bridge_spans_indexed(&roof, &[], &index, angle, 0.56);
            assert_eq!(direct.len(), reused.len(), "span count at angle {angle}");
            for (a, b) in direct.iter().zip(reused.iter()) {
                assert_eq!((a.p0, a.p1, a.s0, a.s1, a.c), (b.p0, b.p1, b.s0, b.s1, b.c));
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

    /// D1 (CLAIM-293): the constant-parity chord decision must agree with
    /// dense brute-force sampling: `Some(v)` only when every sample of the
    /// chord has the same parity `v`; `None` (bail) is always safe.
    #[test]
    fn chord_skip_matches_brute_force() {
        let outer = rect(0.0, 0.0, 40.0, 40.0);
        let hole = rect(10.0, 10.0, 20.0, 20.0);
        let island = rect(12.0, 12.0, 18.0, 18.0);
        let far = rect(100.0, 100.0, 110.0, 110.0);
        let contours = [outer, hole, island, far];
        let idx = ContourParityIndex::new(&contours);
        let chords: [([f64; 2], [f64; 2]); 10] = [
            ([5.0, 5.0], [35.0, 5.0]),        // clean inside outer: the skip fires
            ([5.0, 25.0], [35.0, 25.0]),      // clean inside outer
            ([5.0, 15.0], [35.0, 15.0]),      // crosses the hole: must bail
            ([15.0, 15.0], [17.0, 15.0]),     // inside the island (odd depth)
            ([45.0, 5.0], [48.0, 8.0]),       // fully outside everything
            ([-5.0, 25.0], [50.0, 25.0]),     // crosses outer's left and right walls
            ([0.0, 40.0], [40.0, 40.0]),      // runs along the top edge: degenerate
            ([5.0, 5.0], [5.0, 35.0]),        // vertical, clean inside
            ([19.0, 9.0], [21.0, 11.0]),      // clips the hole corner: degenerate
            ([-30.0, 200.0], [200.0, 200.0]), // outside the indexed Y range
        ];
        for &(p0, p1) in &chords {
            let verdict = idx.chord_parity_is_constant(p0, p1);
            let n = 64usize;
            let mut first: Option<bool> = None;
            let mut all_same = true;
            for k in 0..=n {
                let t = k as f64 / n as f64;
                let pt = [p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t];
                let p = idx.point_in_solid_parity(pt);
                match first {
                    None => first = Some(p),
                    Some(f) => {
                        if f != p {
                            all_same = false;
                        }
                    }
                }
            }
            let first = first.unwrap();
            if let Some(v) = verdict {
                assert!(
                    all_same,
                    "claimed constant parity but samples disagree: {p0:?} -> {p1:?}"
                );
                assert_eq!(
                    v, first,
                    "constant value must equal the sampled parity: {p0:?} -> {p1:?}"
                );
            }
        }
        // Explicit expectations: the skip fires exactly on crossing-free chords.
        assert_eq!(idx.chord_parity_is_constant([5.0, 5.0], [35.0, 5.0]), Some(true));
        assert_eq!(idx.chord_parity_is_constant([15.0, 15.0], [17.0, 15.0]), Some(true));
        assert_eq!(idx.chord_parity_is_constant([45.0, 5.0], [48.0, 8.0]), Some(false));
        assert_eq!(
            idx.chord_parity_is_constant([-30.0, 200.0], [200.0, 200.0]),
            Some(false)
        );
        assert_eq!(idx.chord_parity_is_constant([5.0, 15.0], [35.0, 15.0]), None);
        assert_eq!(idx.chord_parity_is_constant([0.0, 40.0], [40.0, 40.0]), None);
        assert_eq!(idx.chord_parity_is_constant([19.0, 9.0], [21.0, 11.0]), None);
    }
}
