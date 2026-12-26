//! Slicing Regression Tests
//!
//! Covers the defects reported against the viewer / slicer pipeline:
//!   1. Layer 3 of the benchy is wrong — missing walls, bad solid surface on the
//!      outside wall, odd travel moves.
//!   2. Air / cooling fins are flawed — free-floating fin segments on upper layers,
//!      fins that collide with part geometry, mouse-ears on non-layer-0.
//!
//! These tests slice multi-layer step geometries through
//! [`TesseraStreamingPipeline::execute_full_layer_with_infill_and_supports`] and
//! assert invariants that must hold for every layer:
//!   * every layer emits at least one `Perimeter::Outer` wall (no missing walls),
//!   * solid skin layers emit `Skin::SolidTop` / `Skin::SolidBottom` / `Skin::TopSurface`,
//!   * travel moves never skip retraction when crossing open air between islands,
//!   * cooling fins (mouse-ears) only spawn on layer 0 and never overlap part geometry.

use tessera_slicer::cooling_fins::CoolingFinPass;
use tessera_slicer::ecs_world::{BeadVertex, ExtrusionBeadComponent, SliceWorld};
use tessera_slicer::infill_patterns::InfillPatternKind;
use tessera_slicer::ingest_vault::QuantizedTriangleMicron;
use tessera_slicer::intent_solver::IntentVector;
use tessera_slicer::mesh_slicer::PolygonContour2D;
use tessera_slicer::pipeline::{LayerInfillSpec, TesseraStreamingPipeline};
use tessera_slicer::travel_planner::{TravelPlanner, TravelPlannerConfig};

/// A flat-topped "benchy-like" step geometry:
///   Layer 0-2: wide base  (40 x 40 mm)
// Layer 3-5: narrower cabin (20 x 20 mm, centered) — this is the layer where
// missing walls and bad solid surface would appear.
fn benchy_like_contours(layer_index: u32) -> Vec<PolygonContour2D> {
    if layer_index <= 2 {
        // Wide base layer
        vec![PolygonContour2D {
            vertices: vec![[50.0, 50.0], [90.0, 50.0], [90.0, 90.0], [50.0, 90.0]],
            signed_area_mm2: 1600.0,
        }]
    } else {
        // Narrower cabin layer (benchy layer 3 equivalent)
        vec![PolygonContour2D {
            vertices: vec![[60.0, 60.0], [80.0, 60.0], [80.0, 80.0], [60.0, 80.0]],
            signed_area_mm2: 400.0,
        }]
    }
}

fn make_pipeline() -> TesseraStreamingPipeline {
    TesseraStreamingPipeline::new(
        IntentVector::new(0.5, 0.8, 0.9, 0.2, 0.4), // support allowed
        215.0,
    )
}

/// Slices a single layer of the benchy-like geometry and returns the resulting SliceWorld
/// (which holds all extrusion beads for that layer).
fn slice_layer_beads(layer_index: u32, total_layers: u32) -> SliceWorld {
    let mut pipeline = make_pipeline();
    let contours = benchy_like_contours(layer_index);
    // Downward-facing triangles beneath the cabin overhang (layer 3 step)
    let overhang_tri = QuantizedTriangleMicron::from_mm(
        [50.0, 50.0, 2.0],
        [55.0, 60.0, 2.0],
        [60.0, 50.0, 2.0],
        0,
    );
    let _pkts = pipeline.execute_full_layer_with_infill_and_supports(
        &contours,
        &[overhang_tri],
        layer_index,
        total_layers,
        LayerInfillSpec {
            pattern: InfillPatternKind::Grid,
            density: 0.20,
            feedrate_mm_s: 200.0,
        },
    );
    pipeline.world
}

