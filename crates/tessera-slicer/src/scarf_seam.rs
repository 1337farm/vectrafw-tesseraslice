//! Scarf-Joint Seam & Non-Planar Flow Ramp Pass (`scarf_seam.rs`).
//!
//! Eliminates visible vertical Z-seam ridges on closed outer perimeters (`concentric_ring_index == 0`)
//! by applying a linear scarf-joint flow & height taper over the final closure segment
//! ($L_{\text{scarf}} \approx 4.0\text{ mm}$), ensuring constant total volumetric cross-section
//! across the overlapping start/end wedge.

extern crate alloc;
use alloc::vec::Vec;
use crate::ecs_world::{BeadVertex, EntityId, SliceWorld};

/// Scarf-Joint Seam Pass operating over `SliceWorld` outer perimeters.
pub struct ScarfJointSeamPass {
    /// Total arc length of the tapered scarf overlap ($4.0\text{ mm}$ default).
    pub scarf_length_mm: f64,
    /// Number of discrete ramp steps subdivided across each scarf ramp.
    pub ramp_subdivisions: usize,
    /// Scarf joint ramp slope angle in degrees ($3.5^\circ$ default).
    pub slope_angle_deg: f64,
    /// Optional active layer index guard to prevent re-mutating entities in the sliding window.
    pub current_layer: Option<u32>,
}

impl ScarfJointSeamPass {
    pub const fn new_default() -> Self {
        Self {
            scarf_length_mm: 4.0,
            ramp_subdivisions: 4,
            slope_angle_deg: 3.5,
            current_layer: None,
        }
    }

    pub const fn with_layer(
        scarf_length_mm: f64,
        ramp_subdivisions: usize,
        slope_angle_deg: f64,
        current_layer: u32,
    ) -> Self {
        Self {
            scarf_length_mm,
            ramp_subdivisions,
            slope_angle_deg,
            current_layer: Some(current_layer),
        }
    }

    /// Applies a continuous 3.5 deg complementary scarf-joint flow taper to all closed outer perimeters on layers $\ge 1$.
    pub fn run_pass(&self, world: &mut SliceWorld) -> usize {
        let outer_ids: Vec<EntityId> = world
            .perimeters
            .iter()
            .filter(|(_, m)| {
                if let Some(cur) = self.current_layer {
                    if m.layer_index != cur {
                        return false;
                    }
                }
                m.concentric_ring_index == 0 && m.layer_index >= 1
            })
            .map(|(id, _)| *id)
            .collect();

        let mut modified = 0usize;
        let steps = self.ramp_subdivisions.max(2);

        for id in outer_ids {
            if let Some(bead) = world.beads.get_mut(&id) {
                if !bead.is_closed_loop || bead.vertices.len() < 3 {
                    continue;
                }

                // Compute total loop perimeter arc length
                let n = bead.vertices.len();
                let mut total_perimeter_len = 0.0f64;
                for i in 0..n.saturating_sub(1) {
                    let dx = bead.vertices[i + 1].x - bead.vertices[i].x;
                    let dy = bead.vertices[i + 1].y - bead.vertices[i].y;
                    total_perimeter_len += vectra_core::math::sqrt_f64(dx * dx + dy * dy);
                }

                if total_perimeter_len <= 2.0 * self.scarf_length_mm {
                    continue;
                }

                let scarf_len = self.scarf_length_mm;
                let z0 = bead.vertices[0].z - bead.vertices[0].height_mm;
                let h_layer = bead.vertices[0].height_mm;
                let w = bead.vertices[0].width_mm;

                // We will append the new vertices to the END of `bead.vertices`
                // while reading from the original first `n` vertices.
                // This reuses the exact same Vec allocation, executing in-place.

                let path_interp = |target_s: f64, orig_vertices: &[BeadVertex]| -> BeadVertex {
                    if target_s <= 0.0 {
                        return orig_vertices[0];
                    }
                    if target_s >= total_perimeter_len {
                        return orig_vertices[n - 1];
                    }
                    let mut s = 0.0;
                    for i in 0..n - 1 {
                        let dx = orig_vertices[i + 1].x - orig_vertices[i].x;
                        let dy = orig_vertices[i + 1].y - orig_vertices[i].y;
                        let len = vectra_core::math::sqrt_f64(dx * dx + dy * dy);
                        if s + len >= target_s {
                            let t = (target_s - s) / len;
                            let mut v = orig_vertices[i];
                            v.x += t * dx;
                            v.y += t * dy;
                            return v;
                        }
                        s += len;
                    }
                    orig_vertices[n - 1]
                };

                // 1. Lead-In Wedge: 0 -> scarf_len
                for s_step in 0..=steps {
                    let s = (s_step as f64) * scarf_len / (steps as f64);
                    let mut v = path_interp(s, &bead.vertices[0..n]);
                    let alpha = s / scarf_len;
                    let height = h_layer * alpha;
                    v.z = z0 + height;
                    v.height_mm = height;
                    v.width_mm = w;
                    bead.vertices.push(v);
                }

                // 2. Full Body: L_scarf -> total_perimeter_len
                let mut v_idx = 1;
                let mut s_accum = 0.0;
                while v_idx < n {
                    let dx = bead.vertices[v_idx].x - bead.vertices[v_idx - 1].x;
                    let dy = bead.vertices[v_idx].y - bead.vertices[v_idx - 1].y;
                    s_accum += vectra_core::math::sqrt_f64(dx * dx + dy * dy);

                    if s_accum > scarf_len {
                        let mut v = bead.vertices[v_idx];
                        v.z = z0 + h_layer;
                        v.height_mm = h_layer;
                        bead.vertices.push(v);
                    }
                    v_idx += 1;
                }

                // 3. Lead-Out Overlap Wedge
                for s_step in 1..=steps {
                    let s = (s_step as f64) * scarf_len / (steps as f64);
                    let mut v = path_interp(s, &bead.vertices[0..n]);
                    let beta = 1.0 - (s / scarf_len);
                    let height = h_layer * beta;
                    v.z = z0 + h_layer;
                    v.height_mm = height;
                    v.width_mm = w;
                    bead.vertices.push(v);
                }

                // Now remove the original `n` vertices from the front
                bead.vertices.drain(0..n);

                modified += 1;
            }
        }
        modified
    }
}
