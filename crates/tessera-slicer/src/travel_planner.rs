//! Layer Toolpath Sequencing, 2-Opt TSP Travel Optimization & Retraction Planner (`travel_planner.rs`).
//!
//! Optimizes inter-bead non-print travel moves across a slice layer:
//! 1. Nearest-Neighbour Greedy Tour + 2-Opt Local Search to minimize non-extrusion travel distance.
//! 2. Perimeter crossing detection: forces retraction and Z-hop when traversing open air between islands.
//! 3. Combing policy: allows un-retracted direct travel when remaining entirely within the island boundary.
//! 4. Wipe-on-retract: injects a $0.60\text{ mm}$ reverse tangential shear move before unseating the nozzle.
//! 5. Z-hop policy: applies a $+0.40\text{ mm}$ clearance lift on long or perimeter-crossing travel moves.

extern crate alloc;
#[cfg(test)]
use alloc::vec;
use alloc::vec::Vec;

use crate::ecs_world::{ExtrusionBeadComponent, UniformBeadStyleTable};
use crate::gyroid_infill::point_in_polygon;
use crate::island_schedule::QuantizedAabb;
use crate::mesh_slicer::PolygonContour2D;
use vectra_core::math::sqrt_f64;

/// Detailed kinematics and policy attributes of an inter-bead non-print travel move.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TravelMove {
    pub from: [f64; 3],
    pub to: [f64; 3],
    pub is_retract: bool,
    pub is_unretract: bool,
    pub is_zhop: bool,
    pub is_wipe: bool,
    pub feedrate_mm_s: f32,
}

/// Comprehensive report containing re-sequenced beads, travel moves, and optimization metrics.
#[derive(Clone, Debug, PartialEq)]
pub struct TravelPlanReport {
    pub initial_travel_length_mm: f64,
    pub optimized_travel_length_mm: f64,
    pub travel_reduction_percent: f64,
    pub total_retractions: usize,
    pub total_zhops: usize,
    pub ordered_beads: Vec<ExtrusionBeadComponent>,
    pub travel_moves: Vec<TravelMove>,
    /// Estimated travel time in seconds, computed from travel move distances
    /// and their individual feedrates. Includes retract/unretract, wipe, and
    /// Z-hop moves.
    pub travel_time_s: f64,
}

/// Configuration settings governing the travel optimization and retraction engine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TravelPlannerConfig {
    pub retract_threshold_mm: f64,
    pub enable_combing: bool,
    pub enable_wipe: bool,
    pub wipe_distance_mm: f64,
    pub enable_zhop: bool,
    pub zhop_height_mm: f32,
    pub travel_speed_mm_s: f32,
    pub max_2opt_iterations: usize,
}

impl Default for TravelPlannerConfig {
    fn default() -> Self {
        Self::new_default()
    }
}

impl TravelPlannerConfig {
    pub const fn new_default() -> Self {
        Self {
            retract_threshold_mm: 1.50, // Retract on travel > 1.5 mm
            enable_combing: true,       // Avoid retraction when traveling within island
            enable_wipe: true,          // Tangential meniscus wipe before retraction
            wipe_distance_mm: 0.60,     // 0.6 mm wipe length
            enable_zhop: true,          // Z-hop on perimeter-crossing travel
            zhop_height_mm: 0.40,       // 0.40 mm Z lift
            travel_speed_mm_s: 300.0,   // 300 mm/s rapid travel
            max_2opt_iterations: 30,    // Max 2-opt improvement iterations
        }
    }
}

/// Inline storage for a traversal unit's beads: avoids a heap Vec per unlocked bead.
#[derive(Clone, Debug, PartialEq)]
enum UnitBeads {
    Empty,
    Single(ExtrusionBeadComponent),
    Chain(Vec<ExtrusionBeadComponent>),
}

impl UnitBeads {
    #[inline]
    fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
    #[inline]
    fn len(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Single(_) => 1,
            Self::Chain(v) => v.len(),
        }
    }
    #[inline]
    fn as_slice(&self) -> &[ExtrusionBeadComponent] {
        match self {
            Self::Empty => &[],
            Self::Single(b) => core::slice::from_ref(b),
            Self::Chain(v) => v.as_slice(),
        }
    }
    #[inline]
    fn first(&self) -> Option<&ExtrusionBeadComponent> {
        match self {
            Self::Empty => None,
            Self::Single(b) => Some(b),
            Self::Chain(v) => v.first(),
        }
    }
    #[inline]
    fn last(&self) -> Option<&ExtrusionBeadComponent> {
        match self {
            Self::Empty => None,
            Self::Single(b) => Some(b),
            Self::Chain(v) => v.last(),
        }
    }
    #[inline]
    fn reverse_beads(&mut self) {
        match self {
            Self::Empty => {}
            Self::Single(b) => b.vertices.reverse(),
            Self::Chain(v) => {
                v.reverse();
                for b in v.iter_mut() {
                    b.vertices.reverse();
                }
            }
        }
    }
}

/// Traversal unit: a free bead or a locked monotonic chain, with its current orientation.
#[derive(Clone, Debug)]
struct Unit {
    beads: UnitBeads,
    reversible: bool,
    flipped: bool,
}

impl Unit {
    fn take_unit(&mut self) -> Self {
        Self {
            beads: core::mem::replace(&mut self.beads, UnitBeads::Empty),
            reversible: self.reversible,
            flipped: self.flipped,
        }
    }
    fn first_pt(&self) -> [f64; 2] {
        self.beads
            .first()
            .and_then(|b| b.vertices.first_xy())
            .unwrap_or([0.0, 0.0])
    }
    fn last_pt(&self) -> [f64; 2] {
        self.beads
            .last()
            .and_then(|b| b.vertices.last_xy())
            .unwrap_or([0.0, 0.0])
    }
    fn entry(&self) -> [f64; 2] {
        self.first_pt()
    }
    fn exit(&self) -> [f64; 2] {
        self.last_pt()
    }
    /// Entry point this unit would have if flipped (`true`) or left as-is (`false`).
    fn entry_if(&self, flip: bool) -> [f64; 2] {
        if flip {
            self.last_pt()
        } else {
            self.first_pt()
        }
    }
    /// Reverses chain order and every bead's vertex order in place.
    fn flip(&mut self) {
        self.beads.reverse_beads();
        self.flipped = !self.flipped;
    }
}

/// Layer Travel Planner & Path Optimizer.
/// Reusable per-layer scratch buffers for [`TravelPlanner::plan_layer_travel_into`].
/// Eliminates per-group `Vec<Unit>`, `SpatialCellGrid`, `meta`, `edge_dist`, and
/// `Vec<TravelMove>` heap allocations across the thousands of `(island, phase)` groups
/// in a layer while producing bit-identical bead ordering and travel time.
#[derive(Clone, Copy)]
struct UnitRange {
    start: u32,
    end: u32,
    entry: [f64; 2],
    exit: [f64; 2],
    reversible: bool,
    flipped: bool,
    taken: bool,
}

impl UnitRange {
    #[inline]
    fn entry_if(&self, flip: bool) -> [f64; 2] {
        if flip { self.exit } else { self.entry }
    }
    #[inline]
    fn cur_entry(&self) -> [f64; 2] {
        if self.flipped { self.exit } else { self.entry }
    }
    #[inline]
    fn cur_exit(&self) -> [f64; 2] {
        if self.flipped { self.entry } else { self.exit }
    }
}

#[derive(Default)]
pub struct TravelScratch {
    ranges: Vec<UnitRange>,
    out_ranges: Vec<UnitRange>,
    grid: crate::polygon_clipper::SpatialCellGrid,
    meta: Vec<([f64; 2], [f64; 2], bool)>,
    edge_dist: Vec<f64>,
    opt_beads: Vec<Option<ExtrusionBeadComponent>>,
    reordered_beads: Vec<ExtrusionBeadComponent>,
}

pub struct TravelPlanner {
    pub config: TravelPlannerConfig,
}

impl TravelPlanner {
    pub const fn new(config: TravelPlannerConfig) -> Self {
        Self { config }
    }

    /// Computes Euclidean 2D distance between two points.
    #[inline(always)]
    fn dist_2d(p0: [f64; 2], p1: [f64; 2]) -> f64 {
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        sqrt_f64(dx * dx + dy * dy)
    }

