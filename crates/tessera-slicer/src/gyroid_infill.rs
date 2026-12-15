//! Triply Periodic Minimal Surface (TPMS) Gyroid Lattice Infill Engine (`gyroid_infill.rs`).
//!
//! Generates continuous, analytic wave-curve Gyroid infill toolpaths for the TPMS surface:
//! $$f(x, y, z) = \sin(k x)\cos(k y) + \sin(k y)\cos(k z) + \sin(k z)\cos(k x) - t = 0$$
//! where $k = 2\pi / \lambda$ (`cell_size_mm`).
//!
//! # Analytic Continuous-Wave Derivation
//! Rather than 2D Marching Squares (which suffers from per-contour grid-origin jitter,
//! ambiguous saddle-cell flips, and fragmented short chords), we solve $f(x, y, z) = 0$
//! in exact closed form as two continuous periodic wave families per cell wavelength:
//!
//! - **Case 1 ($|\cos(kz)| \ge |\sin(kz)|$, X-running waves $y(x)$):**
//!   Multiply by $s = \operatorname{sign}(\cos(kz))$ so $B' = |\cos(kz)| \ge \frac{1}{\sqrt{2}} > 0$:
//!   $$A'(x)\cos(ky) + B'\sin(ky) = -C'(x)$$
//!   with $A'(x) = s\sin(kx)$ and $C'(x) = s(\sin(kz)\cos(kx) - t)$.
//!   Using $R(x) = \sqrt{A'(x)^2 + B'^2}$ and $\phi(x) = \operatorname{atan2}(A'(x), B') \in (-\frac{\pi}{2}, \frac{\pi}{2})$
//!   ($C^\infty$ smooth with zero branch cuts), we obtain $\sin(ky + \phi(x)) = -C'(x) / R(x)$.
//!   For $t = 0$, $R^2 - C'^2 = (1+\cos^2(kz)) - (1+\sin^2(kz))\cos^2(kx) \ge \cos(2kz) \ge 0$,
//!   so both branches $ky_0 = \alpha - \phi + 2\pi m$ and $ky_1 = (\pi - \alpha) - \phi + 2\pi m$
//!   (where $\alpha = \arcsin(-C'/R)$) exist smoothly for all $x \in \mathbb{R}$.
//!
//! - **Case 2 ($|\sin(kz)| > |\cos(kz)|$, Y-running waves $x(y)$):**
//!   Multiply by $s = \operatorname{sign}(\sin(kz))$ so $B' = |\sin(kz)| > \frac{1}{\sqrt{2}}$:
//!   $$B'\cos(kx) + A'(y)\sin(kx) = -C'(y)$$
//!   with $A'(y) = s\cos(ky)$ and $C'(y) = s(\sin(ky)\cos(kz) - t)$.
//!   With $R(y) = \sqrt{A'(y)^2 + B'^2}$ and $\phi(y) = \operatorname{atan2}(A'(y), B') \in (-\frac{\pi}{2}, \frac{\pi}{2})$,
//!   we obtain $\cos(kx - \phi(y)) = -C'(y) / R(y)$, giving the two smooth branches
//!   $kx_0 = \phi + \beta + 2\pi m$ and $kx_1 = \phi - \beta + 2\pi m$
//!   (where $\beta = \arccos(-C'/R)$).
//!
//! Each continuous wave is sampled in world-aligned coordinates (zero per-layer grid jitter)
//! and clipped exactly against the contour polygon edges so every infill bead anchors cleanly
//! into the inner perimeter.

extern crate alloc;
use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld};
use crate::mesh_slicer::PolygonContour2D;
use alloc::vec::Vec;
use vectra_core::math::{
    acos_f32, asin_f32, atan2_f32, ceil_f64, cos_f32, floor_f32, sin_f32, sqrt_f64,
};

/// Ray-casting point-in-polygon containment test for closed planar contours.
#[inline]
pub fn point_in_polygon(pt: [f64; 2], poly: &PolygonContour2D) -> bool {
    crate::polygon_clipper::point_in_polygon_vertices(pt[0], pt[1], &poly.vertices)
}