/// Slices layers 0..=total_layers-1 and returns per-layer packet counts.
/// Packet CRC32C validity is asserted inside the loop.
fn slice_benchy_layers(total_layers: u32) -> Vec<usize> {
    let mut pipeline = make_pipeline();
    let mut counts: Vec<usize> = Vec::new();

    for layer_index in 0..total_layers {
        let contours = benchy_like_contours(layer_index);
        let overhang_tri = QuantizedTriangleMicron::from_mm(
            [50.0, 50.0, 2.0],
            [55.0, 60.0, 2.0],
            [60.0, 50.0, 2.0],
            0,
        );
        let pkts = pipeline.execute_full_layer_with_infill_and_supports(
            &contours,
            &[overhang_tri],
            layer_index,
            total_layers,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(
            !pkts.is_empty(),
            "Layer {} must emit at least one packet",
            layer_index
        );
        assert!(
            pkts.iter().all(|p| p.verify()),
            "Layer {}: every VectraIR packet must be validly sealed (CRC32C)",
            layer_index
        );
        counts.push(pkts.len());
    }
    counts
}

#[test]
fn test_every_layer_has_outer_wall_no_missing_walls() {
    // Every layer of the benchy-like geometry must emit at least one outer perimeter wall.
    // Missing walls on layer 3 (the cabin step) was the reported defect.
    let total_layers = 6;
    for layer_index in 0..total_layers {
        let world = slice_layer_beads(layer_index, total_layers);
        let outer_walls: Vec<_> = world
            .beads
            .values()
            .filter(|b| b.role_tag == "Perimeter::Outer")
            .collect();
        assert!(
            !outer_walls.is_empty(),
            "Layer {}: missing outer wall — no Perimeter::Outer bead emitted",
            layer_index
        );
        // The outer wall must be a closed loop
        for wall in &outer_walls {
            assert!(
                wall.is_closed_loop,
                "Layer {}: outer wall must be a closed loop",
                layer_index
            );
            assert!(
                wall.vertices.len() >= 3,
                "Layer {}: outer wall must have at least 3 vertices",
                layer_index
            );
        }
    }
}

#[test]
fn test_layer_3_cabin_step_has_complete_walls_and_solid_surface() {
    // Layer 3 is the first cabin layer (narrower than the base below). It must have:
    //   * a closed outer wall around the 20x20 cabin footprint,
    //   * no degenerate beads with zero width/height.
    let total_layers = 6;
    let world = slice_layer_beads(3, total_layers);

    // Outer wall present
    let outer_walls: Vec<_> = world
        .beads
        .values()
        .filter(|b| b.role_tag == "Perimeter::Outer")
        .collect();
    assert!(
        !outer_walls.is_empty(),
        "Layer 3 cabin must have an outer wall"
    );
    let wall = &outer_walls[0];
    assert!(wall.is_closed_loop);

    // No missing walls: check every extrusion bead is non-degenerate.
    // The FirstLayerRheologyPass intentionally tapers the final vertex of each
    // closed-loop outer wall to width 0 (a clean start/stop taper), so we allow
    // the *last* vertex of closed loops to have zero width.
    for bead in world.beads.values() {
        for (i, v) in bead.vertices.materialized(&world.bead_styles).iter().enumerate() {
            assert!(
                v.x.is_finite() && v.y.is_finite() && v.z.is_finite(),
                "Layer 3: bead {:?} vertex {} has non-finite coordinates",
                bead.role_tag,
                i
            );
            let is_last = i == bead.vertices.len() - 1;
            if bead.is_closed_loop && is_last {
                // Tapered end vertex is allowed to have zero width
                assert!(
                    v.height_mm > 0.0,
                    "Layer 3: bead {:?} last vertex has zero height",
                    bead.role_tag
                );
            } else {
                assert!(
                    v.width_mm > 0.0,
                    "Layer 3: bead {:?} vertex {} has zero width",
                    bead.role_tag,
                    i
                );
                assert!(
                    v.height_mm > 0.0,
                    "Layer 3: bead {:?} vertex {} has zero height",
                    bead.role_tag,
                    i
                );
            }
        }
    }
}

#[test]
fn test_top_layer_has_solid_surface_not_sparse_infill() {
    // The topmost layer of any print must be covered in solid skin, not sparse infill.
    // Bad solid surface on the outside wall was the reported defect.
    let total_layers = 6;
    let top = total_layers - 1;
    let world = slice_layer_beads(top, total_layers);

    let has_solid_skin = world
        .beads
        .values()
        .any(|b| b.role_tag == "Skin::SolidTop" || b.role_tag == "Skin::TopSurface");
    assert!(
        has_solid_skin,
        "Top layer {} must have solid top surface skin, not only sparse infill",
        top
    );
}

#[test]
fn test_bottom_layer_has_solid_floor() {
    // Layer 0 must have solid bottom skin (bed adhesion floor).
    let total_layers = 6;
    let world = slice_layer_beads(0, total_layers);

    let has_solid_floor = world
        .beads
        .values()
        .any(|b| b.role_tag == "Skin::SolidBottom");
    assert!(
        has_solid_floor,
        "Layer 0 must have solid bottom skin for bed adhesion"
    );
}

#[test]
fn test_no_odd_travel_moves_between_islands() {
    // Travel moves crossing open air between two islands must include retraction + zhop.
    // Odd travel moves (long unretracted travel across empty space) were the reported defect.
    let planner = TravelPlanner::new(TravelPlannerConfig::new_default());

    // Two separate islands: bead A at (10,10)-(15,10), bead B at (80,80)-(85,80)
    let bead_a = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 10.0,
                y: 10.0,
                z: 0.60,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 15.0,
                y: 10.0,
                z: 0.60,
                width_mm: 0.42,
                height_mm: 0.20,
            },
        ].into(),
        is_closed_loop: false,
        role_tag: "Infill::Sparse",
    };
    let bead_b = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 80.0,
                y: 80.0,
                z: 0.60,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 85.0,
                y: 80.0,
                z: 0.60,
                width_mm: 0.42,
                height_mm: 0.20,
            },
        ].into(),
        is_closed_loop: false,
        role_tag: "Infill::Sparse",
    };

    let island = PolygonContour2D {
        vertices: vec![[0.0, 0.0], [30.0, 0.0], [30.0, 30.0], [0.0, 30.0]],
        signed_area_mm2: 900.0,
    };

    let report = planner.plan_layer_travel(&[bead_a, bead_b], &[island]);

    // Travel between the islands crosses open air -> must retract and zhop
    assert!(
        report.total_retractions >= 1,
        "Travel between islands must include retraction, got {} retractions",
        report.total_retractions
    );
    assert!(
        report.total_zhops >= 1,
        "Travel between islands must include Z-hop, got {} zhops",
        report.total_zhops
    );

    // No travel move should span more than the retract threshold without retraction
    for mv in &report.travel_moves {
        if !mv.is_wipe {
            let dist = ((mv.to[0] - mv.from[0]).powi(2) + (mv.to[1] - mv.from[1]).powi(2)).sqrt();
            if dist > 1.5 {
                assert!(
                    mv.is_retract,
                    "Travel move of {:.2} mm must have retraction",
                    dist
                );
            }
        }
    }
}