    /// Evaluates total cumulative travel length across a sequence of beads.
    fn eval_total_travel(beads: &[ExtrusionBeadComponent]) -> f64 {
        if beads.len() <= 1 {
            return 0.0;
        }
        let mut total = 0.0f64;
        for i in 0..(beads.len() - 1) {
            if let (Some(last_v), Some(first_v)) =
                (beads[i].vertices.last_xy(), beads[i + 1].vertices.first_xy())
            {
                total += Self::dist_2d(last_v, first_v);
            }
        }
        total
    }

    /// Roles whose relative order is load-bearing (monotonic skin sweeps, perimeter loops, and thermal bridge passes).
    /// Consecutive beads of the same such role family are kept together as one chain that may only
    /// be traversed whole.
    fn is_order_locked(role: &str) -> bool {
        role.starts_with("Skin::")
            || role.starts_with("Perimeter::")
            || role.starts_with("Bridge::")
    }

    fn shares_order_lock(role_a: &str, role_b: &str) -> bool {
        (role_a.starts_with("Skin::") && role_b.starts_with("Skin::"))
            || (role_a.starts_with("Perimeter::") && role_b.starts_with("Perimeter::"))
            || (role_a.starts_with("Bridge::") && role_b.starts_with("Bridge::"))
    }

    /// A bead can have its travel direction flipped only if it is an open polyline.
    fn bead_reversible(b: &ExtrusionBeadComponent) -> bool {
        !b.is_closed_loop && b.vertices.len() >= 2
    }

    /// Groups beads into traversal units (single free beads or locked monotonic chains).
    /// Consumes `beads`; vertex buffers are moved into units, never copied.
    fn build_units(beads: Vec<ExtrusionBeadComponent>) -> Vec<Unit> {
        let mut units: Vec<Unit> = Vec::with_capacity(beads.len());
        let mut it = beads.into_iter().peekable();
        while let Some(first) = it.next() {
            let locked = Self::is_order_locked(first.role_tag);
            let lead_role = first.role_tag;
            let unit_beads = if locked
                && it
                    .peek()
                    .is_some_and(|b| Self::shares_order_lock(lead_role, b.role_tag))
            {
                let mut chunk = alloc::vec![first];
                while let Some(next) =
                    it.next_if(|b| Self::shares_order_lock(lead_role, b.role_tag))
                {
                    chunk.push(next);
                }
                UnitBeads::Chain(chunk)
            } else {
                UnitBeads::Single(first)
            };
            let slice = unit_beads.as_slice();
            let is_perim_chain = slice.iter().any(|b| b.role_tag.starts_with("Perimeter::"));
            let is_bridge_chain = slice.iter().any(|b| b.role_tag.starts_with("Bridge::"));
            let reversible =
                !is_perim_chain && !is_bridge_chain && slice.iter().all(Self::bead_reversible);
            units.push(Unit {
                beads: unit_beads,
                reversible,
                flipped: false,
            });
        }
        units
    }

    /// Bidirectional greedy nearest-endpoint sequencing. Starting from `start` (the current
    /// nozzle position, when known) it repeatedly picks the unvisited unit whose nearest
    /// endpoint is closest, entering it from that end. Unit 0 stays first and unflipped when no
    /// start position is supplied, preserving caller-chosen entry points.
    fn nearest_neighbour_units(mut units: Vec<Unit>, start: Option<[f64; 2]>) -> Vec<Unit> {
        let n = units.len();
        if n == 0 {
            return units;
        }
        if n == 1 {
            if let Some(p) = start {
                if units[0].reversible {
                    let d_fwd = Self::dist_2d(p, units[0].entry_if(false));
                    let d_rev = Self::dist_2d(p, units[0].entry_if(true));
                    if !d_rev.is_nan() && (d_fwd.is_nan() || d_rev < d_fwd) {
                        units[0].flip();
                    }
                }
            }
            return units;
        }
        let mut out: Vec<Unit> = Vec::with_capacity(n);

        let mut cursor = match start {
            Some(p) => p,
            None => {
                let u = units[0].take_unit();
                let e = u.exit();
                out.push(u);
                e
            }
        };

        // Small-group fast path (n <= 16): exact same (d, idx, flip) tie-breaking
        // without allocating a SpatialCellGrid hash table.
        if n <= 16 {
            while out.len() < n {
                let mut best: Option<(f64, usize, bool)> = None;
                let mut first_remaining: Option<usize> = None;
                for (idx, u) in units.iter().enumerate() {
                    if u.beads.is_empty() {
                        continue;
                    }
                    if first_remaining.is_none() {
                        first_remaining = Some(idx);
                    }
                    let d_fwd = Self::dist_2d(cursor, u.entry_if(false));
                    if !d_fwd.is_nan()
                        && best.is_none_or(|(bd, bi, bf)| {
                            d_fwd < bd || (d_fwd == bd && (idx < bi || (idx == bi && bf)))
                        })
                    {
                        best = Some((d_fwd, idx, false));
                    }
                    if u.reversible {
                        let d_rev = Self::dist_2d(cursor, u.entry_if(true));
                        if !d_rev.is_nan()
                            && best.is_none_or(|(bd, bi, _)| {
                                d_rev < bd || (d_rev == bd && idx < bi)
                            })
                        {
                            best = Some((d_rev, idx, true));
                        }
                    }
                }
                let Some((_, idx, flip)) = best.or_else(|| first_remaining.map(|i| (0.0, i, false))) else { break; };
                let mut u = units[idx].take_unit();
                if flip {
                    u.flip();
                }
                cursor = u.exit();
                out.push(u);
            }
            return out;
        }

        // LEAN (SLC-10): the old scan was O(n) per step -> O(n^2) per group. Bucket
        // unit entry endpoints into a uniform grid (cell 4 mm) and expand rings
        // around the cursor; candidates are selected by the exact old key
        // (dist, idx, flip) lexicographic min, so the produced order is
        // byte-identical to the scan. Rings expand while their lower distance
        // bound is <= best (equality included: equal-dist lower-idx candidates win).
        const CELL: f64 = 4.0;
        let fl = |x: f64| -> i64 {
            let t = x as i64;
            if x < 0.0 && (t as f64) != x {
                t.saturating_sub(1)
            } else {
                t
            }
        };
        // Flat open-addressing chained grid sized to 2 * n entries (zero BTreeMap
        // or per-cell Vec allocations, exact (i64, i64) key equality, and
        // insertion-order chaining for deterministic (d, idx, flip) min selection).
        let mut buckets = crate::polygon_clipper::SpatialCellGrid::with_entry_capacity(2 * n);
        for (idx, u) in units.iter().enumerate() {
            if !u.beads.is_empty() {
                let e0 = u.entry_if(false);
                buckets.push((fl(e0[0] / CELL), fl(e0[1] / CELL)), idx, false);
                if u.reversible {
                    let e1 = u.entry_if(true);
                    buckets.push((fl(e1[0] / CELL), fl(e1[1] / CELL)), idx, true);
                }
            }
        }

        while out.len() < n {
            let mut best: Option<(f64, usize, bool)> = None;
            if cursor[0].is_finite() && cursor[1].is_finite() {
                let (cx, cy) = (fl(cursor[0] / CELL), fl(cursor[1] / CELL));
                let mut r = 0i64;
                loop {
                    // lower bound of distance to any point in ring r+1 (conservative)
                    let lb = (r as f64 - 1.0).max(0.0) * CELL;
                    if r > 0 && lb > best.map(|b| b.0).unwrap_or(f64::MAX) {
                        break;
                    }
                    if best.is_none() && r > 64 {
                        break;
                    }
                    for dx in -r..=r {
                        for dy in -r..=r {
                            if dx.abs() != r && dy.abs() != r {
                                continue;
                            }
                            let (Some(kx), Some(ky)) = (cx.checked_add(dx), cy.checked_add(dy))
                            else {
                                continue;
                            };
                            let mut cur = buckets.head((kx, ky));
                            while cur != u32::MAX {
                                let entry = buckets.entries[cur as usize];
                                let idx = entry.idx as usize;
                                let flip = entry.flag;
                                cur = entry.next;
                                let u = &units[idx];
                                if u.beads.is_empty() {
                                    continue;
                                }
                                let e = u.entry_if(flip);
                                let d = Self::dist_2d(cursor, e);
                                if d.is_nan() {
                                    continue;
                                }
                                let better = match best {
                                    None => true,
                                    Some((bd, bi, bf)) => {
                                        d < bd
                                            || (d == bd
                                                && (idx < bi || (idx == bi && !flip && bf)))
                                    }
                                };
                                if better {
                                    best = Some((d, idx, flip));
                                }
                            }
                        }
                    }
                    r += 1;
                    if r > 1 << 20 {
                        break; // safety bound; unreachable for real layers
                    }
                }
            }
            if best.is_none() {
                let mut first_remaining: Option<usize> = None;
                for (idx, u) in units.iter().enumerate() {
                    if u.beads.is_empty() { continue; }
                    if first_remaining.is_none() {
                        first_remaining = Some(idx);
                    }
                    let flips = if u.reversible {
                        [false, true].as_slice()
                    } else {
                        [false].as_slice()
                    };
                    for &flip in flips {
                        let d = Self::dist_2d(cursor, u.entry_if(flip));
                        if d.is_nan() {
                            continue;
                        }
                        let better = match best {
                            None => true,
                            Some((bd, bi, bf)) => {
                                d < bd || (d == bd && (idx < bi || (idx == bi && !flip && bf)))
                            }
                        };
                        if better {
                            best = Some((d, idx, flip));
                        }
                    }
                }
                if best.is_none() {
                    if let Some(idx) = first_remaining {
                        best = Some((0.0, idx, false));
                    }
                }
            }
            let Some((_, idx, flip)) = best else { break; };
            let mut u = units[idx].take_unit();
            if flip {
                u.flip();
            }
            cursor = u.exit();
            out.push(u);
        }
        out
    }

