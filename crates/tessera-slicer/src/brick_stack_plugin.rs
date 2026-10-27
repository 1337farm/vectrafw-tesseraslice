//! Staggered Perimeter Interleaving ("Brick Stacking") Slicer Pass (`brick_stack_plugin.rs`).
//!
//! Eliminates vertical crack-propagation planes across perimeter walls by vertically staggering
//! alternating concentric perimeter loops (`concentric_ring_index % 2 == 1`) by
//! $\Delta z = +0.5 \cdot h_{\text{layer}}$:
//! - Layer 0 Base (`!has_lower_neighbor`): Printed at half height ($0.5 \cdot h_{\text{layer}}$)
//!   with role tag `"Perimeter::BrickBaseHalf"`.
//! - Intermediate Layers: Shifted upward by $+0.5 \cdot h_{\text{layer}}$ to straddle the horizontal
//!   seam plane of adjacent even rings, with role tag `"Perimeter::BrickStaggeredFull"`.
//! - Terminal Top Layer (`!has_upper_neighbor`): Emits a closing half-height cap bead
//!   ($0.5 \cdot h_{\text{layer}}$) with role tag `"Perimeter::BrickTopCapHalf"`.
//! - Topological Dependency Wiring: Connects `OuterRing(L) -> OddRing(L) -> TopCap(L)`.

extern crate alloc;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use crate::ecs_world::{
    BeadVertex, EntityId, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld,
};

/// Staggered Perimeter Interleaving ("Brick Stacking") DAG Pass.
pub struct BrickStackPerimeterPass {
    /// Vertical Z stagger ratio for odd concentric perimeter rings (default `0.50`).
    pub z_stagger_ratio: f64,
    /// Optional active layer index guard to prevent re-mutating entities in the sliding window.
    pub current_layer: Option<u32>,
}

impl BrickStackPerimeterPass {
    pub const fn new(z_stagger_ratio: f64) -> Self {
        Self {
            z_stagger_ratio,
            current_layer: None,
        }
    }

    pub const fn with_layer(z_stagger_ratio: f64, current_layer: u32) -> Self {
        Self {
            z_stagger_ratio,
            current_layer: Some(current_layer),
        }
    }

    /// Executes the Brick Stacking pass across all entities in `SliceWorld`
    /// (Technical White Paper Section 9, Module 5).
    pub fn run_pass(&self, world: &mut SliceWorld) {
        let target_entities: Vec<(EntityId, PerimeterLoopComponent)> = world
            .perimeters
            .iter()
            .filter(|(_, meta)| {
                if let Some(cur) = self.current_layer {
                    if meta.layer_index != cur {
                        return false;
                    }
                }
                meta.concentric_ring_index % 2 == 1 && meta.concentric_ring_index < 128
            })
            .map(|(id, meta)| (*id, meta.clone()))
            .collect();

        let mut ring_lookup: BTreeMap<(u32, u32, u32), EntityId> = BTreeMap::new();
        for (id, meta) in &world.perimeters {
            ring_lookup.insert(
                (meta.island_id, meta.layer_index, meta.concentric_ring_index),
                *id,
            );
        }

        let mut newly_spawned_caps: Vec<(
            PerimeterLoopComponent,
            ExtrusionBeadComponent,
            EntityId,
        )> = Vec::new();

        for (entity_id, meta) in target_entities {
            // Check draft angle from adjacent lower layer
            let mut exceeds_draft_angle = false;
            if meta.layer_index > 0 {
                let lower_key = (meta.island_id, meta.layer_index - 1, meta.concentric_ring_index);
                if let Some(&lower_id) = ring_lookup.get(&lower_key) {
                    if let (Some(curr_bead), Some(lower_bead)) = (world.beads.get(&entity_id), world.beads.get(&lower_id)) {
                        if !curr_bead.vertices.is_empty() && !lower_bead.vertices.is_empty() {
                            let curr_v = &curr_bead.vertices[0];
                            let lower_v = &lower_bead.vertices[0];
                            let dx = curr_v.x - lower_v.x;
                            let dy = curr_v.y - lower_v.y;
                            let dz = curr_v.z - lower_v.z;
                            let xy_dist = vectra_core::math::sqrt_f64(dx * dx + dy * dy);
                            // tan(angle) = xy_dist / dz. 15 degrees = 0.2679
                            if dz > 1e-4 && (xy_dist / dz) > 0.2679 {
                                exceeds_draft_angle = true;
                            }
                        }
                    }
                }
            }

            if exceeds_draft_angle {
                continue;
            }

            let Some(bead) = world.beads.get_mut(&entity_id) else {
                continue;
            };

            if bead.role_tag.starts_with("Perimeter::Brick") {
                continue;
            }

            if !meta.has_lower_neighbor {
                for v in &mut bead.vertices {
                    let h_orig = v.height_mm;
                    let h_new = h_orig * self.z_stagger_ratio;
                    v.z -= h_orig - h_new;
                    v.height_mm = h_new;
                }
                bead.role_tag = "Perimeter::BrickBaseHalf";
            } else {
                for v in &mut bead.vertices {
                    v.z += v.height_mm * (1.0 - self.z_stagger_ratio);
                }
                bead.role_tag = "Perimeter::BrickStaggeredFull";
            }

            if !meta.has_upper_neighbor {
                let cap_height_ratio = 1.0 - self.z_stagger_ratio;
                let cap_vertices: Vec<BeadVertex> = bead
                    .vertices
                    .iter()
                    .map(|v| {
                        let unshifted_base_z = if !meta.has_lower_neighbor {
                            v.z
                        } else {
                            v.z - v.height_mm * (1.0 - self.z_stagger_ratio)
                        };
                        let base_h = if !meta.has_lower_neighbor {
                            v.height_mm / self.z_stagger_ratio
                        } else {
                            v.height_mm
                        };
                        let cap_h = base_h * cap_height_ratio;
                        BeadVertex {
                            x: v.x,
                            y: v.y,
                            z: unshifted_base_z + base_h,
                            width_mm: v.width_mm,
                            height_mm: cap_h,
                        }
                    })
                    .collect();

                let cap_meta = PerimeterLoopComponent {
                    island_id: meta.island_id,
                    layer_index: meta.layer_index,
                    concentric_ring_index: meta.concentric_ring_index,
                    has_upper_neighbor: false,
                    has_lower_neighbor: true,
                };
                let cap_bead = ExtrusionBeadComponent {
                    vertices: cap_vertices,
                    is_closed_loop: bead.is_closed_loop,
                    role_tag: "Perimeter::BrickTopCapHalf",
                };
                newly_spawned_caps.push((cap_meta, cap_bead, entity_id));
            }

            let outer_key = (
                meta.island_id,
                meta.layer_index,
                meta.concentric_ring_index - 1,
            );
            if let Some(&outer_id) = ring_lookup.get(&outer_key) {
                if !meta.has_lower_neighbor {
                    // Layer 0: half-height base brick (0.5 * h) prints before full-height outer wall (1.0 * h)
                    world.add_constraint(entity_id, outer_id);
                } else {
                    // Layers >= 1: full-height outer wall (L * h) prints before upward-staggered brick ((L + 0.5) * h)
                    world.add_constraint(outer_id, entity_id);
                }
            }
        }

        for (cap_meta, cap_bead, parent_id) in newly_spawned_caps {
            let cap_id = world.spawn_perimeter(cap_meta, cap_bead);
            world.add_constraint(parent_id, cap_id);
        }
    }

