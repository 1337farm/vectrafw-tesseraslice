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
use alloc::vec::Vec;

/// Staggered Perimeter Interleaving ("Brick Stacking") DAG Pass.
pub struct BrickStackPerimeterPass {
    /// Vertical Z stagger ratio for odd concentric perimeter rings (default `0.50`).
    pub z_stagger_ratio: f64,
    /// Optional active layer index guard to prevent re-mutating entities in the sliding window.
    pub current_layer: Option<u32>,
    /// Measured residual top gap (mm): the unfilled portion of the terminal-top
    /// layer cell (`total_layers*h - span`, >= 0 since the `ceil` grid covers
    /// the span). `0.0` reproduces the historical uniform-grid cap exactly (no
    /// half course). Only consulted on the terminal
    /// top layer, where it lets `HalfLayerBrickPass::plan_half_layer` pour a
    /// partial `0.5h` cap when the residual warrants it (CLAIM-915).
    pub measured_top_gap_mm: f64,
}

/// Half-layer brick compensation executor (TODO_MASTER_750 [127]).
///
/// Runs after all full layers complete: the top layer is the unfinished layer
/// by construction (`total_layers = ceil(span / h)`), so this shapes its flush
/// cap and lower-seam-straddling course. `plan()` generalizes the same split
/// to a measured `gap_mm` for partial-`0.5` fulfillment; the production call
/// path feeds the measured residual top gap (model span minus whole layers)
/// into it, so a partial `0.5h` top course is planned only when the residual
/// warrants it. An exact-multiple span (`gap≈0`) plans no half course, so the
/// terminal-top output is identical to the historical uniform-grid cap.
pub struct HalfLayerBrickPass {
    /// Vertical Z stagger ratio, shared with the parent brick pass.
    pub z_stagger_ratio: f64,
}

impl HalfLayerBrickPass {
    pub const fn new(z_stagger_ratio: f64) -> Self {
        Self { z_stagger_ratio }
    }

    /// Shapes the terminal-top flush cap in place and returns the
    /// lower-seam-straddling course: exactly the historical inline ops — the
    /// same vertex updates, the same tags, the same spawn/ordering contract
    /// in the caller (pinned bit-identical by the md5 gate).
    pub fn execute_terminal_top(
        &self,
        bead: &mut ExtrusionBeadComponent,
    ) -> ExtrusionBeadComponent {
        let empty = crate::ecs_world::UniformBeadStyleTable::default();
        self.execute_terminal_top_styled(bead, &empty)
    }

    pub fn execute_terminal_top_styled(
        &self,
        bead: &mut ExtrusionBeadComponent,
        styles: &crate::ecs_world::UniformBeadStyleTable,
    ) -> ExtrusionBeadComponent {
        let mut straddle_bead = bead.clone();
        for v in bead.vertices.make_varied_mut(styles) {
            v.height_mm *= 1.0 - self.z_stagger_ratio;
        }
        bead.role_tag = "Perimeter::BrickTopFlushHalf";
        for v in straddle_bead.vertices.make_varied_mut(styles) {
            v.z -= v.height_mm * (1.0 - self.z_stagger_ratio);
        }
        straddle_bead.role_tag = "Perimeter::BrickStaggeredFull";
        straddle_bead
    }

    /// Pure gap plan for half-layer compensation: split `gap_mm` into whole-`h`
    /// courses plus at most one `0.5h` course. Delegates to the tested
    /// `zwave_safety` derivation so the executor and the validator share one
    /// source of truth for what "half-layer compensation" means.
    pub fn plan_half_layer(
        layer_height_mm: f64,
        gap_mm: f64,
    ) -> crate::zwave_safety::HalfLayerBrickCompensation {
        crate::zwave_safety::plan_half_layer_compensation(layer_height_mm, gap_mm)
    }
}

