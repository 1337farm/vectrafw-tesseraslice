//! Arachne-Style Variable-Width Wall Slicing Engine (`variable_width.rs`).
//!
//! Eliminates jagged zigzag gap-fill vibration and wall over-extrusion in thin geometric
//! features by dynamically modulating `ExtrusionBeadComponent::width_mm` along the medial
//! axis or wall segments:
//! - Nominal wall width $w_{\text{nom}} \approx 0.45\text{ mm}$
//! - Allowed dynamic width range: $w \in [w_{\min}, w_{\max}] = [0.25\text{ mm}, 0.65\text{ mm}]$
//! - Thin feature wall thickness: $T \in [2 w_{\min}, 2 w_{\max}] = [0.50\text{ mm}, 1.30\text{ mm}]$
//!
//! The perimeter walls already cover $w$ inward from each surface, so a thin feature is only
//! under-filled when its thickness exceeds $2w$. This pass emits a single medial-axis bead
//! sized to the **residual gap** $T - 2w \in [w_{\min}, w_{\max}]$, which fills that gap without
//! re-extruding the volume the walls own — the over-extrusion and CoreXY shaking that a
//! full-thickness bead would cause.

extern crate alloc;
use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent, SliceWorld};
use crate::mesh_slicer::PolygonContour2D;
use alloc::vec::Vec;
use vectra_core::math::sqrt_f64;

#[inline(always)]
fn floor_f64_to_i32(x: f64) -> i32 {
    let i = x as i32;
    if x < (i as f64) {
        i - 1
    } else {
        i
    }
}

/// Minimum nozzle extrusion width (0.25 mm for a standard 0.40 mm nozzle).
pub const DEFAULT_W_MIN_MM: f64 = 0.25;

/// Maximum nozzle extrusion width before die-swell blowout (0.65 mm).
pub const DEFAULT_W_MAX_MM: f64 = 0.65;

/// Nominal extrusion width (0.45 mm).
pub const DEFAULT_W_NOM_MM: f64 = 0.45;

/// Arachne-style Variable-Width Wall Slicing Pass.
/// Reusable per-layer CSR grid scratch for [`VariableWidthWallPass::generate_medial_axis_variable_beads_with_scratch`].
#[derive(Default)]
pub struct MedialAxisScratch {
    off: Vec<u32>,
    idx: Vec<u32>,
    current_vertices: Vec<BeadVertex>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VariableWidthWallPass {
    pub min_width_mm: f64,
    pub max_width_mm: f64,
    pub nominal_width_mm: f64,
    pub current_layer: Option<u32>,
}

impl VariableWidthWallPass {
    pub const fn new(min_width_mm: f64, max_width_mm: f64, nominal_width_mm: f64) -> Self {
        Self {
            min_width_mm,
            max_width_mm,
            nominal_width_mm,
            current_layer: None,
        }
    }

    pub const fn with_layer(current_layer: u32) -> Self {
        Self {
            min_width_mm: DEFAULT_W_MIN_MM,
            max_width_mm: DEFAULT_W_MAX_MM,
            nominal_width_mm: DEFAULT_W_NOM_MM,
            current_layer: Some(current_layer),
        }
    }

    pub const fn new_default() -> Self {
        Self::new(DEFAULT_W_MIN_MM, DEFAULT_W_MAX_MM, DEFAULT_W_NOM_MM)
    }

    /// Returns `true` if thickness $T$ falls within the thin-feature regime $[2 w_{\min}, 2 w_{\max}]$.
    #[inline(always)]
    pub fn is_thin_region(&self, thickness_mm: f64) -> bool {
        let t_min = 2.0 * self.min_width_mm;
        let t_max = 2.0 * self.max_width_mm;
        thickness_mm >= t_min && thickness_mm <= t_max
    }

    /// Width of the gap the perimeter walls leave in a feature of thickness $T$.
    ///
    /// Each surface owns a wall of width $w_{\text{nom}}$ reaching inward, so the walls
    /// together cover $2 w_{\text{nom}}$, and the remainder is gap-fill territory.
    /// Returns `None` when there is nothing a single bead can usefully fill: the walls
    /// already meet ($T \le 2 w_{\text{nom}}$) or the gap needs more than one bead.
    #[inline]
    pub fn residual_gap_width(&self, thickness_mm: f64) -> Option<f64> {
        let gap = thickness_mm - 2.0 * self.nominal_width_mm;
        if gap >= self.min_width_mm && gap <= self.max_width_mm {
            Some(gap)
        } else {
            None
        }
    }

    /// Computes the shortest distance from a 2D point $P$ to a line segment $AB$.
    #[inline]
    pub fn distance_point_to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
        let ab = [b[0] - a[0], b[1] - a[1]];
        let l_sq = ab[0] * ab[0] + ab[1] * ab[1];
        if l_sq < 1e-12 {
            let dx = p[0] - a[0];
            let dy = p[1] - a[1];
            return sqrt_f64(dx * dx + dy * dy);
        }

        let ap = [p[0] - a[0], p[1] - a[1]];
        let t = ((ap[0] * ab[0] + ap[1] * ab[1]) / l_sq).clamp(0.0, 1.0);
        let proj = [a[0] + t * ab[0], a[1] + t * ab[1]];
        let dx = p[0] - proj[0];
        let dy = p[1] - proj[1];
        sqrt_f64(dx * dx + dy * dy)
    }