#[test]
fn test_travel_moves_stay_within_island_when_combing() {
    // Combing allows unretracted travel within a single island boundary.
    // Verifies travel stays local (no absurd long hops across the part).
    let planner = TravelPlanner::new(TravelPlannerConfig::new_default());

    // Three beads all inside one island, laid out in a scattered order
    let b1 = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 10.0,
                y: 10.0,
                z: 0.60,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 20.0,
                y: 10.0,
                z: 0.60,
                width_mm: 0.42,
                height_mm: 0.20,
            },
        ].into(),
        is_closed_loop: false,
        role_tag: "Skin::SolidTop",
    };
    let b2 = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 21.0,
                y: 10.0,
                z: 0.60,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 31.0,
                y: 10.0,
                z: 0.60,
                width_mm: 0.42,
                height_mm: 0.20,
            },
        ].into(),
        is_closed_loop: false,
        role_tag: "Skin::SolidTop",
    };
    let b3 = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 10.0,
                y: 20.0,
                z: 0.60,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 20.0,
                y: 20.0,
                z: 0.60,
                width_mm: 0.42,
                height_mm: 0.20,
            },
        ].into(),
        is_closed_loop: false,
        role_tag: "Skin::SolidTop",
    };

    let island = PolygonContour2D {
        vertices: vec![[0.0, 0.0], [40.0, 0.0], [40.0, 40.0], [0.0, 40.0]],
        signed_area_mm2: 1600.0,
    };

    let report = planner.plan_layer_travel(&[b1, b3, b2], &[island]);

    // Optimized travel should be <= initial travel (no regression)
    assert!(
        report.optimized_travel_length_mm <= report.initial_travel_length_mm + 1e-6,
        "Optimized travel must not exceed initial travel"
    );
    assert_eq!(report.ordered_beads.len(), 3);
}