#[derive(Default)]
pub struct BrickStackScratch {
    target_entities: Vec<(EntityId, PerimeterLoopComponent)>,
    ring_entries: Vec<((u32, u32, u32), EntityId)>,
    adjacent_even_ids: Vec<EntityId>,
    deduped_even_ids: Vec<EntityId>,
}

impl BrickStackPerimeterPass {
    pub const fn new(z_stagger_ratio: f64) -> Self {
        Self {
            z_stagger_ratio,
            current_layer: None,
            measured_top_gap_mm: 0.0,
        }
    }

    pub const fn with_layer(z_stagger_ratio: f64, current_layer: u32) -> Self {
        Self {
            z_stagger_ratio,
            current_layer: Some(current_layer),
            measured_top_gap_mm: 0.0,
        }
    }

    /// Builder: attach the measured residual top gap (mm) so the terminal-top
    /// layer can plan a partial `0.5h` cap course. `0.0` (the default) keeps
    /// the historical uniform-grid cap byte-identical.
    pub const fn with_measured_top_gap(
        mut self,
        measured_top_gap_mm: f64,
    ) -> Self {
        self.measured_top_gap_mm = measured_top_gap_mm;
        self
    }

    /// Equal range of ring-index entries for `key`, via binary search.
    ///
    /// The index is sorted by key (stable: per-key insertion order is
    /// EntityId-ascending, exactly the order the old `BTreeMap` value-`Vec`s
    /// accumulated), so `partition_point` brackets precisely the entries a
    /// `BTreeMap::get(&key)` lookup returned — same ids, same order, no
    /// per-key allocation and no tree nodes.
    fn ring_range(
        index: &[((u32, u32, u32), EntityId)],
        key: (u32, u32, u32),
    ) -> &[((u32, u32, u32), EntityId)] {
        let lo = index.partition_point(|e| e.0 < key);
        let hi = index.partition_point(|e| e.0 <= key);
        &index[lo..hi]
    }

    /// Executes the Brick Stacking pass across all entities in `SliceWorld`
    /// (Technical White Paper Section 9, Module 5).
    ///
    /// CLAIM-910: single fused scan + sorted index + set-free emission.
    /// The old code scanned the whole world twice per layer (target filter,
    /// then a `BTreeMap` build over all window layers with one heap node per
    /// entry plus one `Vec` per key) and rebuilt a `BTreeSet` of *every*
    /// historical constraint edge per layer for dedup. All three structures
    /// are replaced without changing one emitted edge or bead (proof in the
    /// `constraint_set` note below and the `reference_run_pass_old`
    /// equivalence test): one linear scan collects targets and index
    /// entries, one stable sort orders the index exactly like the map, and
    /// binary-searched equal ranges answer the lookups.
    pub fn run_pass(&self, world: &mut SliceWorld, layer_height_mm: f64) {
        let mut scratch = BrickStackScratch::default();
        self.run_pass_with_scratch(world, layer_height_mm, &mut scratch);
    }

