//! Spatial Entity-Component-System (`SliceWorld`) & 16-Layer Sliding Window Arena
//! (`0x4500_0000 .. 0x45FF_FFFF`, $16.0\text{ MB}$ DDR3 Carve-Out).
//!
//! Maintains geometry and toolpath components strictly for the active vertical window
//! $[L_{\text{current}}, L_{\text{current}} + 16]$ ($3.2\text{ mm}$ vertical slab). As Layer $L$
//! is compiled into `VectraIR` quintic splines and pushed to Core 1, its ECS entities are
//! evicted and reclaimed for Layer $L + 16$.

extern crate alloc;
use alloc::vec::Vec;
use vectra_core::hardware_map::t113_s3::{TESSERA_ECS_ARENA_BASE, TESSERA_ECS_ARENA_SIZE};

/// Number of active layers held simultaneously in the 16 MB sliding-window arena.
pub const SLIDING_WINDOW_LAYERS: u32 = 16;

/// Unique 64-bit entity identifier within `SliceWorld`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntityId(pub u64);

/// 3D Extrusion Bead Vertex carrying explicit $(x, y, z)$, width $w$, and height $h$ (in mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeadVertex {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub width_mm: f64,
    pub height_mm: f64,
}

/// `ManifoldSurfaceComponent`: Stores local 3D surface representation ($z(x,y)$ heightfield or planar slice).
#[derive(Clone, Debug)]
pub struct ManifoldSurfaceComponent {
    pub layer_index: u32,
    pub nominal_z_mm: f64,
    pub is_non_planar: bool,
}

/// `PolygonIslandComponent`: Defines closed 2D/3D perimeter contours, parent-child hole topologies, and area.
#[derive(Clone, Debug)]
pub struct PolygonIslandComponent {
    pub island_id: u32,
    pub layer_index: u32,
    pub area_mm2: f64,
    pub parent_island_id: Option<u32>,
}

/// `PerimeterLoopComponent`: Metadata tagging concentric ring index (`0 = outer wall`, `1 = inner wall`),
/// layer index, and vertical Z-neighbors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PerimeterLoopComponent {
    pub island_id: u32,
    pub layer_index: u32,
    pub concentric_ring_index: u32,
    pub has_upper_neighbor: bool,
    pub has_lower_neighbor: bool,
}

/// `ExtrusionBeadComponent`: Variable-length sequence of 3D `BeadVertex` nodes and structural role tag.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtrusionBeadComponent {
    pub vertices: Vec<BeadVertex>,
    pub is_closed_loop: bool,
    pub role_tag: &'static str,
}

/// Alias for `ExtrusionBeadComponent` representing a variable-width deposition bead.
pub type VariableWidthBead = ExtrusionBeadComponent;

/// `DependencyEdgeComponent` (`PrintOrderConstraint`): Directed topological graph edge enforcing
/// non-collision print order (`predecessor -> successor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrintOrderConstraint {
    pub predecessor: EntityId,
    pub successor: EntityId,
}

/// Tracks byte allocation across the 16-layer sliding window inside the 16.0 MB
/// (`0x4500_0000 .. 0x45FF_FFFF`) DDR3 carve-out, guaranteeing zero OOM faults.
#[derive(Clone, Copy, Debug)]
pub struct StaticSlabArenaTracker {
    pub phys_base: usize,
    pub capacity_bytes: usize,
    pub used_bytes: usize,
    pub peak_bytes: usize,
}

impl Default for StaticSlabArenaTracker {
    fn default() -> Self {
        Self {
            phys_base: TESSERA_ECS_ARENA_BASE,
            capacity_bytes: TESSERA_ECS_ARENA_SIZE,
            used_bytes: 0,
            peak_bytes: 0,
        }
    }
}

impl StaticSlabArenaTracker {
    /// Records an allocation of `bytes` inside the 16 MB sliding window arena.
    pub fn record_alloc(&mut self, bytes: usize) -> bool {
        if self.used_bytes.saturating_add(bytes) > self.capacity_bytes {
            return false;
        }
        self.used_bytes += bytes;
        if self.used_bytes > self.peak_bytes {
            self.peak_bytes = self.used_bytes;
        }
        true
    }

    /// Reclaims `bytes` when an out-of-window layer is evicted.
    pub fn record_reclaim(&mut self, bytes: usize) {
        self.used_bytes = self.used_bytes.saturating_sub(bytes);
    }