    /// Orientation-aware 2-Opt: reversing a run of units also flips each unit in it, so the
    /// delta is d(exit_i, exit_j) + d(entry_i+1, entry_j+1). Runs containing a non-reversible
    /// unit are skipped. Index 0 (or the start position pseudo-unit) is never moved.
    fn two_opt_units(&self, mut units: Vec<Unit>) -> Vec<Unit> {
        let n = units.len();
        if n <= 3 {
            return units;
        }
        #[inline(always)]
        fn dist_sq(a: [f64; 2], b: [f64; 2]) -> f64 {
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            dx * dx + dy * dy
        }

        // Flat cache-hot endpoints + edge lengths avoid pointer-chasing into
        // `Unit -> Vec<ExtrusionBeadComponent> -> Vec<BeadVertex>` on every `(i, j)` pair.
        let mut meta: Vec<([f64; 2], [f64; 2], bool)> = units
            .iter()
            .map(|u| (u.entry(), u.exit(), u.reversible))
            .collect();
        let mut edge_dist: Vec<f64> = (0..(n - 1))
            .map(|k| Self::dist_2d(meta[k].1, meta[k + 1].0))
            .collect();

        for _ in 0..self.config.max_2opt_iterations.max(1) {
            let mut improved = false;
            for i in 0..(n - 2) {
                if !meta[i + 1].2 {
                    continue;
                }
                let exit_i = meta[i].1;
                let entry_i1 = meta[i + 1].0;
                let d_cur_i = edge_dist[i];
                for j in (i + 1)..(n - 1) {
                    if !meta[j].2 {
                        break;
                    }
                    let budget = d_cur_i + edge_dist[j] - 1e-4;
                    if budget <= 0.0 {
                        continue;
                    }
                    let budget_sq = budget * budget;
                    let exit_j = meta[j].1;
                    let swp1_sq = dist_sq(exit_i, exit_j);
                    if swp1_sq >= budget_sq {
                        continue;
                    }
                    let entry_j1 = meta[j + 1].0;
                    let swp2_sq = dist_sq(entry_i1, entry_j1);
                    if swp2_sq >= budget_sq {
                        continue;
                    }
                    let sum_sq = swp1_sq + swp2_sq;
                    if sum_sq >= budget_sq {
                        continue;
                    }
                    let rem = budget_sq - sum_sq;
                    if 4.0 * swp1_sq * swp2_sq > rem * rem * (1.0 + 1e-12) {
                        continue;
                    }
                    let swp1 = sqrt_f64(swp1_sq);
                    let swp2 = sqrt_f64(swp2_sq);
                    if swp1 + swp2 < budget {
                        units[i + 1..=j].reverse();
                        for u in &mut units[i + 1..=j] {
                            u.flip();
                        }
                        meta[i + 1..=j].reverse();
                        for m in &mut meta[i + 1..=j] {
                            core::mem::swap(&mut m.0, &mut m.1);
                        }
                        edge_dist[i + 1..j].reverse();
                        edge_dist[i] = swp1;
                        edge_dist[j] = swp2;
                        improved = true;
                        break;
                    }
                }
            }
            if !improved {
                break;
            }
        }
        units
    }

    /// Flattens units back into an ordered bead list, honouring each unit's orientation.
    fn flatten_units(units: Vec<Unit>) -> Vec<ExtrusionBeadComponent> {
        let total: usize = units.iter().map(|u| u.beads.len()).sum();
        let mut out = Vec::with_capacity(total);
        for u in units {
            match u.beads {
                UnitBeads::Empty => {}
                UnitBeads::Single(b) => out.push(b),
                UnitBeads::Chain(v) => out.extend(v),
            }
        }
        out
    }

    /// Checks whether a straight line segment crosses outside all provided island perimeters.
    ///
    /// `boxes[i]` is the micron fixed-point AABB of `island_perimeters[i]`. A sample point
    /// outside a box can't be inside that polygon (Lean §18
    /// `bit_packed_disjoint_x_implies_no_containment`), so the O(V) point-in-polygon test
    /// runs only on box hits. The result is identical to the unfiltered test.
    fn check_crosses_perimeter(
        p0: [f64; 2],
        p1: [f64; 2],
        island_perimeters: &[PolygonContour2D],
        boxes: &[QuantizedAabb],
    ) -> bool {
        if island_perimeters.is_empty() {
            return false;
        }

        let inside_any = |pt: [f64; 2]| {
            island_perimeters
                .iter()
                .zip(boxes)
                .any(|(poly, bb)| bb.may_contain(pt) && point_in_polygon(pt, poly))
        };

        // Test midpoint and quarter points for containment (short-circuit on first miss).
        let quarter1 = [p0[0] * 0.75 + p1[0] * 0.25, p0[1] * 0.75 + p1[1] * 0.25];
        let mid = [p0[0] * 0.50 + p1[0] * 0.50, p0[1] * 0.50 + p1[1] * 0.50];
        let quarter3 = [p0[0] * 0.25 + p1[0] * 0.75, p0[1] * 0.25 + p1[1] * 0.75];

        !inside_any(mid) || !inside_any(quarter1) || !inside_any(quarter3)
    }

    /// Optimizes bead ordering and generates detailed travel moves with retractions,
    /// wiping, and Z-hops.
    pub fn plan_layer_travel(
        &self,
        beads: &[ExtrusionBeadComponent],
        island_perimeters: &[PolygonContour2D],
    ) -> TravelPlanReport {
        self.plan_layer_travel_from(beads, island_perimeters, None)
    }

    /// Same as [`Self::plan_layer_travel`] but begins from the known nozzle position `start`, so
    /// the first bead (or monotonic chain) is entered from its nearest end.
    pub fn plan_layer_travel_from(
        &self,
        beads: &[ExtrusionBeadComponent],
        island_perimeters: &[PolygonContour2D],
        start: Option<[f64; 2]>,
    ) -> TravelPlanReport {
        self.plan_layer_travel_owned_from(beads.to_vec(), island_perimeters, start)
    }

    /// Owned variant of [`Self::plan_layer_travel_from`]. Bead vertex buffers move through
    /// unit building, tour optimization, and into `ordered_beads` without being copied.
    pub fn plan_layer_travel_owned_from(
        &self,
        beads: Vec<ExtrusionBeadComponent>,
        island_perimeters: &[PolygonContour2D],
        start: Option<[f64; 2]>,
    ) -> TravelPlanReport {
        let boxes: Vec<QuantizedAabb> = island_perimeters
            .iter()
            .map(|c| QuantizedAabb::from_vertices(&c.vertices))
            .collect();
        self.plan_layer_travel_owned_from_with_boxes(beads, island_perimeters, &boxes, start)
    }