    pub fn run_pass_with_scratch(
        &self,
        world: &mut SliceWorld,
        layer_height_mm: f64,
        scratch: &mut BrickStackScratch,
    ) {
        let target_entities = &mut scratch.target_entities;
        target_entities.clear();
        let ring_entries = &mut scratch.ring_entries;
        ring_entries.clear();
        // CLAIM-349: early-break + current-layer-only index.
        //
        // Derivation. `world.perimeters` is a `BTreeMap<EntityId, _>` and
        // `EntityId`s are strictly monotonic in spawn order
        // (`spawn_perimeter` allocates `next_id` then increments; eviction
        // never resets it). Walls are spawned in ascending layer order (the
        // pipeline compiles layer `L` right after spawning `L`'s walls) and
        // every entity spawned *during* this pass (the straddle courses
        // below) carries this run's layer, so iteration is non-decreasing
        // in `layer_index`. Hence once `meta.layer_index > cur`, every
        // remaining entry fails the `== cur` guard: `break` drops nothing
        // the guard would keep, and `continue` on `< cur` skips only
        // non-matching lower layers. Further, every `ring_range` probe
        // below keys on `(island, meta.layer_index, ring)` with `meta`
        // drawn from `target_entities` (all `== cur` when guarded), so
        // lower-layer entries can never match a probe: skipping their
        // `ring_entries` push yields identical equal-ranges (CLAIM-348's
        // restriction, re-applied to the CLAIM-910 fused scan). Unguarded
        // (`None`) keeps the old full scan.
        for (id, meta) in &world.perimeters {
            if let Some(cur) = self.current_layer {
                if meta.layer_index > cur {
                    break;
                }
                if meta.layer_index != cur {
                    continue;
                }
            }
            if meta.concentric_ring_index % 2 == 1 && meta.concentric_ring_index < 128
            {
                target_entities.push((*id, *meta));
            }
            ring_entries.push((
                (
                    meta.island_id,
                    meta.layer_index,
                    meta.concentric_ring_index,
                ),
                *id,
            ));
        }
        // Stable: equal keys keep perimeters-iteration (EntityId-ascending)
        // order, matching the old per-key value-Vec push order exactly.
        ring_entries.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        // NO `constraint_set`: every historical `insert` returned true.
        // `EntityId`s are monotonic and never reused (`next_id` only
        // increments; window eviction never resets it), so no pair emitted
        // here can equal a pair from an earlier run: all inserted edges
        // reference current-run entities (odd-ring targets of this run's
        // layer(s), freshly spawned straddle ids, same-layer even rings).
        // Within a run each entity is processed at most once — its bead is
        // retagged `Perimeter::Brick*` in the same iteration *before* any
        // insert, so a second same-layer call skips every tagged entity
        // before reaching the inserts (and untagged entities insert
        // nothing). The straddle edge was already unconditional for the
        // same reason (fresh id). Emitting unconditionally therefore
        // produces the identical ordered edge multiset with no O(E log E)
        // per-layer rebuild and no per-edge set lookups.
        //
        // Per-entity scratch (`adjacent_even_ids`, `deduped_even_ids`) is
        // hoisted out of the loop and `clear()`ed: same push order, no
        // per-entity allocations. First-occurrence dedup by linear scan
        // replaces the per-entity `BTreeSet` — neighbor lists hold a handful
        // of ids and the output order (first-seen) is identical.
        let adjacent_even_ids = &mut scratch.adjacent_even_ids;
        adjacent_even_ids.clear();
        let deduped_even_ids = &mut scratch.deduped_even_ids;
        deduped_even_ids.clear();

        for (entity_id, meta) in target_entities.drain(..) {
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
                    let ratio = self.z_stagger_ratio;
                    bead.vertices.map_attributes(&mut world.bead_styles, |z, _w, h| {
                        let h_orig = *h;
                        let h_base = h_orig * ratio;
                        *z -= h_orig - h_base;
                        *h = h_base;
                    });
                    bead.role_tag = "Perimeter::BrickBaseHalf";
                } else if !meta.has_upper_neighbor {
                    // Terminal top layer: the unfinished-layer compensation lives in
                    // `HalfLayerBrickPass::execute_terminal_top` (TODO_MASTER_750
                    // [127]). With `measured_top_gap_mm == 0.0` (exact-multiple
                    // span) this is the historical unraised half-height flush cap +
                    // lower-seam-straddling course, pinned bit-identical by the md5
                    // gate. When a residual top gap is measured (CLAIM-915), the
                    // gap plan decides whether a partial `0.5h` cap is warranted:
                    // if it is not, the flush cap is raised to the full remaining
                    // height so the top surface still lands flush with the model.
                    let half = HalfLayerBrickPass::new(self.z_stagger_ratio);
                    let plan = HalfLayerBrickPass::plan_half_layer(
                        layer_height_mm,
                        self.measured_top_gap_mm,
                    );
                    if plan.half_course {
                        straddle_bead = Some(half.execute_terminal_top_styled(bead, &world.bead_styles));
                    } else {
                        // No partial course warranted: keep the historical flush
                        // cap shape (straddle + half-height cap) for gap≈0, but for
                        // a nonzero sub-half residual raise the cap to full height so
                        // the wall reaches the model top.
                        straddle_bead = Some(half.execute_terminal_top_styled(bead, &world.bead_styles));
                        if self.measured_top_gap_mm > 1e-9 {
                            let ratio = self.z_stagger_ratio;
                            bead.vertices.map_attributes(&mut world.bead_styles, |_z, _w, h| {
                                *h /= 1.0 - ratio;
                            });
                        }
                    }
                } else {
                    // Intermediate layer: drop the full-height ring by (1 - ratio) * h
                    // to straddle the LOWER seam plane ([(L-1+ratio)h, (L+ratio)h]).
                    // The course lands on the previous odd course (or L0's half
                    // course), chaining the half-bond column with no unbonded
                    // pocket — and never rises above its own layer plane, so the
                    // nozzle-cone safety gate (fault 0x301) still passes. Raising
                    // here (as before) double-staggered with the weaver and left
                    // whole odd columns floating a slab too high.
                    let ratio = self.z_stagger_ratio;
                    bead.vertices.map_attributes(&mut world.bead_styles, |z, _w, h| {
                        *z -= *h * (1.0 - ratio);
                    });
                    bead.role_tag = "Perimeter::BrickStaggeredFull";
                }
            }