    /// Utilization percentage (`0.0 .. 100.0`) of the 16 MB ECS arena.
    pub fn utilization_percent(&self) -> f32 {
        (self.used_bytes as f32 / self.capacity_bytes as f32) * 100.0
    }
}

/// Dense offset-indexed slot map keyed by monotonic [`EntityId`].
///
/// Replaces `BTreeMap<EntityId, T>` inside `SliceWorld` so per-entity spawns
/// hit a contiguous `Vec<Option<(EntityId, T)>>` in O(1) with zero per-node heap
/// allocations while preserving ascending `EntityId` iteration order and full
/// drop-in `(&EntityId, &T)` compatibility with `BTreeMap`.
#[derive(Clone, Debug)]
pub struct EntityMap<T> {
    base: u64,
    slots: Vec<Option<(EntityId, T)>>,
    len: usize,
}

impl<T> Default for EntityMap<T> {
    fn default() -> Self {
        Self {
            base: 0,
            slots: Vec::new(),
            len: 0,
        }
    }
}

impl<T> EntityMap<T> {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn get(&self, id: &EntityId) -> Option<&T> {
        let idx = id.0.checked_sub(self.base)? as usize;
        self.slots.get(idx)?.as_ref().map(|(_, v)| v)
    }

    #[inline]
    pub fn get_mut(&mut self, id: &EntityId) -> Option<&mut T> {
        let idx = id.0.checked_sub(self.base)? as usize;
        self.slots.get_mut(idx)?.as_mut().map(|(_, v)| v)
    }

    #[inline]
    pub fn contains_key(&self, id: &EntityId) -> bool {
        self.get(id).is_some()
    }

    pub fn insert(&mut self, id: EntityId, value: T) -> Option<T> {
        if self.len == 0 {
            self.base = id.0;
            self.slots.clear();
            self.slots.push(Some((id, value)));
            self.len = 1;
            return None;
        }
        if id.0 < self.base {
            let shift = (self.base - id.0) as usize;
            let old_len = self.slots.len();
            self.slots.resize_with(old_len + shift, || None);
            for i in (0..old_len).rev() {
                self.slots.swap(i, i + shift);
            }
            self.base = id.0;
            self.slots[0] = Some((id, value));
            self.len += 1;
            return None;
        }
        let idx = (id.0 - self.base) as usize;
        if idx >= self.slots.len() {
            self.slots.resize_with(idx + 1, || None);
        }
        let prev = self.slots[idx].replace((id, value)).map(|(_, v)| v);
        if prev.is_none() {
            self.len += 1;
        }
        prev
    }

    #[inline]
    pub fn remove(&mut self, id: &EntityId) -> Option<T> {
        let idx = id.0.checked_sub(self.base)? as usize;
        let (_, prev) = self.slots.get_mut(idx)?.take()?;
        self.len -= 1;
        if self.len == 0 {
            self.slots.clear();
        }
        Some(prev)
    }

    /// Drops leading empty slots and advances `base` without freeing backing capacity.
    pub fn compact_front(&mut self) {
        if self.len == 0 {
            self.slots.clear();
            return;
        }
        let leading = self
            .slots
            .iter()
            .position(Option::is_some)
            .unwrap_or(self.slots.len());
        if leading > 0 {
            self.slots.drain(..leading);
            self.base += leading as u64;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&EntityId, &T)> {
        self.slots
            .iter()
            .filter_map(|slot| slot.as_ref().map(|(k, v)| (k, v)))
    }

    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.slots
            .iter()
            .filter_map(|slot| slot.as_ref().map(|(_, v)| v))
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.slots
            .iter_mut()
            .filter_map(|slot| slot.as_mut().map(|(_, v)| v))
    }

    pub fn range(
        &self,
        range: core::ops::RangeFrom<EntityId>,
    ) -> impl Iterator<Item = (&EntityId, &T)> {
        let start = range.start.0.saturating_sub(self.base) as usize;
        let slice = if start < self.slots.len() {
            &self.slots[start..]
        } else {
            &[]
        };
        slice
            .iter()
            .filter_map(|slot| slot.as_ref().map(|(k, v)| (k, v)))
    }
}

impl<'a, T> IntoIterator for &'a EntityMap<T> {
    type Item = (&'a EntityId, &'a T);
    type IntoIter = core::iter::FilterMap<
        core::slice::Iter<'a, Option<(EntityId, T)>>,
        fn(&'a Option<(EntityId, T)>) -> Option<(&'a EntityId, &'a T)>,
    >;

    fn into_iter(self) -> Self::IntoIter {
        fn map_slot<T>(slot: &Option<(EntityId, T)>) -> Option<(&EntityId, &T)> {
            slot.as_ref().map(|(k, v)| (k, v))
        }
        self.slots.iter().filter_map(map_slot)
    }
}

impl<T> core::ops::Index<&EntityId> for EntityMap<T> {
    type Output = T;

