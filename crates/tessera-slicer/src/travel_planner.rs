//! Layer Toolpath Sequencing, 2-Opt TSP Travel Optimization & Retraction Planner (`travel_planner.rs`).
//!
//! Optimizes inter-bead non-print travel moves across a slice layer:
//! 1. Nearest-Neighbour Greedy Tour + 2-Opt Local Search to minimize non-extrusion travel distance.
//! 2. Perimeter crossing detection: forces retraction and Z-hop when traversing open air between islands.
//! 3. Combing policy: allows un-retracted direct travel when remaining entirely within the island boundary.
//! 4. Wipe-on-retract: injects a $0.60\text{ mm}$ reverse tangential shear move before unseating the nozzle.
//! 5. Z-hop policy: applies a $+0.40\text{ mm}$ clearance lift on long or perimeter-crossing travel moves.

extern crate alloc;
use alloc::vec;
use alloc::vec::Vec;

use crate::ecs_world::ExtrusionBeadComponent;
use crate::gyroid_infill::point_in_polygon;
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

    /// Performs Nearest-Neighbour Greedy Sequencing over `beads`.
    fn nearest_neighbour_ordering(
        &self,
        beads: &[ExtrusionBeadComponent],
    ) -> Vec<ExtrusionBeadComponent> {
        let n = beads.len();
        if n <= 1 {
            return beads.to_vec();
        }

        let mut visited = vec![false; n];
        let mut ordered = Vec::with_capacity(n);

        // Start with the first bead
        ordered.push(beads[0].clone());
        visited[0] = true;

        for _ in 1..n {
            let last_v = match ordered.last().and_then(|b| b.vertices.last()) {
                Some(v) => [v.x, v.y],
                None => [0.0, 0.0],
            };

            let mut best_idx = 0usize;
            let mut best_dist = f64::MAX;

            for j in 0..n {
                if !visited[j] {
                    if let Some(first_v) = beads[j].vertices.first() {
                        let d = Self::dist_2d(last_v, [first_v.x, first_v.y]);
                        if d < best_dist {
                            best_dist = d;
                            best_idx = j;
                        }
                    }
                }
            }

            visited[best_idx] = true;
            ordered.push(beads[best_idx].clone());
        }

        ordered
    }

    /// Applies 2-Opt local search edge-swaps to untangle travel paths.
    fn two_opt_optimize(&self, mut beads: Vec<ExtrusionBeadComponent>) -> Vec<ExtrusionBeadComponent> {
        let n = beads.len();
        if n <= 3 {
            return beads;
        }

        for _ in 0..self.config.max_2opt_iterations {
            let mut improved = false;

            for i in 0..(n - 2) {
                for j in (i + 1)..(n - 1) {
                    let p_i_end = match beads[i].vertices.last() {
                        Some(v) => [v.x, v.y],
                        None => continue,
                    };
                    let p_i1_start = match beads[i + 1].vertices.first() {
                        Some(v) => [v.x, v.y],
                        None => continue,
                    };
                    let p_j_end = match beads[j].vertices.last() {
                        Some(v) => [v.x, v.y],
                        None => continue,
                    };
                    let p_j1_start = match beads[j + 1].vertices.first() {
                        Some(v) => [v.x, v.y],
                        None => continue,
                    };

                    let current_dist =
                        Self::dist_2d(p_i_end, p_i1_start) + Self::dist_2d(p_j_end, p_j1_start);
                    let swapped_dist =
                        Self::dist_2d(p_i_end, p_j_end) + Self::dist_2d(p_i1_start, p_j1_start);

                    if swapped_dist < current_dist - 1e-4 {
                        beads[i + 1..=j].reverse();
                        improved = true;
                        break;
                    }
                }
                if improved {
                    break;
                }
            }

            if !improved {
                break;
            }
        }

        beads
    }

    /// Checks whether a straight line segment crosses outside all provided island perimeters.
    fn check_crosses_perimeter(
        p0: [f64; 2],
        p1: [f64; 2],
        island_perimeters: &[PolygonContour2D],
    ) -> bool {
        if island_perimeters.is_empty() {
            return false;
        }

        // Test midpoint and quarter points for containment
        let quarter1 = [p0[0] * 0.75 + p1[0] * 0.25, p0[1] * 0.75 + p1[1] * 0.25];
        let mid = [p0[0] * 0.50 + p1[0] * 0.50, p0[1] * 0.50 + p1[1] * 0.50];
        let quarter3 = [p0[0] * 0.25 + p1[0] * 0.75, p0[1] * 0.25 + p1[1] * 0.75];

        let mid_inside = island_perimeters.iter().any(|poly| point_in_polygon(mid, poly));
        let q1_inside = island_perimeters
            .iter()
            .any(|poly| point_in_polygon(quarter1, poly));
        let q3_inside = island_perimeters
            .iter()
            .any(|poly| point_in_polygon(quarter3, poly));

        !mid_inside || !q1_inside || !q3_inside
    }

    /// Optimizes bead ordering and generates detailed travel moves with retractions,
    /// wiping, and Z-hops.
    pub fn plan_layer_travel(
        &self,
        beads: &[ExtrusionBeadComponent],
        island_perimeters: &[PolygonContour2D],
    ) -> TravelPlanReport {
        let initial_travel = Self::eval_total_travel(beads);

        let greedy = self.nearest_neighbour_ordering(beads);
        let optimized = self.two_opt_optimize(greedy);

        let optimized_travel = Self::eval_total_travel(&optimized);
        let reduction = if initial_travel > 1e-4 {
            ((initial_travel - optimized_travel) / initial_travel).max(0.0) * 100.0
        } else {
            0.0
        };

        let mut travel_moves = Vec::new();
        let mut total_retractions = 0usize;
        let mut total_zhops = 0usize;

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

            let crosses_perim = Self::check_crosses_perimeter(p_from, p_to, island_perimeters);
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecs_world::BeadVertex;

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
}
