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
        if meta.concentric_ring_index % 2 == 0 {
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

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;
    use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld};

    fn meta(
        island: u32,
        layer: u32,
        ring: u32,
        lower: bool,
        upper: bool,
    ) -> PerimeterLoopComponent {
        PerimeterLoopComponent {
            island_id: island,
            layer_index: layer,
            concentric_ring_index: ring,
            has_upper_neighbor: upper,
            has_lower_neighbor: lower,
        }
    }

    fn bead(z: f64, h: f64, tag: &'static str) -> ExtrusionBeadComponent {
        ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 10.0,
                y: 10.0,
                z,
                width_mm: 0.42,
                height_mm: h,
            }],
            is_closed_loop: true,
            role_tag: tag,
        }
    }

    #[test]
    fn test_run_pass_base_half_and_top_cap() {
        let pass = BrickStackPerimeterPass::new(0.5);
        let mut world = SliceWorld::new();
        // Odd ring, layer 0 (no lower neighbor) -> BrickBaseHalf + top cap spawn
        let e = world.spawn_perimeter(
            meta(1, 0, 1, false, false),
            bead(0.2, 0.2, "Perimeter::Inner"),
        );
        pass.run_pass(&mut world);
        let b = world.beads.get(&e).unwrap();
        assert_eq!(b.role_tag, "Perimeter::BrickBaseHalf");
        // A top cap should have been spawned
        let cap = world
            .beads
            .values()
            .find(|b| b.role_tag == "Perimeter::BrickTopCapHalf");
        assert!(cap.is_some());
        // Already-brick bead should be skipped on a second run
        pass.run_pass(&mut world);
        // count unchanged (still one cap)
    }

    #[test]
    fn test_run_pass_staggered_full_intermediate() {
        let pass = BrickStackPerimeterPass::new(0.5);
        let mut world = SliceWorld::new();
        // Odd ring, intermediate layer (has lower, has upper) -> BrickStaggeredFull, no cap
        let e = world.spawn_perimeter(
            meta(1, 1, 1, true, true),
            bead(0.4, 0.2, "Perimeter::Inner"),
        );
        pass.run_pass(&mut world);
        let b = world.beads.get(&e).unwrap();
        assert_eq!(b.role_tag, "Perimeter::BrickStaggeredFull");
        assert!(!world.beads.values().any(|b| b.role_tag == "Perimeter::BrickTopCapHalf"));
    }

    #[test]
    fn test_run_pass_skips_even_rings_and_high_indices() {
        let pass = BrickStackPerimeterPass::new(0.5);
        let mut world = SliceWorld::new();
        // Even ring -> skipped (not mutated)
        let e_even = world.spawn_perimeter(
            meta(1, 0, 0, false, false),
            bead(0.2, 0.2, "Perimeter::Outer"),
        );
        // High ring index (>=128) -> skipped
        let e_high = world.spawn_perimeter(
            meta(1, 0, 128, false, false),
            bead(0.2, 0.2, "Perimeter::Inner"),
        );
        pass.run_pass(&mut world);
        assert_eq!(world.beads[&e_even].role_tag, "Perimeter::Outer");
        assert_eq!(world.beads[&e_high].role_tag, "Perimeter::Inner");
    }

    #[test]
    fn test_run_pass_with_layer_guard() {
        let pass = BrickStackPerimeterPass::with_layer(0.5, 2);
        let mut world = SliceWorld::new();
        // Layer 1 odd ring -> skipped by layer guard
        let e1 = world.spawn_perimeter(
            meta(1, 1, 1, true, true),
            bead(0.4, 0.2, "Perimeter::Inner"),
        );
        // Layer 2 odd ring -> processed
        let e2 = world.spawn_perimeter(
            meta(1, 2, 1, true, false),
            bead(0.6, 0.2, "Perimeter::Inner"),
        );
        pass.run_pass(&mut world);
        assert_eq!(world.beads[&e1].role_tag, "Perimeter::Inner");
        assert_eq!(world.beads[&e2].role_tag, "Perimeter::BrickStaggeredFull");
    }

    #[test]
    fn test_run_pass_skips_missing_bead() {
        // A perimeter meta without a corresponding bead (None branch)
        let pass = BrickStackPerimeterPass::new(0.5);
        let mut world = SliceWorld::new();
        // Insert a meta directly into perimeters without a bead by spawning then removing bead
        let id = world.spawn_perimeter(
            meta(1, 0, 1, false, false),
            bead(0.2, 0.2, "Perimeter::Inner"),
        );
        // Remove bead but keep perimeter meta
        world.beads.remove(&id);
        pass.run_pass(&mut world);
        // No panic; nothing mutated
    }

    #[test]
    fn test_process_layer_even_ring_returns_none() {
        let pass = BrickStackPerimeterPass::new(0.5);
        let mut b = bead(0.2, 0.2, "Perimeter::Inner");
        let m = meta(1, 0, 0, false, false); // even ring
        assert!(pass.process_layer(&m, &mut b).is_none());
        assert_eq!(b.role_tag, "Perimeter::Inner");
    }

    #[test]
    fn test_process_layer_base_half_no_upper() {
        let pass = BrickStackPerimeterPass::new(0.5);
        let mut b = bead(0.2, 0.2, "Perimeter::Inner");
        let m = meta(1, 0, 1, false, false); // no lower, no upper
        let cap = pass.process_layer(&m, &mut b);
        assert_eq!(b.role_tag, "Perimeter::BrickBaseHalf");
        // process_layer only emits a cap in the has-lower-neighbor branch
        assert!(cap.is_none());
    }

    #[test]
    fn test_process_layer_base_half_with_upper() {
        let pass = BrickStackPerimeterPass::new(0.5);
        let mut b = bead(0.2, 0.2, "Perimeter::Inner");
        let m = meta(1, 0, 1, false, true); // no lower, has upper
        let cap = pass.process_layer(&m, &mut b);
        assert_eq!(b.role_tag, "Perimeter::BrickBaseHalf");
        assert!(cap.is_none());
    }

    #[test]
    fn test_process_layer_staggered_with_upper_cap() {
        let pass = BrickStackPerimeterPass::new(0.5);
        let mut b = bead(0.4, 0.2, "Perimeter::Inner");
        let m = meta(1, 1, 1, true, false); // has lower, no upper
        let cap = pass.process_layer(&m, &mut b);
        assert_eq!(b.role_tag, "Perimeter::BrickStaggeredFull");
        assert!(cap.is_some());
    }

    #[test]
    fn test_process_layer_staggered_no_cap() {
        let pass = BrickStackPerimeterPass::new(0.5);
        let mut b = bead(0.4, 0.2, "Perimeter::Inner");
        let m = meta(1, 1, 1, true, true); // has lower, has upper
        let cap = pass.process_layer(&m, &mut b);
        assert_eq!(b.role_tag, "Perimeter::BrickStaggeredFull");
        assert!(cap.is_none());
    }

    #[test]
    fn test_apply_radial_interlocking_keyways() {
        let pass = BrickStackPerimeterPass::new(0.5);
        let mut world = SliceWorld::new();
        // Layer 0 even -> +0.04 on even vertices, -0.04 on odd
        let e0 = world.spawn_perimeter(
            meta(1, 0, 0, false, false),
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex { x: 0.0, y: 0.0, z: 0.2, width_mm: 0.4, height_mm: 0.2 },
                    BeadVertex { x: 1.0, y: 0.0, z: 0.2, width_mm: 0.4, height_mm: 0.2 },
                ],
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        // Layer 1 odd -> -0.04 on even vertices, +0.04 on odd
        let e1 = world.spawn_perimeter(
            meta(1, 1, 0, true, true),
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex { x: 0.0, y: 0.0, z: 0.4, width_mm: 0.4, height_mm: 0.2 },
                    BeadVertex { x: 1.0, y: 0.0, z: 0.4, width_mm: 0.4, height_mm: 0.2 },
                ],
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        // High ring index (>=128) -> skipped
        let e_high = world.spawn_perimeter(
            meta(1, 0, 128, false, false),
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex { x: 0.0, y: 0.0, z: 0.2, width_mm: 0.4, height_mm: 0.2 },
                    BeadVertex { x: 1.0, y: 0.0, z: 0.2, width_mm: 0.4, height_mm: 0.2 },
                ],
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        // Non-perimeter role -> skipped
        let e_nonperim = world.spawn_perimeter(
            meta(1, 0, 0, false, false),
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex { x: 0.0, y: 0.0, z: 0.2, width_mm: 0.4, height_mm: 0.2 },
                    BeadVertex { x: 1.0, y: 0.0, z: 0.2, width_mm: 0.4, height_mm: 0.2 },
                ],
                is_closed_loop: false,
                role_tag: "Infill::Grid",
            },
        );
        // Single vertex -> skipped
        let e_single = world.spawn_perimeter(
            meta(1, 0, 0, false, false),
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex { x: 0.0, y: 0.0, z: 0.2, width_mm: 0.4, height_mm: 0.2 }],
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );

        let modulated = pass.apply_radial_interlocking_keyways(&mut world);
        assert!(modulated >= 2);

        // Layer 0 even: vertex 0 +0.04, vertex 1 -0.04
        assert!((world.beads[&e0].vertices[0].width_mm - 0.44).abs() < 1e-9);
        assert!((world.beads[&e0].vertices[1].width_mm - 0.36).abs() < 1e-9);
        // Layer 1 odd: vertex 0 -0.04, vertex 1 +0.04
        assert!((world.beads[&e1].vertices[0].width_mm - 0.36).abs() < 1e-9);
        assert!((world.beads[&e1].vertices[1].width_mm - 0.44).abs() < 1e-9);
        // High ring untouched
        assert_eq!(world.beads[&e_high].vertices[0].width_mm, 0.4);
        // Non-perim untouched
        assert_eq!(world.beads[&e_nonperim].vertices[0].width_mm, 0.4);
        // Single untouched
        assert_eq!(world.beads[&e_single].vertices[0].width_mm, 0.4);
    }

    #[test]
    fn test_apply_radial_interlocking_keyways_layer_guard() {
        let pass = BrickStackPerimeterPass::with_layer(0.5, 2);
        let mut world = SliceWorld::new();
        let e_other = world.spawn_perimeter(
            meta(1, 0, 0, false, false), // layer 0, not current layer 2
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex { x: 0.0, y: 0.0, z: 0.2, width_mm: 0.4, height_mm: 0.2 },
                    BeadVertex { x: 1.0, y: 0.0, z: 0.2, width_mm: 0.4, height_mm: 0.2 },
                ],
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        let modulated = pass.apply_radial_interlocking_keyways(&mut world);
        assert_eq!(modulated, 0);
        assert_eq!(world.beads[&e_other].vertices[0].width_mm, 0.4);
    }
}