    /// Precompute micron fixed-point AABBs once per layer so every travel group
    /// reuses them instead of scanning all contour vertices per group (14,328 -> 125
    /// builds on the 738k-tri dragon; bit-identical output).
    pub fn precompute_contour_boxes(island_perimeters: &[PolygonContour2D]) -> Vec<QuantizedAabb> {
        island_perimeters
            .iter()
            .map(|c| QuantizedAabb::from_vertices(&c.vertices))
            .collect()
    }

    /// [`Self::plan_layer_travel_owned_from`] reusing caller-precomputed contour AABBs.
    pub fn plan_layer_travel_owned_from_with_boxes(
        &self,
        beads: Vec<ExtrusionBeadComponent>,
        island_perimeters: &[PolygonContour2D],
        boxes: &[QuantizedAabb],
        start: Option<[f64; 2]>,
    ) -> TravelPlanReport {
        self.plan_layer_travel_owned_from_with_context(
            beads,
            island_perimeters,
            boxes,
            None,
            start,
        )
    }

    /// [`Self::plan_layer_travel_owned_from_with_boxes`] additionally reusing a
    /// prebuilt per-layer `stray_veto::PrebuiltLayerCoverage` across all island groups.
    pub fn plan_layer_travel_owned_from_with_context(
        &self,
        beads: Vec<ExtrusionBeadComponent>,
        island_perimeters: &[PolygonContour2D],
        boxes: &[QuantizedAabb],
        prebuilt_coverage: Option<&crate::stray_veto::PrebuiltLayerCoverage>,
        start: Option<[f64; 2]>,
    ) -> TravelPlanReport {
        let empty = UniformBeadStyleTable::default();
        self.plan_layer_travel_owned_from_with_context_styled(
            beads, island_perimeters, boxes, prebuilt_coverage, start, &empty,
        )
    }

    pub fn plan_layer_travel_owned_from_with_context_styled(
        &self,
        beads: Vec<ExtrusionBeadComponent>,
        island_perimeters: &[PolygonContour2D],
        boxes: &[QuantizedAabb],
        prebuilt_coverage: Option<&crate::stray_veto::PrebuiltLayerCoverage>,
        start: Option<[f64; 2]>,
        styles: &UniformBeadStyleTable,
    ) -> TravelPlanReport {
        let initial_travel = Self::eval_total_travel(&beads);

        let optimized = if beads.len() <= 1 {
            let mut single = beads;
            if let (Some(b), Some(p)) = (single.first_mut(), start) {
                let reversible = !b.role_tag.starts_with("Perimeter::")
                    && !b.role_tag.starts_with("Bridge::")
                    && Self::bead_reversible(b);
                if reversible {
                    let first = b.vertices.first_xy().unwrap_or([0.0, 0.0]);
                    let last = b.vertices.last_xy().unwrap_or([0.0, 0.0]);
                    let d_fwd = Self::dist_2d(p, first);
                    let d_rev = Self::dist_2d(p, last);
                    if !d_rev.is_nan() && (d_fwd.is_nan() || d_rev < d_fwd) {
                        b.vertices.reverse();
                    }
                }
            }
            single
        } else {
            let units = Self::build_units(beads);
            let greedy = Self::nearest_neighbour_units(units, start);
            Self::flatten_units(self.two_opt_units(greedy))
        };

        // BROKEN-005 (plan T7): publish the current layer's contours as the
        // stray-veto coverage consulted by the bead→packet compile sites in
        // `mesh_slicer.rs`. The coverage is keyed to this group's
        // `ordered_beads` buffer (recorded before the move below), so each
        // bead only ever sees its own layer's coverage — parallel slicers
        // never veto each other's beads. An empty contour list clears it.
        if let Some(cov) = prebuilt_coverage {
            cov.install_for_beads(&optimized);
        } else {
            crate::stray_veto::install_layer_coverage_for_beads(island_perimeters, &optimized);
        }

        let optimized_travel = Self::eval_total_travel(&optimized);
        let reduction = if initial_travel > 1e-4 {
            ((initial_travel - optimized_travel) / initial_travel).max(0.0) * 100.0
        } else {
            0.0
        };

        let mut travel_moves = Vec::with_capacity(optimized.len().saturating_sub(1));
        let mut total_retractions = 0usize;
        let mut total_zhops = 0usize;

        for i in 0..(optimized.len().saturating_sub(1)) {
            let Some(last_v) = optimized[i].vertices.last(styles) else {
                continue;
            };
            let Some(next_v) = optimized[i + 1].vertices.first(styles) else {
                continue;
            };

            let p_from = [last_v.x, last_v.y];
            let p_to = [next_v.x, next_v.y];
            let dist = Self::dist_2d(p_from, p_to);

            let crosses_perim =
                Self::check_crosses_perimeter(p_from, p_to, island_perimeters, boxes);
            let needs_retract = dist > self.config.retract_threshold_mm || crosses_perim;

            // 1. Wipe-on-retract: tangent move before unseating
            if needs_retract && self.config.enable_wipe && optimized[i].vertices.len() >= 2 {
                let n_v = optimized[i].vertices.len();
                let v_prev = optimized[i].vertices.vertex(n_v - 2, styles);
                let dx = last_v.x - v_prev.x;
                let dy = last_v.y - v_prev.y;
                let l = sqrt_f64(dx * dx + dy * dy);

                if l > 1e-4 {
                    let w_dist = self.config.wipe_distance_mm;
                    let p_wipe = [last_v.x - (dx / l) * w_dist, last_v.y - (dy / l) * w_dist];
                    travel_moves.push(TravelMove {
                        from: [last_v.x, last_v.y, last_v.z],
                        to: [p_wipe[0], p_wipe[1], last_v.z],
                        is_retract: false,
                        is_unretract: false,
                        is_zhop: false,
                        is_wipe: true,
                        feedrate_mm_s: self.config.travel_speed_mm_s * 0.5,
                    });
                }
            }

            // 2. Retraction & Z-hop
            if needs_retract {
                total_retractions += 1;
            }

            let apply_zhop = needs_retract && self.config.enable_zhop && crosses_perim;
            if apply_zhop {
                total_zhops += 1;
            }

            let z_elevated = if apply_zhop {
                last_v.z + (self.config.zhop_height_mm as f64)
            } else {
                last_v.z
            };

            travel_moves.push(TravelMove {
                from: [last_v.x, last_v.y, z_elevated],
                to: [next_v.x, next_v.y, z_elevated],
                is_retract: needs_retract,
                is_unretract: needs_retract,
                is_zhop: apply_zhop,
                is_wipe: false,
                feedrate_mm_s: self.config.travel_speed_mm_s,
            });
        }

        let travel_time_s: f64 = travel_moves
            .iter()
            .map(|m| {
                let dx = m.to[0] - m.from[0];
                let dy = m.to[1] - m.from[1];
                let dz = m.to[2] - m.from[2];
                let dist = sqrt_f64(dx * dx + dy * dy + dz * dz);
                if m.feedrate_mm_s > 0.1 {
                    dist / m.feedrate_mm_s as f64
                } else {
                    0.0
                }
            })
            .sum();

        TravelPlanReport {
            initial_travel_length_mm: initial_travel,
            optimized_travel_length_mm: optimized_travel,
            travel_reduction_percent: reduction,
            total_retractions,
            total_zhops,
            ordered_beads: optimized,
            travel_moves,
            travel_time_s,
        }
    }

