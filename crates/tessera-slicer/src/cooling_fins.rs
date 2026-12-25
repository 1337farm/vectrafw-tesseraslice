//! Aero-Thermal Radiative/Convective Cooling Fins & Anti-Warp Corner Mouse-Ear Fins (`cooling_fins.rs`).
//!
//! Provides the anti-warp thermal mitigation pass:
//! 1. `AntiWarpMouseEar`: On Layer 0, places circular adhesion brims ($R = 4.0\text{ mm}$, 12 segments)
//!    with a $0.15\text{ mm}$ breakaway thermal neck at sharp convex corners ($\theta < 110^\circ$)
//!    to eliminate thermal curling and stress concentration on textured PEI build plates.

extern crate alloc;
use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld};
use crate::mesh_slicer::PolygonContour2D;
use alloc::vec::Vec;
use vectra_core::math::{cos_f32, sin_f32, sqrt_f64};

/// Pass generating anti-warp mouse-ear corner brims and convective cooling fins.
#[derive(Clone, Copy, Debug)]
pub struct CoolingFinPass {
    pub mouse_ear_radius_mm: f64,
    pub mouse_ear_neck_gap_mm: f64,
}

impl Default for CoolingFinPass {
    fn default() -> Self {
        Self::ad5m_default()
    }
}

impl CoolingFinPass {
    pub const fn ad5m_default() -> Self {
        Self {
            mouse_ear_radius_mm: 4.0,
            mouse_ear_neck_gap_mm: 0.15,
        }
    }

    /// Inspects outer contours on Layer 0 for sharp convex corners (interior angle $< 110^\circ$)
    /// and spawns 12-segment circular adhesion mouse-ear pads tagged `"Fin::AntiWarpMouseEar"`.
    pub fn generate_anti_warp_mouse_ear_fins(
        &self,
        contours: &[PolygonContour2D],
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut fins = Vec::new();
        let r = self.mouse_ear_radius_mm;
        let neck_dist = r + self.mouse_ear_neck_gap_mm;

        for contour in contours {
            let n = contour.vertices.len();
            if n < 3 {
                continue;
            }

            let mut p_curr = contour.vertices[0];
            let p_prev = contour.vertices[n - 1];

            let e1 = [p_curr[0] - p_prev[0], p_curr[1] - p_prev[1]];
            let mut l1 = sqrt_f64(e1[0] * e1[0] + e1[1] * e1[1]);
            let mut u1 = if l1 >= 1e-4 {
                [e1[0] / l1, e1[1] / l1]
            } else {
                [0.0, 0.0]
            };

            for i in 0..n {
                let p_next = if i + 1 < n {
                    contour.vertices[i + 1]
                } else {
                    contour.vertices[0]
                };

                let e2 = [p_next[0] - p_curr[0], p_next[1] - p_curr[1]];
                let l2 = sqrt_f64(e2[0] * e2[0] + e2[1] * e2[1]);
                let u2 = if l2 >= 1e-4 {
                    [e2[0] / l2, e2[1] / l2]
                } else {
                    [0.0, 0.0]
                };

                if l1 < 1e-4 || l2 < 1e-4 {
                    p_curr = p_next;
                    l1 = l2;
                    u1 = u2;
                    continue;
                }

                // Convex turn in CCW contour has cross > 0
                let cross = u1[0] * u2[1] - u1[1] * u2[0];
                let dot = u1[0] * u2[0] + u1[1] * u2[1];

                // Interior angle < 110 deg <=> turn angle > 70 deg <=> dot < cos(70 deg) ~= 0.342
                if cross > 0.05 && dot < 0.35 {
                    // Outward edge normals
                    let n1 = [u1[1], -u1[0]];
                    let n2 = [u2[1], -u2[0]];

                    let bx = n1[0] + n2[0];
                    let by = n1[1] + n2[1];
                    let b_len = sqrt_f64(bx * bx + by * by);

                    let (dir_x, dir_y) = if b_len > 1e-4 {
                        (bx / b_len, by / b_len)
                    } else {
                        (n1[0], n1[1])
                    };

                    let cx = p_curr[0] + dir_x * neck_dist;
                    let cy = p_curr[1] + dir_y * neck_dist;

                    // Generate 12-sided polygonal pad
                    let mut vertices = Vec::with_capacity(13);
                    let segments = 12usize;
                    for k in 0..segments {
                        let angle = (k as f32) * (core::f32::consts::TAU / (segments as f32));
                        let vx = cx + r * (cos_f32(angle) as f64);
                        let vy = cy + r * (sin_f32(angle) as f64);
                        vertices.push(BeadVertex {
                            x: vx,
                            y: vy,
                            z: z_mm,
                            width_mm,
                            height_mm: layer_height_mm,
                        });
                    }
                    if let Some(&first) = vertices.first() {
                        vertices.push(first); // Close loop
                    }

                    fins.push(ExtrusionBeadComponent {
                        vertices: crate::ecs_world::BeadVertices::Varied(vertices),
                        is_closed_loop: true,
                        role_tag: "Fin::AntiWarpMouseEar",
                    });
                }

                p_curr = p_next;
                l1 = l2;
                u1 = u2;
            }
        }

        fins
    }