    /// Computes local wall thickness at point `pt` by finding the distance to non-adjacent
    /// opposing edges in `contour`.
    pub fn compute_local_thickness(
        &self,
        pt: [f64; 2],
        contour: &PolygonContour2D,
        ignore_vertex_idx: Option<usize>,
    ) -> f64 {
        let n = contour.vertices.len();
        if n < 3 {
            return self.nominal_width_mm * 2.0;
        }

        let mut min_dist = f64::MAX;

        let (prev_idx, next_idx) = if let Some(idx) = ignore_vertex_idx {
            (
                if idx == 0 { n - 1 } else { idx - 1 },
                if idx + 1 == n { 0 } else { idx + 1 },
            )
        } else {
            (usize::MAX, usize::MAX)
        };

        for i in 0..n {
            let next_i = if i + 1 == n { 0 } else { i + 1 };

            // Ignore edges immediately adjacent to the query vertex
            if let Some(idx) = ignore_vertex_idx {
                if i == idx || i == prev_idx || next_i == idx || i == next_idx {
                    continue;
                }
            }

            let a = contour.vertices[i];
            let b = contour.vertices[next_i];
            let d = Self::distance_point_to_segment(pt, a, b);
            if d < min_dist {
                min_dist = d;
            }
        }

        if min_dist < f64::MAX {
            min_dist
        } else {
            self.nominal_width_mm * 2.0
        }
    }

    /// Dynamically modulates vertex `width_mm` along `bead` based on proximity to opposing
    /// walls of `contour`, clamping strictly within $[w_{\min}, w_{\max}]$.
    pub fn modulate_bead_widths(
        &self,
        bead: &mut ExtrusionBeadComponent,
        contour: &PolygonContour2D,
    ) {
        let styles = crate::ecs_world::UniformBeadStyleTable::default();
        for v in bead.vertices.make_varied_mut(&styles) {
            let opp_dist = self.compute_local_thickness([v.x, v.y], contour, None);
            if self.is_thin_region(opp_dist) {
                // Modulate width to match local thickness share
                let target_width = opp_dist * 0.5;
                v.width_mm = target_width.clamp(self.min_width_mm, self.max_width_mm);
            }
        }
    }

    /// Generates continuous medial-axis variable-width beads along thin geometric regions
    /// of `contour` where the walls leave a residual gap $T - 2 w_{\text{nom}} \in
    /// [w_{\min}, w_{\max}]$, avoiding high-frequency zigzag gap fill. Each bead is sized to
    /// that gap, so it adjoins the walls instead of re-extruding their volume. Splits disjoint
    /// thin segments when step distance > 3.0 mm. When `n > 48`, uses a 2D spatial grid for
    /// $O(V)$ performance.
    pub fn generate_medial_axis_variable_beads(
        &self,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_height_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut scratch = MedialAxisScratch::default();
        self.generate_medial_axis_variable_beads_with_scratch(
            contour,
            z_mm,
            layer_height_mm,
            &mut scratch,
        )
    }

    pub fn generate_medial_axis_variable_beads_with_scratch(
        &self,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_height_mm: f64,
        scratch: &mut MedialAxisScratch,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut beads = Vec::new();
        self.generate_medial_axis_variable_beads_into(contour, z_mm, layer_height_mm, scratch, &mut beads);
        beads
    }

    pub fn generate_medial_axis_variable_beads_into(
        &self,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_height_mm: f64,
        scratch: &mut MedialAxisScratch,
        beads: &mut Vec<ExtrusionBeadComponent>,
    ) {
        self.generate_medial_axis_variable_beads_with_bead_pool_into(
            contour,
            z_mm,
            layer_height_mm,
            scratch,
            None,
            beads,
        );
    }

