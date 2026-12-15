//! Sacrificial Overhang Support Generation Engine (`overhang_support.rs`).
//!
//! Detects cantilever overhangs where the surface normal points downward past the
//! critical gravity-droop threshold:
//! $$n_z < -0.669 \iff \theta_{\text{overhang}} > 48^\circ\text{ from vertical}$$
//! When user intent allows supports (`intent.support_free < 0.80`), spawns sacrificial
//! column loops tagged `"Support::OverhangPillar"` in `SliceWorld` on layers beneath the overhang.

extern crate alloc;
use crate::ecs_world::{
    BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld, VariableWidthBead,
};
use crate::ingest_vault::{
    QuantizedTriangleMicron, StlTriangle, Z_SLAB_BIN_MICRONS, Z_SLAB_BUCKET_COUNT,
};
use crate::intent_solver::IntentVector;
use crate::mesh_slicer::ClosedContour;
use crate::zwave_safety::{is_zwave_overhang, HORIZON_CELLS};
use alloc::vec;
use alloc::vec::Vec;
use vectra_core::math::{cos_f32, sin_f32, sqrt_f32};

/// Default critical overhang downward normal threshold: $\cos(180^\circ - 132^\circ) \approx -0.6691$
/// (equivalent to $> 48^\circ$ from vertical, or $< 42^\circ$ from horizontal).
pub const CRITICAL_OVERHANG_NZ_THRESHOLD: f32 = -0.669;

/// One spatially continuous Z-Wave overhang observation (TODO_MASTER_750 [126]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZWaveOverhang {
    pub layer_index: u32,
    /// Gatekeeper-resolution 1 mm XY cell containing the persistent feature.
    pub cell_xy: [usize; 2],
    pub previous_nz: f32,
    pub current_nz: f32,
}

/// Tracks downward-face continuity by XY feature cell across consecutive layers.
///
/// Candidate triangle slices have no stable array indices between layers, but
/// their centroid cells are spatially stable. For each cell, retaining the
/// minimum (most downward) active normal makes the classification conservative:
/// one severe face is enough to mark the cell. A wave is emitted exactly when
/// the same cell is active on adjacent layer indices and both retained normals
/// satisfy [`is_zwave_overhang`]. Empty or skipped layers break continuity.
pub struct ZWaveOverhangDetector {
    previous_layer_index: Option<u32>,
    previous_normals: Vec<([usize; 2], f32)>,
    scratch_normals: Vec<([usize; 2], f32)>,
    /// CLAIM-1138 sweep-line cursor state (exact, see `observe_layer`):
    /// every caller hands the FULL mesh for observation (the vault window
    /// subslice stays on the `triangles` param for planning and the legacy
    /// support fallback), so the fingerprint below is stable across layers:
    /// intersecting candidates are maintained incrementally instead of
    /// re-scanning all `T` triangles per layer (O(T·L) -> O(T + hits)).
    /// `sweep_job` fingerprints the slice (`(ptr, len)`); any change starts a
    /// new job (cursor reset + full bucket-order re-verification).
    /// Ordering accepted is vault-bucket non-decreasing (see `z_bin`): fully
    /// z_min-sorted input qualifies, as does raw vault output (stably
    /// scattered by 200 µm z_min bin, unsorted within a bin).
    sweep_job: Option<(usize, usize)>,
    /// Consumed prefix length of the bucket-ordered input.
    sweep_cursor: usize,
    /// True once the whole input verified bucket-index non-decreasing.
    sweep_armed: bool,
    /// Last cut plane (monotonic guard: a backward jump restarts the cursor).
    sweep_last_z_um: u32,
    /// Indices (into the job slice) with `z_max >= sweep_last_z_um`.
    sweep_active: Vec<usize>,
}

impl ZWaveOverhangDetector {
    pub fn new() -> Self {
        Self {
            previous_layer_index: None,
            previous_normals: Vec::new(),
            scratch_normals: Vec::new(),
            sweep_job: None,
            sweep_cursor: 0,
            sweep_armed: false,
            sweep_last_z_um: 0,
            sweep_active: Vec::new(),
        }
    }

    /// Resets the sweep cursor for a new job or a backward cut-plane jump.
    /// Bucket-order verdict is kept by the caller (see `observe_layer`).
    fn reset_sweep(&mut self) {
        self.sweep_cursor = 0;
        self.sweep_last_z_um = 0;
        self.sweep_active.clear();
    }

    /// Vault-bucket index of a z height: the sweep's ordering key. Matches
    /// `pass2_radix_scatter_and_vault`'s scatter bins exactly (200 µm bins
    /// clamped to the top bin), so raw vault output verifies bucket
    /// non-decreasing by construction — as does any fully z_min-sorted
    /// input, which the sweep therefore also accepts.
    #[inline]
    fn z_bin(z_um: u32) -> u32 {
        (z_um / Z_SLAB_BIN_MICRONS).min(Z_SLAB_BUCKET_COUNT as u32 - 1)
    }
    /// Observes all triangles intersecting `z_mm` and returns detections in
    /// deterministic XY-cell order. `z_mm` is the actual allocation's cut
    /// plane, so fixed and adaptive layer schedules use the same derivation.
    pub fn observe_layer(
        &mut self,
        layer_index: u32,
        z_mm: f64,
        triangles: &[QuantizedTriangleMicron],
    ) -> Vec<ZWaveOverhang> {
        self.scratch_normals.clear();
        if z_mm.is_finite() && z_mm >= 0.0 {
            let z_um = (z_mm * 1000.0) as u32;
            // CLAIM-1138 Stage A (exact): sweep-line candidate maintenance at
            // vault-bucket granularity.
            // Derivation: observation input is EITHER fully z_min sorted
            // (streaming pipeline, tests) OR vault-bucket partitioned
            // (`pass2_radix_scatter_and_vault` stably scatters by 200 µm
            // z_min bin: bins non-decreasing, file order within a bin).
            // Either way the bin sequence is non-decreasing, so
            // `{i : bin(zmin_i) <= bin(z)}` is a *prefix* `[0, cursor)` and
            // the intersecting set is
            // `prefix retain (zmax >= z) accumulate (zmin <= z)`:
            // the prefix covers `{zmin <= z}` and the per-triangle zmin
            // filter restores exact membership — identical to the full scan
            // below, hence bit-identical `scratch_normals` and `waves`
            // (sorted min-reduction and two-pointer merge are both
            // order-independent). Admitted-but-not-yet-started triangles
            // (same bin, zmin > z) ride in `active` while `zmax >= z` and
            // are accumulated once the plane reaches them — never missed,
            // never double-fed. Bucket order is verified over the WHOLE
            // input once per job (a hidden disordered tail past the cursor
            // would otherwise be missed on early layers); any new slice
            // fingerprint, empty input, or backward `z_um` jump restarts the
            // cursor. All other orderings fall back to the legacy full
            // scan, which is correct by construction.
            let z_bin = Self::z_bin(z_um);
            let sweep = if triangles.is_empty() {
                self.reset_sweep();
                self.sweep_job = None;
                self.sweep_armed = false;
                false
            } else {
                let fp = (triangles.as_ptr() as usize, triangles.len());
                if self.sweep_job != Some(fp) {
                    self.reset_sweep();
                    self.sweep_job = Some(fp);
                    self.sweep_armed = triangles
                        .windows(2)
                        .all(|w| Self::z_bin(w[0].z_min_um()) <= Self::z_bin(w[1].z_min_um()));
                } else if z_um < self.sweep_last_z_um {
                    self.reset_sweep();
                }
                self.sweep_last_z_um = z_um;
                if self.sweep_armed {
                    while self.sweep_cursor < triangles.len() {
                        if Self::z_bin(triangles[self.sweep_cursor].z_min_um()) > z_bin {
                            break;
                        }
                        if triangles[self.sweep_cursor].z_max_um() >= z_um {
                            self.sweep_active.push(self.sweep_cursor);
                        }
                        self.sweep_cursor += 1;
                    }
                }
                self.sweep_armed
            };
            if sweep {
                let mut active = core::mem::take(&mut self.sweep_active);
                active.retain(|&i| triangles[i].z_max_um() >= z_um);
                for &i in &active {
                    // Bucket admission overshoots exact zmin: same-bin
                    // not-yet-started triangles are admitted early and ride
                    // here until the plane reaches them.
                    if triangles[i].z_min_um() <= z_um {
                        Self::accumulate_triangle_normal(&triangles[i], &mut self.scratch_normals);
                    }
                }
                self.sweep_active = active;
            } else {
                for tri in triangles {
                    if tri.z_min_um() > z_um || tri.z_max_um() < z_um {
                        continue;
                    }
                    Self::accumulate_triangle_normal(tri, &mut self.scratch_normals);
                }
            }
        }

        // Sort by cell_xy and fold minimum nz per unique cell in-place.
        self.scratch_normals.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let mut w = 0usize;
        for r in 0..self.scratch_normals.len() {
            let (cell, nz) = self.scratch_normals[r];
            if w > 0 && self.scratch_normals[w - 1].0 == cell {
                self.scratch_normals[w - 1].1 = self.scratch_normals[w - 1].1.min(nz);
            } else {
                self.scratch_normals[w] = (cell, nz);
                w += 1;
            }
        }
        self.scratch_normals.truncate(w);

        let consecutive =
            self.previous_layer_index.and_then(|p| p.checked_add(1)) == Some(layer_index);
        let mut waves = Vec::new();
        if consecutive {
            // O(K) two-pointer merge over sorted cell_xy slices.
            let mut pi = 0usize;
            let mut ci = 0usize;
            while pi < self.previous_normals.len() && ci < self.scratch_normals.len() {
                let (p_cell, previous_nz) = self.previous_normals[pi];
                let (c_cell, current_nz) = self.scratch_normals[ci];
                match p_cell.cmp(&c_cell) {
                    core::cmp::Ordering::Less => pi += 1,
                    core::cmp::Ordering::Greater => ci += 1,
                    core::cmp::Ordering::Equal => {
                        if is_zwave_overhang(previous_nz, current_nz) {
                            waves.push(ZWaveOverhang {
                                layer_index,
                                cell_xy: c_cell,
                                previous_nz,
                                current_nz,
                            });
                        }
                        pi += 1;
                        ci += 1;
                    }
                }
            }
        }
        self.previous_layer_index = Some(layer_index);
        core::mem::swap(&mut self.previous_normals, &mut self.scratch_normals);
        waves
    }

