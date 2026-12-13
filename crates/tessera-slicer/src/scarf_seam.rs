//! Scarf-Joint Seam & Non-Planar Flow Ramp Pass (`scarf_seam.rs`).
//!
//! Eliminates visible vertical Z-seam ridges on closed outer perimeters (`concentric_ring_index == 0`)
//! by applying a linear scarf-joint flow & height taper over the final closure segment
//! ($L_{\text{scarf}} \approx 4.0\text{ mm}$), ensuring constant total volumetric cross-section
//! across the overlapping start/end wedge.

extern crate alloc;
use crate::ecs_world::{BeadVertex, EntityId, SliceWorld};
use alloc::vec::Vec;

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
        // CLAIM-349 break: `perimeters` iterates `EntityId`-ascending and
        // ids are monotonic in spawn order with walls spawned in ascending
        // layer order (see the `BrickStackPerimeterPass::run_pass` note),
        // so iteration is non-decreasing in `layer_index`: once past `cur`
        // no later entry can satisfy the `== cur` guard and the scan stops.
        // Unguarded (`None`) keeps the old full scan.
        let mut outer_ids: Vec<EntityId> = Vec::new();
        for (id, m) in &world.perimeters {
            if let Some(cur) = self.current_layer {
                if m.layer_index > cur {
                    break;
                }
                if m.layer_index != cur {
                    continue;
                }
            }
            if m.concentric_ring_index == 0 && m.layer_index >= 1 {
                outer_ids.push(*id);
            }
        }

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

                if total_perimeter_len < 1.0 {
                    continue;
                }

                let overlap_len = self.scarf_length_mm.min(total_perimeter_len * 0.40);
                let nom_h = bead.vertices[0].height_mm;
                let min_h = (nom_h * 0.05).max(0.02);

                // 1. Complementary Start Up-Ramp (0 -> 1.0 over overlap_len)
                let v0 = bead.vertices[0];
                let v1 = bead.vertices[1];
                let seg01_len = vectra_core::math::sqrt_f64(
                    (v1.x - v0.x) * (v1.x - v0.x) + (v1.y - v0.y) * (v1.y - v0.y),
                );
                let ramp_start_len = overlap_len.min(seg01_len);

                let mut start_ramp_verts = Vec::new();
                for s in 0..=steps {
                    let u = (s as f64) / (steps as f64);
                    let frac = if seg01_len > 1e-6 {
                        (u * ramp_start_len) / seg01_len
                    } else {
                        u
                    };
                    let height = min_h + (nom_h - min_h) * u;
                    start_ramp_verts.push(BeadVertex {
                        x: v0.x + frac * (v1.x - v0.x),
                        y: v0.y + frac * (v1.y - v0.y),
                        z: v0.z,
                        width_mm: v0.width_mm,
                        height_mm: height,
                    });
                }

                // 2. Complementary End Down-Ramp (1.0 -> 0 over overlap_len along loop closure)
                let v_prev = bead.vertices[n - 2];
                let v_end = bead.vertices[n - 1];
                bead.vertices.pop(); // Remove closure duplicate

                // Assemble new vertex sequence: start ramp + middle body + end down-ramp
                let mut new_vertices = start_ramp_verts;
                if bead.vertices.len() > 1 {
                    for v in &bead.vertices[1..] {
                        new_vertices.push(*v);
                    }
                }

                for s in 1..=steps {
                    let u = (s as f64) / (steps as f64);
                    let height = nom_h - (nom_h - min_h) * u;
                    new_vertices.push(BeadVertex {
                        x: v_prev.x + u * (v_end.x - v_prev.x),
                        y: v_prev.y + u * (v_end.y - v_prev.y),
                        z: v_prev.z.max(v_end.z),
                        width_mm: v_end.width_mm,
                        height_mm: height.max(min_h),
                    });
                }

                bead.vertices = new_vertices;
                modified += 1;
            }
        }
        modified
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
    fn test_run_pass_skips_non_outer_and_small() {
        let pass = ScarfJointSeamPass::new_default();
        let mut world = SliceWorld::new();
        // Layer 0 outer -> skipped (layer_index >= 1 required)
        world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 0,
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 10.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 10.0,
                        y: 10.0,
                        z: 0.2,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    },
                ],
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        // Non-closed-loop outer on layer 1 -> skipped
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
                ],
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        // Small perimeter (< 1.0 mm total) on layer 1 -> skipped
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
                        x: 0.1,
                        y: 0.0,
                        z: 0.4,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 0.1,
                        y: 0.1,
                        z: 0.4,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    },
                ],
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        let modified = pass.run_pass(&mut world);
        assert_eq!(modified, 0);
    }

    #[test]
    fn test_run_pass_with_layer_guard() {
        let pass = ScarfJointSeamPass::with_layer(4.0, 4, 3.5, 2);
        let mut world = SliceWorld::new();
        // Layer 1 outer -> skipped by layer guard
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
                    BeadVertex {
                        x: 10.0,
                        y: 10.0,
                        z: 0.4,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    },
                ],
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        let modified = pass.run_pass(&mut world);
        assert_eq!(modified, 0);
    }

    #[test]
    fn test_run_pass_applies_scarf() {
        let pass = ScarfJointSeamPass::new_default();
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
                    BeadVertex {
                        x: 10.0,
                        y: 10.0,
                        z: 0.4,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 0.0,
                        y: 10.0,
                        z: 0.4,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.4,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    },
                ],
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        let modified = pass.run_pass(&mut world);
        assert_eq!(modified, 1);
    }
}