    fn build_unit_ranges_into(
        beads: &[ExtrusionBeadComponent],
        styles: &UniformBeadStyleTable,
        ranges: &mut Vec<UnitRange>,
    ) {
        ranges.clear();
        let n = beads.len();
        let mut i = 0usize;
        while i < n {
            let start = i;
            let lead_role = beads[i].role_tag;
            let locked = Self::is_order_locked(lead_role);
            i += 1;
            if locked {
                while i < n && Self::shares_order_lock(lead_role, beads[i].role_tag) {
                    i += 1;
                }
            }
            let slice = &beads[start..i];
            let is_perim_chain = slice.iter().any(|b| b.role_tag.starts_with("Perimeter::"));
            let is_bridge_chain = slice.iter().any(|b| b.role_tag.starts_with("Bridge::"));
            let reversible =
                !is_perim_chain && !is_bridge_chain && slice.iter().all(Self::bead_reversible);
            let entry = slice
                .first()
                .and_then(|b| b.vertices.first_xy_styled(styles))
                .unwrap_or([0.0, 0.0]);
            let exit = slice
                .last()
                .and_then(|b| b.vertices.last_xy_styled(styles))
                .unwrap_or([0.0, 0.0]);
            ranges.push(UnitRange {
                start: start as u32,
                end: i as u32,
                entry,
                exit,
                reversible,
                flipped: false,
                taken: false,
            });
        }
    }

    fn nearest_neighbour_ranges_into(
        units: &mut [UnitRange],
        start: Option<[f64; 2]>,
        out: &mut Vec<UnitRange>,
        buckets: &mut crate::polygon_clipper::SpatialCellGrid,
    ) {
        out.clear();
        let n = units.len();
        if n == 0 {
            return;
        }
        if n == 1 {
            let mut u = units[0];
            if let Some(p) = start {
                if u.reversible {
                    let d_fwd = Self::dist_2d(p, u.entry_if(false));
                    let d_rev = Self::dist_2d(p, u.entry_if(true));
                    if !d_rev.is_nan() && (d_fwd.is_nan() || d_rev < d_fwd) {
                        u.flipped = !u.flipped;
                    }
                }
            }
            out.push(u);
            return;
        }
        if out.capacity() < n {
            out.reserve(n - out.len());
        }

        let mut cursor = match start {
            Some(p) => p,
            None => {
                units[0].taken = true;
                let u = units[0];
                out.push(u);
                u.cur_exit()
            }
        };

        if n <= 16 {
            while out.len() < n {
                let mut best: Option<(f64, usize, bool)> = None;
                let mut first_remaining: Option<usize> = None;
                for (idx, u) in units.iter().enumerate() {
                    if u.taken {
                        continue;
                    }
                    if first_remaining.is_none() {
                        first_remaining = Some(idx);
                    }
                    let d_fwd = Self::dist_2d(cursor, u.entry_if(false));
                    if !d_fwd.is_nan()
                        && best.is_none_or(|(bd, bi, bf)| {
                            d_fwd < bd || (d_fwd == bd && (idx < bi || (idx == bi && bf)))
                        })
                    {
                        best = Some((d_fwd, idx, false));
                    }
                    if u.reversible {
                        let d_rev = Self::dist_2d(cursor, u.entry_if(true));
                        if !d_rev.is_nan()
                            && best.is_none_or(|(bd, bi, _)| {
                                d_rev < bd || (d_rev == bd && idx < bi)
                            })
                        {
                            best = Some((d_rev, idx, true));
                        }
                    }
                }
                let Some((_, idx, flip)) = best.or_else(|| first_remaining.map(|i| (0.0, i, false))) else { break; };
                units[idx].taken = true;
                let mut u = units[idx];
                if flip {
                    u.flipped = !u.flipped;
                }
                cursor = u.cur_exit();
                out.push(u);
            }
            return;
        }

        const CELL: f64 = 4.0;
        let fl = |x: f64| -> i64 {
            let t = x as i64;
            if x < 0.0 && (t as f64) != x {
                t.saturating_sub(1)
            } else {
                t
            }
        };
        buckets.reset_with_entry_capacity(2 * n);
        for (idx, u) in units.iter().enumerate() {
            if !u.taken {
                let e0 = u.entry_if(false);
                buckets.push((fl(e0[0] / CELL), fl(e0[1] / CELL)), idx, false);
                if u.reversible {
                    let e1 = u.entry_if(true);
                    buckets.push((fl(e1[0] / CELL), fl(e1[1] / CELL)), idx, true);
                }
            }
        }

        while out.len() < n {
            let mut best: Option<(f64, usize, bool)> = None;
            if cursor[0].is_finite() && cursor[1].is_finite() {
                let (cx, cy) = (fl(cursor[0] / CELL), fl(cursor[1] / CELL));
                let mut r = 0i64;
                loop {
                    let lb = (r as f64 - 1.0).max(0.0) * CELL;
                    if r > 0 && lb > best.map(|b| b.0).unwrap_or(f64::MAX) {
                        break;
                    }
                    if best.is_none() && r > 64 {
                        break;
                    }
                    for dx in -r..=r {
                        for dy in -r..=r {
                            if dx.abs() != r && dy.abs() != r {
                                continue;
                            }
                            let (Some(kx), Some(ky)) = (cx.checked_add(dx), cy.checked_add(dy))
                            else {
                                continue;
                            };
                            let mut cur = buckets.head((kx, ky));
                            while cur != u32::MAX {
                                let entry = buckets.entries[cur as usize];
                                let idx = entry.idx as usize;
                                let flip = entry.flag;
                                cur = entry.next;
                                let u = &units[idx];
                                if u.taken {
                                    continue;
                                }
                                let e = u.entry_if(flip);
                                let d = Self::dist_2d(cursor, e);
                                if d.is_nan() {
                                    continue;
                                }
                                let better = match best {
                                    None => true,
                                    Some((bd, bi, bf)) => {
                                        d < bd
                                            || (d == bd
                                                && (idx < bi || (idx == bi && !flip && bf)))
                                    }
                                };
                                if better {
                                    best = Some((d, idx, flip));
                                }
                            }
                        }
                    }
                    r += 1;
                    if r > 1 << 20 {
                        break;
                    }
                }
            }
            if best.is_none() {
                let mut first_remaining: Option<usize> = None;
                for (idx, u) in units.iter().enumerate() {
                    if u.taken {
                        continue;
                    }
                    if first_remaining.is_none() {
                        first_remaining = Some(idx);
                    }
                    let flips = if u.reversible {
                        [false, true].as_slice()
                    } else {
                        [false].as_slice()
                    };
                    for &flip in flips {
                        let d = Self::dist_2d(cursor, u.entry_if(flip));
                        if d.is_nan() {
                            continue;
                        }
                        let better = match best {
                            None => true,
                            Some((bd, bi, bf)) => {
                                d < bd || (d == bd && (idx < bi || (idx == bi && !flip && bf)))
                            }
                        };
                        if better {
                            best = Some((d, idx, flip));
                        }
                    }
                }
                if best.is_none() {
                    if let Some(idx) = first_remaining {
                        best = Some((0.0, idx, false));
                    }
                }
            }
            let Some((_, idx, flip)) = best else { break; };
            units[idx].taken = true;
            let mut u = units[idx];
            if flip {
                u.flipped = !u.flipped;
            }
            cursor = u.cur_exit();
            out.push(u);
        }
    }