    /// Appends one intersecting triangle's `(cell, nz)` sample into the
    /// per-layer scratch vector (sorted and min-folded in `observe_layer`).
    /// Extracted verbatim from `observe_layer` (CLAIM-1138: shared by the
    /// sweep-line fast path and the full-scan fallback so both compute
    /// bit-identical maps).
    fn accumulate_triangle_normal(
        tri: &QuantizedTriangleMicron,
        current_normals: &mut Vec<([usize; 2], f32)>,
    ) {
        let point = |v: [u16; 3]| {
            [
                v[0] as f32 * 0.004,
                v[1] as f32 * 0.004,
                v[2] as f32 * 0.004,
            ]
        };
        let p0 = point(tri.v0);
        let p1 = point(tri.v1);
        let p2 = point(tri.v2);
        let nz = OverhangSupportPass::compute_triangle_normal_nz(p0, p1, p2);
        let cx = (p0[0] + p1[0] + p2[0]) / 3.0;
        let cy = (p0[1] + p1[1] + p2[1]) / 3.0;
        let cell = [
            (cx as usize).min(HORIZON_CELLS - 1),
            (cy as usize).min(HORIZON_CELLS - 1),
        ];
        current_normals.push((cell, nz));
    }
}

impl Default for ZWaveOverhangDetector {
    fn default() -> Self {
        Self::new()
    }
}

/// Floor without `std`/`libm`: truncation rounds toward zero, so subtract one
/// for negative non-integers.
#[inline]
fn floor_to_isize(x: f64) -> isize {
    let trunc = x as isize;
    if x < 0.0 && x != trunc as f64 {
        trunc.saturating_sub(1)
    } else {
        trunc
    }
}

/// Evaluates a single triangle's vertical line crossing at `(x_mm, y_mm)` and
/// pushes `z` into `zs` when it intersects (shared verbatim by both
/// `vertical_surface_crossings_z` and `TriangleXyGrid::query_crossings_into`).
#[inline(always)]
fn push_triangle_crossing_z(
    tri: &QuantizedTriangleMicron,
    x_mm: f64,
    y_mm: f64,
    zs: &mut Vec<f64>,
) {
    if !x_mm.is_finite() || !y_mm.is_finite() {
        return;
    }
    let p0 = [
        tri.v0[0] as f64 * 0.004,
        tri.v0[1] as f64 * 0.004,
        tri.v0[2] as f64 * 0.004,
    ];
    let p1 = [
        tri.v1[0] as f64 * 0.004,
        tri.v1[1] as f64 * 0.004,
        tri.v1[2] as f64 * 0.004,
    ];
    let p2 = [
        tri.v2[0] as f64 * 0.004,
        tri.v2[1] as f64 * 0.004,
        tri.v2[2] as f64 * 0.004,
    ];
    let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    let nx = e1[1] * e2[2] - e1[2] * e2[1];
    let ny = e1[2] * e2[0] - e1[0] * e2[2];
    let nz = e1[0] * e2[1] - e1[1] * e2[0];
    if nz.abs() < 1e-9 {
        return;
    }
    let d0 = (p1[0] - p0[0]) * (y_mm - p0[1]) - (p1[1] - p0[1]) * (x_mm - p0[0]);
    let d1 = (p2[0] - p1[0]) * (y_mm - p1[1]) - (p2[1] - p1[1]) * (x_mm - p1[0]);
    let d2 = (p0[0] - p2[0]) * (y_mm - p2[1]) - (p0[1] - p2[1]) * (x_mm - p2[0]);
    let has_neg = d0 < 0.0 || d1 < 0.0 || d2 < 0.0;
    let has_pos = d0 > 0.0 || d1 > 0.0 || d2 > 0.0;
    if has_neg && has_pos {
        return;
    }
    let z = p0[2] - (nx * (x_mm - p0[0]) + ny * (y_mm - p0[1])) / nz;
    zs.push(z);
}

/// CSR XY-AABB spatial grid for vertical ray queries (`OverhangSupportPass::run_pass`).
///
/// Every non-vertical triangle (`|n_z| >= 1e-9`) is registered across its full
/// `[min_x..=max_x, min_y..=max_y]` XY AABB (never centroid-only), padded by
/// `1e-6` mm for FP boundary safety, with adaptive cell sizing and an
/// `oversized` fallback slice for triangles spanning more than
/// `MAX_CELLS_PER_TRI` cells. Produces `crossings` bit-identical to
/// [`OverhangSupportPass::vertical_surface_crossings_z`].
struct TriangleXyGrid {
    min_x: f64,
    min_y: f64,
    cell_w: f64,
    cell_h: f64,
    nx: usize,
    ny: usize,
    cell_off: Vec<u32>,
    cell_idx: Vec<u32>,
    oversized: Vec<u32>,
}