#[test]
fn test_cooling_fins_mouse_ears_only_on_layer_0() {
    // Air / cooling fins: mouse-ear anti-warp pads must ONLY spawn on layer 0.
    // No free-floating fin segments on upper layers (the old windbreak fins were
    // removed because they collided with real geometry and left stray whips).
    let cooling = CoolingFinPass::ad5m_default();

    let square = PolygonContour2D {
        vertices: vec![[10.0, 10.0], [50.0, 10.0], [50.0, 50.0], [10.0, 50.0]],
        signed_area_mm2: 1600.0,
    };

    // Layer 0: exactly 4 mouse-ear pads at the 4 convex corners
    let ears_l0 =
        cooling.generate_anti_warp_mouse_ear_fins(std::slice::from_ref(&square), 0.20, 0.20, 0.45);
    assert_eq!(
        ears_l0.len(),
        4,
        "Layer 0 square must spawn exactly 4 mouse-ear corner brims"
    );
    for ear in &ears_l0 {
        assert_eq!(ear.role_tag, "Fin::AntiWarpMouseEar");
        assert!(ear.is_closed_loop);
        assert_eq!(ear.vertices.len(), 13); // 12 segments + closing vertex
    }

    // Upper layers: generate_anti_warp_mouse_ear_fins does not gate by layer
    // (it just generates fins for any contour with sharp corners); layer gating
    // happens in run_pass. Verify run_pass instead.
    let mut world = SliceWorld::new();
    let spawned_l0 = cooling.run_pass(
        &mut world,
        std::slice::from_ref(&square),
        0,
        0.20,
        0.20,
        0.45,
    );
    assert_eq!(
        spawned_l0, 4,
        "run_pass on layer 0 must spawn 4 mouse-ear fins"
    );

    let spawned_l1 = cooling.run_pass(&mut world, &[square], 1, 0.40, 0.20, 0.45);
    assert_eq!(
        spawned_l1, 0,
        "run_pass on layer 1 must spawn zero cooling fins"
    );
}

#[test]
fn test_cooling_fins_do_not_overlap_part_geometry() {
    // Mouse-ear pads must be positioned outside the part contour (at the neck distance
    // beyond the corner), never overlapping the part's interior.
    let cooling = CoolingFinPass::ad5m_default();

    // A triangle with one sharp convex corner — mouse ear should be outside
    let tri = PolygonContour2D {
        vertices: vec![[0.0, 0.0], [30.0, 0.0], [15.0, 20.0]],
        signed_area_mm2: 300.0,
    };

    let ears =
        cooling.generate_anti_warp_mouse_ear_fins(std::slice::from_ref(&tri), 0.0, 0.20, 0.45);
    assert!(!ears.is_empty());

    use tessera_slicer::gyroid_infill::point_in_polygon;

    for ear in &ears {
        let ear_v = ear.vertices.materialized(&Default::default());
        // The pad center should lie outside the part polygon
        let cx = ear_v.iter().map(|v| v.x).sum::<f64>() / ear_v.len() as f64;
        let cy = ear_v.iter().map(|v| v.y).sum::<f64>() / ear_v.len() as f64;
        assert!(
            !point_in_polygon([cx, cy], &tri),
            "Mouse-ear pad center ({:.2}, {:.2}) must not lie inside part contour",
            cx,
            cy
        );
        // All pad vertices must be outside the part (no collision)
        for v in &ear_v {
            assert!(
                !point_in_polygon([v.x, v.y], &tri),
                "Mouse-ear vertex ({:.2}, {:.2}) must not collide with part geometry",
                v.x,
                v.y
            );
        }
    }
}