/// Computes the parameter `t` in `[0, 1]` where segment `a0 -> a1` intersects
/// segment `b0 -> b1`, returning `None` if parallel or non-intersecting.
#[inline]
fn segment_intersection_t(a0: [f64; 2], a1: [f64; 2], b0: [f64; 2], b1: [f64; 2]) -> Option<f64> {
    let dax = a1[0] - a0[0];
    let day = a1[1] - a0[1];
    let dbx = b1[0] - b0[0];
    let dby = b1[1] - b0[1];
    let denom = dax * dby - day * dbx;
    if denom.abs() <= 1e-12 {
        return None;
    }
    let rx = b0[0] - a0[0];
    let ry = b0[1] - a0[1];
    let t = (rx * dby - ry * dbx) / denom;
    let u = (rx * day - ry * dax) / denom;
    if (-1e-9..=1.0 + 1e-9).contains(&t) && (-1e-9..=1.0 + 1e-9).contains(&u) {
        Some(t.clamp(0.0, 1.0))
    } else {
        None
    }
}

/// Clips an open polyline against a closed `contour` by splitting each segment at exact
/// polygon-edge intersections and retaining sub-runs whose midpoints lie inside `contour`.
fn clip_polyline_to_contour(
    pts: &[[f64; 2]],
    contour: &PolygonContour2D,
) -> Vec<Vec<[f64; 2]>> {
    if pts.len() < 2 || contour.vertices.len() < 3 {
        return Vec::new();
    }
    let n_edges = contour.vertices.len();
    let mut out: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut active: Vec<[f64; 2]> = Vec::new();
    let mut splits: Vec<f64> = Vec::with_capacity(8);

    let flush = |active: &mut Vec<[f64; 2]>, out: &mut Vec<Vec<[f64; 2]>>| {
        if active.len() >= 2 {
            // Compute total polyline length to discard degenerate micro-stubs at corner grazes
            let mut len = 0.0f64;
            for w in active.windows(2) {
                let dx = w[1][0] - w[0][0];
                let dy = w[1][1] - w[0][1];
                len += sqrt_f64(dx * dx + dy * dy);
            }
            if len > 0.05 {
                out.push(core::mem::take(active));
                return;
            }
        }
        active.clear();
    };

    for seg in pts.windows(2) {
        let a0 = seg[0];
        let a1 = seg[1];
        splits.clear();
        splits.push(0.0);
        splits.push(1.0);

        // Quick segment bbox for rejecting non-overlapping contour edges
        let smin_x = a0[0].min(a1[0]) - 1e-6;
        let smax_x = a0[0].max(a1[0]) + 1e-6;
        let smin_y = a0[1].min(a1[1]) - 1e-6;
        let smax_y = a0[1].max(a1[1]) + 1e-6;

        for ei in 0..n_edges {
            let b0 = contour.vertices[ei];
            let b1 = contour.vertices[if ei + 1 == n_edges { 0 } else { ei + 1 }];
            if b0[0].max(b1[0]) < smin_x
                || b0[0].min(b1[0]) > smax_x
                || b0[1].max(b1[1]) < smin_y
                || b0[1].min(b1[1]) > smax_y
            {
                continue;
            }
            if let Some(t) = segment_intersection_t(a0, a1, b0, b1) {
                splits.push(t);
            }
        }

        splits.sort_by(|x, y| x.partial_cmp(y).unwrap_or(core::cmp::Ordering::Equal));

        for w in splits.windows(2) {
            let ta = w[0];
            let tb = w[1];
            if tb - ta <= 1e-7 {
                continue;
            }
            let tm = 0.5 * (ta + tb);
            let mid = [a0[0] + tm * (a1[0] - a0[0]), a0[1] + tm * (a1[1] - a0[1])];
            if point_in_polygon(mid, contour) {
                let pa = [a0[0] + ta * (a1[0] - a0[0]), a0[1] + ta * (a1[1] - a0[1])];
                let pb = [a0[0] + tb * (a1[0] - a0[0]), a0[1] + tb * (a1[1] - a0[1])];
                if let Some(&last) = active.last() {
                    let dx = last[0] - pa[0];
                    let dy = last[1] - pa[1];
                    if dx * dx + dy * dy > 1e-8 {
                        flush(&mut active, &mut out);
                        active.push(pa);
                    }
                } else {
                    active.push(pa);
                }
                active.push(pb);
            } else if !active.is_empty() {
                flush(&mut active, &mut out);
            }
        }
    }

    flush(&mut active, &mut out);
    out
}