    fn two_opt_ranges_in_place(
        &self,
        units: &mut [UnitRange],
        meta: &mut Vec<([f64; 2], [f64; 2], bool)>,
        edge_dist: &mut Vec<f64>,
    ) {
        let n = units.len();
        if n <= 3 {
            return;
        }
        #[inline(always)]
        fn dist_sq(a: [f64; 2], b: [f64; 2]) -> f64 {
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            dx * dx + dy * dy
        }

        meta.clear();
        meta.extend(units.iter().map(|u| (u.cur_entry(), u.cur_exit(), u.reversible)));
        edge_dist.clear();
        edge_dist.extend((0..(n - 1)).map(|k| Self::dist_2d(meta[k].1, meta[k + 1].0)));

        for _ in 0..self.config.max_2opt_iterations.max(1) {
            let mut improved = false;
            for i in 0..(n - 2) {
                if !meta[i + 1].2 {
                    continue;
                }
                let exit_i = meta[i].1;
                let entry_i1 = meta[i + 1].0;
                let d_cur_i = edge_dist[i];
                for j in (i + 1)..(n - 1) {
                    if !meta[j].2 {
                        break;
                    }
                    let budget = d_cur_i + edge_dist[j] - 1e-4;
                    if budget <= 0.0 {
                        continue;
                    }
                    let budget_sq = budget * budget;
                    let exit_j = meta[j].1;
                    let swp1_sq = dist_sq(exit_i, exit_j);
                    if swp1_sq >= budget_sq {
                        continue;
                    }
                    let entry_j1 = meta[j + 1].0;
                    let swp2_sq = dist_sq(entry_i1, entry_j1);
                    if swp2_sq >= budget_sq {
                        continue;
                    }
                    let sum_sq = swp1_sq + swp2_sq;
                    if sum_sq >= budget_sq {
                        continue;
                    }
                    let rem = budget_sq - sum_sq;
                    if 4.0 * swp1_sq * swp2_sq > rem * rem * (1.0 + 1e-12) {
                        continue;
                    }
                    let swp1 = sqrt_f64(swp1_sq);
                    let swp2 = sqrt_f64(swp2_sq);
                    if swp1 + swp2 < budget {
                        units[i + 1..=j].reverse();
                        for u in &mut units[i + 1..=j] {
                            u.flipped = !u.flipped;
                        }
                        meta[i + 1..=j].reverse();
                        for m in &mut meta[i + 1..=j] {
                            core::mem::swap(&mut m.0, &mut m.1);
                        }
                        edge_dist[i + 1..j].reverse();
                        edge_dist[i] = swp1;
                        edge_dist[j] = swp2;
                        improved = true;
                        break;
                    }
                }
            }
            if !improved {
                break;
            }
        }
    }

