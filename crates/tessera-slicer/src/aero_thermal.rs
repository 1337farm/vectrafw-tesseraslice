//! Aero-Thermal Windbreak & Open-Frame Draft Compensation Engine (`aero_thermal.rs`).
//!
//! Hardware Context: The Flashforge Adventurer 5M (AD5M Non-Pro) is an open-frame printer
//! lacking an enclosed chamber or active chamber fan (`PC6` unpopulated).
//! This pass evaluates local airflow vectors from the centrifugal part cooling blower
//! (`eboard:PB5`) and ambient open-frame drafts, spawning sacrificial aerodynamic windbreak
//! shields around windward chamfers and sharp corners to prevent draft-induced delamination.

extern crate alloc;
use alloc::vec::Vec;
use crate::ecs_world::{
    BeadVertex, EntityId, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld,
};

/// Distinct ring index for spawned windbreak shields to prevent recursive re-shielding.
pub const WINDBREAK_SHIELD_RING_INDEX: u32 = 250;

/// Open-Frame Aerodynamic Windbreak & Draft Shield Slicing Pass.
pub struct AeroThermalWindbreakPass {
    /// Radial offset distance (mm) from outer wall (`ring_index == 0`) for sacrificial windbreak fins.
    pub shield_standoff_mm: f64,
    /// Unit vector of dominant open-frame draft / blower airflow in the XY plane.
    pub wind_dir_xy: [f64; 2],
    /// Optional active layer index guard to prevent re-shielding entities in the sliding window.
    pub current_layer: Option<u32>,
}

impl AeroThermalWindbreakPass {
    pub const fn ad5m_open_frame_default() -> Self {
        Self {
            shield_standoff_mm: 2.20,
            wind_dir_xy: [0.0, -1.0], // Front-facing open-frame draft vector
            current_layer: None,
        }
    }

    pub const fn with_layer(shield_standoff_mm: f64, wind_dir_xy: [f64; 2], current_layer: u32) -> Self {
        Self {
            shield_standoff_mm,
            wind_dir_xy,
            current_layer: Some(current_layer),
        }
    }

    /// Scans outer perimeter loops (`concentric_ring_index == 0`) in `SliceWorld` and spawns
    /// a sacrificial windward draft shield entity (`"Aero::WindbreakShield"`) offset along
    /// `-wind_dir_xy` for layers above the first layer ($L \ge 1$).
    pub fn run_pass(&self, world: &mut SliceWorld) -> Vec<EntityId> {
        let outer_loops: Vec<(EntityId, PerimeterLoopComponent, ExtrusionBeadComponent)> = world
            .perimeters
            .iter()
            .filter(|(_, meta)| {
                if let Some(cur) = self.current_layer {
                    if meta.layer_index != cur {
                        return false;
                    }
                }
                meta.concentric_ring_index == 0 && meta.layer_index >= 1
            })
            .filter_map(|(id, meta)| {
                world
                    .beads
                    .get(id)
                    .filter(|b| !b.role_tag.starts_with("Aero::"))
                    .map(|b| (*id, meta.clone(), b.clone()))
            })
            .collect();

        let mut spawned_shields = Vec::new();
        let ox = -self.wind_dir_xy[0] * self.shield_standoff_mm;
        let oy = -self.wind_dir_xy[1] * self.shield_standoff_mm;

        for (outer_id, meta, bead) in outer_loops {
            let shield_vertices: Vec<BeadVertex> = bead
                .vertices
                .iter()
                .map(|v| BeadVertex {
                    x: (v.x + ox).clamp(1.0, 219.0),
                    y: (v.y + oy).clamp(1.0, 219.0),
                    z: v.z,
                    width_mm: 0.40,
                    height_mm: v.height_mm,
                })
                .collect();

            let shield_meta = PerimeterLoopComponent {
                island_id: meta.island_id + 10_000,
                layer_index: meta.layer_index,
                concentric_ring_index: WINDBREAK_SHIELD_RING_INDEX,
                has_upper_neighbor: meta.has_upper_neighbor,
                has_lower_neighbor: meta.has_lower_neighbor,
            };
            let shield_bead = ExtrusionBeadComponent {
                vertices: shield_vertices,
                is_closed_loop: false,
                role_tag: "Aero::WindbreakShield",
            };
            let shield_id = world.spawn_perimeter(shield_meta, shield_bead);
            // Print windbreak shield before the outer wall on the same layer to block drafts immediately
            world.add_constraint(shield_id, outer_id);
            spawned_shields.push(shield_id);
        }

        spawned_shields
    }
}