/// 3D Isotropic Triply Periodic Minimal Surface (TPMS) Gyroid Lattice Infill Pass.
#[derive(Clone, Copy, Debug)]
pub struct GyroidLatticeInfillPass {
    /// Spatial unit cell wavelength $\lambda$ in millimeters (default: $10.0\text{ mm}$).
    pub cell_size_mm: f64,
    /// Isosurface level offset $t$ (controls volume density / wall thickness).
    pub target_thickness_t: f64,
    /// Spatial discretization step size in millimeters along each analytic wave curve.
    pub sample_step_mm: f64,
}

impl GyroidLatticeInfillPass {
    /// Constructs a new Gyroid infill pass with cell wavelength `cell_size_mm` and offset `target_thickness_t`.
    pub const fn new(cell_size_mm: f64, target_thickness_t: f64) -> Self {
        Self {
            cell_size_mm,
            target_thickness_t,
            sample_step_mm: 0.4,
        }
    }

    /// Default 15% density Gyroid infill configuration.
    pub const fn new_default() -> Self {
        Self::new(10.0, 0.0)
    }

    /// Evaluates the 3D TPMS scalar Gyroid potential field:
    /// $$f(x, y, z) = \sin(k x)\cos(k y) + \sin(k y)\cos(k z) + \sin(k z)\cos(k x) - t$$
    pub fn evaluate_field(&self, x_mm: f64, y_mm: f64, z_mm: f64) -> f64 {
        let k = core::f64::consts::TAU / self.cell_size_mm;
        let kx = (k * x_mm) as f32;
        let ky = (k * y_mm) as f32;
        let kz = (k * z_mm) as f32;

        let term1 = sin_f32(kx) * cos_f32(ky);
        let term2 = sin_f32(ky) * cos_f32(kz);
        let term3 = sin_f32(kz) * cos_f32(kx);

        (term1 + term2 + term3) as f64 - self.target_thickness_t
    }

