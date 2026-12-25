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
    /// Optional active layer index guard to prevent re-mutating entities in the sliding window.
    pub current_layer: Option<u32>,
}

impl FirstLayerRheologyPass {
    pub const fn new_default() -> Self {
        Self {
            first_layer_temp_boost_c: 12.0,
            layer_1_2_desquish_ratio: 0.94,
            guillotine_wipe_length_mm: 1.60,
            current_layer: None,
        }
    }

    pub const fn with_layer(current_layer: u32) -> Self {
        Self {
            first_layer_temp_boost_c: 12.0,
            layer_1_2_desquish_ratio: 0.94,
            guillotine_wipe_length_mm: 1.60,
            current_layer: Some(current_layer),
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
            (
                (base_nozzle_temp_c + self.first_layer_temp_boost_c).min(280.0),
                0,
            )
        } else if layer_index == 1 {
            (base_nozzle_temp_c, base_fan_pwm / 2)
        } else {
            (base_nozzle_temp_c, base_fan_pwm)
        }
    }

    /// Applies hydrostatic de-squish relief on Layers 1–2 and appends a zero-lift tangential
    /// guillotine shear wipe vertex to closed perimeter loops.
    ///
    /// The wipe chord is clamped to 25% of the loop's own perimeter so that small features
    /// (tiny holes, mouse-ear pads, short seam repairs) never receive a wipe vertex that
    /// overshoots the feature boundary and drags the nozzle through unprinted space.
    pub fn run_pass(&self, world: &mut SliceWorld) {
        for (id, meta) in &world.perimeters {
            if let Some(cur) = self.current_layer {
                if meta.layer_index != cur {
                    continue;
                }
            }
            let Some(bead) = world.beads.get_mut(id) else {
                continue;
            };

            if meta.layer_index == 0 {
                continue;
            }
            if meta.layer_index == 1 || meta.layer_index == 2 {
                let ratio = self.layer_1_2_desquish_ratio;
                bead.vertices
                    .map_attributes(&mut world.bead_styles, |_, w, _| {
                        *w *= ratio;
                    });
            }

            // Guillotine shear wipe is strictly forbidden on layer 0: bed contact must not be disrupted
            // by zero-lift wipes across delicate bottom features (such as engraved text) (CLAIM-221).
            if meta.layer_index >= 1 && bead.is_closed_loop && bead.vertices.len() >= 2 {
                let n = bead.vertices.len();
                let (wx, wy) = match &bead.vertices {
                    crate::ecs_world::BeadVertices::Span { start, len, .. } => {
                        let xy = world.bead_styles.span_slice(*start, *len);
                        let mut loop_perimeter_mm = 0.0f64;
                        for w in 0..(n - 1) {
                            let dx = xy[w + 1][0] - xy[w][0];
                            let dy = xy[w + 1][1] - xy[w][1];
                            loop_perimeter_mm += vectra_core::math::sqrt_f64(dx * dx + dy * dy);
                        }
                        let dx = xy[1][0] - xy[0][0];
                        let dy = xy[1][1] - xy[0][1];
                        let first_seg_len = vectra_core::math::sqrt_f64(dx * dx + dy * dy);
                        let wipe_len_mm = self
                            .guillotine_wipe_length_mm
                            .min(0.25 * loop_perimeter_mm)
                            .min(first_seg_len);
                        let norm = first_seg_len.max(1e-6);
                        (xy[0][0] + (dx / norm) * wipe_len_mm, xy[0][1] + (dy / norm) * wipe_len_mm)
                    }
                    crate::ecs_world::BeadVertices::Uniform { xy, .. } => {
                        let mut loop_perimeter_mm = 0.0f64;
                        for w in 0..(n - 1) {
                            let dx = xy[w + 1][0] - xy[w][0];
                            let dy = xy[w + 1][1] - xy[w][1];
                            loop_perimeter_mm += vectra_core::math::sqrt_f64(dx * dx + dy * dy);
                        }
                        let dx = xy[1][0] - xy[0][0];
                        let dy = xy[1][1] - xy[0][1];
                        let first_seg_len = vectra_core::math::sqrt_f64(dx * dx + dy * dy);
                        let wipe_len_mm = self
                            .guillotine_wipe_length_mm
                            .min(0.25 * loop_perimeter_mm)
                            .min(first_seg_len);
                        let norm = first_seg_len.max(1e-6);
                        (xy[0][0] + (dx / norm) * wipe_len_mm, xy[0][1] + (dy / norm) * wipe_len_mm)
                    }
                    crate::ecs_world::BeadVertices::Varied(verts) => {
                        let mut loop_perimeter_mm = 0.0f64;
                        for w in 0..(n - 1) {
                            let dx = verts[w + 1].x - verts[w].x;
                            let dy = verts[w + 1].y - verts[w].y;
                            loop_perimeter_mm += vectra_core::math::sqrt_f64(dx * dx + dy * dy);
                        }
                        let first = verts[0];
                        let second = verts[1];
                        let dx = second.x - first.x;
                        let dy = second.y - first.y;
                        let first_seg_len = vectra_core::math::sqrt_f64(dx * dx + dy * dy);
                        let wipe_len_mm = self
                            .guillotine_wipe_length_mm
                            .min(0.25 * loop_perimeter_mm)
                            .min(first_seg_len);
                        let norm = first_seg_len.max(1e-6);
                        (first.x + (dx / norm) * wipe_len_mm, first.y + (dy / norm) * wipe_len_mm)
                    }
                };
                match &mut bead.vertices {
                    crate::ecs_world::BeadVertices::Span { start, len, style_idx } => {
                        if world.bead_styles.try_append_span_wipe(*start, *len, [wx, wy]) {
                            *len += 1;
                            let mut s = world.bead_styles.get(*style_idx);
                            s.last_width_mul = 0.0;
                            *style_idx = world.bead_styles.intern(s);
                        } else {
                            let mut xy = world.bead_styles.span_slice(*start, *len).to_vec();
                            xy.push([wx, wy]);
                            let mut s = world.bead_styles.get(*style_idx);
                            s.last_width_mul = 0.0;
                            let new_idx = world.bead_styles.intern(s);
                            bead.vertices = crate::ecs_world::BeadVertices::Uniform { xy, style_idx: new_idx };
                        }
                    }
                    crate::ecs_world::BeadVertices::Uniform { xy, style_idx } => {
                        xy.push([wx, wy]);
                        let mut s = world.bead_styles.get(*style_idx);
                        s.last_width_mul = 0.0;
                        *style_idx = world.bead_styles.intern(s);
                    }
                    crate::ecs_world::BeadVertices::Varied(verts) => {
                        let first = verts[0];
                        verts.push(BeadVertex {
                            x: wx,
                            y: wy,
                            z: first.z,    // Zero-lift tangential shear wipe
                            width_mm: 0.0, // Zero extrusion during guillotine shear wipe
                            height_mm: first.height_mm,
                        });
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecs_world::{
        BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld,
    };
    use alloc::vec;

    #[test]
    fn test_thermal_profile_for_layer() {
        let r = FirstLayerRheologyPass::new_default();
        let (t0, f0) = r.thermal_profile_for_layer(215.0, 100, 0);
        assert!((t0 - 227.0).abs() < 1e-6);
        assert_eq!(f0, 0);
        let (t1, f1) = r.thermal_profile_for_layer(215.0, 100, 1);
        assert_eq!(t1, 215.0);
        assert_eq!(f1, 50);
        let (t2, f2) = r.thermal_profile_for_layer(215.0, 100, 5);
        assert_eq!(t2, 215.0);
        assert_eq!(f2, 100);
        // clamp at 280
        let (t3, _) = r.thermal_profile_for_layer(275.0, 100, 0);
        assert_eq!(t3, 280.0);
    }

    #[test]
    fn test_run_pass_missing_bead() {
        let r = FirstLayerRheologyPass::new_default();
        let mut world = SliceWorld::new();
        let id = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 1,
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.4,
                    width_mm: 0.42,
                    height_mm: 0.2,
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        world.beads.remove(&id);
        r.run_pass(&mut world);
        // No panic
    }

    #[test]
    fn test_run_pass_desquish_and_wipe() {
        let r = FirstLayerRheologyPass::new_default();
        let mut world = SliceWorld::new();
        world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 1,
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.4,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 10.0,
                        y: 0.0,
                        z: 0.4,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    },
                ].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        r.run_pass(&mut world);
        let bead = world.beads.values().next().unwrap();
        // width should be multiplied by 0.94
        assert!((bead.vertices[0].width_mm - 0.42 * 0.94).abs() < 1e-9);
        // wipe vertex appended (width 0)
        assert!(bead.vertices.len() >= 3);
        assert_eq!(bead.vertices.last(&world.bead_styles).unwrap().width_mm, 0.0);
    }
}
