//! Integration tests for CLAIM-239 WP-A:
//! Parity-correct bridging, roof floor thickness, and thermal bridge order.

use std::fs;
use tessera_slicer::bridging::{BridgeConfig, BridgeSpanSegment, BridgingPass};
use tessera_slicer::ecs_world::ExtrusionBeadComponent;
use tessera_slicer::infill_patterns::InfillPatternKind;
use tessera_slicer::intent_solver::IntentVector;
use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon, PolygonContour2D,
};
use tessera_slicer::pipeline::{LayerInfillSpec, TesseraStreamingPipeline};

fn make_rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PolygonContour2D {
    PolygonContour2D {
        vertices: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
        signed_area_mm2: (x1 - x0) * (y1 - y0),
    }
}

/// Case (a): Synthetic 40x40 outer square with 30x30 hole on layer i.
/// Previous layer has an open C wall. Hole interior must receive 0 bridge vertices.
#[test]
fn test_case_a_synthetic_hole_no_bridge_in_hole_interior() {
    // Current layer has outer square 40x40 and hole 30x30 (from 5,5 to 35,35)
    let outer = make_rect(0.0, 0.0, 40.0, 40.0);
    let hole = make_rect(5.0, 5.0, 35.0, 35.0);

    // Previous layer: open C wall (three sides: bottom, right, left, open at top)
    let c_wall = PolygonContour2D {
        vertices: vec![
            [0.0, 0.0],
            [40.0, 0.0],
            [40.0, 40.0],
            [35.0, 40.0],
            [35.0, 5.0],
            [5.0, 5.0],
            [5.0, 40.0],
            [0.0, 40.0],
        ],
        signed_area_mm2: 40.0 * 40.0 - 30.0 * 35.0,
    };

    let pass = BridgingPass::new(BridgeConfig::new_default());
    let beads = pass.generate_bridge_lines_with_holes(&outer, &[hole], &[c_wall], 1.0, 0.2, 0.42);

    // Any bridge bead emitted must NOT have vertices inside the hole interior (5.0..35.0 x 5.0..35.0)
    for bead in &beads {
        let vertices = bead.vertices.materialized(&Default::default());
        for v in &vertices {
            let in_hole = v.x > 5.05 && v.x < 34.95 && v.y > 5.05 && v.y < 34.95;
            assert!(
                !in_hole,
                "Bridge vertex ({:.2}, {:.2}) must not lie inside hole interior!",
                v.x, v.y
            );
        }
    }
}

/// Case (b): Synthetic slab over cavity -> first slab layer has Bridge lines
/// spanning the cavity with endpoints anchored in supported solid.
#[test]
fn test_case_b_synthetic_slab_over_cavity_bridged_and_anchored() {
    // Two support pillars on layer i-1: [0, 0]..[10, 40] and [30, 0]..[40, 40]
    // Void gap is X in 10.0..30.0 (20 mm wide)
    let pillar1 = make_rect(0.0, 0.0, 10.0, 40.0);
    let pillar2 = make_rect(30.0, 0.0, 40.0, 40.0);

    // Continuous slab on layer i
    let slab = make_rect(0.0, 0.0, 40.0, 40.0);

    let pass = BridgingPass::new(BridgeConfig::new_default());
    let beads =
        pass.generate_bridge_lines_with_holes(&slab, &[], &[pillar1, pillar2], 1.0, 0.2, 0.42);

    assert!(
        !beads.is_empty(),
        "Must emit bridge lines over the 20 mm gap"
    );
    for bead in &beads {
        assert_eq!(bead.role_tag, "Bridge::Line");
        assert_eq!(bead.vertices.len(), 2);
        let vertices = bead.vertices.materialized(&Default::default());
        let x0 = vertices[0].x;
        let x1 = vertices[1].x;
        let (min_x, max_x) = if x0 < x1 { (x0, x1) } else { (x1, x0) };

        // One endpoint anchored in pillar 1 (X <= 10.0)
        assert!(
            min_x <= 10.0,
            "Start must anchor in pillar 1, got min_x={min_x}"
        );
        // End anchored in pillar 2 (X >= 30.0)
        assert!(
            max_x >= 30.0,
            "End must anchor in pillar 2, got max_x={max_x}"
        );
        // Neither anchor extends outside the slab [0.0, 40.0]
        assert!(
            min_x >= 0.0,
            "Start must not extend past slab edge (min_x={min_x})"
        );
        assert!(
            max_x <= 40.0,
            "End must not extend past slab edge (max_x={max_x})"
        );
    }
}