    /// Samples the interior of `contour` at elevation $Z = z_{\text{mm}}$ and extracts
    /// continuous analytic Gyroid wave toolpath beads (`"Infill::Gyroid"`).
    pub fn generate_infill_beads_for_contour(
        &self,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        if contour.vertices.len() < 3 || self.cell_size_mm <= 1e-6 {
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

        let lambda = self.cell_size_mm;
        let k = core::f64::consts::TAU / lambda;
        let inv_k = lambda / core::f64::consts::TAU;
        let step = if self.sample_step_mm > 0.1 {
            self.sample_step_mm.min(lambda * 0.15)
        } else {
            0.4_f64.min(lambda * 0.15)
        };

        let kz = (k * z_mm) as f32;
        let cz = cos_f32(kz) as f64;
        let sz = sin_f32(kz) as f64;

        let mut polylines: Vec<Vec<[f64; 2]>> = Vec::new();
        let mut wave_buf: Vec<[f64; 2]> = Vec::new();

        if cz.abs() >= sz.abs() {
            // Case 1: X-running continuous waves y(x).
            let s = if cz >= 0.0 { 1.0 } else { -1.0 };
            let b_prime = cz.abs();

            // World-aligned X sample grid extending 1 step past bbox on each side.
            let ix_start = floor_f32(((min_x - step) / step) as f32) as i64;
            let ix_end = ceil_f64((max_x + step) / step) as i64;
            let n_samples = ((ix_end - ix_start + 1).max(2) as usize).min(2000);
            let actual_step = if (ix_end - ix_start + 1) as usize > 2000 {
                (max_x - min_x + 2.0 * step) / (n_samples - 1) as f64
            } else {
                step
            };
            let x_origin = (ix_start as f64) * step;

            // Precompute (x, alpha(x), phi(x), valid) once across all Y periods.
            let mut x_vals: Vec<f64> = Vec::with_capacity(n_samples);
            let mut alpha_vals: Vec<Option<(f64, f64)>> = Vec::with_capacity(n_samples);
            for i in 0..n_samples {
                let x = x_origin + (i as f64) * actual_step;
                let kx = (k * x) as f32;
                let a_prime = s * (sin_f32(kx) as f64);
                let c_prime = s * (sz * (cos_f32(kx) as f64) - self.target_thickness_t);
                let r = sqrt_f64(a_prime * a_prime + b_prime * b_prime);
                let ratio = -c_prime / r;
                x_vals.push(x);
                if ratio.abs() <= 1.0 + 1e-6 {
                    let alpha = asin_f32(ratio.clamp(-1.0, 1.0) as f32) as f64;
                    let phi = atan2_f32(a_prime as f32, b_prime as f32) as f64;
                    alpha_vals.push(Some((alpha, phi)));
                } else {
                    alpha_vals.push(None);
                }
            }

            let m_min = floor_f32((min_y / lambda) as f32) as i64 - 1;
            let m_max = ceil_f64(max_y / lambda) as i64 + 1;

            for m in m_min..=m_max {
                let y_period_offset = (m as f64) * lambda;
                for branch in 0..2u8 {
                    wave_buf.clear();
                    let mut flush_wave = |buf: &mut Vec<[f64; 2]>| {
                        if buf.len() >= 2 {
                            // Quick Y-range rejection against contour bbox before clipping
                            let mut wmin_y = f64::MAX;
                            let mut wmax_y = f64::MIN;
                            for p in buf.iter() {
                                if p[1] < wmin_y {
                                    wmin_y = p[1];
                                }
                                if p[1] > wmax_y {
                                    wmax_y = p[1];
                                }
                            }
                            if wmax_y >= min_y - 1e-6 && wmin_y <= max_y + 1e-6 {
                                polylines.extend(clip_polyline_to_contour(buf, contour));
                            }
                        }
                        buf.clear();
                    };

                    for i in 0..n_samples {
                        if let Some((alpha, phi)) = alpha_vals[i] {
                            let ky = if branch == 0 {
                                alpha - phi
                            } else {
                                core::f64::consts::PI - alpha - phi
                            };
                            let y = ky * inv_k + y_period_offset;
                            wave_buf.push([x_vals[i], y]);
                        } else if !wave_buf.is_empty() {
                            flush_wave(&mut wave_buf);
                        }
                    }
                    flush_wave(&mut wave_buf);
                }
            }
        } else {
            // Case 2: Y-running continuous waves x(y).
            let s = if sz >= 0.0 { 1.0 } else { -1.0 };
            let b_prime = sz.abs();

            let iy_start = floor_f32(((min_y - step) / step) as f32) as i64;
            let iy_end = ceil_f64((max_y + step) / step) as i64;
            let n_samples = ((iy_end - iy_start + 1).max(2) as usize).min(2000);
            let actual_step = if (iy_end - iy_start + 1) as usize > 2000 {
                (max_y - min_y + 2.0 * step) / (n_samples - 1) as f64
            } else {
                step
            };
            let y_origin = (iy_start as f64) * step;

            let mut y_vals: Vec<f64> = Vec::with_capacity(n_samples);
            let mut beta_vals: Vec<Option<(f64, f64)>> = Vec::with_capacity(n_samples);
            for j in 0..n_samples {
                let y = y_origin + (j as f64) * actual_step;
                let ky = (k * y) as f32;
                let a_prime = s * (cos_f32(ky) as f64);
                let c_prime = s * ((sin_f32(ky) as f64) * cz - self.target_thickness_t);
                let r = sqrt_f64(a_prime * a_prime + b_prime * b_prime);
                let ratio = -c_prime / r;
                y_vals.push(y);
                if ratio.abs() <= 1.0 + 1e-6 {
                    let beta = acos_f32(ratio.clamp(-1.0, 1.0) as f32) as f64;
                    let phi = atan2_f32(a_prime as f32, b_prime as f32) as f64;
                    beta_vals.push(Some((beta, phi)));
                } else {
                    beta_vals.push(None);
                }
            }

            let m_min = floor_f32((min_x / lambda) as f32) as i64 - 1;
            let m_max = ceil_f64(max_x / lambda) as i64 + 1;

            for m in m_min..=m_max {
                let x_period_offset = (m as f64) * lambda;
                for branch in 0..2u8 {
                    wave_buf.clear();
                    let mut flush_wave = |buf: &mut Vec<[f64; 2]>| {
                        if buf.len() >= 2 {
                            let mut wmin_x = f64::MAX;
                            let mut wmax_x = f64::MIN;
                            for p in buf.iter() {
                                if p[0] < wmin_x {
                                    wmin_x = p[0];
                                }
                                if p[0] > wmax_x {
                                    wmax_x = p[0];
                                }
                            }
                            if wmax_x >= min_x - 1e-6 && wmin_x <= max_x + 1e-6 {
                                polylines.extend(clip_polyline_to_contour(buf, contour));
                            }
                        }
                        buf.clear();
                    };

                    for j in 0..n_samples {
                        if let Some((beta, phi)) = beta_vals[j] {
                            let kx = if branch == 0 {
                                phi + beta
                            } else {
                                phi - beta
                            };
                            let x = kx * inv_k + x_period_offset;
                            wave_buf.push([x, y_vals[j]]);
                        } else if !wave_buf.is_empty() {
                            flush_wave(&mut wave_buf);
                        }
                    }
                    flush_wave(&mut wave_buf);
                }
            }
        }

        // Convert clipped continuous wave polylines into ExtrusionBeadComponent
        polylines
            .into_iter()
            .map(|pts| {
                let vertices = pts
                    .into_iter()
                    .map(|p| BeadVertex {
                        x: p[0],
                        y: p[1],
                        z: z_mm,
                        width_mm,
                        height_mm: layer_height_mm,
                    })
                    .collect();
                ExtrusionBeadComponent {
                    vertices,
                    is_closed_loop: false,
                    role_tag: "Infill::Gyroid",
                }
            })
            .collect()
    }

    /// Alias for `generate_infill_beads_for_contour`.
    pub fn generate_gyroid_infill_for_contour(
        &self,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        self.generate_infill_beads_for_contour(contour, z_mm, layer_height_mm, width_mm)
    }

    /// Executes the Gyroid lattice infill pass over `contours`, spawning infill beads
    /// into `world` and returning the count of beads spawned.
    pub fn run_pass(
        &self,
        world: &mut SliceWorld,
        contours: &[PolygonContour2D],
        layer_index: u32,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> usize {
        let mut spawned = 0usize;
        for (contour_idx, contour) in contours.iter().enumerate() {
            let beads =
                self.generate_infill_beads_for_contour(contour, z_mm, layer_height_mm, width_mm);
            for bead in beads {
                let meta = PerimeterLoopComponent {
                    island_id: 30_000 + (contour_idx as u32 * 1_000) + (spawned as u32),
                    layer_index,
                    concentric_ring_index: 254,
                    has_upper_neighbor: false,
                    has_lower_neighbor: false,
                };
                world.spawn_perimeter(meta, bead);
                spawned += 1;
            }
        }
        spawned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use crate::mesh_slicer::PolygonContour2D;

    #[test]
    fn test_default() {
        let g = GyroidLatticeInfillPass::new_default();
        assert_eq!(g.cell_size_mm, 10.0);
        assert_eq!(g.target_thickness_t, 0.0);
    }

    #[test]
    fn test_evaluate_field() {
        let g = GyroidLatticeInfillPass::new(10.0, 0.0);
        let v = g.evaluate_field(0.0, 0.0, 0.0);
        assert!(v.is_finite());
    }

    #[test]
    fn test_generate_infill_too_few_vertices() {
        let g = GyroidLatticeInfillPass::new_default();
        let contour = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [1.0, 0.0]],
            signed_area_mm2: 0.0,
        };
        let beads = g.generate_infill_beads_for_contour(&contour, 0.0, 0.2, 0.4);
        assert!(beads.is_empty());
    }

    #[test]
    fn test_generate_infill_degenerate_contour() {
        let g = GyroidLatticeInfillPass::new_default();
        let contour = PolygonContour2D {
            vertices: vec![[5.0, 5.0], [5.0, 5.0], [5.0, 5.0]],
            signed_area_mm2: 0.0,
        };
        let beads = g.generate_infill_beads_for_contour(&contour, 0.0, 0.2, 0.4);
        assert!(beads.is_empty());
    }

    #[test]
    fn test_analytic_waves_satisfy_tpms_zero_crossing_across_all_z_octants() {
        let g = GyroidLatticeInfillPass::new(8.0, 0.0);
        let contour = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            signed_area_mm2: 400.0,
        };
        // Sweep a full wavelength in Z including both Case 1 (X-waves), Case 2 (Y-waves),
        // and the exact saddle transitions at kz = pi/4, 3pi/4, 5pi/4, 7pi/4.
        for step_idx in 0..16 {
            let z = (step_idx as f64) * (g.cell_size_mm / 16.0);
            let beads = g.generate_infill_beads_for_contour(&contour, z, 0.2, 0.42);
            assert!(
                !beads.is_empty(),
                "expected continuous gyroid waves at z={z:.3}"
            );
            for bead in &beads {
                assert!(bead.vertices.len() >= 2);
                for (vi, v) in bead.vertices.iter().enumerate() {
                    // Every interior vertex (not a boundary-clipped endpoint) lies directly on f=0.
                    let is_interior = vi > 0 && vi + 1 < bead.vertices.len();
                    if is_interior {
                        let residual = g.evaluate_field(v.x, v.y, z).abs();
                        assert!(
                            residual < 1e-2,
                            "TPMS residual too large at z={z:.3}, ({:.3},{:.3}): {residual}",
                            v.x,
                            v.y
                        );
                    }
                    // Every vertex must stay inside or on the contour boundary [0, 20]^2.
                    assert!(
                        v.x >= -1e-6 && v.x <= 20.0 + 1e-6 && v.y >= -1e-6 && v.y <= 20.0 + 1e-6,
                        "vertex ({:.4},{:.4}) escaped contour bounds at z={z:.3}",
                        v.x,
                        v.y
                    );
                }
            }
        }
    }

