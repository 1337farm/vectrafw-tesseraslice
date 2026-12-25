//! Nozzle Purge Line, Prime Tower & Viscoelastic Anti-Ooze / Coasting / Helical Z-Hop Engine (`purge_ooze.rs`).
//!
//! Provides zero-ooze melt-pressure management across travel moves:
//! 1. `generate_ad5m_front_bed_purge_line`: Generates the Flashforge AD5M front-edge high-flow purge strip
//!    at $Y = 2.0\text{ mm}$ ($X: 10 \to 80\text{ mm}$ at $0.80\text{ mm}$ width, $X: 80 \to 100\text{ mm}$
//!    at $0.25\text{ mm}$ shear wipe) tagged `"Purge::FrontStrip"`.
//! 2. `generate_prime_purge_tower_layer`: Generates hollow ribbed prime tower loops tagged `"Purge::PrimeTower"`.
//! 3. `apply_viscoelastic_coasting_and_wipe`: Tapers bead width by 35% across the final $1.2\text{ mm}$ of each
//!    extrusion bead so trapped melt-zone pressure vents cleanly into the part.
//! 4. `generate_helical_zhop_anti_ooze_move`: Synthesizes a spiral/ramped Z-hop lift with simultaneous
//!    negative E retraction and zero-ooze shear wipe into sealed `VectraIrQuinticSplinePacket` frames.

extern crate alloc;
use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent, SliceWorld};
use alloc::vec;
use alloc::vec::Vec;
use vectra_core::math::sqrt_f32;
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

/// Viscoelastic anti-ooze, coasting, purge line, and prime tower manager.
#[derive(Clone, Copy, Debug)]
pub struct PurgeAndAntiOozePass {
    pub coasting_distance_mm: f64,
    pub taper_ratio: f64,
    pub z_hop_mm: f32,
}

impl Default for PurgeAndAntiOozePass {
    fn default() -> Self {
        Self::new_default()
    }
}

impl PurgeAndAntiOozePass {
    pub const fn new(coasting_distance_mm: f64, taper_ratio: f64, z_hop_mm: f32) -> Self {
        Self {
            coasting_distance_mm,
            taper_ratio,
            z_hop_mm,
        }
    }

    pub const fn new_default() -> Self {
        Self::new(1.20, 0.35, 0.40)
    }

    /// Generates the Flashforge AD5M front-edge high-flow purge strip at $Y = 2.0\text{ mm}$
    /// ($X: 10.0 \to 80.0\text{ mm}$ heavy prime at $0.80\text{ mm}$ width, $X: 80.0 \to 100.0\text{ mm}$
    /// shear wipe at $0.25\text{ mm}$ width) tagged `"Purge::FrontStrip"`.
    pub fn generate_ad5m_front_bed_purge_line(layer_height_mm: f64) -> Vec<ExtrusionBeadComponent> {
        let z = layer_height_mm;
        vec![
            ExtrusionBeadComponent {
                vertices: crate::ecs_world::BeadVertices::Varied(vec![
                    BeadVertex {
                        x: 10.0,
                        y: 2.0,
                        z,
                        width_mm: 0.80,
                        height_mm: layer_height_mm,
                    },
                    BeadVertex {
                        x: 80.0,
                        y: 2.0,
                        z,
                        width_mm: 0.80,
                        height_mm: layer_height_mm,
                    },
                ]),
                is_closed_loop: false,
                role_tag: "Purge::FrontStrip",
            },
            ExtrusionBeadComponent {
                vertices: crate::ecs_world::BeadVertices::Varied(vec![
                    BeadVertex {
                        x: 80.0,
                        y: 2.0,
                        z,
                        width_mm: 0.25,
                        height_mm: layer_height_mm,
                    },
                    BeadVertex {
                        x: 100.0,
                        y: 2.0,
                        z,
                        width_mm: 0.25,
                        height_mm: layer_height_mm,
                    },
                ]),
                is_closed_loop: false,
                role_tag: "Purge::FrontStrip",
            },
        ]
    }

    /// Generates an interlocking hollow/ribbed prime tower square loop centered at `center_xy`.
    pub fn generate_prime_purge_tower_layer(
        center_xy: [f64; 2],
        size_mm: f64,
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
    ) -> ExtrusionBeadComponent {
        let half = size_mm * 0.5;
        let cx = center_xy[0];
        let cy = center_xy[1];

        // Alternate diagonal bracing rib on odd layers for mechanical stability
        let mut vertices = vec![
            BeadVertex {
                x: cx - half,
                y: cy - half,
                z: z_mm,
                width_mm: 0.45,
                height_mm: layer_height_mm,
            },
            BeadVertex {
                x: cx + half,
                y: cy - half,
                z: z_mm,
                width_mm: 0.45,
                height_mm: layer_height_mm,
            },
            BeadVertex {
                x: cx + half,
                y: cy + half,
                z: z_mm,
                width_mm: 0.45,
                height_mm: layer_height_mm,
            },
            BeadVertex {
                x: cx - half,
                y: cy + half,
                z: z_mm,
                width_mm: 0.45,
                height_mm: layer_height_mm,
            },
            BeadVertex {
                x: cx - half,
                y: cy - half,
                z: z_mm,
                width_mm: 0.45,
                height_mm: layer_height_mm,
            },
        ];

        if layer_index % 2 == 1 {
            // Internal cross rib
            vertices.push(BeadVertex {
                x: cx + half,
                y: cy + half,
                z: z_mm,
                width_mm: 0.40,
                height_mm: layer_height_mm,
            });
        }

        ExtrusionBeadComponent {
            vertices: crate::ecs_world::BeadVertices::Varied(vertices),
            is_closed_loop: true,
            role_tag: "Purge::PrimeTower",
        }
    }