impl TriangleXyGrid {
    fn build(triangles: &[QuantizedTriangleMicron]) -> Self {
        const MAX_DIM: usize = 128;
        const MAX_CELLS_PER_TRI: usize = 64;
        const EPS: f64 = 1e-6;

        let mut aabbs: Vec<(u32, f64, f64, f64, f64)> = Vec::new();
        let (mut min_x, mut max_x) = (f64::MAX, f64::MIN);
        let (mut min_y, mut max_y) = (f64::MAX, f64::MIN);
        let (mut sum_dx, mut sum_dy) = (0.0f64, 0.0f64);

        for (idx, tri) in triangles.iter().enumerate() {
            let p0 = [
                tri.v0[0] as f64 * 0.004,
                tri.v0[1] as f64 * 0.004,
                tri.v0[2] as f64 * 0.004,
            ];
            let p1 = [
                tri.v1[0] as f64 * 0.004,
                tri.v1[1] as f64 * 0.004,
                tri.v1[2] as f64 * 0.004,
            ];
            let p2 = [
                tri.v2[0] as f64 * 0.004,
                tri.v2[1] as f64 * 0.004,
                tri.v2[2] as f64 * 0.004,
            ];
            let e1 = [p1[0] - p0[0], p1[1] - p0[1]];
            let e2 = [p2[0] - p0[0], p2[1] - p0[1]];
            let nz = e1[0] * e2[1] - e1[1] * e2[0];
            if nz.abs() < 1e-9 {
                continue;
            }
            let tx0 = p0[0].min(p1[0]).min(p2[0]);
            let tx1 = p0[0].max(p1[0]).max(p2[0]);
            let ty0 = p0[1].min(p1[1]).min(p2[1]);
            let ty1 = p0[1].max(p1[1]).max(p2[1]);
            min_x = min_x.min(tx0);
            max_x = max_x.max(tx1);
            min_y = min_y.min(ty0);
            max_y = max_y.max(ty1);
            sum_dx += tx1 - tx0;
            sum_dy += ty1 - ty0;
            aabbs.push((idx as u32, tx0, tx1, ty0, ty1));
        }

        if aabbs.is_empty() {
            return Self {
                min_x: 0.0,
                min_y: 0.0,
                cell_w: 1.0,
                cell_h: 1.0,
                nx: 0,
                ny: 0,
                cell_off: Vec::new(),
                cell_idx: Vec::new(),
                oversized: Vec::new(),
            };
        }

        let span_x = (max_x - min_x).max(1e-6);
        let span_y = (max_y - min_y).max(1e-6);
        let k = aabbs.len() as f64;
        let avg_dx = (sum_dx / k).max(1e-3);
        let avg_dy = (sum_dy / k).max(1e-3);
        let cell_w = (span_x / (MAX_DIM as f64)).max(avg_dx * 2.0).max(1e-3);
        let cell_h = (span_y / (MAX_DIM as f64)).max(avg_dy * 2.0).max(1e-3);
        let nx = ((span_x / cell_w) as usize + 1).clamp(1, MAX_DIM);
        let ny = ((span_y / cell_h) as usize + 1).clamp(1, MAX_DIM);

        let mut counts = alloc::vec![0u32; nx * ny];
        let mut spans: Vec<(u32, usize, usize, usize, usize)> = Vec::with_capacity(aabbs.len());
        let mut oversized: Vec<u32> = Vec::new();

        for &(tri_idx, tx0, tx1, ty0, ty1) in &aabbs {
            let ix0 = floor_to_isize((tx0 - EPS - min_x) / cell_w).clamp(0, nx as isize - 1) as usize;
            let ix1 = floor_to_isize((tx1 + EPS - min_x) / cell_w).clamp(0, nx as isize - 1) as usize;
            let iy0 = floor_to_isize((ty0 - EPS - min_y) / cell_h).clamp(0, ny as isize - 1) as usize;
            let iy1 = floor_to_isize((ty1 + EPS - min_y) / cell_h).clamp(0, ny as isize - 1) as usize;
            let n_cells = (ix1 - ix0 + 1) * (iy1 - iy0 + 1);
            if n_cells > MAX_CELLS_PER_TRI {
                oversized.push(tri_idx);
            } else {
                spans.push((tri_idx, ix0, ix1, iy0, iy1));
                for iy in iy0..=iy1 {
                    let row = iy * nx;
                    for ix in ix0..=ix1 {
                        counts[row + ix] += 1;
                    }
                }
            }
        }

        let mut cell_off = Vec::with_capacity(nx * ny + 1);
        let mut acc = 0u32;
        cell_off.push(0);
        for &c in &counts {
            acc += c;
            cell_off.push(acc);
        }
        let mut cell_idx = alloc::vec![0u32; acc as usize];
        let mut cursor = cell_off.clone();
        for &(tri_idx, ix0, ix1, iy0, iy1) in &spans {
            for iy in iy0..=iy1 {
                let row = iy * nx;
                for ix in ix0..=ix1 {
                    let cell = row + ix;
                    let at = cursor[cell] as usize;
                    cell_idx[at] = tri_idx;
                    cursor[cell] += 1;
                }
            }
        }

        Self {
            min_x,
            min_y,
            cell_w,
            cell_h,
            nx,
            ny,
            cell_off,
            cell_idx,
            oversized,
        }
    }

    fn query_crossings_into(
        &self,
        triangles: &[QuantizedTriangleMicron],
        x_mm: f64,
        y_mm: f64,
        zs: &mut Vec<f64>,
    ) {
        zs.clear();
        if self.nx == 0 || self.ny == 0 || !x_mm.is_finite() || !y_mm.is_finite() {
            return;
        }
        let ix = floor_to_isize((x_mm - self.min_x) / self.cell_w)
            .clamp(0, self.nx as isize - 1) as usize;
        let iy = floor_to_isize((y_mm - self.min_y) / self.cell_h)
            .clamp(0, self.ny as isize - 1) as usize;
        let cell = iy * self.nx + ix;
        for &tri_idx in &self.cell_idx[self.cell_off[cell] as usize..self.cell_off[cell + 1] as usize]
        {
            push_triangle_crossing_z(&triangles[tri_idx as usize], x_mm, y_mm, zs);
        }
        for &tri_idx in &self.oversized {
            push_triangle_crossing_z(&triangles[tri_idx as usize], x_mm, y_mm, zs);
        }
        zs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
    }
}

/// Overhang Support Slicing Pass.
#[derive(Clone, Copy, Debug)]
pub struct OverhangSupportPass {
    /// Critical downward $Z$ component of unit normal triggering support generation (default: `-0.669`).
    pub critical_nz_threshold: f32,
    /// Support pillar column footprint radius in millimeters (default: `2.0\text{ mm}`).
    pub pillar_radius_mm: f64,
    /// Extrusion bead width for support column loops (default: `0.45\text{ mm}`).
    pub pillar_bead_width_mm: f64,
}

impl OverhangSupportPass {
    pub const fn new(critical_nz_threshold: f32) -> Self {
        Self {
            critical_nz_threshold,
            pillar_radius_mm: 2.0,
            pillar_bead_width_mm: 0.45,
        }
    }

    pub const fn new_default() -> Self {
        Self::new(CRITICAL_OVERHANG_NZ_THRESHOLD)
    }

    /// Highest layer index that receives a support pillar for an overhang whose
    /// lowest point sits at `z_min_mm`: `floor(z_min / h) - 1`, saturating at 0.
    ///
    /// Public seam for the Lean↔Rust contract bridge (`lean_contract_bridge.rs`):
    /// the Lean model `SlicerSupports.supportMaxLayer` must reproduce this value
    /// exactly. `run_pass` iterates `0..support_max_layer(..)` with pillar z-level
    /// `(l + 1) * layer_height_mm`, so pillars occupy z-levels `{h, .., (N-1)·h}` —
    /// every layer strictly below the overhang.
    #[inline]
    pub fn support_max_layer(z_min_mm: f64, layer_height_mm: f64) -> u32 {
        ((z_min_mm / layer_height_mm) as u32).saturating_sub(1)
    }

    /// Sorted z-values (mm) of the mesh-surface crossings of the vertical line
    /// at `(x_mm, y_mm)` — the LEAN `isSolid` column oracle for the
    /// `pillarPlacementOK` collision gate (CLAIM-294). Near-vertical triangles
    /// (`|n_z| < 1e-9`, zero-area projection) are skipped; 2-D containment is
    /// the edge-inclusive barycentric sign test.
    pub fn vertical_surface_crossings_z(
        triangles: &[QuantizedTriangleMicron],
        x_mm: f64,
        y_mm: f64,
    ) -> alloc::vec::Vec<f64> {
        let mut zs = alloc::vec::Vec::new();
        for tri in triangles {
            push_triangle_crossing_z(tri, x_mm, y_mm, &mut zs);
        }
        zs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
        zs
    }

    /// Even-odd solidity at `z_mm` given the sorted crossing column from
    /// [`Self::vertical_surface_crossings_z`]: the model is solid at
    /// `(x, y, z)` iff a `+z` ray crosses the surface an odd number of times
    /// strictly above `z + 1e-9` (boundary z counts as air — the half-open
    /// slab convention the LEAN slab pins use).
    pub fn model_solid_at_z(crossings_sorted: &[f64], z_mm: f64) -> bool {
        let at_or_below = crossings_sorted.partition_point(|&zc| zc <= z_mm + 1e-9);
        (crossings_sorted.len() - at_or_below) % 2 == 1
    }

    /// Computes the normalized $Z$ component of the face normal vector for triangle $(p_0, p_1, p_2)$.
    #[inline(always)]
    pub fn compute_triangle_normal_nz(p0: [f32; 3], p1: [f32; 3], p2: [f32; 3]) -> f32 {
        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];

        let nx = e1[1] * e2[2] - e1[2] * e2[1];
        let ny = e1[2] * e2[0] - e1[0] * e2[2];
        let nz = e1[0] * e2[1] - e1[1] * e2[0];