/// Case (c): Thermal order test on 9 lines -> verify exact index order
/// (G1 shortest->longest, G2, G3) and that emitted packet order matches.
#[test]
fn test_case_c_thermal_order_9_lines_and_packet_order() {
    let make_span = |c: f64, s0: f64, s1: f64| -> BridgeSpanSegment {
        BridgeSpanSegment {
            p0: [c, s0],
            p1: [c, s1],
            s0,
            s1,
            chord_s0: s0 - 1.0,
            chord_s1: s1 + 1.0,
            c,
            ux: 0.0,
            uy: 1.0,
            nx: 1.0,
            ny: 0.0,
        }
    };

    // Construct 9 spans at c = 0..8 with non-monotonic lengths within each third
    let mut spans = Vec::new();
    // G1 (lines 0..3): lengths 12, 4, 8
    spans.push(make_span(0.0, 0.0, 12.0));
    spans.push(make_span(1.0, 0.0, 4.0));
    spans.push(make_span(2.0, 0.0, 8.0));
    // G3 (lines 3..6): lengths 15, 6, 10
    spans.push(make_span(3.0, 0.0, 15.0));
    spans.push(make_span(4.0, 0.0, 6.0));
    spans.push(make_span(5.0, 0.0, 10.0));
    // G2 (lines 6..9): lengths 14, 5, 9
    spans.push(make_span(6.0, 0.0, 14.0));
    spans.push(make_span(7.0, 0.0, 5.0));
    spans.push(make_span(8.0, 0.0, 9.0));

    let ordered = BridgingPass::order_spans_thermally(spans);
    assert_eq!(ordered.len(), 9);

    // Expected order:
    // G1: c=1 (len 4), c=2 (len 8), c=0 (len 12)
    // G2: c=7 (len 5), c=8 (len 9), c=6 (len 14)
    // G3: c=4 (len 6), c=5 (len 10), c=3 (len 15)
    let ordered_c: Vec<f64> = ordered.iter().map(|s| s.c).collect();
    assert_eq!(ordered_c, vec![1.0, 2.0, 0.0, 7.0, 8.0, 6.0, 4.0, 5.0, 3.0]);

    // Verify lengths are strictly non-decreasing within each third
    let len_of = |s: &BridgeSpanSegment| (s.s1 - s.s0).abs();
    // G1
    assert!(len_of(&ordered[0]) <= len_of(&ordered[1]));
    assert!(len_of(&ordered[1]) <= len_of(&ordered[2]));
    // G2
    assert!(len_of(&ordered[3]) <= len_of(&ordered[4]));
    assert!(len_of(&ordered[4]) <= len_of(&ordered[5]));
    // G3
    assert!(len_of(&ordered[6]) <= len_of(&ordered[7]));
    assert!(len_of(&ordered[7]) <= len_of(&ordered[8]));

    // Now test through pipeline with enable_travel_opt: true
    let mut pipe = TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.4, 0.5, 0.5), 215.0);
    pipe.profile.enable_travel_opt = true;
    pipe.profile.enable_bridging = true;

    // Convert ordered spans into beads and verify travel planner preserves order
    let beads: Vec<ExtrusionBeadComponent> = ordered
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let reversed = i % 2 == 1;
            let (y0, y1) = if reversed { (s.s1, s.s0) } else { (s.s0, s.s1) };
            ExtrusionBeadComponent {
                vertices: vec![
                    tessera_slicer::ecs_world::BeadVertex {
                        x: s.c,
                        y: y0,
                        z: 1.0,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    },
                    tessera_slicer::ecs_world::BeadVertex {
                        x: s.c,
                        y: y1,
                        z: 1.0,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    },
                ].into(),
                is_closed_loop: false,
                role_tag: "Bridge::Line",
            }
        })
        .collect();

    let planner = tessera_slicer::travel_planner::TravelPlanner::new(
        tessera_slicer::travel_planner::TravelPlannerConfig::new_default(),
    );
    let report = planner.plan_layer_travel_from(&beads, &[], None);
    let planned_c: Vec<f64> = report
        .ordered_beads
        .iter()
        .map(|b| b.vertices.materialized(&Default::default())[0].x)
        .collect();
    assert_eq!(
        planned_c,
        vec![1.0, 2.0, 0.0, 7.0, 8.0, 6.0, 4.0, 5.0, 3.0],
        "Travel planner must preserve thermal bridge schedule"
    );
}

