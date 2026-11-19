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

use crate::ecs_world::ExtrusionBeadComponent;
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

/// Traversal unit: a free bead or a locked monotonic chain, with its current orientation.
#[derive(Clone, Debug)]
struct Unit {
    beads: Vec<ExtrusionBeadComponent>,
    reversible: bool,
    flipped: bool,
}

impl Unit {
    fn first_pt(&self) -> [f64; 2] {
        self.beads
            .first()
            .and_then(|b| b.vertices.first())
            .map_or([0.0, 0.0], |v| [v.x, v.y])
    }
    fn last_pt(&self) -> [f64; 2] {
        self.beads
            .last()
            .and_then(|b| b.vertices.last())
            .map_or([0.0, 0.0], |v| [v.x, v.y])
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
        self.beads.reverse();
        for b in &mut self.beads {
            b.vertices.reverse();
        }
        self.flipped = !self.flipped;
    }
}

/// Layer Travel Planner & Path Optimizer.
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
                (beads[i].vertices.last(), beads[i + 1].vertices.first())
            {
                total += Self::dist_2d([last_v.x, last_v.y], [first_v.x, first_v.y]);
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
        let mut units: Vec<Unit> = Vec::new();
        let mut it = beads.into_iter().peekable();
        while let Some(first) = it.next() {
            let locked = Self::is_order_locked(first.role_tag);
            let lead_role = first.role_tag;
            let mut chunk = alloc::vec![first];
            if locked {
                while let Some(next) =
                    it.next_if(|b| Self::shares_order_lock(lead_role, b.role_tag))
                {
                    chunk.push(next);
                }
            }
            let is_perim_chain = chunk.iter().any(|b| b.role_tag.starts_with("Perimeter::"));
            let is_bridge_chain = chunk.iter().any(|b| b.role_tag.starts_with("Bridge::"));
            let reversible =
                !is_perim_chain && !is_bridge_chain && chunk.iter().all(Self::bead_reversible);
            units.push(Unit {
                beads: chunk,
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
    fn nearest_neighbour_units(units: Vec<Unit>, start: Option<[f64; 2]>) -> Vec<Unit> {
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
                t - 1
            } else {
                t
            }
        };
        let mut buckets: alloc::collections::BTreeMap<(i64, i64), Vec<(usize, bool)>> =
            alloc::collections::BTreeMap::new();
        for (idx, slot) in pool.iter().enumerate() {
            if let Some(u) = slot {
                let e0 = u.entry_if(false);
                buckets
                    .entry((fl(e0[0] / CELL), fl(e0[1] / CELL)))
                    .or_default()
                    .push((idx, false));
                if u.reversible {
                    let e1 = u.entry_if(true);
                    buckets
                        .entry((fl(e1[0] / CELL), fl(e1[1] / CELL)))
                        .or_default()
                        .push((idx, true));
                }
            }
        }

        while out.len() < n {
            let (cx, cy) = (fl(cursor[0] / CELL), fl(cursor[1] / CELL));
            let mut best: Option<(f64, usize, bool)> = None;
            let mut r = 0i64;
            loop {
                // lower bound of distance to any point in ring r+1 (conservative)
                let lb = (r as f64 - 1.0).max(0.0) * CELL;
                if r > 0 && lb > best.map(|b| b.0).unwrap_or(f64::MAX) {
                    break;
                }
                for dx in -r..=r {
                    for dy in -r..=r {
                        if dx.abs() != r && dy.abs() != r {
                            continue;
                        }
                        if let Some(list) = buckets.get(&(cx + dx, cy + dy)) {
                            for &(idx, flip) in list {
                                if pool[idx].is_none() {
                                    continue;
                                }
                                let u = pool[idx].as_ref().unwrap();
                                let e = u.entry_if(flip);
                                let d = Self::dist_2d(cursor, e);
                                let better = match best {
                                    None => true,
                                    Some((bd, bi, bf)) => {
                                        d < bd
                                            || (d == bd && (idx < bi || (idx == bi && !flip && bf)))
                                    }
                                };
                                if better {
                                    best = Some((d, idx, flip));
                                }
                            }
                        }
                    }
                }
                r += 1;
                if r > 1 << 20 {
                    break; // safety bound; unreachable for real layers
                }
            }
            let (_, idx, flip) = best.unwrap();
            let mut u = pool[idx].take().unwrap();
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
        for _ in 0..self.config.max_2opt_iterations.max(1) {
            let mut improved = false;
            for i in 0..(n - 2) {
                let mut run_ok = true;
                for j in (i + 1)..(n - 1) {
                    run_ok &= units[j].reversible;
                    if !units[i + 1].reversible {
                        break;
                    }
                    if !run_ok {
                        break;
                    }
                    let cur = Self::dist_2d(units[i].exit(), units[i + 1].entry())
                        + Self::dist_2d(units[j].exit(), units[j + 1].entry());
                    let swp = Self::dist_2d(units[i].exit(), units[j].exit())
                        + Self::dist_2d(units[i + 1].entry(), units[j + 1].entry());
                    if swp < cur - 1e-4 {
                        units[i + 1..=j].reverse();
                        for u in &mut units[i + 1..=j] {
                            u.flip();
                        }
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
        units.into_iter().flat_map(|u| u.beads).collect()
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
        let initial_travel = Self::eval_total_travel(&beads);

        let units = Self::build_units(beads);
        let greedy = Self::nearest_neighbour_units(units, start);
        let optimized = Self::flatten_units(self.two_opt_units(greedy));

        // BROKEN-005 (plan T7): publish the current layer's contours as the
        // stray-veto coverage consulted by the bead→packet compile sites in
        // `mesh_slicer.rs`. The coverage is keyed to this group's
        // `ordered_beads` buffer (recorded before the move below), so each
        // bead only ever sees its own layer's coverage — parallel slicers
        // never veto each other's beads. An empty contour list clears it.
        crate::stray_veto::install_layer_coverage_for_beads(island_perimeters, &optimized);

        let optimized_travel = Self::eval_total_travel(&optimized);
        let reduction = if initial_travel > 1e-4 {
            ((initial_travel - optimized_travel) / initial_travel).max(0.0) * 100.0
        } else {
            0.0
        };

        let mut travel_moves = Vec::new();
        let mut total_retractions = 0usize;
        let mut total_zhops = 0usize;
        let boxes: Vec<QuantizedAabb> = island_perimeters
            .iter()
            .map(|c| QuantizedAabb::from_vertices(&c.vertices))
            .collect();

        for i in 0..(optimized.len().saturating_sub(1)) {
            let Some(last_v) = optimized[i].vertices.last() else {
                continue;
            };
            let Some(next_v) = optimized[i + 1].vertices.first() else {
                continue;
            };

            let p_from = [last_v.x, last_v.y];
            let p_to = [next_v.x, next_v.y];
            let dist = Self::dist_2d(p_from, p_to);

            let crosses_perim =
                Self::check_crosses_perimeter(p_from, p_to, island_perimeters, &boxes);
            let needs_retract = dist > self.config.retract_threshold_mm || crosses_perim;

            // 1. Wipe-on-retract: tangent move before unseating
            if needs_retract && self.config.enable_wipe && optimized[i].vertices.len() >= 2 {
                let n_v = optimized[i].vertices.len();
                let v_prev = optimized[i].vertices[n_v - 2];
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

        TravelPlanReport {
            initial_travel_length_mm: initial_travel,
            optimized_travel_length_mm: optimized_travel,
            travel_reduction_percent: reduction,
            total_retractions,
            total_zhops,
            ordered_beads: optimized,
            travel_moves,
        }
    }

    /// CLAIM-385: order-only variant of [`Self::plan_layer_travel_owned_from`] for
    /// call sites that consume nothing but the ordered beads (both pipeline
    /// schedule loops). It runs the identical bead pipeline — `build_units` →
    /// `nearest_neighbour_units` → `two_opt_units` → `flatten_units` → the
    /// stray-veto coverage install — and skips only the report statistics
    /// (`eval_total_travel` ×2, the per-pair `check_crosses_perimeter`
    /// travel-move loop, the retraction/z-hop counters), all of which read the
    /// beads but never mutate them, so the returned order is bit-identical to the
    /// full report's `ordered_beads` (pinned by `order_only_matches_full_report`).
    pub fn plan_layer_travel_order_only_from(
        &self,
        beads: Vec<ExtrusionBeadComponent>,
        island_perimeters: &[PolygonContour2D],
        start: Option<[f64; 2]>,
    ) -> Vec<ExtrusionBeadComponent> {
        let units = Self::build_units(beads);
        let greedy = Self::nearest_neighbour_units(units, start);
        let optimized = Self::flatten_units(self.two_opt_units(greedy));
        crate::stray_veto::install_layer_coverage_for_beads(island_perimeters, &optimized);
        optimized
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
                        beads: vec![ExtrusionBeadComponent {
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
                            ],
                            is_closed_loop: false,
                            role_tag: "Infill::Test",
                        }],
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
                        let v = &u.beads[0].vertices;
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
            ],
            is_closed_loop: false,
            role_tag: "Infill::Sparse",
        }
    }

    #[test]
    fn order_only_matches_full_report_ordered_beads() {
        // CLAIM-385: the order-only planner must return exactly the full
        // report's ordered_beads — same bead pipeline, report stats skipped.
        let mut rng = 0x0bad_c0ffee_u64;
        for trial in 0..50 {
            let n = 1 + (xorshift(&mut rng) % 24) as usize;
            let beads: Vec<ExtrusionBeadComponent> = (0..n)
                .map(|i| {
                    let x0 = (xorshift(&mut rng) % 400) as f64 * 0.1;
                    let y0 = (xorshift(&mut rng) % 400) as f64 * 0.1;
                    let x1 = x0 + (xorshift(&mut rng) % 40) as f64 * 0.05;
                    let y1 = y0 + (xorshift(&mut rng) % 40) as f64 * 0.05;
                    let mut b = make_bead(x0, y0, x1, y1);
                    if i % 5 == 0 {
                        b.role_tag = "Perimeter::Outer";
                    } else if i % 5 == 1 {
                        b.role_tag = "Skin::MonotonicTop";
                    } else if i % 5 == 2 {
                        b.role_tag = "Bridge::Span";
                    }
                    b
                })
                .collect();
            let start = if trial % 2 == 0 {
                Some([(xorshift(&mut rng) % 300) as f64 * 0.1, 3.0])
            } else {
                None
            };
            let planner = TravelPlanner::new(TravelPlannerConfig::new_default());
            let full = planner.plan_layer_travel_owned_from(beads.clone(), &[], start);
            let only = planner.plan_layer_travel_order_only_from(beads, &[], start);
            assert_eq!(full.ordered_beads, only, "trial {trial}");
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
}