    /// Single-loop processor matching System Architecture Specification Section 5.
    pub fn process_layer(
        &self,
        meta: &PerimeterLoopComponent,
        bead: &mut ExtrusionBeadComponent,
    ) -> Option<(PerimeterLoopComponent, ExtrusionBeadComponent)> {
        if meta.concentric_ring_index % 2 == 0 || meta.concentric_ring_index < 1 {
            return None;
        }
        if !meta.has_lower_neighbor {
            for v in &mut bead.vertices {
                let h_orig = v.height_mm;
                v.height_mm *= self.z_stagger_ratio;
                v.z -= h_orig - v.height_mm;
            }
            bead.role_tag = "Perimeter::BrickBaseHalf";
            None
        } else {
            for v in &mut bead.vertices {
                v.z += v.height_mm * (1.0 - self.z_stagger_ratio);
            }
            bead.role_tag = "Perimeter::BrickStaggeredFull";
            if !meta.has_upper_neighbor {
                let cap_vertices: Vec<BeadVertex> = bead
                    .vertices
                    .iter()
                    .map(|v| {
                        let cap_h = v.height_mm * self.z_stagger_ratio;
                        BeadVertex {
                            x: v.x,
                            y: v.y,
                            z: v.z + cap_h,
                            width_mm: v.width_mm,
                            height_mm: cap_h,
                        }
                    })
                    .collect();
                let cap_meta = PerimeterLoopComponent {
                    island_id: meta.island_id,
                    layer_index: meta.layer_index,
                    concentric_ring_index: meta.concentric_ring_index,
                    has_upper_neighbor: false,
                    has_lower_neighbor: true,
                };
                let cap_bead = ExtrusionBeadComponent {
                    vertices: cap_vertices,
                    is_closed_loop: bead.is_closed_loop,
                    role_tag: "Perimeter::BrickTopCapHalf",
                };
                Some((cap_meta, cap_bead))
            } else {
                None
            }
        }
    }

    /// Alternates micro-dove-tail radial width modulation (±0.04 mm) between odd and even
    /// layers across perimeter beads to create 3D interlocked mechanical keyways, drastically
    /// enhancing interlaminar shear strength and delamination resistance.
    pub fn apply_radial_interlocking_keyways(&self, world: &mut SliceWorld) -> usize {
        let mut modulated = 0usize;

        for (id, meta) in &world.perimeters {
            if let Some(cur) = self.current_layer {
                if meta.layer_index != cur {
                    continue;
                }
            }
            if meta.concentric_ring_index >= 128 {
                continue; // Skip infill and support structures
            }

            if let Some(bead) = world.beads.get_mut(id) {
                if !bead.role_tag.starts_with("Perimeter::") || bead.vertices.len() < 2 {
                    continue;
                }

                let layer_is_even = meta.layer_index % 2 == 0;
                for (v_idx, v) in bead.vertices.iter_mut().enumerate() {
                    let delta = if layer_is_even {
                        if v_idx % 2 == 0 { 0.04 } else { -0.04 }
                    } else {
                        if v_idx % 2 == 0 { -0.04 } else { 0.04 }
                    };
                    v.width_mm = (v.width_mm + delta).clamp(0.25, 0.75);
                }
                modulated += 1;
            }
        }

        modulated
    }
}