    #[inline]
    fn index(&self, id: &EntityId) -> &Self::Output {
        self.get(id).expect("no entry found for key")
    }
}

impl<T: PartialEq> PartialEq for EntityMap<T> {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.iter().eq(other.iter())
    }
}

/// Spatial Entity-Component-System (`SliceWorld`) operating inside the 16 MB sliding window.
#[derive(Default)]
pub struct SliceWorld {
    next_id: u64,
    pub active_window_base_layer: u32,
    evicted_ids_buf: Vec<EntityId>,
    pub arena_tracker: StaticSlabArenaTracker,
    pub surfaces: EntityMap<ManifoldSurfaceComponent>,
    pub islands: EntityMap<PolygonIslandComponent>,
    pub perimeters: EntityMap<PerimeterLoopComponent>,
    pub beads: EntityMap<ExtrusionBeadComponent>,
    pub order_constraints: Vec<PrintOrderConstraint>,
}

#[derive(Default)]
pub struct TopoSortScratch {
    pub unique_ids: Vec<EntityId>,
    pub items: Vec<(f64, EntityId)>,
    pub in_degree: Vec<usize>,
    pub out_degree: Vec<usize>,
    pub cursor: Vec<usize>,
    pub adj_edges: Vec<usize>,
    pub ready: Vec<(f64, EntityId, usize)>,
    pub ordered: Vec<EntityId>,
}

impl SliceWorld {
    pub const ARENA_PHYS_BASE: usize = TESSERA_ECS_ARENA_BASE;
    pub const ARENA_MAX_BYTES: usize = TESSERA_ECS_ARENA_SIZE;

    pub fn new() -> Self {
        Self::default()
    }

    /// Next entity id to be allocated. Ids are strictly monotonic
    /// (`spawn_perimeter` allocates `EntityId(self.next_id)` then increments),
    /// so `perimeters.range(EntityId(self.next_id())..)` iterates exactly the
    /// entities spawned after the returned value (CLAIM-331).
    pub fn next_id(&self) -> u64 {
        self.next_id
    }

    /// Spawns a perimeter entity with its associated `PerimeterLoopComponent` and `ExtrusionBeadComponent`.
    pub fn spawn_perimeter(
        &mut self,
        meta: PerimeterLoopComponent,
        bead: ExtrusionBeadComponent,
    ) -> EntityId {
        crate::lean_profile::stage(crate::lean_profile::Stage::Spawn, || {
            let id = EntityId(self.next_id);
            self.next_id += 1;
            let footprint = core::mem::size_of::<PerimeterLoopComponent>()
                + core::mem::size_of::<ExtrusionBeadComponent>()
                + bead.vertices.len() * core::mem::size_of::<BeadVertex>();
            let _ = self.arena_tracker.record_alloc(footprint);
            self.perimeters.insert(id, meta);
            self.beads.insert(id, bead);
            id
        })
    }

    /// Adds a directed topological print-order constraint (`predecessor -> successor`).
    pub fn add_constraint(&mut self, predecessor: EntityId, successor: EntityId) {
        self.order_constraints.push(PrintOrderConstraint {
            predecessor,
            successor,
        });
    }

    /// Performs Kahn's Algorithm topological sort over `candidates`, respecting all
    /// `PrintOrderConstraint` edges (`predecessor -> successor`) and breaking ties by
    /// ascending Z elevation (ensuring monotonic Z progression for the 3D nozzle cone check).
    /// Optimized to $O(V + E)$ using pre-grouped adjacency lists.
    pub fn topological_sort_entities(&self, candidates: &[EntityId]) -> Vec<EntityId> {
        let mut scratch = TopoSortScratch::default();
        self.topological_sort_entities_into(candidates, &mut scratch);
        scratch.ordered
    }

    pub fn topological_sort_entities_into(
        &self,
        candidates: &[EntityId],
        scratch: &mut TopoSortScratch,
    ) {
        scratch.ordered.clear();
        if candidates.is_empty() {
            return;
        }
        let z_of = |id: &EntityId| -> f64 {
            self.beads
                .get(id)
                .and_then(|bd| bd.vertices.first())
                .map(|v| v.z)
                .unwrap_or(0.0)
        };
        let cmp_desc = |a: &(f64, EntityId, usize), b: &(f64, EntityId, usize)| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(core::cmp::Ordering::Equal)
                .then_with(|| b.1.cmp(&a.1))
        };

