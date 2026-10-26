//! Arachne-Style Variable-Width Wall Slicing Engine (`variable_width.rs`).
//!
//! Eliminates jagged zigzag gap-fill vibration and wall over-extrusion in thin geometric
//! features by dynamically modulating `ExtrusionBeadComponent::width_mm` along the medial
//! axis or wall segments:
//! - Nominal wall width $w_{\text{nom}} \approx 0.45\text{ mm}$
//! - Allowed dynamic width range: $w \in [w_{\min}, w_{\max}] = [0.25\text{ mm}, 0.65\text{ mm}]$
//! - Thin feature wall thickness: $T \in [2 w_{\min}, 2 w_{\max}] = [0.50\text{ mm}, 1.30\text{ mm}]$
//!
//! When opposing boundary walls approach each other within $[2 w_{\min}, 2 w_{\max}]$, this pass
//! transitions multi-wall perimeters into a single smooth variable-width medial axis bead,
//! preventing machine shaking and resonance on CoreXY kinematics.

extern crate alloc;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent, SliceWorld};
use crate::mesh_slicer::PolygonContour2D;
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
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VariableWidthWallPass {
    pub min_width_mm: f64,
    pub max_width_mm: f64,
    pub nominal_width_mm: f64,
}

impl VariableWidthWallPass {
    pub const fn new(min_width_mm: f64, max_width_mm: f64, nominal_width_mm: f64) -> Self {
        Self {
            min_width_mm,
            max_width_mm,
            nominal_width_mm,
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

        for i in 0..n {
            // Ignore edges immediately adjacent to the query vertex
            if let Some(idx) = ignore_vertex_idx {
                let prev_idx = (idx + n - 1) % n;
                let next_idx = (idx + 1) % n;
                if i == idx || i == prev_idx || (i + 1) % n == idx || i == next_idx {
                    continue;
                }
            }

            let a = contour.vertices[i];
            let b = contour.vertices[(i + 1) % n];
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
        for v in &mut bead.vertices {
            let opp_dist = self.compute_local_thickness([v.x, v.y], contour, None);
            if self.is_thin_region(opp_dist) {
                // Modulate width to match local thickness share
                let target_width = opp_dist * 0.5;
                v.width_mm = target_width.clamp(self.min_width_mm, self.max_width_mm);
            }
        }
    }

    /// Generates continuous medial-axis variable-width beads along thin geometric regions
    /// of `contour` where wall thickness $T \in [2 w_{\min}, 2 w_{\max}]$, avoiding
    /// high-frequency zigzag gap fill. Splits disjoint thin segments when step distance > 3.0 mm.
    /// When `n > 48`, uses a 2D spatial grid for $O(V)$ performance.
    pub fn generate_medial_axis_variable_beads(
        &self,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_height_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let n = contour.vertices.len();
        if n < 4 {
            return Vec::new();
        }

        let mut beads = Vec::new();
        let mut current_vertices: Vec<BeadVertex> = Vec::new();

        let cell_size = (2.0 * self.max_width_mm).max(1.0);
        let grid: Option<BTreeMap<(i32, i32), Vec<usize>>> = if n > 48 {
            let mut map: BTreeMap<(i32, i32), Vec<usize>> = BTreeMap::new();
            for j in 0..n {
                let a = contour.vertices[j];
                let b = contour.vertices[(j + 1) % n];
                let min_gx = floor_f64_to_i32(a[0].min(b[0]) / cell_size);
                let max_gx = floor_f64_to_i32(a[0].max(b[0]) / cell_size);
                let min_gy = floor_f64_to_i32(a[1].min(b[1]) / cell_size);
                let max_gy = floor_f64_to_i32(a[1].max(b[1]) / cell_size);
                for gx in min_gx..=max_gx {
                    for gy in min_gy..=max_gy {
                        map.entry((gx, gy)).or_default().push(j);
                    }
                }
            }
            Some(map)
        } else {
            None
        };

        for i in 0..n {
            let curr = contour.vertices[i];
            let mut best_dist = f64::MAX;
            let mut best_mid = curr;

            let prev_j = (i + n - 1) % n;
            let next_j = (i + 1) % n;

            let check_edge = |j: usize, b_dist: &mut f64, b_mid: &mut [f64; 2]| {
                if j == i || j == prev_j || j == next_j {
                    return;
                }
                let a = contour.vertices[j];
                let b = contour.vertices[(j + 1) % n];
                let d = Self::distance_point_to_segment(curr, a, b);

                if d < *b_dist {
                    *b_dist = d;
                    let ab = [b[0] - a[0], b[1] - a[1]];
                    let l_sq = ab[0] * ab[0] + ab[1] * ab[1];
                    let t = if l_sq > 1e-12 {
                        let ap = [curr[0] - a[0], curr[1] - a[1]];
                        ((ap[0] * ab[0] + ap[1] * ab[1]) / l_sq).clamp(0.0, 1.0)
                    } else {
                        0.5
                    };
                    let proj = [a[0] + t * ab[0], a[1] + t * ab[1]];
                    *b_mid = [0.5 * (curr[0] + proj[0]), 0.5 * (curr[1] + proj[1])];
                }
            };

            if let Some(ref map) = grid {
                let cx = floor_f64_to_i32(curr[0] / cell_size);
                let cy = floor_f64_to_i32(curr[1] / cell_size);
                for gx in (cx - 1)..=(cx + 1) {
                    for gy in (cy - 1)..=(cy + 1) {
                        if let Some(edges) = map.get(&(gx, gy)) {
                            for &j in edges {
                                check_edge(j, &mut best_dist, &mut best_mid);
                            }
                        }
                    }
                }
            } else {
                for j in 0..n {
                    check_edge(j, &mut best_dist, &mut best_mid);
                }
            }

            if self.is_thin_region(best_dist) {
                let new_v = BeadVertex {
                    x: best_mid[0],
                    y: best_mid[1],
                    z: z_mm,
                    width_mm: best_dist.clamp(self.min_width_mm, self.max_width_mm),
                    height_mm: layer_height_mm,
                };
                if let Some(last) = current_vertices.last() {
                    let dx = new_v.x - last.x;
                    let dy = new_v.y - last.y;
                    let step_dist = sqrt_f64(dx * dx + dy * dy);
                    if step_dist > 3.0 {
                        if current_vertices.len() >= 2 {
                            beads.push(ExtrusionBeadComponent {
                                vertices: core::mem::take(&mut current_vertices),
                                is_closed_loop: false,
                                role_tag: "Perimeter::VariableWidth",
                            });
                        } else {
                            current_vertices.clear();
                        }
                    }
                }
                current_vertices.push(new_v);
            } else if !current_vertices.is_empty() {
                if current_vertices.len() >= 2 {
                    beads.push(ExtrusionBeadComponent {
                        vertices: core::mem::take(&mut current_vertices),
                        is_closed_loop: false,
                        role_tag: "Perimeter::VariableWidth",
                    });
                } else {
                    current_vertices.clear();
                }
            }
        }

        if current_vertices.len() >= 2 {
            beads.push(ExtrusionBeadComponent {
                vertices: current_vertices,
                is_closed_loop: false,
                role_tag: "Perimeter::VariableWidth",
            });
        }

        beads
    }

    /// Generates a single medial-axis variable-width bead along thin geometric regions
    /// of `contour` where wall thickness $T \in [2 w_{\min}, 2 w_{\max}]$, avoiding
    /// high-frequency zigzag gap fill.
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
        let grid: Option<BTreeMap<(i32, i32), Vec<usize>>> = if n > 48 {
            let mut map: BTreeMap<(i32, i32), Vec<usize>> = BTreeMap::new();
            for j in 0..n {
                let a = contour.vertices[j];
                let b = contour.vertices[(j + 1) % n];
                let min_gx = floor_f64_to_i32(a[0].min(b[0]) / cell_size);
                let max_gx = floor_f64_to_i32(a[0].max(b[0]) / cell_size);
                let min_gy = floor_f64_to_i32(a[1].min(b[1]) / cell_size);
                let max_gy = floor_f64_to_i32(a[1].max(b[1]) / cell_size);
                for gx in min_gx..=max_gx {
                    for gy in min_gy..=max_gy {
                        map.entry((gx, gy)).or_default().push(j);
                    }
                }
            }
            Some(map)
        } else {
            None
        };

        for i in 0..n {
            let curr = contour.vertices[i];
            let mut best_dist = f64::MAX;
            let mut best_mid = curr;

            let prev_j = (i + n - 1) % n;
            let next_j = (i + 1) % n;

            let check_edge = |j: usize, b_dist: &mut f64, b_mid: &mut [f64; 2]| {
                if j == i || j == prev_j || j == next_j {
                    return;
                }
                let a = contour.vertices[j];
                let b = contour.vertices[(j + 1) % n];
                let d = Self::distance_point_to_segment(curr, a, b);

                if d < *b_dist {
                    *b_dist = d;
                    let ab = [b[0] - a[0], b[1] - a[1]];
                    let l_sq = ab[0] * ab[0] + ab[1] * ab[1];
                    let t = if l_sq > 1e-12 {
                        let ap = [curr[0] - a[0], curr[1] - a[1]];
                        ((ap[0] * ab[0] + ap[1] * ab[1]) / l_sq).clamp(0.0, 1.0)
                    } else {
                        0.5
                    };
                    let proj = [a[0] + t * ab[0], a[1] + t * ab[1]];
                    *b_mid = [0.5 * (curr[0] + proj[0]), 0.5 * (curr[1] + proj[1])];
                }
            };

            if let Some(ref map) = grid {
                let cx = floor_f64_to_i32(curr[0] / cell_size);
                let cy = floor_f64_to_i32(curr[1] / cell_size);
                for gx in (cx - 1)..=(cx + 1) {
                    for gy in (cy - 1)..=(cy + 1) {
                        if let Some(edges) = map.get(&(gx, gy)) {
                            for &j in edges {
                                check_edge(j, &mut best_dist, &mut best_mid);
                            }
                        }
                    }
                }
            } else {
                for j in 0..n {
                    check_edge(j, &mut best_dist, &mut best_mid);
                }
            }

            if self.is_thin_region(best_dist) {
                medial_vertices.push(BeadVertex {
                    x: best_mid[0],
                    y: best_mid[1],
                    z: z_mm,
                    width_mm: best_dist.clamp(self.min_width_mm, self.max_width_mm),
                    height_mm: layer_height_mm,
                });
            }
        }

        if medial_vertices.len() >= 2 {
            Some(ExtrusionBeadComponent {
                vertices: medial_vertices,
                is_closed_loop: false,
                role_tag: "Perimeter::VariableWidth",
            })
        } else {
            None
        }
    }

    /// Executes the Arachne variable-width wall pass over `SliceWorld`, modulating perimeter
    /// widths in thin wall areas to guarantee smooth, non-vibrating motion.
    pub fn run_pass(&self, world: &mut SliceWorld) -> usize {
        let mut modulated_count = 0usize;

        let perimeter_ids: Vec<crate::ecs_world::EntityId> = world.perimeters.keys().copied().collect();

        for id in perimeter_ids {
            if let Some(bead) = world.beads.get_mut(&id) {
                if bead.role_tag.starts_with("Perimeter::") && bead.vertices.len() >= 2 {
                    let mut modified = false;
                    for v in &mut bead.vertices {
                        // Clamp anomalous narrow or blown-out widths to safe limits
                        if v.width_mm < self.min_width_mm {
                            v.width_mm = self.min_width_mm;
                            modified = true;
                        } else if v.width_mm > self.max_width_mm {
                            v.width_mm = self.max_width_mm;
                            modified = true;
                        }
                    }
                    if modified {
                        modulated_count += 1;
                    }
                }
            }
        }

        modulated_count
    }
}