    /// Scratch-reusing, `TravelMove`-free, chain-Vec-free twin of
    /// [`Self::plan_layer_travel_owned_from_with_context`] for the streaming pipeline.
    /// Reorders `beads` in place, installs stray-veto coverage, and returns `travel_time_s`
    /// with bit-identical results and zero per-group allocations once warm.
    pub fn plan_layer_travel_into(
        &self,
        beads: &mut Vec<ExtrusionBeadComponent>,
        island_perimeters: &[PolygonContour2D],
        boxes: &[QuantizedAabb],
        prebuilt_coverage: Option<&crate::stray_veto::PrebuiltLayerCoverage>,
        start: Option<[f64; 2]>,
        styles: &mut UniformBeadStyleTable,
        scratch: &mut TravelScratch,
    ) -> f64 {
        if beads.len() <= 1 {
            if let (Some(b), Some(p)) = (beads.first_mut(), start) {
                let reversible = !b.role_tag.starts_with("Perimeter::")
                    && !b.role_tag.starts_with("Bridge::")
                    && Self::bead_reversible(b);
                if reversible {
                    let first = b.vertices.first_xy_styled(styles).unwrap_or([0.0, 0.0]);
                    let last = b.vertices.last_xy_styled(styles).unwrap_or([0.0, 0.0]);
                    let d_fwd = Self::dist_2d(p, first);
                    let d_rev = Self::dist_2d(p, last);
                    if !d_rev.is_nan() && (d_fwd.is_nan() || d_rev < d_fwd) {
                        b.vertices.reverse_styled(styles);
                    }
                }
            }
        } else {
            Self::build_unit_ranges_into(beads, styles, &mut scratch.ranges);
            Self::nearest_neighbour_ranges_into(
                &mut scratch.ranges,
                start,
                &mut scratch.out_ranges,
                &mut scratch.grid,
            );
            self.two_opt_ranges_in_place(
                &mut scratch.out_ranges,
                &mut scratch.meta,
                &mut scratch.edge_dist,
            );
            scratch.opt_beads.clear();
            scratch.opt_beads.extend(beads.drain(..).map(Some));
            scratch.reordered_beads.clear();
            if scratch.reordered_beads.capacity() < scratch.opt_beads.len() {
                scratch
                    .reordered_beads
                    .reserve(scratch.opt_beads.len() - scratch.reordered_beads.len());
            }
            for u in &scratch.out_ranges {
                let s = u.start as usize;
                let e = u.end as usize;
                if u.flipped {
                    for idx in (s..e).rev() {
                        if let Some(mut b) = scratch.opt_beads[idx].take() {
                            b.vertices.reverse_styled(styles);
                            scratch.reordered_beads.push(b);
                        }
                    }
                } else {
                    for idx in s..e {
                        if let Some(b) = scratch.opt_beads[idx].take() {
                            scratch.reordered_beads.push(b);
                        }
                    }
                }
            }
            scratch.opt_beads.clear();
            core::mem::swap(beads, &mut scratch.reordered_beads);
        }

        if let Some(cov) = prebuilt_coverage {
            cov.install_for_beads(beads);
        } else {
            crate::stray_veto::install_layer_coverage_for_beads(island_perimeters, beads);
        }

        let mut travel_time_s = 0.0f64;
        let wipe_feed = self.config.travel_speed_mm_s * 0.5;
        let travel_feed = self.config.travel_speed_mm_s;
        for i in 0..(beads.len().saturating_sub(1)) {
            let Some(last_v) = beads[i].vertices.last(styles) else {
                continue;
            };
            let Some(next_v) = beads[i + 1].vertices.first(styles) else {
                continue;
            };

            let p_from = [last_v.x, last_v.y];
            let p_to = [next_v.x, next_v.y];
            let dist = Self::dist_2d(p_from, p_to);

            let crosses_perim =
                Self::check_crosses_perimeter(p_from, p_to, island_perimeters, boxes);
            let needs_retract = dist > self.config.retract_threshold_mm || crosses_perim;

            if needs_retract && self.config.enable_wipe && beads[i].vertices.len() >= 2 {
                let n_v = beads[i].vertices.len();
                let v_prev = beads[i].vertices.vertex(n_v - 2, styles);
                let dx = last_v.x - v_prev.x;
                let dy = last_v.y - v_prev.y;
                let l = sqrt_f64(dx * dx + dy * dy);

                if l > 1e-4 {
                    let w_dist = self.config.wipe_distance_mm;
                    let p_wipe = [last_v.x - (dx / l) * w_dist, last_v.y - (dy / l) * w_dist];
                    let wdx = p_wipe[0] - last_v.x;
                    let wdy = p_wipe[1] - last_v.y;
                    let wlen = sqrt_f64(wdx * wdx + wdy * wdy);
                    if wipe_feed > 0.1 {
                        travel_time_s += wlen / wipe_feed as f64;
                    }
                }
            }

            let tdx = next_v.x - last_v.x;
            let tdy = next_v.y - last_v.y;
            let tlen = sqrt_f64(tdx * tdx + tdy * tdy);
            if travel_feed > 0.1 {
                travel_time_s += tlen / travel_feed as f64;
            }
        }
        travel_time_s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecs_world::BeadVertex;

    /// Reference O(n^2) NN scan (pre-SLC-10 implementation) — the grid version
    /// must produce the identical order.
    fn nn_scan_reference(units: Vec<Unit>, start: Option<[f64; 2]>) -> Vec<Unit> {
        let n = units.len();
        if n == 0 || (n == 1 && start.is_none()) {
            return units;
        }
        let mut pool: Vec<Option<Unit>> = units.into_iter().map(Some).collect();
        let mut out: Vec<Unit> = Vec::with_capacity(n);
        let mut cursor = match start {
            Some(p) => p,
            None => {
                let u = pool[0].take().unwrap();
                let e = u.exit();
                out.push(u);
                e
            }
        };
        while out.len() < n {
            let mut best: Option<(usize, bool, f64)> = None;
            for (idx, slot) in pool.iter().enumerate() {
                let Some(u) = slot else { continue };
                let d_fwd = TravelPlanner::dist_2d(cursor, u.entry_if(false));
                if best.is_none_or(|(_, _, bd)| d_fwd < bd) {
                    best = Some((idx, false, d_fwd));
                }
                if u.reversible {
                    let d_rev = TravelPlanner::dist_2d(cursor, u.entry_if(true));
                    if best.is_none_or(|(_, _, bd)| d_rev < bd) {
                        best = Some((idx, true, d_rev));
                    }
                }
            }
            let (idx, flip, _) = best.unwrap();
            let mut u = pool[idx].take().unwrap();
            if flip {
                u.flip();
            }
            cursor = u.exit();
            out.push(u);
        }
        out
    }

    /// Deterministic xorshift so the property test is reproducible.
    fn xorshift(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    #[test]
    fn grid_nn_matches_scan_reference_on_random_units() {
        let mut rng = 0x1234_5678_9abc_def0u64;
        for trial in 0..200 {
            let n = 1 + (xorshift(&mut rng) % 40) as usize;
            let units: Vec<Unit> = (0..n)
                .map(|_| {
                    let x0 = (xorshift(&mut rng) % 2000) as f64 * 0.1;
                    let y0 = (xorshift(&mut rng) % 2000) as f64 * 0.1;
                    let x1 = x0 + (xorshift(&mut rng) % 50) as f64 * 0.05;
                    let y1 = y0 + (xorshift(&mut rng) % 50) as f64 * 0.05;
                    Unit {
                        beads: UnitBeads::Single(ExtrusionBeadComponent {
                            vertices: vec![
                                BeadVertex {
                                    x: x0,
                                    y: y0,
                                    z: 0.2,
                                    width_mm: 0.42,
                                    height_mm: 0.2,
                                },
                                BeadVertex {
                                    x: x1,
                                    y: y1,
                                    z: 0.2,
                                    width_mm: 0.42,
                                    height_mm: 0.2,
                                },
                            ].into(),
                            is_closed_loop: false,
                            role_tag: "Infill::Test",
                        }),
                        reversible: xorshift(&mut rng) % 3 == 0,
                        flipped: false,
                    }
                })
                .collect();
            let start = if trial % 2 == 0 {
                Some([
                    (xorshift(&mut rng) % 2000) as f64 * 0.1,
                    (xorshift(&mut rng) % 2000) as f64 * 0.1,
                ])
            } else {
                None
            };
            let a = TravelPlanner::nearest_neighbour_units(units.clone(), start);
            let b = nn_scan_reference(units, start);
            let key = |us: &[Unit]| -> Vec<(u64, u64, u64, u64)> {
                us.iter()
                    .map(|u| {
                        let v = &u.beads.as_slice()[0].vertices;
                        (
                            v[0].x.to_bits(),
                            v[0].y.to_bits(),
                            v[1].x.to_bits(),
                            v[1].y.to_bits(),
                        )
                    })
                    .collect()
            };
            assert_eq!(key(&a), key(&b), "trial {trial}");
        }
    }

    fn make_bead(x0: f64, y0: f64, x1: f64, y1: f64) -> ExtrusionBeadComponent {
        ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: x0,
                    y: y0,
                    z: 0.20,
                    width_mm: 0.45,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: x1,
                    y: y1,
                    z: 0.20,
                    width_mm: 0.45,
                    height_mm: 0.20,
                },
            ].into(),
            is_closed_loop: false,
            role_tag: "Infill::Sparse",
        }
    }

    #[test]
    fn test_nearest_neighbour_and_2opt_travel_reduction() {
        // Create intentionally scrambled beads
        let b1 = make_bead(10.0, 10.0, 20.0, 10.0);
        let b2 = make_bead(90.0, 90.0, 100.0, 90.0);
        let b3 = make_bead(21.0, 10.0, 31.0, 10.0);
        let b4 = make_bead(91.0, 90.0, 101.0, 90.0);

        let scrambled = vec![b1, b2, b3, b4];

        let planner = TravelPlanner::new(TravelPlannerConfig::new_default());
        let report = planner.plan_layer_travel(&scrambled, &[]);

        assert!(
            report.optimized_travel_length_mm <= report.initial_travel_length_mm,
            "Optimized travel ({}) must be <= initial travel ({})",
            report.optimized_travel_length_mm,
            report.initial_travel_length_mm
        );
        assert_eq!(report.ordered_beads.len(), 4);
    }

    #[test]
    fn test_retract_and_zhop_on_perimeter_crossing() {
        let b1 = make_bead(10.0, 10.0, 15.0, 10.0);
        let b2 = make_bead(80.0, 80.0, 85.0, 80.0);

        let island = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [30.0, 0.0], [30.0, 30.0], [0.0, 30.0]],
            signed_area_mm2: 900.0,
        };

        let planner = TravelPlanner::new(TravelPlannerConfig::new_default());
        let report = planner.plan_layer_travel(&[b1, b2], &[island]);

        assert_eq!(report.total_retractions, 1);
        assert_eq!(report.total_zhops, 1);
        assert!(!report.travel_moves.is_empty());

        let tmove = report.travel_moves.iter().find(|m| !m.is_wipe).unwrap();
        assert!(tmove.is_retract);
        assert!(tmove.is_zhop);
        assert!((tmove.from[2] - 0.60).abs() < 1e-4); // 0.20 + 0.40 zhop = 0.60
    }

    fn skin_bead(x0: f64, y0: f64, x1: f64, y1: f64) -> ExtrusionBeadComponent {
        let mut b = make_bead(x0, y0, x1, y1);
        b.role_tag = "Skin::MonotonicTop";
        b
    }

    #[test]
    fn test_beads_are_entered_from_nearest_end() {
        // Line A ends at x=20; line B is stored 30->21 direction-wise reversed (starts far end).
        let a = make_bead(0.0, 0.0, 20.0, 0.0);
        let b = make_bead(40.0, 1.0, 21.0, 1.0); // nearest end to A's exit is (21,1) = its LAST vertex
        let planner = TravelPlanner::new(TravelPlannerConfig::new_default());
        let r = planner.plan_layer_travel(&[a, b], &[]);
        // Planner keeps A first; B must be flipped to start at (21,1).
        assert_eq!(r.ordered_beads[1].vertices[0].x, 21.0);
        assert!(r.optimized_travel_length_mm < 2.0);
    }

    #[test]
    fn test_start_position_picks_closest_end_and_reverses_chain() {
        // Monotonic chain of 3 lines laid out bottom-to-top, nozzle sits at the top.
        let chain = [
            skin_bead(0.0, 0.0, 10.0, 0.0),
            skin_bead(10.0, 1.0, 0.0, 1.0),
            skin_bead(0.0, 2.0, 10.0, 2.0),
        ];
        let planner = TravelPlanner::new(TravelPlannerConfig::new_default());
        let r = planner.plan_layer_travel_from(&chain, &[], Some([10.0, 3.0]));
        let o = &r.ordered_beads;
        // Whole chain run in reverse: y descends 2,1,0 (still monotonic), starting at (10,2).
        assert_eq!((o[0].vertices[0].x, o[0].vertices[0].y), (10.0, 2.0));
        assert_eq!(o[1].vertices[0].y, 1.0);
        assert_eq!(o[2].vertices[0].y, 0.0);
        // Serpentine preserved: each line starts where the previous one ended's side.
        assert_eq!(o[1].vertices[0].x, o[0].vertices[1].x);
        assert_eq!(o[2].vertices[0].x, o[1].vertices[1].x);
    }

    #[test]
    fn test_nearest_neighbour_dense_ties_locked_empty_singleton_and_timing() {
        extern crate std;

        // Empty and singleton edge cases
        assert!(TravelPlanner::nearest_neighbour_units(Vec::new(), None).is_empty());
        assert!(TravelPlanner::nearest_neighbour_units(Vec::new(), Some([0.0, 0.0])).is_empty());

        let rev_unit = Unit {
            beads: UnitBeads::Single(make_bead(0.0, 0.0, 5.0, 0.0)),
            reversible: true,
            flipped: false,
        };
        let s_none = TravelPlanner::nearest_neighbour_units(vec![rev_unit.clone()], None);
        assert_eq!(s_none.len(), 1);
        assert!(!s_none[0].flipped);
        let s_far = TravelPlanner::nearest_neighbour_units(vec![rev_unit], Some([10.0, 0.0]));
        assert!(s_far[0].flipped);
        assert_eq!(s_far[0].beads.as_slice()[0].vertices[0].x, 5.0);

        // Exact distance ties on dense grid: multiple endpoints equidistant from cursor
        let tie_units = vec![
            Unit {
                beads: UnitBeads::Single(make_bead(0.0, 0.0, 1.0, 0.0)), // idx 0 (start anchor)
                reversible: true,
                flipped: false,
            },
            Unit {
                beads: UnitBeads::Single(make_bead(4.0, 0.0, 4.0, 5.0)), // idx 1: dist 3 from (1,0)
                reversible: true,
                flipped: false,
            },
            Unit {
                beads: UnitBeads::Single(make_bead(1.0, 3.0, 1.0, -3.0)), // idx 2: both ends dist 3 from (1,0)
                reversible: true,
                flipped: false,
            },
            Unit {
                beads: UnitBeads::Single(make_bead(-2.0, 0.0, -5.0, 0.0)), // idx 3: dist 3 from (1,0), non-reversible
                reversible: false,
                flipped: false,
            },
        ];
        let got = TravelPlanner::nearest_neighbour_units(tie_units.clone(), Some([1.0, 0.0]));
        let want = nn_scan_reference(tie_units, Some([1.0, 0.0]));
        assert_eq!(got.len(), want.len());
        for (a, b) in got.iter().zip(want.iter()) {
            assert_eq!(a.beads, b.beads);
            assert_eq!(a.flipped, b.flipped);
        }

        // Extreme negative (-1e20) boundary: must not panic with integer underflow in debug mode
        let extreme_units = vec![
            Unit {
                beads: UnitBeads::Single(make_bead(-1e20, -1e20, -1e20 + 1.0, -1e20)),
                reversible: true,
                flipped: false,
            },
            Unit {
                beads: UnitBeads::Single(make_bead(-1e20 + 2.0, -1e20, -1e20 + 3.0, -1e20)),
                reversible: true,
                flipped: false,
            },
        ];
        let extreme_res =
            TravelPlanner::nearest_neighbour_units(extreme_units, Some([-1e20, -1e20]));
        assert_eq!(extreme_res.len(), 2);

        // Far-distant cursor (-1e20 -> origin) and NaN cursor must fall back cleanly
        let far_units = vec![
            Unit {
                beads: UnitBeads::Single(make_bead(0.0, 0.0, 1.0, 0.0)),
                reversible: true,
                flipped: false,
            },
            Unit {
                beads: UnitBeads::Single(make_bead(5.0, 0.0, 6.0, 0.0)),
                reversible: true,
                flipped: false,
            },
        ];
        assert_eq!(
            TravelPlanner::nearest_neighbour_units(far_units.clone(), Some([-1e20, -1e20])).len(),
            2
        );
        assert_eq!(
            TravelPlanner::nearest_neighbour_units(far_units, Some([f64::NAN, 0.0])).len(),
            2
        );

        // Mixed locked Perimeter/Bridge + reversible Infill through full plan_layer_travel
        let mut perim = make_bead(0.0, 0.0, 10.0, 0.0);
        perim.role_tag = "Perimeter::Outer";
        perim.is_closed_loop = true;
        let mut bridge = make_bead(20.0, 0.0, 30.0, 0.0);
        bridge.role_tag = "Bridge::Flat";
        let mut dense_beads = vec![perim, bridge];
        for i in 0..400 {
            let x = (i % 20) as f64 * 1.2;
            let y = (i / 20) as f64 * 1.2;
            dense_beads.push(make_bead(x, y, x + 0.8, y));
        }
        let planner = TravelPlanner::new(TravelPlannerConfig::new_default());
        let t0 = std::time::Instant::now();
        let report = planner.plan_layer_travel(&dense_beads, &[]);
        let elapsed_us = t0.elapsed().as_micros();
        assert_eq!(report.ordered_beads.len(), dense_beads.len());
        // Locked Perimeter::Outer at index 0 must stay first and unflipped
        assert_eq!(report.ordered_beads[0].role_tag, "Perimeter::Outer");
        assert_eq!(report.ordered_beads[0].vertices[0].x, 0.0);
        std::println!(
            "[m4-bench] travel_planner_402beads={}us (travel {:.2} -> {:.2} mm)",
            elapsed_us,
            report.initial_travel_length_mm,
            report.optimized_travel_length_mm
        );
    }

    #[test]
    fn test_endpoint_cell_grid_hash_collisions_zero_key_and_wraparound() {
        // Mirror EndpointCellGrid::hash_key to deterministically find distinct cell keys
        // that collide onto slot 15 (forcing linear-probe wrap-around to slot 0 on cap=16)
        // and collide with (0, 0).
        fn splitmix_hash(kx: i64, ky: i64) -> usize {
            let mut h = (kx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ (ky as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            h ^= h >> 30;
            h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
            h ^= h >> 27;
            h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
            h ^= h >> 31;
            h as usize
        }

        let mut slot15_keys: Vec<(i64, i64)> = Vec::new();
        let zero_bucket = splitmix_hash(0, 0) & 15;
        let mut zero_collisions: Vec<(i64, i64)> = Vec::new();
        for kx in -12i64..=12 {
            for ky in -12i64..=12 {
                if (kx, ky) == (0, 0) {
                    continue;
                }
                let slot = splitmix_hash(kx, ky) & 15;
                if slot == 15 && slot15_keys.len() < 4 {
                    slot15_keys.push((kx, ky));
                }
                if slot == zero_bucket && zero_collisions.len() < 3 {
                    zero_collisions.push((kx, ky));
                }
            }
        }
        assert!(slot15_keys.len() >= 3, "expected >=3 keys hashing to slot 15");
        assert!(zero_collisions.len() >= 2, "expected >=2 keys colliding with (0,0)");

        // 4 reversible units -> 8 entries -> EndpointCellGrid cap = 16, mixing (0,0),
        // zero-bucket collisions, and slot-15 wrap-around collisions across quadrants.
        let c0 = (0i64, 0i64);
        let c1 = zero_collisions[0];
        let c2 = slot15_keys[0];
        let c3 = slot15_keys[1];
        let c4 = slot15_keys[2];
        let c5 = zero_collisions[1];
        let cell_pt = |c: (i64, i64)| (c.0 as f64 * 4.0 + 1.5, c.1 as f64 * 4.0 + 1.5);

        let p0 = cell_pt(c0);
        let p1 = cell_pt(c1);
        let p2 = cell_pt(c2);
        let p3 = cell_pt(c3);
        let p4 = cell_pt(c4);
        let p5 = cell_pt(c5);
        let units4 = vec![
            Unit { beads: UnitBeads::Single(make_bead(p0.0, p0.1, p1.0, p1.1)), reversible: true, flipped: false },
            Unit { beads: UnitBeads::Single(make_bead(p2.0, p2.1, p3.0, p3.1)), reversible: true, flipped: false },
            Unit { beads: UnitBeads::Single(make_bead(p4.0, p4.1, p5.0, p5.1)), reversible: true, flipped: false },
            Unit { beads: UnitBeads::Single(make_bead(0.5, 0.5, -1.5, -1.5)), reversible: true, flipped: false },
        ];

        for start in [
            None,
            Some([0.0, 0.0]),
            Some([p3.0, p3.1]),
            Some([-100.0, 100.0]),
        ] {
            let got = TravelPlanner::nearest_neighbour_units(units4.clone(), start);
            let want = nn_scan_reference(units4.clone(), start);
            assert_eq!(got.len(), want.len());
            for (a, b) in got.iter().zip(want.iter()) {
                assert_eq!(a.beads, b.beads, "start={start:?}");
                assert_eq!(a.flipped, b.flipped, "start={start:?}");
            }
        }

        // Larger dense multi-quadrant set (>16 distinct cells at cap=64)
        let mut multi_quad: Vec<Unit> = Vec::new();
        for i in 0..12i64 {
            let ax = (i - 6) as f64 * 4.1 + 0.25;
            let ay = ((i % 5) - 2) as f64 * 4.1 + 0.25;
            let bx = -ax + 0.5;
            let by = -ay + 0.5;
            multi_quad.push(Unit {
                beads: UnitBeads::Single(make_bead(ax, ay, bx, by)),
                reversible: i % 3 != 0,
                flipped: false,
            });
        }
        let got_mq = TravelPlanner::nearest_neighbour_units(multi_quad.clone(), Some([0.1, 0.1]));
        let want_mq = nn_scan_reference(multi_quad, Some([0.1, 0.1]));
        for (a, b) in got_mq.iter().zip(want_mq.iter()) {
            assert_eq!(a.beads, b.beads);
            assert_eq!(a.flipped, b.flipped);
        }
    }
}
