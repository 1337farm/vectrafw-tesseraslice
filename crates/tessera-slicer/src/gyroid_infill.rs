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

/// Saddle-transition strategy for Gyroid infill.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GyroidSaddleMode {
    /// Default 1:1 isotropic analytic continuous-wave TPMS gyroid.
    #[default]
    Standard,
    /// Variant A: 1.4x Z-aspect with smooth per-vertex flow/width bulge (1.0x -> 1.6x)
    /// right at each saddle pinch so opposing lobes weld shut with zero crossings.
    PinchFlowBulge,
    /// Variant B1: Planar staggered 2-layer straight-through weave (Branch 0 on L,
    /// Branch 1 on L+1 across each saddle) with zero same-layer crossings.
    StaggeredWeave,
    /// Variant B2: Non-planar 3D Z-weave on transition layer L (Branch 1 arches
    /// +0.5*layer_height in Z over Branch 0 at each saddle crossing via poly_z).
    NonPlanarZWeave,
}

impl GyroidSaddleMode {
    /// Parses an optional `gyroid:<mode>` token from a user intent string.
    pub fn from_intent_str(intent: &str) -> Self {
        let lower = intent.to_ascii_lowercase();
        if lower.contains("gyroid:bulge") || lower.contains("saddle:bulge") {
            Self::PinchFlowBulge
        } else if lower.contains("gyroid:staggered") || lower.contains("saddle:staggered") {
            Self::StaggeredWeave
        } else if lower.contains("gyroid:zweave") || lower.contains("saddle:zweave") {
            Self::NonPlanarZWeave
        } else {
            Self::Standard
        }
    }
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
    /// Saddle-transition strategy (default: `Standard`).
    pub saddle_mode: GyroidSaddleMode,
}

impl GyroidLatticeInfillPass {
    /// Constructs a new Gyroid infill pass with cell wavelength `cell_size_mm` and offset `target_thickness_t`.
    pub const fn new(cell_size_mm: f64, target_thickness_t: f64) -> Self {
        Self {
            cell_size_mm,
            target_thickness_t,
            sample_step_mm: 0.4,
            saddle_mode: GyroidSaddleMode::Standard,
        }
    }