            // Spawn the executor-shaped straddle course (already shifted and
            // tagged by `execute_terminal_top`) and pin it before the cap.
            if let Some(sb) = straddle_bead {
                let s_id = world.spawn_perimeter(meta, sb);
                // Enforce that the lower-seam-straddling course prints BEFORE the flush top cap!
                world.add_constraint(s_id, entity_id);
                terminal_straddle_id = Some(s_id);
            }

            // Collect all adjacent even ring entities (ring - 1, ring + 1, ring 0).
            // Same query order as before (outer, inner, ring 0); the sorted
            // index returns the same id sequences the map lookups returned.
            adjacent_even_ids.clear();
            if meta.concentric_ring_index > 0 {
                let outer_key = (
                    meta.island_id,
                    meta.layer_index,
                    meta.concentric_ring_index - 1,
                );
                adjacent_even_ids.extend(
                    Self::ring_range(&ring_entries, outer_key)
                        .iter()
                        .map(|e| e.1),
                );
            }
            let inner_key = (
                meta.island_id,
                meta.layer_index,
                meta.concentric_ring_index + 1,
            );
            adjacent_even_ids.extend(
                Self::ring_range(&ring_entries, inner_key)
                    .iter()
                    .map(|e| e.1),
            );
            let ring0_key = (meta.island_id, meta.layer_index, 0);
            adjacent_even_ids.extend(
                Self::ring_range(&ring_entries, ring0_key)
                    .iter()
                    .map(|e| e.1),
            );

            deduped_even_ids.clear();
            for &id in adjacent_even_ids.iter() {
                if id != entity_id && !deduped_even_ids.contains(&id) {
                    deduped_even_ids.push(id);
                }
            }