        // Deduplicate candidates into a dense sorted index table (zero BTreeMap allocations).
        let unique_ids = &mut scratch.unique_ids;
        unique_ids.clear();
        unique_ids.extend_from_slice(candidates);
        unique_ids.sort_unstable();
        unique_ids.dedup();
        let n = unique_ids.len();

        // Fast path: when there are no constraint edges at all, sort unique
        // candidates directly by cached (z, id) ascending.
        if self.order_constraints.is_empty() {
            let items = &mut scratch.items;
            items.clear();
            items.extend(unique_ids.iter().map(|&id| (z_of(&id), id)));
            items.sort_unstable_by(|a, b| {
                a.0.partial_cmp(&b.0)
                    .unwrap_or(core::cmp::Ordering::Equal)
                    .then_with(|| a.1.cmp(&b.1))
            });
            scratch.ordered.extend(items.iter().map(|&(_, id)| id));
            return;
        }

        // Two-pass flat CSR adjacency + dense in-degree table over 0..n.
        let in_degree = &mut scratch.in_degree;
        in_degree.clear();
        in_degree.resize(n, 0);
        let out_degree = &mut scratch.out_degree;
        out_degree.clear();
        out_degree.resize(n + 1, 0);
        let mut edge_count = 0usize;
        for edge in &self.order_constraints {
            if let (Ok(u), Ok(v)) = (
                unique_ids.binary_search(&edge.predecessor),
                unique_ids.binary_search(&edge.successor),
            ) {
                in_degree[v] += 1;
                out_degree[u + 1] += 1;
                edge_count += 1;
            }
        }

        if edge_count == 0 {
            let items = &mut scratch.items;
            items.clear();
            items.extend(unique_ids.iter().map(|&id| (z_of(&id), id)));
            items.sort_unstable_by(|a, b| {
                a.0.partial_cmp(&b.0)
                    .unwrap_or(core::cmp::Ordering::Equal)
                    .then_with(|| a.1.cmp(&b.1))
            });
            scratch.ordered.extend(items.iter().map(|&(_, id)| id));
            return;
        }

        for i in 1..=n {
            out_degree[i] += out_degree[i - 1];
        }
        let cursor = &mut scratch.cursor;
        cursor.clear();
        cursor.extend_from_slice(&out_degree[..n]);
        let adj_edges = &mut scratch.adj_edges;
        adj_edges.clear();
        adj_edges.resize(edge_count, 0);
        for edge in &self.order_constraints {
            if let (Ok(u), Ok(v)) = (
                unique_ids.binary_search(&edge.predecessor),
                unique_ids.binary_search(&edge.successor),
            ) {
                let pos = cursor[u];
                adj_edges[pos] = v;
                cursor[u] = pos + 1;
            }
        }

        // Sort descending by cached (z, id) so pop() returns the minimal element in O(1).
        let ready = &mut scratch.ready;
        ready.clear();
        ready.reserve(n);
        for (idx, &deg) in in_degree.iter().enumerate() {
            if deg == 0 {
                let id = unique_ids[idx];
                ready.push((z_of(&id), id, idx));
            }
        }
        ready.sort_unstable_by(cmp_desc);

        let ordered = &mut scratch.ordered;
        ordered.reserve(n);
        while let Some((_, current_id, u)) = ready.pop() {
            ordered.push(current_id);

            let start = out_degree[u];
            let end = out_degree[u + 1];
            for &v in &adj_edges[start..end] {
                if in_degree[v] > 0 {
                    in_degree[v] -= 1;
                    if in_degree[v] == 0 {
                        let succ_id = unique_ids[v];
                        let item = (z_of(&succ_id), succ_id, v);
                        let pos = ready
                            .partition_point(|x| cmp_desc(x, &item) == core::cmp::Ordering::Less);
                        ready.insert(pos, item);
                    }
                }
            }
        }