        let len = sqrt_f32(nx * nx + ny * ny + nz * nz);
        if len > 1e-6 {
            nz / len
        } else {
            0.0
        }
    }

    /// Returns `true` if triangle $(p_0, p_1, p_2)$ exceeds the critical downward overhang threshold.
    #[inline(always)]
    pub fn is_overhang(&self, p0: [f32; 3], p1: [f32; 3], p2: [f32; 3]) -> bool {
        Self::compute_triangle_normal_nz(p0, p1, p2) < self.critical_nz_threshold
    }

    /// Returns `true` if `tri` exceeds the critical downward overhang threshold.
    #[inline(always)]
    pub fn is_quantized_triangle_overhang(&self, tri: &QuantizedTriangleMicron) -> bool {
        let p0 = [
            tri.v0[0] as f32 * 0.004,
            tri.v0[1] as f32 * 0.004,
            tri.v0[2] as f32 * 0.004,
        ];
        let p1 = [
            tri.v1[0] as f32 * 0.004,
            tri.v1[1] as f32 * 0.004,
            tri.v1[2] as f32 * 0.004,
        ];
        let p2 = [
            tri.v2[0] as f32 * 0.004,
            tri.v2[1] as f32 * 0.004,
            tri.v2[2] as f32 * 0.004,
        ];
        self.is_overhang(p0, p1, p2)
    }

    /// Evaluates `triangles` against the critical overhang angle and, if `intent.support_free < 0.80`,
    /// spawns sacrificial closed pillar loops (`"Support::OverhangPillar"`) into `world` for all
    /// layers beneath each overhang.
    pub fn run_pass(
        &self,
        world: &mut SliceWorld,
        triangles: &[QuantizedTriangleMicron],
        intent: IntentVector,
        layer_height_mm: f64,
    ) -> usize {
        // Bypass support generation when user explicitly demands high support-free ratio
        if intent.support_free >= 0.80 {
            return 0;
        }
        // SECURITY (SLC-04): layer_height_mm <= 0 makes z_min/layer_height
        // inf, `as u32` saturates to u32::MAX and the loop below would spawn
        // ~4e9 beads (hang/OOM). Hoist before grid construction.
        if !layer_height_mm.is_finite() || layer_height_mm <= 0.0 || triangles.is_empty() {
            return 0;
        }
        let has_active_overhang = triangles.iter().any(|tri| {
            self.is_quantized_triangle_overhang(tri)
                && Self::support_max_layer((tri.z_min_um() as f64) * 0.001, layer_height_mm) > 0
        });
        if !has_active_overhang {
            return 0;
        }

        let grid = TriangleXyGrid::build(triangles);
        let mut crossings: Vec<f64> = Vec::new();
        let mut spawned = 0usize;
        let r = self.pillar_radius_mm;

        for tri in triangles {
            if !self.is_quantized_triangle_overhang(tri) {
                continue;
            }

            let p0 = [
                tri.v0[0] as f64 * 0.004,
                tri.v0[1] as f64 * 0.004,
                tri.v0[2] as f64 * 0.004,
            ];
            let p1 = [
                tri.v1[0] as f64 * 0.004,
                tri.v1[1] as f64 * 0.004,
                tri.v1[2] as f64 * 0.004,
            ];
            let p2 = [
                tri.v2[0] as f64 * 0.004,
                tri.v2[1] as f64 * 0.004,
                tri.v2[2] as f64 * 0.004,
            ];

            let cx = (p0[0] + p1[0] + p2[0]) / 3.0;
            let cy = (p0[1] + p1[1] + p2[1]) / 3.0;
            let z_min_mm = (tri.z_min_um() as f64) * 0.001;

            let max_layer = Self::support_max_layer(z_min_mm, layer_height_mm);
            if max_layer == 0 {
                continue;
            }

            // LEAN (SlicerSupports.pillarPlacementOK, CLAIM-294): a pillar may
            // occupy a layer only if its z-span start is not inside solid
            // material. Column solidity at the pillar's own (cx, cy) via the
            // XY-indexed even-odd vertical ray cast (bit-identical to
            // `vertical_surface_crossings_z`), reusing `crossings`.
            grid.query_crossings_into(triangles, cx, cy, &mut crossings);

            for l in 0..max_layer {
                let z_layer = (l as f64 + 1.0) * layer_height_mm;
                if Self::model_solid_at_z(&crossings, z_layer) {
                    continue;
                }
                let vertices = vec![
                    BeadVertex {
                        x: cx - r,
                        y: cy - r,
                        z: z_layer,
                        width_mm: self.pillar_bead_width_mm,
                        height_mm: layer_height_mm,
                    },
                    BeadVertex {
                        x: cx + r,
                        y: cy - r,
                        z: z_layer,
                        width_mm: self.pillar_bead_width_mm,
                        height_mm: layer_height_mm,
                    },
                    BeadVertex {
                        x: cx + r,
                        y: cy + r,
                        z: z_layer,
                        width_mm: self.pillar_bead_width_mm,
                        height_mm: layer_height_mm,
                    },
                    BeadVertex {
                        x: cx - r,
                        y: cy + r,
                        z: z_layer,
                        width_mm: self.pillar_bead_width_mm,
                        height_mm: layer_height_mm,
                    },
                    BeadVertex {
                        x: cx - r,
                        y: cy - r,
                        z: z_layer,
                        width_mm: self.pillar_bead_width_mm,
                        height_mm: layer_height_mm,
                    },
                ];

                let meta = PerimeterLoopComponent {
                    island_id: 80_000 + (spawned as u32),
                    layer_index: l,
                    concentric_ring_index: 0,
                    has_upper_neighbor: l + 1 < max_layer,
                    has_lower_neighbor: l > 0,
                };

                let bead = ExtrusionBeadComponent {
                    vertices,
                    is_closed_loop: true,
                    role_tag: "Support::OverhangPillar",
                };

                world.spawn_perimeter(meta, bead);
                spawned += 1;
            }
        }

        spawned
    }

    /// Generates organic tree support branches that taper smoothly from trunk base (4.0 mm)
    /// to contact tip (1.2 mm) with a breakaway Z-interface layer tagged `"Support::OrganicTree"`.
    pub fn generate_organic_tree_support_branches(
        &self,
        world: &mut SliceWorld,
        triangles: &[QuantizedTriangleMicron],
        layer_index: u32,
        z_mm: f64,
        layer_height_mm: f64,
        layer_contours: &[ClosedContour],
    ) -> usize {
        let mut spawned = 0usize;

        for tri in triangles {
            if !self.is_quantized_triangle_overhang(tri) {
                continue;
            }

            let z_min_mm = (tri.z_min_um() as f64) * 0.001;
            // Breakaway vertical air gap (standard 0.20 mm 1-layer gap):
            // Stops strictly beneath (z_min_mm - 0.20 mm) so that plastic does not fuse solid into the overhang.
            const BREAKAWAY_Z_AIR_GAP_MM: f64 = 0.20;
            if z_mm >= (z_min_mm - BREAKAWAY_Z_AIR_GAP_MM + 1e-4) {
                continue;
            }

            let p0 = [tri.v0[0] as f64 * 0.004, tri.v0[1] as f64 * 0.004];
            let p1 = [tri.v1[0] as f64 * 0.004, tri.v1[1] as f64 * 0.004];
            let p2 = [tri.v2[0] as f64 * 0.004, tri.v2[1] as f64 * 0.004];

            let cx = (p0[0] + p1[0] + p2[0]) / 3.0;
            let cy = (p0[1] + p1[1] + p2[1]) / 3.0;

            // Strict XY wall clearance to prevent lateral fusing to part perimeters:
            const XY_CLEARANCE_MM: f64 = 0.60;
            let mut min_dist_to_contour = f64::MAX;
            // A seed outside bbox+clearance cannot be inside that polygon, so
            // its parity test can be skipped. Its exact boundary distance is
            // still required below to clamp branch_radius; skipping that distance
            // would incorrectly leave distant seeds at the full 4 mm radius.
            let boxes: Vec<Option<[f64; 4]>> = layer_contours
                .iter()
                .map(crate::polygon_clipper::contour_bbox_mm)
                .collect();
            for (poly, bb) in layer_contours.iter().zip(boxes.iter()) {
                let outside_bbox_clearance = if let Some([x0, y0, x1, y1]) = bb {
                    cx < x0 - XY_CLEARANCE_MM
                        || cx > x1 + XY_CLEARANCE_MM
                        || cy < y0 - XY_CLEARANCE_MM
                        || cy > y1 + XY_CLEARANCE_MM
                } else {
                    false
                };
                let d_sq =
                    crate::polygon_clipper::min_dist_sq_to_polygon_boundary(cx, cy, &poly.vertices);
                let d = sqrt_f32(d_sq as f32) as f64;
                if d < min_dist_to_contour {
                    min_dist_to_contour = d;
                }
                if !outside_bbox_clearance
                    && crate::gyroid_infill::point_in_polygon([cx, cy], poly)
                {
                    min_dist_to_contour = 0.0;
                    break;
                }
            }

            if min_dist_to_contour < XY_CLEARANCE_MM {
                continue;
            }

            // Height fraction t from bed (z=0) to overhang contact point (z=z_min_mm)
            let t = if z_min_mm > 1e-4 {
                (z_mm / z_min_mm).clamp(0.0, 1.0)
            } else {
                1.0
            };

            // Taper branch radius from trunk base (4.0 mm) to tip (1.2 mm), clamped by wall clearance
            let mut branch_radius = 4.0 * (1.0 - t) + 1.2 * t;
            if min_dist_to_contour < f64::MAX * 0.5 {
                branch_radius = branch_radius.min((min_dist_to_contour - XY_CLEARANCE_MM).max(0.5));
            }
            if branch_radius < 0.6 {
                continue;
            }

            // Breakaway Z-interface: if within 1 layer height of the overhang, decrease width for easy detachment
            let is_interface = (z_min_mm - z_mm) <= (layer_height_mm * 1.5);
            let bead_width = if is_interface {
                0.35
            } else {
                self.pillar_bead_width_mm
            };

            // Generate 8-segment regular polygon branch loop
            let segments = 8usize;
            let mut vertices = Vec::with_capacity(segments + 1);
            for k in 0..segments {
                let angle = (k as f32) * (core::f32::consts::TAU / (segments as f32));
                let vx = cx + branch_radius * (cos_f32(angle) as f64);
                let vy = cy + branch_radius * (sin_f32(angle) as f64);
                vertices.push(BeadVertex {
                    x: vx,
                    y: vy,
                    z: z_mm,
                    width_mm: bead_width,
                    height_mm: layer_height_mm,
                });
            }
            if let Some(&first) = vertices.first() {
                vertices.push(first);
            }

            let meta = PerimeterLoopComponent {
                island_id: 85_000 + (layer_index * 1_000) + (spawned as u32),
                layer_index,
                concentric_ring_index: 252,
                has_upper_neighbor: (z_mm + layer_height_mm) < z_min_mm,
                has_lower_neighbor: layer_index > 0,
            };

            let bead = ExtrusionBeadComponent {
                vertices,
                is_closed_loop: true,
                role_tag: "Support::OrganicTree",
            };

            world.spawn_perimeter(meta, bead);
            spawned += 1;
        }

        spawned
    }

    /// Extracts spatially deduplicated 3D centroids $[cx, cy, cz_{\min}]$ of downward-facing overhang
    /// regions in $O(N_{\text{tri}})$ using a $6.0\text{ mm}$ XY grid.
    pub fn extract_overhang_centroids(
        &self,
        triangles: &[StlTriangle],
        z_min: f32,
    ) -> Vec<[f32; 3]> {
        let mut grid: alloc::collections::BTreeMap<(i32, i32), [f32; 3]> =
            alloc::collections::BTreeMap::new();
        for tri in triangles {
            if !self.is_quantized_triangle_overhang(tri) {
                continue;
            }
            let p0 = [
                tri.v0[0] as f32 * 0.004,
                tri.v0[1] as f32 * 0.004,
                tri.v0[2] as f32 * 0.004,
            ];
            let p1 = [
                tri.v1[0] as f32 * 0.004,
                tri.v1[1] as f32 * 0.004,
                tri.v1[2] as f32 * 0.004,
            ];
            let p2 = [
                tri.v2[0] as f32 * 0.004,
                tri.v2[1] as f32 * 0.004,
                tri.v2[2] as f32 * 0.004,
            ];
            let z_min_tri = p0[2].min(p1[2]).min(p2[2]);
            if z_min_tri <= z_min + 0.8 {
                continue;
            }
            let cx = (p0[0] + p1[0] + p2[0]) / 3.0;
            let cy = (p0[1] + p1[1] + p2[1]) / 3.0;
            let cell = ((cx / 6.0) as i32, (cy / 6.0) as i32);
            grid.entry(cell).or_insert([cx, cy, z_min_tri]);
            if grid.len() >= 12 {
                break;
            }
        }
        grid.into_values().collect()
    }

    /// Generates organic tree support branches from pre-extracted overhang centroids for elevation `current_z`.
    pub fn generate_organic_tree_support_branches_from_seeds(
        &self,
        overhang_centroids: &[[f32; 3]],
        current_z: f32,
        layer_contours: &[ClosedContour],
    ) -> Vec<VariableWidthBead> {
        let mut beads = Vec::new();
        let segments = 8usize;
        let layer_height_mm = 0.20f64;

        for seed in overhang_centroids {
            let z_contact = seed[2];
            // Breakaway vertical air gap (standard 0.20 mm 1-layer gap):
            // Stops strictly beneath (z_contact - 0.20 mm) so that plastic does not fuse solid into the overhang.
            const BREAKAWAY_Z_AIR_GAP_MM: f64 = 0.20;
            if (current_z as f64) >= ((z_contact as f64) - BREAKAWAY_Z_AIR_GAP_MM + 1e-4) {
                continue;
            }

            let cx = seed[0] as f64;
            let cy = seed[1] as f64;

            // Strict XY wall clearance to prevent lateral fusing to part perimeters:
            const XY_CLEARANCE_MM: f64 = 0.60;
            let mut min_dist_to_contour = f64::MAX;
            // A seed outside bbox+clearance cannot be inside that polygon, so
            // its parity test can be skipped. Its exact boundary distance is
            // still required below to clamp branch_radius; skipping that distance
            // would incorrectly leave distant seeds at the full 4 mm radius.
            let boxes: Vec<Option<[f64; 4]>> = layer_contours
                .iter()
                .map(crate::polygon_clipper::contour_bbox_mm)
                .collect();
            for (poly, bb) in layer_contours.iter().zip(boxes.iter()) {
                let outside_bbox_clearance = if let Some([x0, y0, x1, y1]) = bb {
                    cx < x0 - XY_CLEARANCE_MM
                        || cx > x1 + XY_CLEARANCE_MM
                        || cy < y0 - XY_CLEARANCE_MM
                        || cy > y1 + XY_CLEARANCE_MM
                } else {
                    false
                };
                let d_sq =
                    crate::polygon_clipper::min_dist_sq_to_polygon_boundary(cx, cy, &poly.vertices);
                let d = sqrt_f32(d_sq as f32) as f64;
                if d < min_dist_to_contour {
                    min_dist_to_contour = d;
                }
                if !outside_bbox_clearance
                    && crate::gyroid_infill::point_in_polygon([cx, cy], poly)
                {
                    min_dist_to_contour = 0.0;
                    break;
                }
            }

            if min_dist_to_contour < XY_CLEARANCE_MM {
                continue;
            }

            // Height fraction t from bed (z=0) to overhang contact point (z=z_contact)
            let t = if z_contact > 1e-4 {
                (current_z / z_contact).clamp(0.0, 1.0) as f64
            } else {
                1.0
            };

            // Taper branch radius from trunk base (4.0 mm) to tip (1.2 mm), clamped by wall clearance
            let mut branch_radius = 4.0 * (1.0 - t) + 1.2 * t;
            if min_dist_to_contour < f64::MAX * 0.5 {
                branch_radius = branch_radius.min((min_dist_to_contour - XY_CLEARANCE_MM).max(0.5));
            }
            if branch_radius < 0.6 {
                continue;
            }

            // Breakaway Z-interface: if within 2 layer heights of the overhang, decrease width for easy detachment
            let is_interface = ((z_contact - current_z) as f64) <= (layer_height_mm * 2.0);
            let bead_width = if is_interface {
                0.30
            } else {
                self.pillar_bead_width_mm
            };

            let mut vertices = Vec::with_capacity(segments + 1);
            for k in 0..segments {
                let angle = (k as f32) * (core::f32::consts::TAU / (segments as f32));
                let vx = cx + branch_radius * (cos_f32(angle) as f64);
                let vy = cy + branch_radius * (sin_f32(angle) as f64);
                vertices.push(BeadVertex {
                    x: vx,
                    y: vy,
                    z: current_z as f64,
                    width_mm: bead_width,
                    height_mm: layer_height_mm,
                });
            }
            if let Some(&first) = vertices.first() {
                vertices.push(first);
            }

            beads.push(ExtrusionBeadComponent {
                vertices,
                is_closed_loop: true,
                role_tag: "Support::OrganicTree",
            });
        }

        beads
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh_slicer::PolygonContour2D;

    fn square_wall() -> PolygonContour2D {
        PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        }
    }

    fn assert_seed_branch_clears_square(bead: &ExtrusionBeadComponent) {
        assert_eq!(bead.vertices.len(), 9);
        // The seed (12,5) is 2 mm from the square. Its circumradius must be
        // clamped to distance - clearance = 2.0 - 0.6 = 1.4 mm, not left at
        // the default 4 mm merely because the seed is outside the bbox+0.6.
        for vertex in &bead.vertices[..8] {
            let dx = vertex.x - 12.0;
            let dy = vertex.y - 5.0;
            // Distance is intentionally evaluated through the generator's sqrt_f32.
            let radius_error = (dx * dx + dy * dy - 1.4 * 1.4).abs();
            // Measured worst vertex error from the existing trig approximation is
            // 1.402e-5 mm²; retain margin without admitting the old 4 mm radius.
            assert!(radius_error < 5e-5, "squared-radius error = {radius_error}");
        }
        let square = square_wall();
        for branch in bead.vertices.windows(2) {
            for i in 0..square.vertices.len() {
                let a = square.vertices[i];
                let b = square.vertices[(i + 1) % square.vertices.len()];
                assert!(
                    !crate::polygon_clipper::segments_intersect_proper(
                        [branch[0].x, branch[0].y],
                        [branch[1].x, branch[1].y],
                        a,
                        b,
                    ),
                    "support branch crosses the square wall"
                );
            }
        }
    }

    #[test]
    fn organic_tree_seed_branch_uses_exact_distance_beyond_bbox_clearance() {
        let beads = OverhangSupportPass::new_default()
            .generate_organic_tree_support_branches_from_seeds(
                &[[12.0, 5.0, 10.0]],
                0.0,
                core::slice::from_ref(&square_wall()),
            );
        assert_eq!(beads.len(), 1);
        assert_seed_branch_clears_square(&beads[0]);
    }

    #[test]
    fn organic_tree_triangle_branch_uses_exact_distance_beyond_bbox_clearance() {
        // Downward-facing horizontal triangle with centroid (12,5,10).
        let triangle = QuantizedTriangleMicron::from_mm(
            [9.0, 3.0, 10.0],
            [12.0, 9.0, 10.0],
            [15.0, 3.0, 10.0],
            0,
        );
        let mut world = SliceWorld::new();
        let spawned = OverhangSupportPass::new_default()
            .generate_organic_tree_support_branches(
                &mut world,
                &[triangle],
                0,
                0.0,
                0.2,
                core::slice::from_ref(&square_wall()),
            );
        assert_eq!(spawned, 1);
        assert_seed_branch_clears_square(world.beads.values().next().unwrap());
    }

    fn continuous_downward_triangle() -> QuantizedTriangleMicron {
        // cross((0,1,1), (1,0,0)) = (0,1,-1), hence nz=-1/sqrt(2)
        // and the feature intersects both the z=0.2 and z=0.4 planes.
        QuantizedTriangleMicron::from_mm(
            [10.0, 10.0, 0.0],
            [10.0, 11.0, 1.0],
            [11.0, 10.0, 0.0],
            0,
        )
    }

    #[test]
    fn zwave_detector_tracks_xy_continuity_across_candidate_slices() {
        // Derivation: for spatial cell c, W_L(c) = A_L(c) && A_{L-1}(c)
        // && nz_{L-1}(c)<T && nz_L(c)<T, where A means at least one
        // triangle in c intersects that layer's cut plane. Indexing by XY,
        // rather than a candidate-slice offset, keeps c stable when the CLI's
        // candidate range changes between L-1 and L.
        let triangle = continuous_downward_triangle();
        let inactive = QuantizedTriangleMicron::from_mm(
            [30.0, 30.0, 5.0],
            [30.0, 31.0, 5.0],
            [31.0, 30.0, 5.0],
            0,
        );
        let mut detector = ZWaveOverhangDetector::new();
        assert!(detector.observe_layer(0, 0.2, &[inactive, triangle]).is_empty());
        let waves = detector.observe_layer(1, 0.4, core::slice::from_ref(&triangle));
        assert_eq!(waves.len(), 1);
        assert_eq!(waves[0].layer_index, 1);
        assert_eq!(waves[0].cell_xy, [10, 10]);
        assert!(waves[0].previous_nz < CRITICAL_OVERHANG_NZ_THRESHOLD);
        assert!(waves[0].current_nz < CRITICAL_OVERHANG_NZ_THRESHOLD);
    }

    #[test]
    fn zwave_detector_resets_after_empty_or_nonconsecutive_layers() {
        let triangle = continuous_downward_triangle();
        let mut detector = ZWaveOverhangDetector::new();
        assert!(detector.observe_layer(0, 0.2, &[triangle]).is_empty());
        assert!(detector.observe_layer(2, 0.6, &[triangle]).is_empty());
        assert_eq!(detector.observe_layer(3, 0.8, &[triangle]).len(), 1);
        assert!(detector.observe_layer(4, 1.0, &[]).is_empty());
        assert!(detector.observe_layer(5, 1.0, &[triangle]).is_empty());
        assert!(detector.observe_layer(6, f64::NAN, &[triangle]).is_empty());
        assert!(detector.observe_layer(7, 1.0, &[triangle]).is_empty());
        assert!(detector.observe_layer(8, -0.2, &[triangle]).is_empty());
        assert!(detector.observe_layer(9, 1.0, &[triangle]).is_empty());
    }

    /// CLAIM-1138 Stage A pin: the sweep-line fast path is bit-identical to the
    /// full scan. Derivation: on bucket-ordered input the intersecting set is
    /// `prefix(bin(zmin) <= bin(z)) retain (zmax >= z) accumulate (zmin <= z)`
    /// — same membership as the legacy scan, and both reduce through the same
    /// per-cell min + sorted BTreeMap iteration, so `waves` and
    /// `previous_normals` must agree exactly. Sorted input arms the sweep;
    /// bucket-ordered-but-not-zmin-sorted input (raw vault shape: t1/t5 share
    /// bin 2 with inverted zmins) arms it too and rides unstarted triangles
    /// in `active` for a layer; reversed input trips the guard into the
    /// full-scan fallback; all three must still agree layer by layer.
    #[test]
    fn zwave_sweep_matches_full_scan_sorted_and_unsorted() {
        // t2/t3 share cell (20,20) with overlapping spans (min-reduction path);
        // t4 spans every layer (wave continuity path); t1 is single-layer.
        let t1 = QuantizedTriangleMicron::from_mm(
            [9.0, 10.0, 0.5],
            [10.0, 11.0, 0.5],
            [11.0, 10.0, 0.5],
            0,
        );
        let t2 = QuantizedTriangleMicron::from_mm(
            [19.0, 20.0, 0.25],
            [20.0, 21.0, 0.75],
            [21.0, 20.0, 0.25],
            0,
        );
        let t3 = QuantizedTriangleMicron::from_mm(
            [19.0, 20.0, 0.5],
            [20.0, 21.0, 1.0],
            [21.0, 20.0, 0.5],
            0,
        );
        let t4 = QuantizedTriangleMicron::from_mm(
            [38.0, 40.0, 0.25],
            [40.0, 42.0, 1.5],
            [42.0, 40.0, 0.25],
            0,
        );
        // t5 shares t1's 200 µm bin (bin 2) with a SMALLER zmin: the pair is
        // bucket-ordered but z_min-inverted, exactly the raw-vault shape the
        // production driver hands the sweep (file order within a bin).
        let t5 = QuantizedTriangleMicron::from_mm(
            [60.0, 61.0, 0.45],
            [61.0, 62.0, 1.3],
            [62.0, 61.0, 0.45],
            0,
        );
        let mut sorted = [t2, t4, t1, t5, t3];
        sorted.sort_by_key(|t| t.z_min_um());
        assert!(sorted.windows(2).all(|w| w[0].z_min_um() <= w[1].z_min_um()));
        let mut reversed = sorted;
        reversed.reverse();
        let shuffled = [t2, t4, t1, t5, t3];
        assert!(
            !shuffled.windows(2).all(|w| w[0].z_min_um() <= w[1].z_min_um()),
            "shuffled must invert zmin inside bin 2"
        );
        assert!(
            shuffled
                .windows(2)
                .all(|w| ZWaveOverhangDetector::z_bin(w[0].z_min_um())
                    <= ZWaveOverhangDetector::z_bin(w[1].z_min_um())),
            "shuffled must stay bucket-ordered (vault shape)"
        );
        assert!(
            !reversed
                .windows(2)
                .all(|w| ZWaveOverhangDetector::z_bin(w[0].z_min_um())
                    <= ZWaveOverhangDetector::z_bin(w[1].z_min_um())),
            "reversed must trip the bucket guard"
        );
        // z=0.40 lands inside bin 2 below the t5/t1 zmins: both ride
        // admitted-but-unstarted for exactly one layer, then start at 0.50.
        // (`(z_mm * 1000.0) as u32` truncates 400.00000000000006 to 400 and
        // 450.00000000000001 to 450, so layer membership stays unambiguous.)
        let layers = [0.25, 0.4, 0.5, 0.75, 1.0, 1.25, 1.5];
        let mut det_sorted = ZWaveOverhangDetector::new();
        let mut det_reversed = ZWaveOverhangDetector::new();
        let mut det_shuffled = ZWaveOverhangDetector::new();
        let mut total_waves = 0usize;
        for (li, &z) in layers.iter().enumerate() {
            let w_sorted = det_sorted.observe_layer(li as u32, z, &sorted);
            let w_reversed = det_reversed.observe_layer(li as u32, z, &reversed);
            let w_shuffled = det_shuffled.observe_layer(li as u32, z, &shuffled);
            assert_eq!(w_sorted, w_reversed, "layer {li} z={z}");
            assert_eq!(w_sorted, w_shuffled, "layer {li} z={z}");
            assert_eq!(
                det_sorted.previous_normals, det_reversed.previous_normals,
                "layer {li} z={z}"
            );
            assert_eq!(
                det_sorted.previous_normals, det_shuffled.previous_normals,
                "layer {li} z={z}"
            );
            total_waves += w_sorted.len();
        }
        assert!(det_sorted.sweep_armed, "sorted input must arm the sweep");
        assert!(
            det_shuffled.sweep_armed,
            "bucket-ordered (vault-shape) input must arm the sweep"
        );
        assert!(!det_reversed.sweep_armed, "reversed input must fall back");
        // t4 spans all six layers with nz ~= -0.848 < -0.669, so layers 1..=5
        // each emit at least the (40,40) wave; t2/t3 add (20,20) waves.
        assert!(total_waves >= 5, "expected continuity waves, got {total_waves}");
    }

    /// Reference brute-force `OverhangSupportPass::run_pass` using
    /// `vertical_surface_crossings_z` directly.
    fn ref_run_pass(
        pass: &OverhangSupportPass,
        world: &mut SliceWorld,
        triangles: &[QuantizedTriangleMicron],
        intent: IntentVector,
        layer_height_mm: f64,
    ) -> usize {
        if intent.support_free >= 0.80 || !layer_height_mm.is_finite() || layer_height_mm <= 0.0 {
            return 0;
        }
        let mut spawned = 0usize;
        let r = pass.pillar_radius_mm;
        for tri in triangles {
            if !pass.is_quantized_triangle_overhang(tri) {
                continue;
            }
            let p0 = [
                tri.v0[0] as f64 * 0.004,
                tri.v0[1] as f64 * 0.004,
                tri.v0[2] as f64 * 0.004,
            ];
            let p1 = [
                tri.v1[0] as f64 * 0.004,
                tri.v1[1] as f64 * 0.004,
                tri.v1[2] as f64 * 0.004,
            ];
            let p2 = [
                tri.v2[0] as f64 * 0.004,
                tri.v2[1] as f64 * 0.004,
                tri.v2[2] as f64 * 0.004,
            ];
            let cx = (p0[0] + p1[0] + p2[0]) / 3.0;
            let cy = (p0[1] + p1[1] + p2[1]) / 3.0;
            let z_min_mm = (tri.z_min_um() as f64) * 0.001;
            let max_layer = OverhangSupportPass::support_max_layer(z_min_mm, layer_height_mm);
            if max_layer == 0 {
                continue;
            }
            let crossings = OverhangSupportPass::vertical_surface_crossings_z(triangles, cx, cy);
            for l in 0..max_layer {
                let z_layer = (l as f64 + 1.0) * layer_height_mm;
                if OverhangSupportPass::model_solid_at_z(&crossings, z_layer) {
                    continue;
                }
                let vertices = vec![
                    BeadVertex {
                        x: cx - r,
                        y: cy - r,
                        z: z_layer,
                        width_mm: pass.pillar_bead_width_mm,
                        height_mm: layer_height_mm,
                    },
                    BeadVertex {
                        x: cx + r,
                        y: cy - r,
                        z: z_layer,
                        width_mm: pass.pillar_bead_width_mm,
                        height_mm: layer_height_mm,
                    },
                    BeadVertex {
                        x: cx + r,
                        y: cy + r,
                        z: z_layer,
                        width_mm: pass.pillar_bead_width_mm,
                        height_mm: layer_height_mm,
                    },
                    BeadVertex {
                        x: cx - r,
                        y: cy + r,
                        z: z_layer,
                        width_mm: pass.pillar_bead_width_mm,
                        height_mm: layer_height_mm,
                    },
                    BeadVertex {
                        x: cx - r,
                        y: cy - r,
                        z: z_layer,
                        width_mm: pass.pillar_bead_width_mm,
                        height_mm: layer_height_mm,
                    },
                ];
                let meta = PerimeterLoopComponent {
                    island_id: 80_000 + (spawned as u32),
                    layer_index: l,
                    concentric_ring_index: 0,
                    has_upper_neighbor: l + 1 < max_layer,
                    has_lower_neighbor: l > 0,
                };
                let bead = ExtrusionBeadComponent {
                    vertices,
                    is_closed_loop: true,
                    role_tag: "Support::OverhangPillar",
                };
                world.spawn_perimeter(meta, bead);
                spawned += 1;
            }
        }
        spawned
    }

    #[test]
    fn overhang_run_pass_and_grid_match_brute_force_with_oversized_and_edges() {
        extern crate std;
        let pass = OverhangSupportPass::new_default();
        let intent_allow = IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.30);
        let intent_block = IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.80);

        // Edge cases: empty, invalid layer_height_mm, support_free >= 0.80
        let sample_tri = QuantizedTriangleMicron::from_mm(
            [10.0, 10.0, 5.0],
            [15.0, 20.0, 5.0],
            [20.0, 10.0, 5.0],
            0,
        );
        for &(tris, intent, lh) in &[
            (&[][..], intent_allow, 0.2),
            (&[sample_tri][..], intent_allow, 0.0),
            (&[sample_tri][..], intent_allow, -0.2),
            (&[sample_tri][..], intent_allow, f64::NAN),
            (&[sample_tri][..], intent_allow, f64::INFINITY),
            (&[sample_tri][..], intent_block, 0.2),
        ] {
            let mut w = SliceWorld::new();
            assert_eq!(pass.run_pass(&mut w, tris, intent, lh), 0);
            assert!(w.beads.is_empty());
        }

        // Dense grid of small detail triangles PLUS oversized full-span roof & floor
        // triangles (> MAX_CELLS_PER_TRI) so both CSR cells and `oversized` run.
        let mut mesh = Vec::new();
        // Oversized roof (upward, z=12) and oversized overhang (downward, z=8) spanning [0, 100] x [0, 100]
        mesh.push(QuantizedTriangleMicron::from_mm(
            [0.0, 0.0, 12.0],
            [100.0, 0.0, 12.0],
            [100.0, 100.0, 12.0],
            0,
        ));
        mesh.push(QuantizedTriangleMicron::from_mm(
            [0.0, 0.0, 8.0],
            [50.0, 100.0, 8.0],
            [100.0, 0.0, 8.0],
            0,
        ));
        // Small detail overhang + blocking triangles across a 20x20 lattice
        for ix in 0..20 {
            for iy in 0..20 {
                let x = 2.0f32 + ix as f32 * 4.5;
                let y = 2.0f32 + iy as f32 * 4.5;
                // Downward overhang at z=6.0
                mesh.push(QuantizedTriangleMicron::from_mm(
                    [x, y, 6.0],
                    [x + 0.5, y + 1.0, 6.0],
                    [x + 1.0, y, 6.0],
                    0,
                ));
                // Solid pedestal block below half of them (z=2.0..4.0)
                if (ix + iy) % 2 == 0 {
                    mesh.push(QuantizedTriangleMicron::from_mm(
                        [x - 0.2, y - 0.2, 4.0],
                        [x + 1.2, y - 0.2, 4.0],
                        [x + 0.5, y + 1.2, 4.0],
                        0,
                    ));
                    mesh.push(QuantizedTriangleMicron::from_mm(
                        [x - 0.2, y - 0.2, 2.0],
                        [x + 0.5, y + 1.2, 2.0],
                        [x + 1.2, y - 0.2, 2.0],
                        0,
                    ));
                }
            }
        }

        let grid = TriangleXyGrid::build(&mesh);
        assert!(
            !grid.oversized.is_empty(),
            "test mesh must exercise oversized fallback slice"
        );
        let mut buf = Vec::new();
        for probe in &[[50.0, 30.0], [10.0, 10.0], [2.5, 2.3], [99.0, 99.0], [0.0, 0.0]] {
            grid.query_crossings_into(&mesh, probe[0], probe[1], &mut buf);
            let want = OverhangSupportPass::vertical_surface_crossings_z(&mesh, probe[0], probe[1]);
            assert_eq!(buf, want, "crossings mismatch at {probe:?}");
        }
        // Extreme negative / NaN boundary: must not panic with integer underflow in debug mode
        assert_eq!(floor_to_isize(-1e20), isize::MIN);
        assert_eq!(floor_to_isize(isize::MIN as f64), isize::MIN);
        let _ = floor_to_isize(f64::NAN);
        grid.query_crossings_into(&mesh, -1e20, f64::NAN, &mut buf);
        assert!(buf.is_empty());

        let mut world_fast = SliceWorld::new();
        let t0 = std::time::Instant::now();
        let n_fast = pass.run_pass(&mut world_fast, &mesh, intent_allow, 1.0);
        let fast_us = t0.elapsed().as_micros();

        let mut world_ref = SliceWorld::new();
        let t1 = std::time::Instant::now();
        let n_ref = ref_run_pass(&pass, &mut world_ref, &mesh, intent_allow, 1.0);
        let ref_us = t1.elapsed().as_micros();

        assert_eq!(n_fast, n_ref);
        assert_eq!(world_fast.beads.len(), world_ref.beads.len());
        for (id, bead_fast) in &world_fast.beads {
            assert_eq!(Some(bead_fast), world_ref.beads.get(id));
        }

        // Also benchmark ZWaveOverhangDetector across 20 layers
        let mut det = ZWaveOverhangDetector::new();
        let t2 = std::time::Instant::now();
        let mut wave_count = 0usize;
        for l in 0..20u32 {
            wave_count += det.observe_layer(l, l as f64 * 0.5, &mesh).len();
        }
        let zwave_us = t2.elapsed().as_micros();
        assert_eq!(core::hint::black_box(wave_count), 0);

        std::println!(
            "[m4-bench] overhang_run_pass: fast={}us vs brute={}us ({} pillars), zwave_20layers={}us",
            fast_us,
            ref_us,
            n_fast,
            zwave_us
        );
    }

    #[test]
    fn zwave_flat_vec_matches_btreemap_reference() {
        use alloc::collections::BTreeMap;

        let tris = [
            QuantizedTriangleMicron::from_mm([10.0, 10.0, 0.0], [10.0, 11.0, 1.0], [11.0, 10.0, 0.0], 0),
            QuantizedTriangleMicron::from_mm([10.1, 10.1, 0.0], [10.9, 10.1, 0.0], [10.5, 10.9, 0.5], 0),
            QuantizedTriangleMicron::from_mm([20.0, 20.0, 0.2], [20.5, 21.0, 1.2], [21.0, 20.0, 0.2], 0),
            QuantizedTriangleMicron::from_mm([30.0, 30.0, 0.5], [31.0, 30.0, 1.5], [30.0, 31.0, 0.5], 0),
        ];

        // Reference BTreeMap implementation
        let mut ref_prev_layer: Option<u32> = None;
        let mut ref_prev: BTreeMap<[usize; 2], f32> = BTreeMap::new();
        let mut det = ZWaveOverhangDetector::new();

        for &(li, z) in &[
            (0u32, 0.2f64),
            (1, 0.4),
            (2, 0.6),
            (4, 0.8), // non-consecutive gap
            (5, 0.9),
            (6, f64::NAN),
            (7, 0.9),
        ] {
            let got = det.observe_layer(li, z, &tris);
            let mut cur: BTreeMap<[usize; 2], f32> = BTreeMap::new();
            if z.is_finite() && z >= 0.0 {
                let z_um = (z * 1000.0) as u32;
                for tri in &tris {
                    if tri.z_min_um() > z_um || tri.z_max_um() < z_um {
                        continue;
                    }
                    let p0 = [tri.v0[0] as f32 * 0.004, tri.v0[1] as f32 * 0.004, tri.v0[2] as f32 * 0.004];
                    let p1 = [tri.v1[0] as f32 * 0.004, tri.v1[1] as f32 * 0.004, tri.v1[2] as f32 * 0.004];
                    let p2 = [tri.v2[0] as f32 * 0.004, tri.v2[1] as f32 * 0.004, tri.v2[2] as f32 * 0.004];
                    let nz = OverhangSupportPass::compute_triangle_normal_nz(p0, p1, p2);
                    let cell = [
                        (((p0[0] + p1[0] + p2[0]) / 3.0) as usize).min(HORIZON_CELLS - 1),
                        (((p0[1] + p1[1] + p2[1]) / 3.0) as usize).min(HORIZON_CELLS - 1),
                    ];
                    cur.entry(cell).and_modify(|s| *s = s.min(nz)).or_insert(nz);
                }
            }
            let mut want = Vec::new();
            if ref_prev_layer.and_then(|p| p.checked_add(1)) == Some(li) {
                for (&cell_xy, &current_nz) in &cur {
                    if let Some(&previous_nz) = ref_prev.get(&cell_xy) {
                        if is_zwave_overhang(previous_nz, current_nz) {
                            want.push(ZWaveOverhang {
                                layer_index: li,
                                cell_xy,
                                previous_nz,
                                current_nz,
                            });
                        }
                    }
                }
            }
            ref_prev_layer = Some(li);
            ref_prev = cur;
            assert_eq!(got, want, "layer {li} z={z}");
        }
    }

    #[test]
    fn test_triangle_xy_grid_outside_aabb_and_zwave_degenerate_triangles() {
        // 1. Vertical-only triangles (|nz| < 1e-9) produce an empty grid (nx == 0) without panic
        let vert_only = [QuantizedTriangleMicron::from_mm(
            [10.0, 10.0, 0.0],
            [20.0, 10.0, 0.0],
            [15.0, 10.0, 5.0],
            0,
        )];
        let vgrid = TriangleXyGrid::build(&vert_only);
        assert_eq!(vgrid.nx, 0);
        let mut buf = Vec::new();
        vgrid.query_crossings_into(&vert_only, 15.0, 10.0, &mut buf);
        assert!(buf.is_empty());

        // 2. Non-vertical triangle: queries strictly outside AABB and on exact min/max bounds
        let roof = QuantizedTriangleMicron::from_mm(
            [10.0, 10.0, 5.0],
            [20.0, 10.0, 5.0],
            [20.0, 20.0, 5.0],
            0,
        );
        let sloped = QuantizedTriangleMicron::from_mm(
            [10.0, 10.0, 2.0],
            [20.0, 20.0, 3.0],
            [10.0, 20.0, 2.5],
            0,
        );
        let tris = [roof, sloped];
        let grid = TriangleXyGrid::build(&tris);
        for &(x, y) in &[
            (-5.0, -5.0),
            (0.0, 15.0),
            (50.0, 50.0),
            (10.0, 10.0),
            (20.0, 20.0),
            (20.0, 10.0),
            (15.0, 15.0),
        ] {
            grid.query_crossings_into(&tris, x, y, &mut buf);
            let want = OverhangSupportPass::vertical_surface_crossings_z(&tris, x, y);
            assert_eq!(buf, want, "crossing mismatch at ({x}, {y})");
        }

        // 3. ZWaveOverhangDetector with degenerate zero-area & collinear triangles across layers
        use alloc::collections::BTreeMap;
        let degen_tris = [
            QuantizedTriangleMicron::from_mm([10.0, 10.0, 0.0], [10.0, 10.0, 0.0], [10.0, 10.0, 0.0], 0),
            QuantizedTriangleMicron::from_mm([10.0, 10.0, 0.0], [12.0, 10.0, 0.5], [14.0, 10.0, 1.0], 0),
            QuantizedTriangleMicron::from_mm([10.1, 10.1, 0.0], [10.1, 10.9, 1.0], [10.9, 10.1, 0.0], 0),
        ];
        let mut det = ZWaveOverhangDetector::new();
        let mut ref_prev: BTreeMap<[usize; 2], f32> = BTreeMap::new();
        for li in 0..3u32 {
            let z = (li as f64 + 1.0) * 0.2;
            let got = det.observe_layer(li, z, &degen_tris);
            let z_um = (z * 1000.0) as u32;
            let mut cur: BTreeMap<[usize; 2], f32> = BTreeMap::new();
            for tri in &degen_tris {
                if tri.z_min_um() > z_um || tri.z_max_um() < z_um {
                    continue;
                }
                let p0 = [tri.v0[0] as f32 * 0.004, tri.v0[1] as f32 * 0.004, tri.v0[2] as f32 * 0.004];
                let p1 = [tri.v1[0] as f32 * 0.004, tri.v1[1] as f32 * 0.004, tri.v1[2] as f32 * 0.004];
                let p2 = [tri.v2[0] as f32 * 0.004, tri.v2[1] as f32 * 0.004, tri.v2[2] as f32 * 0.004];
                let nz = OverhangSupportPass::compute_triangle_normal_nz(p0, p1, p2);
                let cell = [
                    (((p0[0] + p1[0] + p2[0]) / 3.0) as usize).min(HORIZON_CELLS - 1),
                    (((p0[1] + p1[1] + p2[1]) / 3.0) as usize).min(HORIZON_CELLS - 1),
                ];
                cur.entry(cell).and_modify(|s| *s = s.min(nz)).or_insert(nz);
            }
            let mut want = Vec::new();
            if li > 0 {
                for (&cell_xy, &current_nz) in &cur {
                    if let Some(&previous_nz) = ref_prev.get(&cell_xy) {
                        if is_zwave_overhang(previous_nz, current_nz) {
                            want.push(ZWaveOverhang {
                                layer_index: li,
                                cell_xy,
                                previous_nz,
                                current_nz,
                            });
                        }
                    }
                }
            }
            ref_prev = cur;
            assert_eq!(got, want, "degenerate layer {li}");
        }
    }
}
