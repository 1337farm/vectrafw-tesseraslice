//! Staggered Perimeter Interleaving ("Brick Stacking") Slicer Pass (`brick_stack_plugin.rs`).
//!
//! Eliminates vertical crack-propagation planes across perimeter walls by vertically
//! staggering alternating concentric perimeter loops (`concentric_ring_index % 2 == 1`)
//! relative to the nominal layer grid:
//! - Layer 0 Base (`!has_lower_neighbor`): a gate-safe half-height course
//!   (`ratio * h`, default `0.5 * h`) extruded upward from the plate. Role tag
//!   `"Perimeter::BrickBaseHalf"`. NOTE: every same-layer bead stays at or
//!   below the nominal layer plane, because `DeterministicSafetyGatekeeper`
//!   rejects any subsequent pass whose capsule crosses a shared 1 mm horizon
//!   cell more than 50 µm above the current nozzle plane (fault 0x301). The
//!   `0.5 * h` notch above the half course is poured full by the next layer's
//!   descending odd ring, so the odd column bonds continuously with no
//!   unbonded pocket (wall_solid_bond).
//! - Intermediate Layers: shifted DOWNWARD by `(1 - ratio) * h` to straddle the
//!   LOWER horizontal seam plane ([(L-1+ratio)h, (L+ratio)h]). Role tag
//!   `"Perimeter::BrickStaggeredFull"`. (Lowered beads top out `(1 - ratio) * h`
//!   BELOW their own layer's nozzle plane, so no pass ever collides with the
//!   nozzle cone, and each course lands on the odd course below.)
//! - Terminal Top Layer (`!has_upper_neighbor`): an unraised half-height
//!   (`ratio * h`) cap course flush with the part's top surface, continuous with the
//!   odd column rising from below. Role tag `"Perimeter::BrickTopFlushHalf"`.
//!   (The ring was previously raised a full layer above the part top and capped with a
//!   floating bead above that.)
//! - Topological Dependency Wiring: Layer 0 prints the base before the outer wall;
//!   layers >= 1 print the outer wall before the descending odd ring.