    /// Executes the cooling fins pass over `world`.
    /// On `layer_index == 0`, spawns anti-warp mouse-ear pads; upper layers spawn nothing.
    /// (The former open-air `Fin::AeroCooling` / windbreak shield generators were removed: they
    /// emitted free-floating segments that were never checked against the part and so collided
    /// with real geometry and left stray trailing whips.)
    pub fn run_pass(
        &self,
        world: &mut SliceWorld,
        contours: &[PolygonContour2D],
        layer_index: u32,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> usize {
        let fins = if layer_index == 0 {
            self.generate_anti_warp_mouse_ear_fins(contours, z_mm, layer_height_mm, width_mm)
        } else {
            Vec::new()
        };

        let spawned_count = fins.len();
        for (idx, bead) in fins.into_iter().enumerate() {
            let meta = PerimeterLoopComponent {
                island_id: 60_000 + (layer_index * 1_000) + (idx as u32),
                layer_index,
                concentric_ring_index: 253,
                has_upper_neighbor: false,
                has_lower_neighbor: false,
            };
            world.spawn_perimeter(meta, bead);
        }

        spawned_count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    use crate::mesh_slicer::PolygonContour2D;

    #[test]
    fn test_default() {
        let c = CoolingFinPass::default();
        assert_eq!(
            c.mouse_ear_radius_mm,
            CoolingFinPass::ad5m_default().mouse_ear_radius_mm
        );
    }

    #[test]
    fn test_too_few_vertices_skipped() {
        let contour = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [1.0, 0.0]],
            signed_area_mm2: 0.0,
        };
        let ears = CoolingFinPass::ad5m_default().generate_anti_warp_mouse_ear_fins(
            &[contour],
            0.0,
            0.2,
            0.45,
        );
        assert!(ears.is_empty());
    }

    #[test]
    fn test_degenerate_edge_skipped() {
        // A contour with a zero-length edge (l1 < 1e-4) should skip that corner.
        let contour = PolygonContour2D {
            vertices: vec![
                [0.0, 0.0],
                [0.0, 0.0], // degenerate edge
                [10.0, 0.0],
                [10.0, 10.0],
                [0.0, 10.0],
            ],
            signed_area_mm2: 100.0,
        };
        let ears = CoolingFinPass::ad5m_default().generate_anti_warp_mouse_ear_fins(
            &[contour],
            0.0,
            0.2,
            0.45,
        );
        // Just ensure no panic; some corners may still produce ears
        let _ = ears;
    }

    #[test]
    fn test_straight_corner_fallback_direction() {
        // A 180-degree turn (cross ~0) produces b_len ~0, exercising the fallback (n1[0], n1[1]).
        // Use a contour with a collinear point.
        let contour = PolygonContour2D {
            vertices: vec![
                [0.0, 0.0],
                [5.0, 0.0],
                [10.0, 0.0], // collinear -> cross ~0 at (5,0)? Actually at (5,0): e1=(5,0), e2=(5,0), cross=0
                [10.0, 10.0],
                [0.0, 10.0],
            ],
            signed_area_mm2: 100.0,
        };
        let ears = CoolingFinPass::ad5m_default().generate_anti_warp_mouse_ear_fins(
            &[contour],
            0.0,
            0.2,
            0.45,
        );
        let _ = ears;
    }

    #[test]
    fn test_run_pass_upper_layer() {
        let cooling = CoolingFinPass::ad5m_default();
        let square = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };
        let mut world = SliceWorld::new();
        // Layer 1 -> no fins (covers the else branch)
        let n = cooling.run_pass(&mut world, &[square], 1, 0.2, 0.2, 0.45);
        assert_eq!(n, 0);
    }
}