    pub(crate) fn generate_medial_axis_variable_beads_with_bead_pool_into(
        &self,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_height_mm: f64,
        scratch: &mut MedialAxisScratch,
        mut vertex_pool: Option<&mut crate::ecs_world::BeadVertexPool>,
        beads: &mut Vec<ExtrusionBeadComponent>,
    ) {
        beads.clear();
        let n = contour.vertices.len();
        if n < 4 {
            return;
        }

        scratch.current_vertices.clear();

        let cell_size = (2.0 * self.max_width_mm).max(1.0);
        let inv_cell = 1.0 / cell_size;
        struct EdgeCsrGrid<'a> {
            min_gx: i32,
            min_gy: i32,
            nx: usize,
            ny: usize,
            off: &'a [u32],
            idx: &'a [u32],
        }
        let grid: Option<EdgeCsrGrid<'_>> = if n > 48 {
            let mut min_gx = i32::MAX;
            let mut max_gx = i32::MIN;
            let mut min_gy = i32::MAX;
            let mut max_gy = i32::MIN;
            for v in &contour.vertices {
                let gx = floor_f64_to_i32(v[0] * inv_cell);
                let gy = floor_f64_to_i32(v[1] * inv_cell);
                if gx < min_gx { min_gx = gx; }
                if gx > max_gx { max_gx = gx; }
                if gy < min_gy { min_gy = gy; }
                if gy > max_gy { max_gy = gy; }
            }
            let nx = (max_gx - min_gx + 1).max(1) as usize;
            let ny = (max_gy - min_gy + 1).max(1) as usize;
            let max_cells = n.saturating_mul(8).clamp(512, 16_384);
            if nx.saturating_mul(ny) <= max_cells {
                let n_cells = nx * ny;
                scratch.off.clear();
                scratch.off.resize(n_cells + 1, 0u32);
                for j in 0..n {
                    let a = contour.vertices[j];
                    let b = contour.vertices[if j + 1 == n { 0 } else { j + 1 }];
                    let x0 = floor_f64_to_i32(a[0].min(b[0]) * inv_cell).max(min_gx);
                    let x1 = floor_f64_to_i32(a[0].max(b[0]) * inv_cell).min(max_gx);
                    let y0 = floor_f64_to_i32(a[1].min(b[1]) * inv_cell).max(min_gy);
                    let y1 = floor_f64_to_i32(a[1].max(b[1]) * inv_cell).min(max_gy);
                    for gy in y0..=y1 {
                        let row = (gy - min_gy) as usize * nx;
                        for gx in x0..=x1 {
                            scratch.off[row + (gx - min_gx) as usize + 1] += 1;
                        }
                    }
                }
                let mut total = 0u32;
                for ci in 0..n_cells {
                    let c = scratch.off[ci + 1];
                    scratch.off[ci] = total;
                    total += c;
                }
                scratch.off[n_cells] = total;
                scratch.idx.clear();
                scratch.idx.resize(total as usize, 0u32);
                for j in 0..n {
                    let a = contour.vertices[j];
                    let b = contour.vertices[if j + 1 == n { 0 } else { j + 1 }];
                    let x0 = floor_f64_to_i32(a[0].min(b[0]) * inv_cell).max(min_gx);
                    let x1 = floor_f64_to_i32(a[0].max(b[0]) * inv_cell).min(max_gx);
                    let y0 = floor_f64_to_i32(a[1].min(b[1]) * inv_cell).max(min_gy);
                    let y1 = floor_f64_to_i32(a[1].max(b[1]) * inv_cell).min(max_gy);
                    for gy in y0..=y1 {
                        let row = (gy - min_gy) as usize * nx;
                        for gx in x0..=x1 {
                            let ci = row + (gx - min_gx) as usize;
                            scratch.idx[scratch.off[ci] as usize] = j as u32;
                            scratch.off[ci] += 1;
                        }
                    }
                }
                for ci in (1..=n_cells).rev() {
                    scratch.off[ci] = scratch.off[ci - 1];
                }
                scratch.off[0] = 0;
                Some(EdgeCsrGrid {
                    min_gx,
                    min_gy,
                    nx,
                    ny,
                    off: &scratch.off,
                    idx: &scratch.idx,
                })
            } else {
                None
            }
        } else {
            None
        };

        // Wave-206: exact squared thickness bounds for `residual_gap_width`
        // (`min_t <= best_dist <= max_t`). Any vertex with an edge closer than
        // `min_t_sq` provably yields `None` and aborts its 3x3 cell scan early;
        // vertices outside `[min_t_sq, max_t_sq]` skip software `sqrt_f64`.
        let min_t = (2.0 * self.nominal_width_mm + self.min_width_mm - 1e-6).max(0.0);
        let max_t = 2.0 * self.nominal_width_mm + self.max_width_mm + 1e-6;
        let min_t_sq = min_t * min_t;
        let max_t_sq = max_t * max_t;

        for i in 0..n {
            let curr = contour.vertices[i];
            let mut best_dist_sq = f64::MAX;
            let mut best_mid = curr;

            let prev_j = if i == 0 { n - 1 } else { i - 1 };
            let next_j = if i + 1 == n { 0 } else { i + 1 };

            let check_edge = |j: usize, b_dist_sq: &mut f64, b_mid: &mut [f64; 2]| {
                if j == i || j == prev_j || j == next_j {
                    return;
                }
                let a = contour.vertices[j];
                let b = contour.vertices[if j + 1 == n { 0 } else { j + 1 }];
                let ab0 = b[0] - a[0];
                let ab1 = b[1] - a[1];
                let l_sq = ab0 * ab0 + ab1 * ab1;
                let t = if l_sq > 1e-12 {
                    let dot = (curr[0] - a[0]) * ab0 + (curr[1] - a[1]) * ab1;
                    // Reject projections outside [0, 1] before paying for f64 division.
                    if dot < 0.0 || dot > l_sq {
                        return;
                    }
                    dot / l_sq
                } else {
                    0.5
                };
                let px = a[0] + t * ab0;
                let py = a[1] + t * ab1;
                let dx = curr[0] - px;
                let dy = curr[1] - py;
                let d_sq = dx * dx + dy * dy;

                if d_sq < *b_dist_sq {
                    *b_dist_sq = d_sq;
                    *b_mid = [0.5 * (curr[0] + px), 0.5 * (curr[1] + py)];
                }
            };

            if let Some(ref g) = grid {
                let cx = floor_f64_to_i32(curr[0] * inv_cell);
                let cy = floor_f64_to_i32(curr[1] * inv_cell);
                let x0 = (cx - 1 - g.min_gx).max(0) as usize;
                let x1 = (cx + 1 - g.min_gx).min(g.nx as i32 - 1);
                let y0 = (cy - 1 - g.min_gy).max(0) as usize;
                let y1 = (cy + 1 - g.min_gy).min(g.ny as i32 - 1);
                if x1 >= 0 && y1 >= 0 {
                    let x1 = x1 as usize;
                    let y1 = y1 as usize;
                    'cell_scan: for gy in y0..=y1 {
                        let row = gy * g.nx;
                        for gx in x0..=x1 {
                            let ci = row + gx;
                            let start = g.off[ci] as usize;
                            let end = g.off[ci + 1] as usize;
                            for &j in &g.idx[start..end] {
                                check_edge(j as usize, &mut best_dist_sq, &mut best_mid);
                                if best_dist_sq < min_t_sq {
                                    break 'cell_scan;
                                }
                            }
                        }
                    }
                }
            } else {
                for j in 0..n {
                    check_edge(j, &mut best_dist_sq, &mut best_mid);
                    if best_dist_sq < min_t_sq {
                        break;
                    }
                }
            }
            let gap_opt = if best_dist_sq >= min_t_sq && best_dist_sq <= max_t_sq {
                self.residual_gap_width(sqrt_f64(best_dist_sq))
            } else {
                None
            };

            if let Some(gap_width) = gap_opt {
                let new_v = BeadVertex {
                    x: best_mid[0],
                    y: best_mid[1],
                    z: z_mm,
                    width_mm: gap_width,
                    height_mm: layer_height_mm,
                };
                if let Some(last) = scratch.current_vertices.last() {
                    let dx = new_v.x - last.x;
                    let dy = new_v.y - last.y;
                    if dx * dx + dy * dy > 9.0 {
                        if scratch.current_vertices.len() >= 2 {
                            let len = scratch.current_vertices.len();
                            let mut out = if let Some(ref mut pool) = vertex_pool {
                                if len == 2 {
                                    pool.pop_tiny().unwrap_or_else(|| Vec::with_capacity(2))
                                } else {
                                    pool.pop_fit_or_alloc(len)
                                }
                            } else {
                                Vec::with_capacity(len)
                            };
                            out.extend_from_slice(&scratch.current_vertices);
                            beads.push(ExtrusionBeadComponent {
                                vertices: crate::ecs_world::BeadVertices::Varied(out),
                                is_closed_loop: false,
                                role_tag: "Perimeter::VariableWidth",
                            });
                        }
                        scratch.current_vertices.clear();
                    }
                }
                scratch.current_vertices.push(new_v);
            } else if !scratch.current_vertices.is_empty() {
                if scratch.current_vertices.len() >= 2 {
                    let len = scratch.current_vertices.len();
                    let mut out = if let Some(ref mut pool) = vertex_pool {
                        if len == 2 {
                            pool.pop_tiny().unwrap_or_else(|| Vec::with_capacity(2))
                        } else {
                            pool.pop_fit_or_alloc(len)
                        }
                    } else {
                        Vec::with_capacity(len)
                    };
                    out.extend_from_slice(&scratch.current_vertices);
                    beads.push(ExtrusionBeadComponent {
                        vertices: crate::ecs_world::BeadVertices::Varied(out),
                        is_closed_loop: false,
                        role_tag: "Perimeter::VariableWidth",
                    });
                }
                scratch.current_vertices.clear();
            }
        }

        if scratch.current_vertices.len() >= 2 {
            let len = scratch.current_vertices.len();
            let mut out = if let Some(ref mut pool) = vertex_pool {
                if len == 2 {
                    pool.pop_tiny().unwrap_or_else(|| Vec::with_capacity(2))
                } else {
                    pool.pop_fit_or_alloc(len)
                }
            } else {
                Vec::with_capacity(len)
            };
            out.extend_from_slice(&scratch.current_vertices);
            beads.push(ExtrusionBeadComponent {
                vertices: crate::ecs_world::BeadVertices::Varied(out),
                is_closed_loop: false,
                role_tag: "Perimeter::VariableWidth",
            });
            scratch.current_vertices.clear();
        }
    }

    /// Generates a single medial-axis variable-width bead along thin geometric regions
    /// of `contour` where the walls leave a residual gap $T - 2 w_{\text{nom}} \in
    /// [w_{\min}, w_{\max}]$, avoiding high-frequency zigzag gap fill. The bead is sized to
    /// the gap rather than the full feature thickness.
    pub fn generate_medial_axis_variable_bead(
        &self,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_height_mm: f64,
    ) -> Option<ExtrusionBeadComponent> {
        let n = contour.vertices.len();
        if n < 4 {
            return None;
        }

        let mut medial_vertices = Vec::new();

        let cell_size = (2.0 * self.max_width_mm).max(1.0);
        let inv_cell = 1.0 / cell_size;
        struct EdgeCsrGrid {
            min_gx: i32,
            min_gy: i32,
            nx: usize,
            ny: usize,
            off: Vec<u32>,
            idx: Vec<u32>,
        }
        let grid: Option<EdgeCsrGrid> = if n > 48 {
            let mut min_gx = i32::MAX;
            let mut max_gx = i32::MIN;
            let mut min_gy = i32::MAX;
            let mut max_gy = i32::MIN;
            for v in &contour.vertices {
                let gx = floor_f64_to_i32(v[0] * inv_cell);
                let gy = floor_f64_to_i32(v[1] * inv_cell);
                if gx < min_gx { min_gx = gx; }
                if gx > max_gx { max_gx = gx; }
                if gy < min_gy { min_gy = gy; }
                if gy > max_gy { max_gy = gy; }
            }
            let nx = (max_gx - min_gx + 1).max(1) as usize;
            let ny = (max_gy - min_gy + 1).max(1) as usize;
            let max_cells = n.saturating_mul(8).clamp(512, 16_384);
            if nx.saturating_mul(ny) <= max_cells {
                let n_cells = nx * ny;
                // Single allocation for counts -> prefix sums -> scatter cursors -> shifted offsets.
                let mut off = alloc::vec![0u32; n_cells + 1];
                for j in 0..n {
                    let a = contour.vertices[j];
                    let b = contour.vertices[if j + 1 == n { 0 } else { j + 1 }];
                    let x0 = floor_f64_to_i32(a[0].min(b[0]) * inv_cell).max(min_gx);
                    let x1 = floor_f64_to_i32(a[0].max(b[0]) * inv_cell).min(max_gx);
                    let y0 = floor_f64_to_i32(a[1].min(b[1]) * inv_cell).max(min_gy);
                    let y1 = floor_f64_to_i32(a[1].max(b[1]) * inv_cell).min(max_gy);
                    for gy in y0..=y1 {
                        let row = (gy - min_gy) as usize * nx;
                        for gx in x0..=x1 {
                            off[row + (gx - min_gx) as usize + 1] += 1;
                        }
                    }
                }
                let mut total = 0u32;
                for ci in 0..n_cells {
                    let c = off[ci + 1];
                    off[ci] = total;
                    total += c;
                }
                off[n_cells] = total;
                let mut idx = alloc::vec![0u32; total as usize];
                for j in 0..n {
                    let a = contour.vertices[j];
                    let b = contour.vertices[if j + 1 == n { 0 } else { j + 1 }];
                    let x0 = floor_f64_to_i32(a[0].min(b[0]) * inv_cell).max(min_gx);
                    let x1 = floor_f64_to_i32(a[0].max(b[0]) * inv_cell).min(max_gx);
                    let y0 = floor_f64_to_i32(a[1].min(b[1]) * inv_cell).max(min_gy);
                    let y1 = floor_f64_to_i32(a[1].max(b[1]) * inv_cell).min(max_gy);
                    for gy in y0..=y1 {
                        let row = (gy - min_gy) as usize * nx;
                        for gx in x0..=x1 {
                            let ci = row + (gx - min_gx) as usize;
                            idx[off[ci] as usize] = j as u32;
                            off[ci] += 1;
                        }
                    }
                }
                for ci in (1..=n_cells).rev() {
                    off[ci] = off[ci - 1];
                }
                off[0] = 0;
                Some(EdgeCsrGrid { min_gx, min_gy, nx, ny, off, idx })
            } else {
                None
            }
        } else {
            None
        };

        for i in 0..n {
            let curr = contour.vertices[i];
            let mut best_dist_sq = f64::MAX;
            let mut best_mid = curr;

            let prev_j = if i == 0 { n - 1 } else { i - 1 };
            let next_j = if i + 1 == n { 0 } else { i + 1 };

            let check_edge = |j: usize, b_dist_sq: &mut f64, b_mid: &mut [f64; 2]| {
                if j == i || j == prev_j || j == next_j {
                    return;
                }
                let a = contour.vertices[j];
                let b = contour.vertices[if j + 1 == n { 0 } else { j + 1 }];
                let ab = [b[0] - a[0], b[1] - a[1]];
                let l_sq = ab[0] * ab[0] + ab[1] * ab[1];
                let t = if l_sq > 1e-12 {
                    let ap = [curr[0] - a[0], curr[1] - a[1]];
                    (ap[0] * ab[0] + ap[1] * ab[1]) / l_sq
                } else {
                    0.5
                };
                if !(0.0..=1.0).contains(&t) {
                    return;
                }
                let px = a[0] + t * ab[0];
                let py = a[1] + t * ab[1];
                let dx = curr[0] - px;
                let dy = curr[1] - py;
                let d_sq = dx * dx + dy * dy;

                if d_sq < *b_dist_sq {
                    *b_dist_sq = d_sq;
                    *b_mid = [0.5 * (curr[0] + px), 0.5 * (curr[1] + py)];
                }
            };

            if let Some(ref g) = grid {
                let cx = floor_f64_to_i32(curr[0] * inv_cell);
                let cy = floor_f64_to_i32(curr[1] * inv_cell);
                let x0 = (cx - 1 - g.min_gx).max(0) as usize;
                let x1 = (cx + 1 - g.min_gx).min(g.nx as i32 - 1);
                let y0 = (cy - 1 - g.min_gy).max(0) as usize;
                let y1 = (cy + 1 - g.min_gy).min(g.ny as i32 - 1);
                if x1 >= 0 && y1 >= 0 {
                    let x1 = x1 as usize;
                    let y1 = y1 as usize;
                    for gy in y0..=y1 {
                        let row = gy * g.nx;
                        for gx in x0..=x1 {
                            let ci = row + gx;
                            let start = g.off[ci] as usize;
                            let end = g.off[ci + 1] as usize;
                            for &j in &g.idx[start..end] {
                                check_edge(j as usize, &mut best_dist_sq, &mut best_mid);
                            }
                        }
                    }
                }
            } else {
                for j in 0..n {
                    check_edge(j, &mut best_dist_sq, &mut best_mid);
                }
            }
            let best_dist = if best_dist_sq < f64::MAX {
                sqrt_f64(best_dist_sq)
            } else {
                f64::MAX
            };

            if let Some(gap_width) = self.residual_gap_width(best_dist) {
                medial_vertices.push(BeadVertex {
                    x: best_mid[0],
                    y: best_mid[1],
                    z: z_mm,
                    width_mm: gap_width,
                    height_mm: layer_height_mm,
                });
            }
        }

        if medial_vertices.len() >= 2 {
            Some(ExtrusionBeadComponent {
                vertices: crate::ecs_world::BeadVertices::Varied(medial_vertices),
                is_closed_loop: false,
                role_tag: "Perimeter::VariableWidth",
            })
        } else {
            None
        }
    }

    /// Clamps every perimeter bead in `SliceWorld` to $[w_{\min}, w_{\max}]$, returning how
    /// many beads changed.
    ///
    /// This is a safety net for widths produced elsewhere (overhang flow scaling, first-layer
    /// swell); it does not modulate widths by local thickness. Per-contour modulation is
    /// [`Self::modulate_bead_widths`], and medial-axis gap fill is
    /// [`Self::generate_medial_axis_variable_beads`].
    pub fn run_pass(&self, world: &mut SliceWorld) -> usize {
        let mut modulated_count = 0usize;

        for (id, meta) in &world.perimeters {
            if let Some(cur) = self.current_layer {
                if meta.layer_index > cur {
                    break;
                }
                if meta.layer_index != cur {
                    continue;
                }
            }
            if let Some(bead) = world.beads.get_mut(id) {
                if bead.role_tag.starts_with("Perimeter::") && bead.vertices.len() >= 2 {
                    let mut modified = false;
                    bead.vertices.map_attributes(&mut world.bead_styles, |_, width_mm, _| {
                        // Clamp anomalous narrow or blown-out widths to safe limits
                        if *width_mm < self.min_width_mm {
                            *width_mm = self.min_width_mm;
                            modified = true;
                        } else if *width_mm > self.max_width_mm {
                            *width_mm = self.max_width_mm;
                            modified = true;
                        }
                    });
                    if modified {
                        modulated_count += 1;
                    }
                }
            }
        }

        modulated_count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecs_world::PerimeterLoopComponent;
    use alloc::vec;
    use alloc::vec::Vec;

    fn meta(layer: u32, ring: u32) -> PerimeterLoopComponent {
        PerimeterLoopComponent {
            island_id: 1,
            layer_index: layer,
            concentric_ring_index: ring,
            has_upper_neighbor: false,
            has_lower_neighbor: false,
        }
    }

    /// Thin rectangle `[0,0]..[10,1]` (thickness 1.0 mm, in the thin regime).
    fn thin_rect() -> PolygonContour2D {
        PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 1.0], [0.0, 1.0]],
            signed_area_mm2: 10.0,
        }
    }

    /// 1.3 mm thick rectangle `[0,0]..[10,1.3]`: the walls leave a 0.4 mm gap, so this
    /// is the thinnest strip that still justifies a single medial-axis bead.
    fn gap_rect() -> PolygonContour2D {
        PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 1.3], [0.0, 1.3]],
            signed_area_mm2: 13.0,
        }
    }

    /// Thin rectangle with subdivided long edges, > 48 vertices to force the grid path.
    fn thin_subdivided_rect(n_long: usize) -> PolygonContour2D {
        let mut vertices = Vec::new();
        for i in 0..=n_long {
            let x = -10.0 + 20.0 * (i as f64) / (n_long as f64);
            vertices.push([x, -0.65]);
        }
        for i in 0..=n_long {
            let x = 10.0 - 20.0 * (i as f64) / (n_long as f64);
            vertices.push([x, 0.65]);
        }
        PolygonContour2D {
            vertices,
            signed_area_mm2: 26.0,
        }
    }

    #[test]
    fn test_constructors_and_thin_region() {
        let pass = VariableWidthWallPass::new(0.3, 0.6, 0.45);
        assert_eq!(pass.min_width_mm, 0.3);
        assert_eq!(pass.max_width_mm, 0.6);
        assert_eq!(pass.nominal_width_mm, 0.45);
        let d = VariableWidthWallPass::new_default();
        assert_eq!(d, VariableWidthWallPass::new_default());
        // Thin regime is [2*w_min, 2*w_max] = [0.5, 1.3]
        assert!(d.is_thin_region(0.5));
        assert!(d.is_thin_region(1.3));
        assert!(d.is_thin_region(0.8));
        assert!(!d.is_thin_region(0.499));
        assert!(!d.is_thin_region(1.301));
    }

    #[test]
    fn test_distance_point_to_segment_degenerate_and_normal() {
        // Degenerate segment (a == b) takes the squared-distance branch.
        let d =
            VariableWidthWallPass::distance_point_to_segment([1.0, 1.0], [0.0, 0.0], [0.0, 0.0]);
        assert!((d - 2.0f64.sqrt()).abs() < 1e-9);
        // Normal projection onto the segment.
        let d2 =
            VariableWidthWallPass::distance_point_to_segment([5.0, 3.0], [0.0, 0.0], [10.0, 0.0]);
        assert!((d2 - 3.0).abs() < 1e-9);
        // Projection clamped beyond an endpoint.
        let d3 =
            VariableWidthWallPass::distance_point_to_segment([-4.0, 0.0], [0.0, 0.0], [10.0, 0.0]);
        assert!((d3 - 4.0).abs() < 1e-9);
    }

    #[test]
    fn test_residual_gap_width_only_fills_uncovered_strip() {
        let pass = VariableWidthWallPass::new_default();
        // Two 0.45 mm walls own 0.9 mm of every feature.
        assert_eq!(pass.residual_gap_width(0.8), None);
        assert_eq!(pass.residual_gap_width(0.9), None);
        assert_eq!(pass.residual_gap_width(1.0), None); // 0.1 mm gap is below the nozzle floor
        let gap = pass
            .residual_gap_width(1.3)
            .expect("1.3 mm leaves a 0.4 mm gap");
        assert!((gap - 0.4).abs() < 1e-9, "gap={gap}");
        assert_eq!(pass.residual_gap_width(1.6), None); // 0.7 mm gap needs more than one bead
    }

    #[test]
    fn test_medial_axis_beads_skip_walled_thin_strip() {
        // A 0.8 mm strip is fully covered by its two walls; adding a full-thickness
        // medial bead there would re-extrude the walls' own volume.
        let pass = VariableWidthWallPass::new_default();
        let strip = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 0.8], [0.0, 0.8]],
            signed_area_mm2: 8.0,
        };
        assert!(pass
            .generate_medial_axis_variable_beads(&strip, 0.2, 0.2)
            .is_empty());
    }

    #[test]
    fn test_compute_local_thickness_variants() {
        let pass = VariableWidthWallPass::new_default();

        // Fewer than 3 vertices -> nominal * 2
        let degenerate = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [1.0, 0.0]],
            signed_area_mm2: 0.0,
        };
        assert_eq!(
            pass.compute_local_thickness([0.0, 0.0], &degenerate, None),
            pass.nominal_width_mm * 2.0
        );

        // Interior point of a thin rect: nearest opposing edge is 0.5 mm away.
        let rect = thin_rect();
        let d = pass.compute_local_thickness([5.0, 0.5], &rect, None);
        assert!((d - 0.5).abs() < 1e-6, "d={d}");

        // With ignore_vertex_idx set, adjacent edges are skipped but an opposing edge
        // still yields a finite distance.
        let d_ignored = pass.compute_local_thickness([5.0, 0.5], &rect, Some(0));
        assert!(d_ignored < f64::MAX);

        // A triangle with every edge skipped by the ignore set falls back to nominal * 2.
        let tri = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [5.0, 5.0]],
            signed_area_mm2: 25.0,
        };
        assert_eq!(
            pass.compute_local_thickness([5.0, 1.0], &tri, Some(0)),
            pass.nominal_width_mm * 2.0
        );
    }

    #[test]
    fn test_modulate_bead_widths_thin_and_non_thin() {
        let pass = VariableWidthWallPass::new_default();
        let rect = thin_rect();
        let mut bead = ExtrusionBeadComponent {
            vertices: vec![
                // Mid-line point: thickness 0.5 -> thin -> target 0.25
                BeadVertex {
                    x: 5.0,
                    y: 0.5,
                    z: 0.2,
                    width_mm: 0.45,
                    height_mm: 0.2,
                },
                // Near-edge point: thickness 0.2 -> not thin -> unchanged
                BeadVertex {
                    x: 5.0,
                    y: 0.2,
                    z: 0.2,
                    width_mm: 0.45,
                    height_mm: 0.2,
                },
            ].into(),
            is_closed_loop: false,
            role_tag: "Perimeter::Outer",
        };
        pass.modulate_bead_widths(&mut bead, &rect);
        assert!(
            (bead.vertices[0].width_mm - 0.25).abs() < 1e-6,
            "w0={}",
            bead.vertices[0].width_mm
        );
        assert!((bead.vertices[1].width_mm - 0.45).abs() < 1e-6);
    }

    #[test]
    fn test_medial_axis_beads_split_push_and_clear() {
        let pass = VariableWidthWallPass::new_default();

        // L-shape with a long bottom strip (many vertices) and a vertical strip far away.
        // The jump from the bottom strip's medial points to the vertical strip's medial
        // points exceeds 3.0 mm, triggering the split-with-push branch.
        let subdivided_l = PolygonContour2D {
            vertices: vec![
                [0.0, 0.0],
                [2.0, 0.0],
                [4.0, 0.0],
                [6.0, 0.0],
                [8.0, 0.0],
                [10.0, 0.0],
                [10.0, 1.3],
                [9.0, 1.3],
                [1.3, 1.3],
                [1.3, 3.0],
                [1.3, 5.0],
                [1.3, 7.0],
                [1.3, 9.0],
                [1.3, 10.0],
                [0.0, 10.0],
            ],
            signed_area_mm2: 0.0,
        };
        let beads = pass.generate_medial_axis_variable_beads(&subdivided_l, 0.2, 0.2);
        // Should produce at least one bead (the bottom strip)
        assert!(
            !beads.is_empty(),
            "expected at least one bead, got {}",
            beads.len()
        );
        for b in &beads {
            assert_eq!(b.role_tag, "Perimeter::VariableWidth");
            assert!(!b.is_closed_loop);
            assert!(b.vertices.len() >= 2);
        }
    }

    #[test]
    fn test_medial_axis_beads_grid_path_large_contour() {
        let pass = VariableWidthWallPass::new_default();
        let contour = thin_subdivided_rect(30);
        assert!(contour.vertices.len() > 48);
        let beads = pass.generate_medial_axis_variable_beads(&contour, 0.2, 0.2);
        assert!(!beads.is_empty());
        for b in &beads {
            assert_eq!(b.role_tag, "Perimeter::VariableWidth");
            for v in &b.vertices {
                assert!(v.width_mm >= pass.min_width_mm && v.width_mm <= pass.max_width_mm);
            }
        }
    }

    #[test]
    fn test_medial_axis_beads_too_few_vertices() {
        let pass = VariableWidthWallPass::new_default();
        let tri = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
            signed_area_mm2: 0.5,
        };
        assert!(pass
            .generate_medial_axis_variable_beads(&tri, 0.2, 0.2)
            .is_empty());
        assert!(pass
            .generate_medial_axis_variable_bead(&tri, 0.2, 0.2)
            .is_none());
    }

    #[test]
    fn test_medial_axis_beads_duplicate_vertex_degenerate_edge() {
        // Duplicate consecutive vertices create a zero-length edge, exercising the
        // `else { 0.5 }` projection branch.
        let pass = VariableWidthWallPass::new_default();
        let contour = PolygonContour2D {
            vertices: vec![
                [0.0, 0.0],
                [10.0, 0.0],
                [10.0, 0.0],
                [10.0, 1.3],
                [0.0, 1.3],
            ],
            signed_area_mm2: 13.0,
        };
        let beads = pass.generate_medial_axis_variable_beads(&contour, 0.2, 0.2);
        for b in &beads {
            assert_eq!(b.role_tag, "Perimeter::VariableWidth");
        }
    }

    #[test]
    fn test_single_medial_axis_bead_grid_and_none() {
        let pass = VariableWidthWallPass::new_default();

        // Grid path (n > 48) produces a single bead.
        let contour = thin_subdivided_rect(30);
        let bead = pass.generate_medial_axis_variable_bead(&contour, 0.2, 0.2);
        assert!(bead.is_some());
        assert_eq!(bead.unwrap().role_tag, "Perimeter::VariableWidth");

        // A large square has no thin regions -> None.
        let big = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };
        assert!(pass
            .generate_medial_axis_variable_bead(&big, 0.2, 0.2)
            .is_none());

        // Non-grid path (n <= 48) on a strip with a residual gap produces a bead.
        let thin = gap_rect();
        let bead2 = pass.generate_medial_axis_variable_bead(&thin, 0.2, 0.2);
        assert!(bead2.is_some());

        // A 1.0 mm strip is entirely covered by its two 0.45 mm walls: no gap, no bead.
        let walled = thin_rect();
        assert!(pass
            .generate_medial_axis_variable_bead(&walled, 0.2, 0.2)
            .is_none());
    }

    #[test]
    fn test_run_pass_clamps_anomalous_widths() {
        let pass = VariableWidthWallPass::new_default();
        let mut world = SliceWorld::new();

        let narrow = world.spawn_perimeter(
            meta(0, 0),
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.10,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 1.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.10,
                        height_mm: 0.2,
                    },
                ].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        let wide = world.spawn_perimeter(
            meta(0, 1),
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.90,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 1.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.90,
                        height_mm: 0.2,
                    },
                ].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Inner",
            },
        );
        let non_perim = world.spawn_perimeter(
            meta(0, 2),
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.10,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 1.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.10,
                        height_mm: 0.2,
                    },
                ].into(),
                is_closed_loop: false,
                role_tag: "Infill::Grid",
            },
        );
        let single = world.spawn_perimeter(
            meta(0, 3),
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.2,
                    width_mm: 0.10,
                    height_mm: 0.2,
                }].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );

        let count = pass.run_pass(&mut world);
        assert_eq!(count, 2);
        assert_eq!(world.beads[&narrow].vertices[0].width_mm, pass.min_width_mm);
        assert_eq!(world.beads[&wide].vertices[0].width_mm, pass.max_width_mm);
        // Non-perimeter role untouched
        assert_eq!(world.beads[&non_perim].vertices[0].width_mm, 0.10);
        // Single-vertex bead untouched
        assert_eq!(world.beads[&single].vertices[0].width_mm, 0.10);
    }
}