    #[test]
    fn test_analytic_waves_are_invariant_to_contour_origin_shift() {
        // Unlike Marching Squares, shifting the contour boundary by a fractional offset
        // must not shift the interior wave coordinates at all.
        let g = GyroidLatticeInfillPass::new(10.0, 0.0);
        let c1 = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            signed_area_mm2: 400.0,
        };
        let c2 = PolygonContour2D {
            vertices: vec![[0.13, 0.27], [19.81, 0.27], [19.81, 19.73], [0.13, 19.73]],
            signed_area_mm2: 380.0,
        };
        let b1 = g.generate_infill_beads_for_contour(&c1, 1.25, 0.2, 0.42);
        let b2 = g.generate_infill_beads_for_contour(&c2, 1.25, 0.2, 0.42);
        assert!(!b1.is_empty() && !b2.is_empty());
        // Every interior vertex of b2 inside [2, 18]^2 must match a vertex in b1 within 1e-9.
        for bead in &b2 {
            for v in &bead.vertices {
                if v.x > 2.0 && v.x < 18.0 && v.y > 2.0 && v.y < 18.0 {
                    let min_d2 = b1
                        .iter()
                        .flat_map(|b| b.vertices.iter())
                        .map(|u| (u.x - v.x).powi(2) + (u.y - v.y).powi(2))
                        .fold(f64::INFINITY, f64::min);
                    assert!(
                        min_d2 < 1e-12,
                        "world-space wave shifted by {:.6}mm when contour bbox shifted!",
                        sqrt_f64(min_d2)
                    );
                }
            }
        }
    }

    #[test]
    fn test_run_pass() {
        let g = GyroidLatticeInfillPass::new_default();
        let mut world = SliceWorld::new();
        let contour = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            signed_area_mm2: 400.0,
        };
        let count = g.run_pass(&mut world, &[contour], 0, 0.0, 0.2, 0.4);
        assert!(count > 0);
    }
}