extern crate alloc;
use crate::ecs_world::{EntityId, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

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
        // CLAIM-349: perimeter ids are allocated in layer order (spawn happens
        // inside the per-layer loop), so BTreeMap iteration is non-decreasing in
        // layer_index; once an entry's layer exceeds current_layer, every later
        // entry fails the current-layer filter too — break, preserving the
        // collected vec's order exactly.
        let mut target_entities: Vec<(EntityId, PerimeterLoopComponent)> = Vec::new();
        for (id, meta) in &world.perimeters {
            if let Some(cur) = self.current_layer {
                if meta.layer_index > cur {
                    break;
                }
                if meta.layer_index != cur {
                    continue;
                }
            }
            if meta.concentric_ring_index % 2 == 1 && meta.concentric_ring_index < 128 {
                target_entities.push((*id, meta.clone()));
            }
        }

        let mut ring_lookup: BTreeMap<(u32, u32, u32), Vec<EntityId>> = BTreeMap::new();
        // CLAIM-348: every lookup below uses a key whose layer component is the
        // target entity's `meta.layer_index`, and target entities are already
        // filtered to `current_layer` when it is set. So when `current_layer`
        // is Some, entries of other layers are never queried — skipping them
        // here yields identical lookup results (bit-identical constraints)
        // while making the build O(current-layer perimeters) instead of
        // O(whole sliding window) per layer.
        for (id, meta) in &world.perimeters {
            if let Some(cur) = self.current_layer {
                // CLAIM-349: same layer-ordered early break as target_entities.
                if meta.layer_index > cur {
                    break;
                }
                if meta.layer_index != cur {
                    continue;
                }
            }
            ring_lookup
                .entry((meta.island_id, meta.layer_index, meta.concentric_ring_index))
                .or_default()
                .push(*id);
        }
        // LEAN: membership set of existing constraint edges so the per-entity
        // "already constrained?" checks are O(1) instead of O(E) scans. The Vec
        // push order is untouched, so topological output is byte-identical.
        // CLAIM-349: every membership query below uses a pair containing a
        // current-layer entity id or a freshly spawned id; fresh ids appear in
        // no pre-existing edge (ids are strictly monotonic), so keeping only
        // edges that touch the current layer preserves every query result.
        let mut constraint_set: alloc::collections::BTreeSet<(EntityId, EntityId)> =
            alloc::collections::BTreeSet::new();
        for c in &world.order_constraints {
            if let Some(cur) = self.current_layer {
                let layer_of = |id: EntityId| world.perimeters.get(&id).map(|m| m.layer_index);
                if layer_of(c.predecessor) != Some(cur) && layer_of(c.successor) != Some(cur) {
                    continue;
                }
            }
            constraint_set.insert((c.predecessor, c.successor));
        }

        for (entity_id, meta) in target_entities {
            let mut terminal_straddle_id: Option<EntityId> = None;
            let mut straddle_bead: Option<ExtrusionBeadComponent> = None;

            {
                let Some(bead) = world.beads.get_mut(&entity_id) else {
                    continue;
                };

                if bead.role_tag.starts_with("Perimeter::Brick")
                    || bead.role_tag.starts_with("Perimeter::Hole")
                {
                    continue;
                }

                if !meta.has_lower_neighbor {
                    // Layer 0 base: gate-safe half-height course extruded upward from the
                    // plate (spans [0, ratio*h]). Every same-layer bead stays at or below
                    // the nominal layer plane so the nozzle-cone safety gate (fault 0x301)
                    // never rejects subsequent passes sharing the same 1 mm horizon cell.
                    for v in &mut bead.vertices {
                        let h_orig = v.height_mm;
                        let h_base = h_orig * self.z_stagger_ratio;
                        v.z -= h_orig - h_base;
                        v.height_mm = h_base;
                    }
                    bead.role_tag = "Perimeter::BrickBaseHalf";
                } else if !meta.has_upper_neighbor {
                    // Terminal top layer: an unraised half-height cap course flush with the
                    // part's top surface. Also clone the bead to spawn the lower-seam-straddling
                    // course [(N-2+r)*h, (N-1+r)*h] below it, closing the vertical air gap.
                    straddle_bead = Some(bead.clone());
                    for v in &mut bead.vertices {
                        v.height_mm *= 1.0 - self.z_stagger_ratio;
                    }
                    bead.role_tag = "Perimeter::BrickTopFlushHalf";
                } else {
                    // Intermediate layer: drop the full-height ring by (1 - ratio) * h
                    // to straddle the LOWER seam plane ([(L-1+ratio)h, (L+ratio)h]).
                    // The course lands on the previous odd course (or L0's half
                    // course), chaining the half-bond column with no unbonded
                    // pocket — and never rises above its own layer plane, so the
                    // nozzle-cone safety gate (fault 0x301) still passes. Raising
                    // here (as before) double-staggered with the weaver and left
                    // whole odd columns floating a slab too high.
                    for v in &mut bead.vertices {
                        v.z -= v.height_mm * (1.0 - self.z_stagger_ratio);
                    }
                    bead.role_tag = "Perimeter::BrickStaggeredFull";
                }
            }

            if let Some(mut sb) = straddle_bead {
                for v in &mut sb.vertices {
                    v.z -= v.height_mm * (1.0 - self.z_stagger_ratio);
                }
                sb.role_tag = "Perimeter::BrickStaggeredFull";
                let s_id = world.spawn_perimeter(meta.clone(), sb);
                // Enforce that the lower-seam-straddling course prints BEFORE the flush top cap!
                world.add_constraint(s_id, entity_id);
                terminal_straddle_id = Some(s_id);
            }

            // Collect all adjacent even ring entities (ring - 1, ring + 1, ring 0)
            let mut adjacent_even_ids: Vec<EntityId> = Vec::new();
            if meta.concentric_ring_index > 0 {
                let outer_key = (
                    meta.island_id,
                    meta.layer_index,
                    meta.concentric_ring_index - 1,
                );
                if let Some(ids) = ring_lookup.get(&outer_key) {
                    adjacent_even_ids.extend(ids);
                }
            }
            let inner_key = (
                meta.island_id,
                meta.layer_index,
                meta.concentric_ring_index + 1,
            );
            if let Some(ids) = ring_lookup.get(&inner_key) {
                adjacent_even_ids.extend(ids);
            }
            let ring0_key = (meta.island_id, meta.layer_index, 0);
            if let Some(ids) = ring_lookup.get(&ring0_key) {
                adjacent_even_ids.extend(ids);
            }

            let mut deduped_even_ids: Vec<EntityId> = Vec::new();
            let mut seen: alloc::collections::BTreeSet<EntityId> =
                alloc::collections::BTreeSet::new();
            for id in adjacent_even_ids {
                if id != entity_id && seen.insert(id) {
                    deduped_even_ids.push(id);
                }
            }

            if !meta.has_lower_neighbor {
                // Layer 0: gate-safe half-height first course (0 .. ratio*h)
                // prints before the full-height outer wall (0 .. h) and preceding ring.
                for even_id in deduped_even_ids {
                    if constraint_set.insert((entity_id, even_id)) {
                        world.add_constraint(entity_id, even_id);
                    }
                }
            } else {
                // Layers >= 1: full-height outer wall (L*h .. (L+1)h) prints
                // before the lower-seam-straddling brick
                // ((L-1+ratio)h .. (L+ratio)h), which leans on the outer
                // wall's lower half and the odd course below.
                for even_id in deduped_even_ids {
                    if constraint_set.insert((even_id, entity_id)) {
                        world.add_constraint(even_id, entity_id);
                    }
                    if let Some(s_id) = terminal_straddle_id {
                        if constraint_set.insert((even_id, s_id)) {
                            world.add_constraint(even_id, s_id);
                        }
                    }
                }
            }
        }
    }

    /// Single-loop processor matching System Architecture Specification Section 5.
    ///
    /// Returns `Some((meta, cap_bead))` only for the legacy top-cap contract, which is now
    /// retired: the terminal top layer is handled inline as an unraised flush half course,
    /// so this always returns `None` after mutating `bead` in place.
    pub fn process_layer(
        &self,
        meta: &PerimeterLoopComponent,
        bead: &mut ExtrusionBeadComponent,
    ) -> Option<(PerimeterLoopComponent, ExtrusionBeadComponent)> {
        if meta.concentric_ring_index.is_multiple_of(2) {
            return None;
        }
        if !meta.has_lower_neighbor {
            for v in &mut bead.vertices {
                let h_orig = v.height_mm;
                let h_base = h_orig * self.z_stagger_ratio;
                v.z -= h_orig - h_base;
                v.height_mm = h_base;
            }
            bead.role_tag = "Perimeter::BrickBaseHalf";
            None
        } else if !meta.has_upper_neighbor {
            for v in &mut bead.vertices {
                v.height_mm *= 1.0 - self.z_stagger_ratio;
            }
            bead.role_tag = "Perimeter::BrickTopFlushHalf";
            None
        } else {
            // Intermediate layer: lower-seam straddle matching `run_pass` —
            // chains onto the odd course below with no unbonded pocket.
            for v in &mut bead.vertices {
                v.z -= v.height_mm * (1.0 - self.z_stagger_ratio);
            }
            bead.role_tag = "Perimeter::BrickStaggeredFull";
            None
        }
    }

    /// Alternates micro-dove-tail radial width modulation (±0.04 mm) between odd and even
    /// layers across perimeter beads to create 3D interlocked mechanical keyways, drastically
    /// enhancing interlaminar shear strength and delamination resistance.
    pub fn apply_radial_interlocking_keyways(&self, world: &mut SliceWorld) -> usize {
        let mut modulated = 0usize;

        for (id, meta) in &world.perimeters {
            if let Some(cur) = self.current_layer {
                // CLAIM-349: layer-ordered early break (see run_pass).
                if meta.layer_index > cur {
                    break;
                }
                if meta.layer_index != cur {
                    continue;
                }
            }
            if meta.concentric_ring_index >= 128 {
                continue; // Skip infill and support structures
            }

            if let Some(bead) = world.beads.get_mut(id) {
                if !bead.role_tag.starts_with("Perimeter::")
                    || bead.role_tag.starts_with("Perimeter::Hole")
                    || bead.vertices.len() < 2
                {
                    continue;
                }

                let layer_is_even = meta.layer_index % 2 == 0;
                for (v_idx, v) in bead.vertices.iter_mut().enumerate() {
                    let delta = if layer_is_even {
                        if v_idx % 2 == 0 {
                            0.04
                        } else {
                            -0.04
                        }
                    } else {
                        if v_idx % 2 == 0 {
                            -0.04
                        } else {
                            0.04
                        }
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

    use crate::ecs_world::{
        BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld,
    };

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
        // Odd ring, layer 0 (no lower neighbor) -> BrickBaseFirstCourse, no cap
        let e = world.spawn_perimeter(
            meta(1, 0, 1, false, false),
            bead(0.2, 0.2, "Perimeter::Inner"),
        );
        pass.run_pass(&mut world);
        {
            let b = world.beads.get(&e).unwrap();
            assert_eq!(b.role_tag, "Perimeter::BrickBaseHalf");
            assert!((b.vertices[0].height_mm - 0.10).abs() < 1e-9);
            assert!((b.vertices[0].z - 0.10).abs() < 1e-9);
        }
        // The floating top-cap bead is retired.
        let cap = world
            .beads
            .values()
            .find(|b| b.role_tag == "Perimeter::BrickTopCapHalf");
        assert!(cap.is_none());
        // Already-brick bead should be skipped on a second run
        pass.run_pass(&mut world);
        let b = world.beads.get(&e).unwrap();
        assert!((b.vertices[0].height_mm - 0.10).abs() < 1e-9);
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
        // Lower-seam straddle, same as `process_layer`: [(L-1+r)h,(L+r)h].
        assert!((b.vertices[0].height_mm - 0.20).abs() < 1e-9);
        assert!((b.vertices[0].z - 0.30).abs() < 1e-9);
        assert!(!world
            .beads
            .values()
            .any(|b| b.role_tag == "Perimeter::BrickTopCapHalf"));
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
        // Terminal top-layer odd ring: unraised half-height flush cap course
        assert_eq!(world.beads[&e2].role_tag, "Perimeter::BrickTopFlushHalf");
        assert!((world.beads[&e2].vertices[0].height_mm - 0.10).abs() < 1e-9);
        assert!((world.beads[&e2].vertices[0].z - 0.60).abs() < 1e-9);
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
        // process_layer never emits cap beads anymore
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
        // Terminal top layer: unraised half-height flush course instead of a raised
        // ring with a floating cap bead above the part top.
        assert_eq!(b.role_tag, "Perimeter::BrickTopFlushHalf");
        assert!((b.vertices[0].height_mm - 0.10).abs() < 1e-9);
        assert!((b.vertices[0].z - 0.40).abs() < 1e-9);
        assert!(cap.is_none());
    }

    #[test]
    fn test_process_layer_staggered_no_cap() {
        let pass = BrickStackPerimeterPass::new(0.5);
        let mut b = bead(0.4, 0.2, "Perimeter::Inner");
        let m = meta(1, 1, 1, true, true); // has lower, has upper
        let cap = pass.process_layer(&m, &mut b);
        assert_eq!(b.role_tag, "Perimeter::BrickStaggeredFull");
        // Lower-seam straddle: full-height ring drops by (1-ratio)*h onto the
        // odd course below ([0.2,0.4] -> [0.1,0.3]), chaining the half-bond
        // column with no unbonded pocket and never above its layer plane.
        assert!((b.vertices[0].height_mm - 0.20).abs() < 1e-9);
        assert!((b.vertices[0].z - 0.30).abs() < 1e-9);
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
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.4,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 1.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.4,
                        height_mm: 0.2,
                    },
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
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.4,
                        width_mm: 0.4,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 1.0,
                        y: 0.0,
                        z: 0.4,
                        width_mm: 0.4,
                        height_mm: 0.2,
                    },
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
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.4,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 1.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.4,
                        height_mm: 0.2,
                    },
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
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.4,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 1.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.4,
                        height_mm: 0.2,
                    },
                ],
                is_closed_loop: false,
                role_tag: "Infill::Grid",
            },
        );
        // Single vertex -> skipped
        let e_single = world.spawn_perimeter(
            meta(1, 0, 0, false, false),
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.2,
                    width_mm: 0.4,
                    height_mm: 0.2,
                }],
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        // Hole perimeter -> skipped
        let e_hole = world.spawn_perimeter(
            meta(1, 0, 0, false, false),
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.4,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 1.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.4,
                        height_mm: 0.2,
                    },
                ],
                is_closed_loop: false,
                role_tag: "Perimeter::HoleOuter",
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
        // Hole perimeter untouched
        assert_eq!(world.beads[&e_hole].vertices[0].width_mm, 0.4);
    }

    #[test]
    fn test_apply_radial_interlocking_keyways_layer_guard() {
        let pass = BrickStackPerimeterPass::with_layer(0.5, 2);
        let mut world = SliceWorld::new();
        let e_other = world.spawn_perimeter(
            meta(1, 0, 0, false, false), // layer 0, not current layer 2
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.4,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 1.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.4,
                        height_mm: 0.2,
                    },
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