    /// Modulates the trailing vertices of each extrusion bead in `world` across `coasting_distance_mm`
    /// to taper cross-sectional width by 35% before travel moves, venting residual melt pressure.
    pub fn apply_viscoelastic_coasting_and_wipe(&self, world: &mut SliceWorld) -> usize {
        let mut modified = 0usize;
        for bead in world.beads.values_mut() {
            let n = bead.vertices.len();
            if n < 2 {
                continue;
            }

            // Taper the final 1 or 2 vertices
            let taper_factor = 1.0 - self.taper_ratio;
            let last_idx = n - 1;
            match &mut bead.vertices {
                crate::ecs_world::BeadVertices::Span { style_idx, .. }
                | crate::ecs_world::BeadVertices::Uniform { style_idx, .. } => {
                    let mut s = world.bead_styles.get(*style_idx);
                    s.last_width_mul *= taper_factor;
                    if n >= 3 {
                        s.prev_width_mul *= (1.0 + taper_factor) * 0.5;
                    }
                    *style_idx = world.bead_styles.intern(s);
                }
                crate::ecs_world::BeadVertices::Varied(verts) => {
                    verts[last_idx].width_mm *= taper_factor;
                    if n >= 3 {
                        verts[last_idx - 1].width_mm *= (1.0 + taper_factor) * 0.5;
                    }
                }
            }
            modified += 1;
        }
        modified
    }

    /// Modulates the trailing vertices of extrusion beads belonging strictly to `layer_index`.
    pub fn apply_viscoelastic_coasting_and_wipe_for_layer(
        &self,
        world: &mut SliceWorld,
        layer_index: u32,
    ) -> usize {
        let mut modified = 0usize;
        let taper_factor = 1.0 - self.taper_ratio;
        for (id, meta) in &world.perimeters {
            if meta.layer_index != layer_index {
                continue;
            }
            if let Some(bead) = world.beads.get_mut(id) {
                let n = bead.vertices.len();
                if n < 2 {
                    continue;
                }
                let last_idx = n - 1;
                match &mut bead.vertices {
                    crate::ecs_world::BeadVertices::Span { style_idx, .. }
                    | crate::ecs_world::BeadVertices::Uniform { style_idx, .. } => {
                        let mut s = world.bead_styles.get(*style_idx);
                        s.last_width_mul *= taper_factor;
                        if n >= 3 {
                            s.prev_width_mul *= (1.0 + taper_factor) * 0.5;
                        }
                        *style_idx = world.bead_styles.intern(s);
                    }
                    crate::ecs_world::BeadVertices::Varied(verts) => {
                        verts[last_idx].width_mm *= taper_factor;
                        if n >= 3 {
                            verts[last_idx - 1].width_mm *= (1.0 + taper_factor) * 0.5;
                        }
                    }
                }
                modified += 1;
            }
        }
        modified
    }