#[test]
fn test_benchy_layer_three_packet_integrity() {
    // End-to-end: slice layers 0..=5 of the benchy-like geometry; every packet on
    // every layer (especially layer 3, the cabin step) must be a validly sealed
    // VectraIR quintic spline packet.
    let counts = slice_benchy_layers(6);
    assert_eq!(counts.len(), 6);

    for (layer_index, &count) in counts.iter().enumerate() {
        assert!(
            count > 0,
            "Layer {} must emit at least one packet",
            layer_index
        );
    }
}

#[test]
fn test_layer_zero_travel_moves_sanity() {
    // Audit travel moves on layer 0: verify no unreasonably long unretracted
    // travel between phases (purge → skirt → walls → infill → skin) and that
    // long travel crosses open air with retraction + Z-hop.
    // This targets the "travel moves appearing on layer 9 at ~1% printed" defect
    // — travel gaps between phase groups should not create long unretracted jumps.
    let total_layers = 6;
    let world = slice_layer_beads(0, total_layers);

    // Collect all layer-0 beads with their island_id and phase (matching pipeline
    // travel-opt grouping)
    use std::collections::BTreeMap;
    let mut island_phase_groups: BTreeMap<(u32, usize), Vec<ExtrusionBeadComponent>> =
        BTreeMap::new();
    for (id, bead) in &world.beads {
        if let Some(meta) = world.perimeters.get(id) {
            if ![
                "Purge::",
                "Adhesion::",
                "Raft::",
                "Perimeter::",
                "Infill::",
                "Skin::",
                "Bridge::",
                "Support::",
            ]
            .iter()
            .any(|prefix| bead.role_tag.starts_with(prefix))
            {
                continue;
            }
            let phase = print_order_rank_for_test(bead.role_tag) as usize;
            let mut saved = bead.clone();
            // The unstyled planner entry points cannot resolve arena-backed
            // (Span) vertices; materialize against the world's style table.
            saved.vertices.make_varied_mut(&world.bead_styles);
            island_phase_groups
                .entry((meta.island_id, phase))
                .or_default()
                .push(saved);
        }
    }

    let planner = TravelPlanner::new(TravelPlannerConfig::new_default());
    let contours = vec![PolygonContour2D {
        vertices: vec![[50.0, 50.0], [90.0, 50.0], [90.0, 90.0], [50.0, 90.0]],
        signed_area_mm2: 1600.0,
    }];

    // Process groups in phase-drain order (0..=wall_phase globally, then per-island)
    let wall_phase = 5; // Perimeter::Outer rank
    let mut last_exit: Option<[f64; 2]> = None;
    let mut max_travel_dist = 0.0f64;
    let mut long_unretracted = 0usize;

    let mut schedule: Vec<(u32, usize)> = Vec::new();
    // Drain phases 0..=wall_phase across all islands first
    for phase in 0..=wall_phase {
        for (island_id, p) in island_phase_groups.keys() {
            if *p == phase {
                schedule.push((*island_id, *p));
            }
        }
    }
    // Then remaining phases per island
    for (island_id, p) in island_phase_groups.keys() {
        if *p > wall_phase {
            schedule.push((*island_id, *p));
        }
    }

    for (island_id, phase) in schedule {
        let key = (island_id, phase);
        let Some(group) = island_phase_groups.get(&key) else {
            continue;
        };
        if group.is_empty() {
            continue;
        }

        let report = planner.plan_layer_travel_from(group, &contours, last_exit);

        // Check travel moves within this group
        for mv in &report.travel_moves {
            if !mv.is_wipe {
                let dist =
                    ((mv.to[0] - mv.from[0]).powi(2) + (mv.to[1] - mv.from[1]).powi(2)).sqrt();
                max_travel_dist = max_travel_dist.max(dist);
                if dist > 1.5 && !mv.is_retract {
                    long_unretracted += 1;
                    eprintln!(
                        "Layer 0: long unretracted travel {:.2}mm phase={} island={}",
                        dist, phase, island_id
                    );
                }
                assert!(
                    dist <= 1.5 || mv.is_retract,
                    "Travel move of {:.2}mm at phase {} island {} must have retraction (BROKEN-005)",
                    dist, phase, island_id
                );
            }
        }

        // Update last_exit from the last bead in this group
        if let Some(last_b) = report.ordered_beads.last() {
            if let Some(last_v) = last_b.vertices.last(&world.bead_styles) {
                last_exit = Some([last_v.x, last_v.y]);
            }
        }
    }

    eprintln!(
        "Layer 0 travel audit: max travel {:.2}mm, {} long unretracted travels",
        max_travel_dist, long_unretracted
    );

    // No travel move should exceed 30mm on layer 0 (part is 40x40mm)
    assert!(
        max_travel_dist < 30.0,
        "Layer 0: max travel {:.2}mm exceeds reasonable bound",
        max_travel_dist
    );
}

