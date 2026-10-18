//! Aero-Thermal Radiative/Convective Cooling Fins & Anti-Warp Corner Mouse-Ear Fins (`cooling_fins.rs`).
//!
//! Provides two specialized thermal mitigation passes:
//! 1. `AntiWarpMouseEar`: On Layer 0, places circular adhesion brims ($R = 4.0\text{ mm}$, 12 segments)
//!    with a $0.15\text{ mm}$ breakaway thermal neck at sharp convex corners ($\theta < 110^\circ$)
//!    to eliminate thermal curling and stress concentration on textured PEI build plates.
//! 2. `AeroCooling`: On upper layers ($L \ge 1$), spawns thin 2-vertex sacrificial cooling fins
//!    ($3.5\text{ mm}$ length, $0.18\text{ mm}$ air gap) aligned parallel to the AD5M `eboard:PB5`
//!    centrifugal blower airflow vector (`[0.0, -1.0]`) to freeze steep overhangs and spires.

extern crate alloc;
use alloc::vec;
use alloc::vec::Vec;
use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld};
use crate::mesh_slicer::PolygonContour2D;
use vectra_core::math::{cos_f32, sin_f32, sqrt_f64};

/// Pass generating anti-warp mouse-ear corner brims and convective cooling fins.
#[derive(Clone, Copy, Debug)]
pub struct CoolingFinPass {
    pub mouse_ear_radius_mm: f64,
    pub mouse_ear_neck_gap_mm: f64,
    pub aero_fin_length_mm: f64,
    pub aero_fin_airgap_mm: f64,
    pub blower_vector_xy: [f64; 2],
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
            aero_fin_length_mm: 3.5,
            aero_fin_airgap_mm: 0.18,
            blower_vector_xy: [0.0, -1.0], // Front-facing centrifugal duct airflow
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

            for i in 0..n {
                let p_prev = contour.vertices[(i + n - 1) % n];
                let p_curr = contour.vertices[i];
                let p_next = contour.vertices[(i + 1) % n];

                let e1 = [p_curr[0] - p_prev[0], p_curr[1] - p_prev[1]];
                let e2 = [p_next[0] - p_curr[0], p_next[1] - p_curr[1]];

                let l1 = sqrt_f64(e1[0] * e1[0] + e1[1] * e1[1]);
                let l2 = sqrt_f64(e2[0] * e2[0] + e2[1] * e2[1]);

                if l1 < 1e-4 || l2 < 1e-4 {
                    continue;
                }

                let u1 = [e1[0] / l1, e1[1] / l1];
                let u2 = [e2[0] / l2, e2[1] / l2];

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
                        vertices,
                        is_closed_loop: true,
                        role_tag: "Fin::AntiWarpMouseEar",
                    });
                }
            }
        }

        fins
    }

    /// Spawns 2-vertex sacrificial aero-thermal cooling fins ($3.5\text{ mm}$ length, $0.18\text{ mm}$ gap)
    /// aligned parallel to `blower_vector_xy` on windward outer contours.
    pub fn generate_aero_cooling_fins(
        &self,
        contours: &[PolygonContour2D],
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut fins = Vec::new();
        let wx = self.blower_vector_xy[0];
        let wy = self.blower_vector_xy[1];
        let w_len = sqrt_f64(wx * wx + wy * wy);
        if w_len < 1e-4 {
            return fins;
        }
        let u_wx = wx / w_len;
        let u_wy = wy / w_len;

        for contour in contours {
            let n = contour.vertices.len();
            if n < 3 {
                continue;
            }

            let stride = (n / 4).max(1);
            for i in (0..n).step_by(stride) {
                let p = contour.vertices[i];
                let p_next = contour.vertices[(i + 1) % n];
                let dx = p_next[0] - p[0];
                let dy = p_next[1] - p[1];
                let l = sqrt_f64(dx * dx + dy * dy);
                if l < 1e-4 {
                    continue;
                }

                // Outward normal: (dy/l, -dx/l)
                let nx = dy / l;
                let ny = -dx / l;

                // Check if surface faces the windward blower stream
                let alignment = nx * u_wx + ny * u_wy;
                if alignment > 0.15 {
                    let start_x = p[0] + u_wx * self.aero_fin_airgap_mm;
                    let start_y = p[1] + u_wy * self.aero_fin_airgap_mm;
                    let end_x = start_x + u_wx * self.aero_fin_length_mm;
                    let end_y = start_y + u_wy * self.aero_fin_length_mm;

                    fins.push(ExtrusionBeadComponent {
                        vertices: vec![
                            BeadVertex {
                                x: start_x,
                                y: start_y,
                                z: z_mm,
                                width_mm,
                                height_mm: layer_height_mm,
                            },
                            BeadVertex {
                                x: end_x,
                                y: end_y,
                                z: z_mm,
                                width_mm,
                                height_mm: layer_height_mm,
                            },
                        ],
                        is_closed_loop: false,
                        role_tag: "Fin::AeroCooling",
                    });
                }
            }
        }

        fins
    }

    /// Executes the cooling fins pass over `world`.
    /// On `layer_index == 0`, spawns anti-warp mouse-ear pads; on `layer_index >= 1`, spawns
    /// convective aero-cooling fins.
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
            self.generate_aero_cooling_fins(contours, z_mm, layer_height_mm, width_mm)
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