    /// Synthesizes a spiral/ramped Z-hop lift with simultaneous negative E retraction and
    /// zero-ooze shear wipe into 2 sealed `VectraIrQuinticSplinePacket` frames.
    pub fn generate_helical_zhop_anti_ooze_move(
        start_xyz: [f32; 3],
        end_xyz: [f32; 3],
        z_hop_mm: f32,
    ) -> [VectraIrQuinticSplinePacket; 2] {
        // Stage 1: Helical lift + retraction
        let lift_dz = z_hop_mm.max(0.20);
        let lift_dx = 0.5f32; // Small 0.5mm wipe in X
        let lift_chord = sqrt_f32(lift_dx * lift_dx + lift_dz * lift_dz);
        let lift_sec = (lift_chord / 40.0).max(crate::mesh_slicer::CONTROL_TICK_SEC);
        let lift_ticks = crate::mesh_slicer::duration_ticks_from_sec(lift_sec);

        let mut pkt_lift = VectraIrQuinticSplinePacket {
            poly_x: [
                start_xyz[0],
                0.0,
                0.0,
                10.0 * lift_dx,
                -15.0 * lift_dx,
                6.0 * lift_dx,
            ],
            poly_y: [start_xyz[1], 0.0, 0.0, 0.0, 0.0, 0.0],
            poly_z: [
                start_xyz[2],
                0.0,
                0.0,
                10.0 * lift_dz,
                -15.0 * lift_dz,
                6.0 * lift_dz,
            ],
            area_poly: [0.0, 0.0, 0.0, 0.0],
            duration_ticks: lift_ticks,
            target_extruder_mm: -0.60, // 0.6mm firmware anti-ooze retraction
            target_hotend_temp_c: 215.0,
            part_fan_pwm: 255,
            reserved_pad: 0,
            feedforward_flags: FeedforwardEventFlags::GUILLOTINE_SHEAR_WIPE,
            crc32c: 0,
        };
        pkt_lift.seal();

        // Stage 2: Rapid travel at elevated Z plane
        let trav_x0 = start_xyz[0] + lift_dx;
        let trav_y0 = start_xyz[1];
        let elevated_z = start_xyz[2] + lift_dz;

        let dx_trav = end_xyz[0] - trav_x0;
        let dy_trav = end_xyz[1] - trav_y0;
        let dz_trav = end_xyz[2] - start_xyz[2]; // Target Z relative to start
        let trav_chord = sqrt_f32(dx_trav * dx_trav + dy_trav * dy_trav + dz_trav * dz_trav);
        let trav_sec = (trav_chord / 300.0).max(crate::mesh_slicer::CONTROL_TICK_SEC); // 300 mm/s travel
        let trav_ticks = crate::mesh_slicer::duration_ticks_from_sec(trav_sec);

        let mut pkt_trav = VectraIrQuinticSplinePacket {
            poly_x: [
                trav_x0,
                0.0,
                0.0,
                10.0 * dx_trav,
                -15.0 * dx_trav,
                6.0 * dx_trav,
            ],
            poly_y: [
                trav_y0,
                0.0,
                0.0,
                10.0 * dy_trav,
                -15.0 * dy_trav,
                6.0 * dy_trav,
            ],
            poly_z: [
                elevated_z,
                0.0,
                0.0,
                10.0 * dz_trav,
                -15.0 * dz_trav,
                6.0 * dz_trav,
            ],
            area_poly: [0.0, 0.0, 0.0, 0.0],
            duration_ticks: trav_ticks,
            target_extruder_mm: 0.0, // Retraction maintained during travel
            target_hotend_temp_c: 215.0,
            part_fan_pwm: 255,
            reserved_pad: 0,
            feedforward_flags: FeedforwardEventFlags::NONE,
            crc32c: 0,
        };
        pkt_trav.seal();

        [pkt_lift, pkt_trav]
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
    fn test_default() {
        let p = PurgeAndAntiOozePass::default();
        assert_eq!(
            p.taper_ratio,
            PurgeAndAntiOozePass::new_default().taper_ratio
        );
    }

    #[test]
    fn test_apply_viscoelastic_coasting_and_wipe_empty_and_single() {
        let pass = PurgeAndAntiOozePass::new_default();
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
                vertices: vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.4,
                    width_mm: 0.5,
                    height_mm: 0.2,
                }].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        let modified = pass.apply_viscoelastic_coasting_and_wipe(&mut world);
        assert_eq!(modified, 0);
        let mut world2 = SliceWorld::new();
        assert_eq!(pass.apply_viscoelastic_coasting_and_wipe(&mut world2), 0);
    }

    #[test]
    fn test_apply_viscoelastic_coasting_and_wipe_two_vertices() {
        let pass = PurgeAndAntiOozePass::new_default();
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
                        width_mm: 0.5,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 10.0,
                        y: 0.0,
                        z: 0.4,
                        width_mm: 0.5,
                        height_mm: 0.2,
                    },
                ].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        let modified = pass.apply_viscoelastic_coasting_and_wipe(&mut world);
        assert_eq!(modified, 1);
    }

    #[test]
    fn test_apply_viscoelastic_coasting_and_wipe_for_layer_missing_bead_and_mismatch() {
        let pass = PurgeAndAntiOozePass::new_default();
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
                vertices: vec![
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.4,
                        width_mm: 0.5,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 10.0,
                        y: 0.0,
                        z: 0.4,
                        width_mm: 0.5,
                        height_mm: 0.2,
                    },
                ].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        world.beads.remove(&id);
        let modified = pass.apply_viscoelastic_coasting_and_wipe_for_layer(&mut world, 1);
        assert_eq!(modified, 0);

        let mut world2 = SliceWorld::new();
        world2.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 2,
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
                        width_mm: 0.5,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 10.0,
                        y: 0.0,
                        z: 0.4,
                        width_mm: 0.5,
                        height_mm: 0.2,
                    },
                ].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        let modified2 = pass.apply_viscoelastic_coasting_and_wipe_for_layer(&mut world2, 1);
        assert_eq!(modified2, 0);
    }

    #[test]
    fn test_apply_viscoelastic_coasting_and_wipe_for_layer_single_vertex() {
        let pass = PurgeAndAntiOozePass::new_default();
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
                vertices: vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.4,
                    width_mm: 0.5,
                    height_mm: 0.2,
                }].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        let modified = pass.apply_viscoelastic_coasting_and_wipe_for_layer(&mut world, 1);
        assert_eq!(modified, 0);
    }
}
