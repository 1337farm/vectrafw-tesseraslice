//! First-Layer Rheology & Tangential Guillotine Shear Wipe Engine (`first_layer_rheology.rs`).
//!
//! Optimizes PEI spring-steel adhesion and prevents nozzle-to-ridge collisions on Layers 0–2:
//! 1. Superheated First-Layer Wetting Profile ($+12^\circ\text{C}$ nozzle boost on Layer 0, part fan = `0`).
//! 2. Hydrostatic De-Squish Relief on Layers 1–2 (reduces bead width by $6\%$ to prevent over-extrusion
//!    ridges caused by Layer 0 PEI squish).
//! 3. Zero-Lift Tangential Guillotine Shear Wipe appended at closed-loop seams to shear viscoelastic
//!    polymer strands cleanly without Z-hop stringing.

use crate::ecs_world::{BeadVertex, SliceWorld};

/// Rheology & Seam Closure Slicing Pass for Layers 0–2.
pub struct FirstLayerRheologyPass {
    /// Superheated nozzle temperature delta ($^\circ\text{C}$) applied during Layer 0 wetting.
    pub first_layer_temp_boost_c: f32,
    /// Hydrostatic de-squish flow multiplier applied on Layers 1 and 2 (`0.94`).
    pub layer_1_2_desquish_ratio: f64,
    /// Tangential guillotine wipe chord length (mm) appended at closed loop ends.
    pub guillotine_wipe_length_mm: f64,
}

impl FirstLayerRheologyPass {
    pub const fn new_default() -> Self {
        Self {
            first_layer_temp_boost_c: 12.0,
            layer_1_2_desquish_ratio: 0.94,
            guillotine_wipe_length_mm: 1.60,
        }
    }

    /// Computes the target nozzle temperature ($^\circ\text{C}$) and part cooling fan PWM (`0..=255`)
    /// for `layer_index`.
    #[inline(always)]
    pub fn thermal_profile_for_layer(
        &self,
        base_nozzle_temp_c: f32,
        base_fan_pwm: u8,
        layer_index: u32,
    ) -> (f32, u8) {
        if layer_index == 0 {
            ((base_nozzle_temp_c + self.first_layer_temp_boost_c).min(280.0), 0)
        } else if layer_index == 1 {
            (base_nozzle_temp_c, base_fan_pwm / 2)
        } else {
            (base_nozzle_temp_c, base_fan_pwm)
        }
    }

    /// Applies hydrostatic de-squish relief on Layers 1–2 and appends a zero-lift tangential
    /// guillotine shear wipe vertex to closed perimeter loops.
    pub fn run_pass(&self, world: &mut SliceWorld) {
        for (id, meta) in &world.perimeters {
            let Some(bead) = world.beads.get_mut(id) else {
                continue;
            };

            if meta.layer_index == 1 || meta.layer_index == 2 {
                for v in &mut bead.vertices {
                    v.width_mm *= self.layer_1_2_desquish_ratio;
                }
            }

            if bead.is_closed_loop && bead.vertices.len() >= 2 {
                let first = bead.vertices[0];
                let second = bead.vertices[1];
                let dx = second.x - first.x;
                let dy = second.y - first.y;
                let norm = vectra_core::math::sqrt_f64(dx * dx + dy * dy).max(1e-6);

                // Compute feature diameter bounding box
                let mut min_x = first.x;
                let mut max_x = first.x;
                let mut min_y = first.y;
                let mut max_y = first.y;
                for v in &bead.vertices {
                    if v.x < min_x { min_x = v.x; }
                    if v.x > max_x { max_x = v.x; }
                    if v.y < min_y { min_y = v.y; }
                    if v.y > max_y { max_y = v.y; }
                }
                let feat_dia = (max_x - min_x).max(max_y - min_y);
                let wipe_len = self.guillotine_wipe_length_mm.min(0.5 * feat_dia);

                let wipe_vertex = BeadVertex {
                    x: first.x + (dx / norm) * wipe_len,
                    y: first.y + (dy / norm) * wipe_len,
                    z: first.z, // Zero-lift tangential shear wipe
                    width_mm: 0.0, // Zero extrusion during guillotine shear wipe
                    height_mm: first.height_mm,
                };
                bead.vertices.push(wipe_vertex);
            }
        }
    }
}