/// Case (d): Benchy fixture:
/// - L149 has no bridge vertex inside L150 cabin hole polygon;
/// - L160 has Bridge lines over cavity;
/// - L160..L162 all have solid skin over cavity;
/// - L165 has non-empty skin or infill.
#[test]
fn test_case_d_benchy_roof_bridging_and_floor_thickness() {
    let repo_root = std::env::var("CARGO_MANIFEST_DIR")
        .unwrap_or_else(|_| "/home/fff/vectrafw-tesseraslice/crates/tessera-slicer".to_string());
    let stl_path = format!("{}/../../tests/fixtures/3d_benchy.stl", repo_root);
    let stl_bytes = fs::read(&stl_path).expect("read benchy");

    let gbnf = vectra_cli::SlmGbnfCompiler::compile_natural_language_to_json(
        "supportless, fast prototype, structural",
    );
    let (_iv, profile) = vectra_cli::TwoStageIntentSolver::solve(&gbnf).expect("solve");

    let (mut triangles, _) = vectra_cli::ingest_and_autocenter_mesh(&stl_bytes).expect("ingest");
    triangles.sort_unstable_by_key(|t| t.z_min_um());

    let h = profile.layer_height_mm as f64;
    let mut horizon = ActiveSweepPlaneHorizon::new();

    let total_layers = 211;
    let mut all_contours: Vec<Vec<PolygonContour2D>> = Vec::new();
    for l in 0..total_layers {
        let z = (l as f64 + 1.0) * h;
        let segments = horizon.advance_and_slice(&triangles, z);
        let contours = stitch_segments_topological_fixed_point(&segments);
        all_contours.push(contours);
    }

    let mut pipe = TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.4, 0.5, 0.5), 215.0);
    pipe.profile = profile.clone();

    // Find the L150 cabin hole polygon
    let l150_contours = &all_contours[150];
    let (l150_depths, _, _) = tessera_slicer::pipeline::classify_contour_nesting(l150_contours);
    let cabin_hole = l150_contours
        .iter()
        .enumerate()
        .find(|(idx, c)| l150_depths[*idx] % 2 == 1 && c.signed_area_mm2.abs() > 50.0)
        .map(|(_, c)| c.clone())
        .expect("L150 must have a cabin hole polygon");

    let mut l149_beads = Vec::new();
    let mut l160_beads = Vec::new();
    let mut l161_beads = Vec::new();
    let mut l162_beads = Vec::new();
    let mut l165_beads = Vec::new();

    for l in 0..=166 {
        let contours = &all_contours[l as usize];

        // Set lookahead stacks
        let above_count = pipe.profile.solid_layers_top as usize;
        let below_count = pipe.profile.solid_layers_bottom as usize;

        pipe.next_contours_stack.clear();
        for k in 1..=above_count {
            if (l as usize + k) < all_contours.len() {
                pipe.next_contours_stack
                    .push(all_contours[l as usize + k].clone());
            }
        }
        pipe.next_contours = pipe.next_contours_stack.first().cloned();

        pipe.previous_contours_stack.clear();
        for k in 1..=below_count {
            if (l as usize) >= k {
                pipe.previous_contours_stack
                    .push(all_contours[l as usize - k].clone());
            }
        }
        pipe.previous_contours = pipe.previous_contours_stack.first().cloned();

        let _pkts = pipe.execute_full_layer_with_infill_and_supports(
            contours,
            &[],
            l,
            total_layers as u32,
            LayerInfillSpec {
                pattern: InfillPatternKind::Gyroid,
                density: pipe.profile.infill_density as f64,
                feedrate_mm_s: 200.0,
            },
        );

        match l {
            149 => l149_beads = pipe.last_ordered_layer_beads.clone(),
            160 => l160_beads = pipe.last_ordered_layer_beads.clone(),
            161 => l161_beads = pipe.last_ordered_layer_beads.clone(),
            162 => l162_beads = pipe.last_ordered_layer_beads.clone(),
            165 => l165_beads = pipe.last_ordered_layer_beads.clone(),
            _ => {}
        }
    }

    // Assertion 1: L149 has no bridge vertex inside L150 cabin hole polygon
    let l149_bridge_lines: Vec<_> = l149_beads
        .iter()
        .filter(|b| b.role_tag == "Bridge::Line")
        .collect();
    for bead in &l149_bridge_lines {
        let vertices = bead.vertices.materialized(&Default::default());
        for v in &vertices {
            let inside = tessera_slicer::gyroid_infill::point_in_polygon([v.x, v.y], &cabin_hole);
            assert!(
                !inside,
                "L149 bridge bead vertex ({:.2}, {:.2}) must not lie inside L150 cabin hole!",
                v.x, v.y
            );
        }
    }

    // Assertion 2: L160 has Bridge lines over cavity
    let l160_bridges = l160_beads
        .iter()
        .filter(|b| b.role_tag == "Bridge::Line")
        .count();
    assert!(
        l160_bridges >= 40,
        "L160 must have Bridge::Line over cabin cavity, got {l160_bridges}"
    );

    // Assertion 2b: All Bridge::Line beads must strictly precede any Infill or Skin beads (Theorem L8b)
    let last_bridge_idx = l160_beads
        .iter()
        .rposition(|b| b.role_tag == "Bridge::Line")
        .expect("must have Bridge::Line");
    let first_fill_or_skin_idx = l160_beads
        .iter()
        .position(|b| b.role_tag.starts_with("Skin::") || b.role_tag.starts_with("Infill::"))
        .expect("must have Skin or Infill");
    assert!(
        last_bridge_idx < first_fill_or_skin_idx,
        "All Bridge::Line beads (last at index {last_bridge_idx}) must precede all Infill/Skin beads (first at index {first_fill_or_skin_idx})! Zero interleaving."
    );

    // Assertion 2c: Bridge lines have slight nozzle lift (+0.05 mm) to prevent droop
    let expected_bridge_z = (160.0 + 1.0) * h + 0.05;
    for bead in l160_beads.iter().filter(|b| b.role_tag == "Bridge::Line") {
        let vertices = bead.vertices.materialized(&Default::default());
        for v in &vertices {
            assert!(
                (v.z - expected_bridge_z).abs() < 1e-4,
                "Bridge line vertex z={:.3} must have +0.05 mm nozzle lift (expected {:.3})",
                v.z,
                expected_bridge_z
            );
        }
    }

    // Assertion 3: L160..L162 all have solid skin over cavity
    let l160_solid = l160_beads
        .iter()
        .filter(|b| b.role_tag.starts_with("Skin::Solid"))
        .count();
    let l161_solid = l161_beads
        .iter()
        .filter(|b| b.role_tag.starts_with("Skin::Solid"))
        .count();
    let l162_solid = l162_beads
        .iter()
        .filter(|b| b.role_tag.starts_with("Skin::Solid"))
        .count();

    assert!(
        l160_solid >= 20,
        "L160 solid bottom skin count={l160_solid}"
    );
    assert!(
        l161_solid >= 20,
        "L161 solid bottom skin count={l161_solid}"
    );
    assert!(
        l162_solid >= 20,
        "L162 solid bottom skin count={l162_solid}"
    );

    // Assertion 4: L165 has non-empty skin or infill
    let l165_interior = l165_beads
        .iter()
        .filter(|b| b.role_tag.starts_with("Skin::") || b.role_tag.starts_with("Infill::"))
        .count();
    assert!(
        l165_interior >= 20,
        "L165 interior must not be empty! Got {l165_interior} interior beads"
    );
}