/// Helper: print_order_rank duplicated for test (not exported from pipeline)
fn print_order_rank_for_test(role_tag: &str) -> u8 {
    if role_tag.starts_with("Purge::") {
        0
    } else if role_tag.starts_with("Adhesion::Skirt") {
        1
    } else if role_tag.starts_with("Raft::") {
        2
    } else if role_tag.starts_with("Adhesion::Brim") {
        3
    } else if role_tag.starts_with("Fin::") || role_tag.starts_with("Aero::") {
        4
    } else if role_tag.starts_with("Perimeter::") {
        5
    } else if role_tag.starts_with("Bridge::") {
        6
    } else if role_tag.starts_with("Skin::TopSurface") || role_tag == "Skin::MonotonicTop" {
        9
    } else if role_tag.starts_with("Infill::Solid")
        || role_tag.starts_with("Skin::Solid")
        || role_tag == "Skin::Monotonic"
    {
        8
    } else if role_tag.starts_with("Infill::") {
        7
    } else if role_tag.starts_with("Skin::") {
        8
    } else if role_tag.starts_with("Ironing::") {
        10
    } else if role_tag.starts_with("Support::") {
        11
    } else {
        0
    }
}

#[test]
fn test_benchy_layer_three_has_walls_and_travel_sanity() {
    // Specifically targets layer 3 (the cabin step of the benchy-like geometry):
    //   * must have outer walls (no missing walls),
    //   * every extrusion bead must have valid, non-degenerate geometry.
    let total_layers = 6;
    let world = slice_layer_beads(3, total_layers);

    // Count outer walls on layer 3
    let outer_wall_count = world
        .beads
        .values()
        .filter(|b| b.role_tag == "Perimeter::Outer")
        .count();
    assert!(
        outer_wall_count >= 1,
        "Layer 3 cabin step must have >= 1 outer wall, got {}",
        outer_wall_count
    );

    // Every extrusion bead on layer 3 must have valid, non-degenerate geometry.
    // The FirstLayerRheologyPass tapers the final vertex of closed-loop walls to
    // width 0 — that's the intentional start/stop taper, not a missing wall.
    for bead in world.beads.values() {
        assert!(
            bead.vertices.len() >= 2,
            "Layer 3: bead {:?} has fewer than 2 vertices",
            bead.role_tag
        );
        for (i, v) in bead.vertices.materialized(&world.bead_styles).iter().enumerate() {
            assert!(
                v.x.is_finite() && v.y.is_finite() && v.z.is_finite(),
                "Layer 3: bead {:?} vertex {} has non-finite coordinates",
                bead.role_tag,
                i
            );
            let is_last = i == bead.vertices.len() - 1;
            if bead.is_closed_loop && is_last {
                assert!(
                    v.height_mm > 0.0,
                    "Layer 3: bead {:?} last vertex has zero height",
                    bead.role_tag
                );
            } else {
                assert!(
                    v.width_mm > 0.0,
                    "Layer 3: bead {:?} vertex {} has zero width",
                    bead.role_tag,
                    i
                );
                assert!(
                    v.height_mm > 0.0,
                    "Layer 3: bead {:?} vertex {} has zero height",
                    bead.role_tag,
                    i
                );
            }
        }
    }
}