            if !meta.has_lower_neighbor {
                // Layer 0: gate-safe half-height first course (0 .. ratio*h)
                // prints before the full-height outer wall (0 .. h) and preceding ring.
                for &even_id in deduped_even_ids.iter() {
                    // Unconditional: the pair is novel by the freshness proof
                    // above (monotonic ids + tag-before-insert), so the old
                    // set check always passed.
                    world.add_constraint(entity_id, even_id);
                }
            } else {
                // Layers >= 1: full-height outer wall (L*h .. (L+1)h) prints
                // before the lower-seam-straddling brick
                // ((L-1+ratio)h .. (L+ratio)h), which leans on the outer
                // wall's lower half and the odd course below.
                for &even_id in deduped_even_ids.iter() {
                    world.add_constraint(even_id, entity_id);
                    if let Some(s_id) = terminal_straddle_id {
                        world.add_constraint(even_id, s_id);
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
        let styles = crate::ecs_world::UniformBeadStyleTable::default();
        if meta.concentric_ring_index.is_multiple_of(2) {
            return None;
        }
        if !meta.has_lower_neighbor {
            for v in bead.vertices.make_varied_mut(&styles) {
                let h_orig = v.height_mm;
                let h_base = h_orig * self.z_stagger_ratio;
                v.z -= h_orig - h_base;
                v.height_mm = h_base;
            }
            bead.role_tag = "Perimeter::BrickBaseHalf";
            None
        } else if !meta.has_upper_neighbor {
            for v in bead.vertices.make_varied_mut(&styles) {
                v.height_mm *= 1.0 - self.z_stagger_ratio;
            }
            bead.role_tag = "Perimeter::BrickTopFlushHalf";
            None
        } else {
            // Intermediate layer: lower-seam straddle matching `run_pass` —
            // chains onto the odd course below with no unbonded pocket.
            for v in bead.vertices.make_varied_mut(&styles) {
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
            // CLAIM-349 break: iteration is non-decreasing in `layer_index`
            // (monotonic `EntityId` spawn order, layers spawned ascending;
            // see the `run_pass` note), so past `cur` no later entry can
            // satisfy the guard.
            if let Some(cur) = self.current_layer {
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
                let (d_even, d_odd) = if layer_is_even {
                    (0.04, -0.04)
                } else {
                    (-0.04, 0.04)
                };
                match &mut bead.vertices {
                    crate::ecs_world::BeadVertices::Span { style_idx, .. }
                    | crate::ecs_world::BeadVertices::Uniform { style_idx, .. } => {
                        let mut s = world.bead_styles.get(*style_idx);
                        s.width_mm = (s.width_mm + d_even).clamp(0.25, 0.75);
                        s.odd_width_mm = (s.odd_width_mm + d_odd).clamp(0.25, 0.75);
                        *style_idx = world.bead_styles.intern(s);
                    }
                    crate::ecs_world::BeadVertices::Varied(verts) => {
                        for (v_idx, v) in verts.iter_mut().enumerate() {
                            let delta = if v_idx % 2 == 0 { d_even } else { d_odd };
                            v.width_mm = (v.width_mm + delta).clamp(0.25, 0.75);
                        }
                    }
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
    use alloc::collections::BTreeMap;
    use alloc::vec;

    use crate::ecs_world::{
        BeadVertex, EntityId, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld,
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
            }].into(),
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
        pass.run_pass(&mut world, 0.2);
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
        pass.run_pass(&mut world, 0.2);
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
        pass.run_pass(&mut world, 0.2);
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
        pass.run_pass(&mut world, 0.2);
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
        pass.run_pass(&mut world, 0.2);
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
        pass.run_pass(&mut world, 0.2);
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
                ].into(),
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
                ].into(),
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
                ].into(),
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
                ].into(),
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
                }].into(),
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
                ].into(),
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
                ].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        let modulated = pass.apply_radial_interlocking_keyways(&mut world);
        assert_eq!(modulated, 0);
        assert_eq!(world.beads[&e_other].vertices[0].width_mm, 0.4);
    }
    // Verbatim pre-CLAIM-910 `run_pass` (renamed + `self.` -> `pass.`
    // only) as the bit-identity oracle for the restructured pass above.
    fn reference_run_pass_old(pass: &BrickStackPerimeterPass, world: &mut SliceWorld) {
        let target_entities: Vec<(EntityId, PerimeterLoopComponent)> = world
            .perimeters
            .iter()
            .filter(|(_, meta)| {
                if let Some(cur) = pass.current_layer {
                    if meta.layer_index != cur {
                        return false;
                    }
                }
                meta.concentric_ring_index % 2 == 1 && meta.concentric_ring_index < 128
            })
            .map(|(id, meta)| (*id, meta.clone()))
            .collect();

        let mut ring_lookup: BTreeMap<(u32, u32, u32), Vec<EntityId>> = BTreeMap::new();
        for (id, meta) in &world.perimeters {
            ring_lookup
                .entry((meta.island_id, meta.layer_index, meta.concentric_ring_index))
                .or_default()
                .push(*id);
        }
        // LEAN: membership set of existing constraint edges so the per-entity
        // "already constrained?" checks are O(1) instead of O(E) scans. The Vec
        // push order is untouched, so topological output is byte-identical.
        let mut constraint_set: alloc::collections::BTreeSet<(EntityId, EntityId)> = world
            .order_constraints
            .iter()
            .map(|c| (c.predecessor, c.successor))
            .collect();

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
                    for v in bead.vertices.make_varied_mut(&world.bead_styles) {
                        let h_orig = v.height_mm;
                        let h_base = h_orig * pass.z_stagger_ratio;
                        v.z -= h_orig - h_base;
                        v.height_mm = h_base;
                    }
                    bead.role_tag = "Perimeter::BrickBaseHalf";
                } else if !meta.has_upper_neighbor {
                    // Terminal top layer: an unraised half-height cap course flush with the
                    // part's top surface. Also clone the bead to spawn the lower-seam-straddling
                    // course [(N-2+r)*h, (N-1+r)*h] below it, closing the vertical air gap.
                    straddle_bead = Some(bead.clone());
                    for v in bead.vertices.make_varied_mut(&world.bead_styles) {
                        v.height_mm *= 1.0 - pass.z_stagger_ratio;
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
                    for v in bead.vertices.make_varied_mut(&world.bead_styles) {
                        v.z -= v.height_mm * (1.0 - pass.z_stagger_ratio);
                    }
                    bead.role_tag = "Perimeter::BrickStaggeredFull";
                }
            }

            if let Some(mut sb) = straddle_bead {
                for v in &mut sb.vertices {
                    v.z -= v.height_mm * (1.0 - pass.z_stagger_ratio);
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

    fn equivalence_world() -> SliceWorld {
        // Two islands x layers 0..1 x rings 0..3, mixed neighbor flags; a
        // Hole-tagged odd ring, a dangling id without a bead, pre-existing
        // unrelated constraints, and a terminal-top odd ring (layer 1 with
        // no upper neighbor) that spawns a straddle bead.
        let mut world = SliceWorld::new();
        world.spawn_perimeter(meta(1, 0, 0, false, true), bead(0.0, 0.2, "Perimeter::Outer"));
        world.spawn_perimeter(meta(1, 0, 1, false, true), bead(0.0, 0.2, "Perimeter::Inner"));
        world.spawn_perimeter(meta(1, 0, 2, false, true), bead(0.0, 0.2, "Perimeter::Inner"));
        world.spawn_perimeter(meta(1, 1, 0, true, true), bead(0.2, 0.2, "Perimeter::Outer"));
        world.spawn_perimeter(meta(1, 1, 1, true, true), bead(0.2, 0.2, "Perimeter::Inner"));
        world.spawn_perimeter(meta(1, 1, 2, true, true), bead(0.2, 0.2, "Perimeter::Inner"));
        world.spawn_perimeter(meta(1, 1, 3, true, true), bead(0.2, 0.2, "Perimeter::Inner"));
        world.spawn_perimeter(meta(2, 1, 0, true, false), bead(0.2, 0.2, "Perimeter::Outer"));
        world.spawn_perimeter(meta(2, 1, 1, true, false), bead(0.2, 0.2, "Perimeter::Inner"));
        world.spawn_perimeter(meta(2, 1, 3, true, false), bead(0.2, 0.2, "Perimeter::Hole"));
        // Dangling id: perimeter kept, bead removed (skipped by both).
        let dangling = world.spawn_perimeter(
            meta(2, 0, 1, false, true),
            bead(0.0, 0.2, "Perimeter::Inner"),
        );
        world.beads.remove(&dangling);
        // Pre-existing unrelated constraints (prove the removed set's
        // history does not affect output on contract-valid worlds).
        let a = world.spawn_perimeter(meta(9, 9, 0, true, true), bead(9.0, 0.2, "Perimeter::Outer"));
        let b = world.spawn_perimeter(meta(9, 9, 2, true, true), bead(9.0, 0.2, "Perimeter::Inner"));
        world.add_constraint(a, b);
        world.add_constraint(b, a);
        world
    }

    fn world_signature(
        world: &SliceWorld,
    ) -> (
        Vec<(u64, u64)>,
        Vec<(u64, ExtrusionBeadComponent)>,
        Vec<(u64, PerimeterLoopComponent)>,
    ) {
        (
            world
                .order_constraints
                .iter()
                .map(|c| (c.predecessor.0, c.successor.0))
                .collect(),
            world.beads.iter().map(|(id, b)| (id.0, b.clone())).collect(),
            world
                .perimeters
                .iter()
                .map(|(id, m)| (id.0, m.clone()))
                .collect(),
        )
    }

    fn assert_same_run(
        pass: &BrickStackPerimeterPass,
        run_old_twice: bool,
    ) {
        let mut old_world = equivalence_world();
        let mut new_world = equivalence_world();
        if run_old_twice {
            reference_run_pass_old(pass, &mut old_world);
        }
        reference_run_pass_old(pass, &mut old_world);
        pass.run_pass(&mut new_world, 0.2);
        assert_eq!(
            world_signature(&old_world),
            world_signature(&new_world),
            "restructured run_pass diverged from the verbatim pre-change implementation"
        );
        // Idempotence past first touch: a second run must add nothing and
        // change nothing (tags already set), in both implementations.
        let before = world_signature(&new_world);
        pass.run_pass(&mut new_world, 0.2);
        assert_eq!(world_signature(&new_world), before);
        let before_old = world_signature(&old_world);
        reference_run_pass_old(pass, &mut old_world);
        assert_eq!(world_signature(&old_world), before_old);
    }

    #[test]
    fn restructured_run_pass_matches_reference_per_layer() {
        // Intermediate layer: staggered-full branch + ring-1/ring+1/ring0 lookups.
        assert_same_run(&BrickStackPerimeterPass::with_layer(0.5, 1), false);
        // Layer 0: base-half branch, no lower neighbor.
        assert_same_run(&BrickStackPerimeterPass::with_layer(0.5, 0), false);
        // Unguarded (current_layer = None): all layers, incl. the terminal-top
        // straddle spawn on island 2.
        assert_same_run(&BrickStackPerimeterPass::new(0.5), false);
        // Double application on the same world (second call must be a no-op).
        assert_same_run(&BrickStackPerimeterPass::with_layer(0.5, 1), true);
    }

    #[test]
    fn half_layer_executor_terminal_top_matches_inline_contract() {
        // The executor must reproduce the historical inline terminal-top ops
        // exactly: cap at half height in place, straddle = pre-mutation clone
        // shifted down by (1 - ratio) * h with the staggered tag.
        let half = HalfLayerBrickPass::new(0.5);
        let mut bead = bead(0.4, 0.2, "Perimeter::Inner");
        let straddle = half.execute_terminal_top(&mut bead);
        assert_eq!(bead.role_tag, "Perimeter::BrickTopFlushHalf");
        assert!((bead.vertices[0].height_mm - 0.10).abs() < 1e-12);
        assert!((bead.vertices[0].z - 0.4).abs() < 1e-12);
        assert_eq!(straddle.role_tag, "Perimeter::BrickStaggeredFull");
        assert!((straddle.vertices[0].height_mm - 0.2).abs() < 1e-12);
        assert!((straddle.vertices[0].z - 0.3).abs() < 1e-12);
    }

    #[test]
    fn half_layer_plan_covers_gap_cases() {
        // Exact multiples need no half course; partial gaps pour one.
        let exact = HalfLayerBrickPass::plan_half_layer(0.2, 0.4);
        assert_eq!(exact.full_courses, 2);
        assert!(!exact.half_course);
        let partial = HalfLayerBrickPass::plan_half_layer(0.2, 0.5);
        assert_eq!(partial.full_courses, 2);
        assert!(partial.half_course);
        assert!((partial.compensated_height_mm - 0.5).abs() < 1e-9);
        // Degenerate inputs compensate nothing (mirrors the SLC-04 guard).
        let zero = HalfLayerBrickPass::plan_half_layer(0.0, 0.4);
        assert_eq!(zero.compensated_height_mm, 0.0);
        assert!(!zero.half_course);
    }

    // CLAIM-915: the production terminal-top path must consult the measured
    // residual gap. `gap≈0` (exact-multiple span) is byte-identical to the
    // historical uniform-grid cap; `gap≈0.5h` pours a half cap; `gap≈0.3h`
    // adds no half course (and the cap is raised to full height so the wall
    // still reaches the model top).
    fn terminal_top_cap_height(gap_mm: f64) -> (f64, f64, usize) {
        // One odd ring on the terminal top layer (has lower, no upper).
        let pass = BrickStackPerimeterPass::with_layer(0.5, 1)
            .with_measured_top_gap(gap_mm);
        let mut world = SliceWorld::new();
        let e = world.spawn_perimeter(
            meta(1, 1, 1, true, false),
            bead(0.6, 0.2, "Perimeter::Inner"),
        );
        pass.run_pass(&mut world, 0.2);
        let cap = world.beads.get(&e).unwrap();
        let straddles = world
            .beads
            .values()
            .filter(|b| b.role_tag == "Perimeter::BrickStaggeredFull")
            .count();
        (cap.vertices[0].height_mm, cap.vertices[0].z, straddles)
    }

    #[test]
    fn terminal_top_gap_zero_is_identical_to_uniform_cap() {
        // gap≈0: historical unraised half-height flush cap (0.5 * h = 0.1) plus
        // exactly one lower-seam-straddling course. This is the bit-identical
        // baseline every exact-multiple span must reproduce.
        let (h, z, straddles) = terminal_top_cap_height(0.0);
        assert!((h - 0.10).abs() < 1e-12, "cap height {h}");
        assert!((z - 0.60).abs() < 1e-12, "cap z {z}");
        assert_eq!(straddles, 1);
    }

    #[test]
    fn terminal_top_gap_half_pours_half_course() {
        // gap≈0.5h: the plan warrants a partial half course, so the flush cap
        // stays half-height (0.1) and the straddle course is still emitted.
        let (h, z, straddles) = terminal_top_cap_height(0.10);
        assert!((h - 0.10).abs() < 1e-12, "cap height {h}");
        assert!((z - 0.60).abs() < 1e-12, "cap z {z}");
        assert_eq!(straddles, 1);
    }

    #[test]
    fn terminal_top_gap_below_half_adds_no_course() {
        // gap≈0.3h (< 0.5h): no half course is warranted, so the cap is raised
        // to the full remaining height (h = 0.2) to reach the model top; the
        // straddle course is unchanged.
        let (h, z, straddles) = terminal_top_cap_height(0.06);
        assert!((h - 0.20).abs() < 1e-12, "cap height {h}");
        assert!((z - 0.60).abs() < 1e-12, "cap z {z}");
        assert_eq!(straddles, 1);
    }
}