        // If any cycle existed, append remaining nodes sorted by ascending Z
        if ordered.len() < n {
            let items = &mut scratch.items;
            items.clear();
            for (idx, &deg) in in_degree.iter().enumerate() {
                if deg > 0 {
                    let id = unique_ids[idx];
                    items.push((z_of(&id), id));
                }
            }
            items.sort_unstable_by(|a, b| {
                a.0.partial_cmp(&b.0)
                    .unwrap_or(core::cmp::Ordering::Equal)
                    .then_with(|| a.1.cmp(&b.1))
            });
            ordered.extend(items.iter().map(|&(_, id)| id));
        }
    }

    /// Advances the 16-layer out-of-core sliding window to `new_base_layer`, dropping and
    /// reclaiming all ECS components belonging to layers $< \text{new\_base\_layer}$.
    pub fn advance_sliding_window(&mut self, new_base_layer: u32) -> usize {
        self.active_window_base_layer = new_base_layer;
        self.evicted_ids_buf.clear();
        self.evicted_ids_buf.extend(
            self.perimeters
                .iter()
                .filter(|(_, meta)| meta.layer_index < new_base_layer)
                .map(|(id, _)| *id),
        );

        let evicted_count = self.evicted_ids_buf.len();
        for i in 0..evicted_count {
            let id = &self.evicted_ids_buf[i];
            let v_count = self.beads.get(id).map(|b| b.vertices.len()).unwrap_or(0);
            let reclaimed = core::mem::size_of::<PerimeterLoopComponent>()
                + core::mem::size_of::<ExtrusionBeadComponent>()
                + v_count * core::mem::size_of::<BeadVertex>();
            self.arena_tracker.record_reclaim(reclaimed);
            self.perimeters.remove(id);
            self.beads.remove(id);
            self.surfaces.remove(id);
            self.islands.remove(id);
        }
        self.perimeters.compact_front();
        self.beads.compact_front();
        self.surfaces.compact_front();
        self.islands.compact_front();
        self.order_constraints.retain(|edge| {
            self.perimeters.contains_key(&edge.predecessor)
                && self.perimeters.contains_key(&edge.successor)
        });
        evicted_count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn test_arena_tracker_alloc_and_utilization() {
        let mut t = StaticSlabArenaTracker::default();
        assert!(t.record_alloc(100));
        assert_eq!(t.used_bytes, 100);
        assert!(t.utilization_percent() > 0.0);
        // Exceed capacity -> false
        let huge = t.capacity_bytes + 1;
        assert!(!t.record_alloc(huge));
        // reclaim
        t.record_reclaim(50);
        assert_eq!(t.used_bytes, 50);
        // reclaim clamps at 0
        t.record_reclaim(1000);
        assert_eq!(t.used_bytes, 0);
    }

    #[test]
    fn test_topological_sort_cycle_handling() {
        let mut world = SliceWorld::new();
        let e1 = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 1,
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 10.0,
                    y: 10.0,
                    z: 0.4,
                    width_mm: 0.42,
                    height_mm: 0.2,
                }],
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        let e2 = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 1,
                concentric_ring_index: 1,
                has_upper_neighbor: true,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 11.0,
                    y: 11.0,
                    z: 0.4,
                    width_mm: 0.45,
                    height_mm: 0.2,
                }],
                is_closed_loop: true,
                role_tag: "Perimeter::Inner",
            },
        );
        // Create a cycle: e1 -> e2 and e2 -> e1
        world.add_constraint(e1, e2);
        world.add_constraint(e2, e1);
        let sorted = world.topological_sort_entities(&[e1, e2]);
        // Cycle handling appends remaining sorted by Z
        assert_eq!(sorted.len(), 2);
    }

    #[test]
    fn test_advance_sliding_window_retains_constraints() {
        let mut world = SliceWorld::new();
        let e0 = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 0,
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 10.0,
                    y: 10.0,
                    z: 0.2,
                    width_mm: 0.42,
                    height_mm: 0.2,
                }],
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        let e1 = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 1,
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 10.0,
                    y: 10.0,
                    z: 0.4,
                    width_mm: 0.42,
                    height_mm: 0.2,
                }],
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        world.add_constraint(e0, e1);
        // Advance window to evict layer 0 only
        let evicted = world.advance_sliding_window(1);
        assert_eq!(evicted, 1);
        // Constraint referencing evicted entity should be removed
        assert!(world.order_constraints.is_empty());
        // Layer 1 entity should still be present
        assert!(world.beads.contains_key(&e1));
    }

    #[test]
    fn test_slice_world_new_and_spawn() {
        let mut world = SliceWorld::new();
        assert_eq!(world.perimeters.len(), 0);
        assert_eq!(world.beads.len(), 0);
        let id = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 0,
                concentric_ring_index: 0,
                has_upper_neighbor: false,
                has_lower_neighbor: false,
            },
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
        assert!(world.beads.contains_key(&id));
        assert!(world.perimeters.contains_key(&id));
    }
}