    /// Distance from `(x, y)` to the nearest TPMS saddle point on saddle plane `saddle_n`.
    /// For `saddle_n` even (kz = pi/4, 5pi/4): saddles at `(m*lambda, (j - 0.25)*lambda)`
    /// and `((m + 0.5)*lambda, (j + 0.25)*lambda)`. For `saddle_n` odd (3pi/4, 7pi/4):
    /// the +/-0.25 Y-offsets swap.
    #[inline]
    fn dist_to_nearest_saddle_xy(x: f64, y: f64, lambda: f64, saddle_n: i64) -> f64 {
        let half = 0.5 * lambda;
        let q = 0.25 * lambda;
        let odd_plane = (saddle_n & 1) != 0;
        let ix = floor_f32((x / half) as f32) as i64;
        let mut best_d2 = f64::MAX;
        for di in 0..=1 {
            let hx = ix + di;
            let sx = (hx as f64) * half;
            let y_shift = if ((hx & 1) != 0) ^ odd_plane { q } else { -q };
            let iy = floor_f32(((y - y_shift) / lambda) as f32) as i64;
            for dj in 0..=1 {
                let sy = ((iy + dj) as f64) * lambda + y_shift;
                let dx = x - sx;
                let dy = y - sy;
                let d2 = dx * dx + dy * dy;
                if d2 < best_d2 {
                    best_d2 = d2;
                }
            }
        }
        sqrt_f64(best_d2)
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

        // Determine effective Z, straight-through saddle weave flags, and pinch bulge weight.
        let z_aspect = match self.saddle_mode {
            GyroidSaddleMode::Standard => 1.0,
            GyroidSaddleMode::PinchFlowBulge
            | GyroidSaddleMode::StaggeredWeave
            | GyroidSaddleMode::NonPlanarZWeave => 1.4,
        };
        let z_eff = z_mm / z_aspect;
        let quarter = 0.25 * lambda;
        let saddle_n = floor_f32((z_eff / quarter) as f32) as i64;
        let z_saddle = (saddle_n as f64 + 0.5) * quarter;
        let dz_eff = (layer_height_mm / z_aspect).max(1e-4);
        let z_delta = z_eff - z_saddle;

        let mut z_eval = z_eff;
        let mut swap_at_saddle = false;
        let mut only_branch: Option<u8> = None;
        let mut zweave_branch1_arch = false;
        let mut bulge_z_weight = 0.0f64;

        match self.saddle_mode {
            GyroidSaddleMode::Standard => {}
            GyroidSaddleMode::PinchFlowBulge => {
                // Smooth quadratic Z-envelope peaking on layers adjacent to the saddle plane
                let z_win = 1.15 * dz_eff;
                let u = (z_delta.abs() / z_win).min(1.0);
                bulge_z_weight = (1.0 - u) * (1.0 - u);
            }
            GyroidSaddleMode::StaggeredWeave => {
                // Two consecutive transition layers straddling z_saddle:
                // L (just before/at saddle) = Branch 0 straight-through (\)
                // L+1 (just after saddle)   = Branch 1 straight-through (/)
                if z_delta > -dz_eff && z_delta <= 0.0 {
                    z_eval = z_saddle;
                    swap_at_saddle = true;
                    only_branch = Some(0);
                } else if z_delta > 0.0 && z_delta <= dz_eff {
                    z_eval = z_saddle;
                    swap_at_saddle = true;
                    only_branch = Some(1);
                }
            }
            GyroidSaddleMode::NonPlanarZWeave => {
                // Single transition layer closest to z_saddle: both straight-through
                // branches print, with Branch 1 smoothly arching +0.5*h over Branch 0.
                if z_delta.abs() <= 0.5 * dz_eff {
                    z_eval = z_saddle;
                    swap_at_saddle = true;
                    zweave_branch1_arch = true;
                }
            }
        }

        let kz = (k * z_eval) as f32;
        let cz = cos_f32(kz) as f64;
        let sz = sin_f32(kz) as f64;

        // Track `(branch_id, clipped_polyline)` so Branch 1 can apply non-planar Z-weave arch.
        let mut polylines: Vec<(u8, Vec<[f64; 2]>)> = Vec::new();
        let mut wave_buf: Vec<[f64; 2]> = Vec::new();

        if swap_at_saddle || cz.abs() >= sz.abs() {
            // Case 1: X-running continuous waves y(x) (or straight-through saddle weave).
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

            let m_min = floor_f32((min_y / lambda) as f32) as i64 - 2;
            let m_max = ceil_f64(max_y / lambda) as i64 + 2;

            for m in m_min..=m_max {
                let y_period_offset = (m as f64) * lambda;
                for branch in 0..2u8 {
                    if let Some(req) = only_branch {
                        if branch != req {
                            continue;
                        }
                    }
                    wave_buf.clear();
                    let mut flush_wave = |buf: &mut Vec<[f64; 2]>| {
                        if buf.len() >= 2 {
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
                                for clipped in clip_polyline_to_contour(buf, contour) {
                                    polylines.push((branch, clipped));
                                }
                            }
                        }
                        buf.clear();
                    };

                    for i in 0..n_samples {
                        if let Some((alpha, phi)) = alpha_vals[i] {
                            let eff_branch = if swap_at_saddle {
                                let half_idx = floor_f32((x_vals[i] / (0.5 * lambda)) as f32) as i64;
                                branch ^ ((half_idx & 1) as u8)
                            } else {
                                branch
                            };
                            let ky = if eff_branch == 0 {
                                alpha - phi
                            } else {
                                core::f64::consts::PI - alpha - phi
                            };
                            let mut y = ky * inv_k + y_period_offset;
                            if swap_at_saddle {
                                if let Some(&prev) = wave_buf.last() {
                                    while y - prev[1] > 0.5 * lambda {
                                        y -= lambda;
                                    }
                                    while y - prev[1] < -0.5 * lambda {
                                        y += lambda;
                                    }
                                }
                            }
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
                                for clipped in clip_polyline_to_contour(buf, contour) {
                                    polylines.push((branch, clipped));
                                }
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
        let bulge_radius = 0.22 * lambda;
        let arch_radius = 0.30 * lambda;
        polylines
            .into_iter()
            .map(|(branch, pts)| {
                let vertices = pts
                    .into_iter()
                    .map(|p| {
                        let mut v_width = width_mm;
                        let mut v_z = z_mm;
                        if bulge_z_weight > 0.01 {
                            let d = Self::dist_to_nearest_saddle_xy(p[0], p[1], lambda, saddle_n);
                            if d < bulge_radius {
                                let w_xy = 1.0 - d / bulge_radius;
                                let boost = 0.60 * bulge_z_weight * w_xy * w_xy;
                                v_width = width_mm * (1.0 + boost);
                            }
                        }
                        if zweave_branch1_arch && branch == 1 {
                            let d = Self::dist_to_nearest_saddle_xy(p[0], p[1], lambda, saddle_n);
                            if d < arch_radius {
                                // Smooth raised-cosine overpass arch: full +1.0*layer_height_mm
                                // clearance across the crossing crown so Branch 1's bottom sits
                                // cleanly atop Branch 0's top surface (gentle ~9 deg ramp).
                                let phase = (core::f64::consts::PI * d / arch_radius) as f32;
                                let arch = 0.5 * (1.0 + cos_f32(phase) as f64);
                                v_z = z_mm + layer_height_mm * arch;
                            }
                        }
                        BeadVertex {
                            x: p[0],
                            y: p[1],
                            z: v_z,
                            width_mm: v_width,
                            height_mm: layer_height_mm,
                        }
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
    fn test_saddle_modes_bulge_staggered_and_zweave() {
        let contour = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [15.0, 0.0], [15.0, 15.0], [0.0, 15.0]],
            signed_area_mm2: 225.0,
        };
        let lambda = 5.0;
        let h = 0.228;
        let base_w = 0.50;
        // Saddle 0 at z_eff = 0.625 => z_mm = 0.625 * 1.4 = 0.875mm
        let z_saddle_mm = 0.625 * 1.4;

        // 1. PinchFlowBulge: must boost width_mm significantly above base_w near saddles
        let mut g_bulge = GyroidLatticeInfillPass::new(lambda, 0.0);
        g_bulge.saddle_mode = GyroidSaddleMode::PinchFlowBulge;
        let beads_bulge = g_bulge.generate_infill_beads_for_contour(&contour, z_saddle_mm, h, base_w);
        assert!(!beads_bulge.is_empty());
        let max_w = beads_bulge
            .iter()
            .flat_map(|b| b.vertices.iter())
            .map(|v| v.width_mm)
            .fold(0.0f64, f64::max);
        assert!(
            max_w > base_w * 1.25,
            "PinchFlowBulge should visibly widen bead at saddle, got max_w={max_w:.3}"
        );

        // 2. StaggeredWeave: L (just before saddle) and L+1 (just after) each emit non-empty straight-through waves
        let mut g_stag = GyroidLatticeInfillPass::new(lambda, 0.0);
        g_stag.saddle_mode = GyroidSaddleMode::StaggeredWeave;
        let b_l0 = g_stag.generate_infill_beads_for_contour(&contour, z_saddle_mm - 0.10, h, base_w);
        let b_l1 = g_stag.generate_infill_beads_for_contour(&contour, z_saddle_mm + 0.10, h, base_w);
        assert!(!b_l0.is_empty() && !b_l1.is_empty());

        // 3. NonPlanarZWeave: Branch 1 must arch upward in Z by > 0.25*h over saddle crossings
        let mut g_zw = GyroidLatticeInfillPass::new(lambda, 0.0);
        g_zw.saddle_mode = GyroidSaddleMode::NonPlanarZWeave;
        let b_zw = g_zw.generate_infill_beads_for_contour(&contour, z_saddle_mm, h, base_w);
        assert!(!b_zw.is_empty());
        let max_z = b_zw
            .iter()
            .flat_map(|b| b.vertices.iter())
            .map(|v| v.z)
            .fold(f64::MIN, f64::max);
        assert!(
            max_z > z_saddle_mm + 0.85 * h,
            "NonPlanarZWeave should arch Branch 1 by ~1.0*h over crossings, got max_z={max_z:.4} vs z={z_saddle_mm:.4}"
        );

        // 4. Intent token parsing
        assert_eq!(GyroidSaddleMode::from_intent_str("structural"), GyroidSaddleMode::Standard);
        assert_eq!(GyroidSaddleMode::from_intent_str("structural, gyroid:bulge"), GyroidSaddleMode::PinchFlowBulge);
        assert_eq!(GyroidSaddleMode::from_intent_str("gyroid:staggered"), GyroidSaddleMode::StaggeredWeave);
        assert_eq!(GyroidSaddleMode::from_intent_str("gyroid:zweave"), GyroidSaddleMode::NonPlanarZWeave);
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
