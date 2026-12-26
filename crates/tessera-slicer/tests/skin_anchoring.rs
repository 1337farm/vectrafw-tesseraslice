//! Tests for anchored full-length solid skin runs across role boundaries (CLAIM-240 WP-B).
//!
//! Enforces:
//! 1. Contiguous solid intervals (TopSurface / SolidTop / SolidBottom) on each
//!    scanline merge into ONE continuous bead.
//! 2. Anchored-span Invariant (Invariant L6): any sub-interval unsupported by
//!    layer i-1 parity must lie strictly inside the run; both endpoints must
//!    land in supported material or on the infill boundary next to the innermost wall.
//!    Never pull an end back into air (veto-safe hole margin pull-back).
//!    Floating stubs (< 1.0 mm) ending in air must be dropped.
//! 3. unsupported_run_violations helper passes with 0 violations.

use std::fs;
use std::path::Path;
use tessera_slicer::infill_anchoring::{
    unsupported_run_violations, ContourParityClassifier, LayerParityClassifier,
};
use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon, PolygonContour2D,
};
use tessera_slicer::solid_layers::{SolidLayersConfig, SolidLayersPass};
use vectra_core::math::sqrt_f64;

fn make_rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PolygonContour2D {
    PolygonContour2D {
        vertices: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
        signed_area_mm2: (x1 - x0) * (y1 - y0),
    }
}

/// (a) Synthetic 30x30 slab with a 20x20 hole below and SolidTop patch above
/// -> single continuous beads across each scanline, 0 violations.
#[test]
fn test_synthetic_slab_with_hole_below_merges_across_role_boundaries() {
    // Current layer (layer 1): 30x30 slab [10, 40] x [10, 40]
    let current_poly = make_rect(10.0, 10.0, 40.0, 40.0);

    // Layer below (layer 0): 30x30 outer with 20x20 hole [15, 35] x [15, 35]
    let outer_below = make_rect(10.0, 10.0, 40.0, 40.0);
    let hole_below = make_rect(15.0, 15.0, 35.0, 35.0);
    let below = vec![vec![outer_below, hole_below]];

    // Layer above (layer 2): 10x10 roof patch [20, 30] x [20, 30]
    // Outside the patch, above is air, requiring SolidTop.
    // Over the hole, below is air, requiring SolidBottom.
    let patch_above = make_rect(20.0, 20.0, 30.0, 30.0);
    let above = vec![vec![patch_above]];

    let pass = SolidLayersPass::new(SolidLayersConfig::new(2, 2));
    let classifier = pass.build_classifier(&above, &below, 1);

    let beads = pass.generate_classified_infill_multilayer_with_holes(
        &classifier,
        &current_poly,
        &[],
        0.40,
        1,
        0.20,
        0.42,
    );

    assert!(!beads.is_empty(), "must generate skin beads");

    // Parity classifier from layer 0 contours
    let parity = ContourParityClassifier::new(&below[0]);

    // Invariant L6: 0 unsupported run violations
    let violations = unsupported_run_violations(&beads, &parity);
    assert_eq!(
        violations, 0,
        "synthetic slab must have 0 unsupported run violations, got {violations}"
    );

    // Verify that scanlines crossing the hole are single continuous beads
    // Hole is [15, 35] in x and y. Scanlines at 45 deg crossing center (x+y ~ 50)
    // span across the hole. None of these scanlines should be split into multiple beads.
    for bead in &beads {
        assert_eq!(
            bead.vertices.len(),
            2,
            "skin beads on a convex contour must be single continuous lines"
        );
        let vertices = bead.vertices.materialized(&Default::default());
        let (p0, p1) = (&vertices[0], &vertices[1]);
        let len = sqrt_f64((p1.x - p0.x) * (p1.x - p0.x) + (p1.y - p0.y) * (p1.y - p0.y));

        // If the bead crosses the void [15, 35], both ends must be outside the hole [15, 35]
        let mid = [0.5 * (p0.x + p1.x), 0.5 * (p0.y + p1.y)];
        if mid[0] > 15.0 && mid[0] < 35.0 && mid[1] > 15.0 && mid[1] < 35.0 {
            // It crosses over the void. Verify endpoints are supported or on infill boundary
            assert!(
                parity.is_supported([p0.x, p0.y])
                    || (p0.x <= 10.01 || p0.x >= 39.99 || p0.y <= 10.01 || p0.y >= 39.99),
                "start point {p0:?} must land in supported material or wall boundary"
            );
            assert!(
                parity.is_supported([p1.x, p1.y])
                    || (p1.x <= 10.01 || p1.x >= 39.99 || p1.y <= 10.01 || p1.y >= 39.99),
                "end point {p1:?} must land in supported material or wall boundary"
            );
            assert!(
                len > 1.0,
                "bead crossing void must be a full-length run, not a stub (len={len:.2})"
            );
        }
    }
}

/// (b) Skin end next to hole over air is not retracted into air.
#[test]
fn test_skin_end_next_to_hole_not_retracted_into_air() {
    // Current layer 1 has an island with a hole
    let current_outer = make_rect(10.0, 10.0, 40.0, 40.0);
    let current_hole = make_rect(20.0, 20.0, 30.0, 30.0);

    // Layer 0 below has solid only where layer 1 is solid (aligned hole)
    let below_outer = make_rect(10.0, 10.0, 40.0, 40.0);
    let below_hole = make_rect(20.0, 20.0, 30.0, 30.0);
    let below = vec![vec![below_outer, below_hole.clone()]];
    let above: Vec<Vec<PolygonContour2D>> = vec![vec![]];

    let pass = SolidLayersPass::new(SolidLayersConfig::new(1, 1));
    let classifier = pass.build_classifier(&above, &below, 1);

    let beads = pass.generate_classified_infill_multilayer_with_holes(
        &classifier,
        &current_outer,
        &[current_hole],
        0.40,
        1,
        0.20,
        0.42,
    );

    let parity = ContourParityClassifier::new(&below[0]);
    let violations = unsupported_run_violations(&beads, &parity);
    assert_eq!(
        violations, 0,
        "skin lines abutting hole must not retract into air, got {violations} violations"
    );

    for bead in &beads {
        let vertices = bead.vertices.materialized(&Default::default());
        for v in &vertices {
            // No vertex should land inside the void [20.05, 29.95]
            let in_void = v.x > 20.05 && v.x < 29.95 && v.y > 20.05 && v.y < 29.95;
            assert!(
                !in_void,
                "vertex at ({:.2}, {:.2}) must not land inside void",
                v.x, v.y
            );
        }
    }
}

/// (c) Supported region keeps existing bead count/coverage within tolerance.
#[test]
fn test_supported_region_bead_count_within_tolerance() {
    let slab = make_rect(10.0, 10.0, 30.0, 30.0);
    let below = vec![vec![slab.clone()]];
    let above: Vec<Vec<PolygonContour2D>> = vec![vec![]];

    let pass = SolidLayersPass::new(SolidLayersConfig::new(1, 1));
    let classifier = pass.build_classifier(&above, &below, 1);

    let beads = pass.generate_classified_infill_multilayer_with_holes(
        &classifier,
        &slab,
        &[],
        0.40,
        1,
        0.20,
        0.42,
    );

    // 20x20 mm slab with 0.42 mm spacing at 45 deg
    // Diagonal span is ~28.28 mm, so expected count ~ 28.28 / 0.42 ~ 65-68 beads
    let count = beads.len();
    assert!(
        count >= 60 && count <= 75,
        "fully supported region bead count {count} must be within tolerance [60, 75]"
    );

    let parity = ContourParityClassifier::new(&below[0]);
    let violations = unsupported_run_violations(&beads, &parity);
    assert_eq!(violations, 0);
}

/// (d) Benchy fixture layer 160: 0 beads with an endpoint over air (parity vs L159 contours),
///     0 stubs < 1.0 mm ending in air.
#[test]
fn test_benchy_layer160_anchored_solid_skin_runs() {
    let repo_root = std::env::var("CARGO_MANIFEST_DIR")
        .unwrap_or_else(|_| "/home/fff/vectrafw-tesseraslice/crates/tessera-slicer".to_string());
    let stl_path = Path::new(&repo_root).join("../../tests/fixtures/3d_benchy.stl");
    assert!(
        stl_path.exists(),
        "3d_benchy.stl fixture missing at {stl_path:?}"
    );
    let stl_bytes = fs::read(&stl_path).expect("read benchy fixture");

    let intent = "supportless, fast prototype, structural";
    let gbnf = vectra_cli::SlmGbnfCompiler::compile_natural_language_to_json(intent);
    let (_iv, profile) = vectra_cli::TwoStageIntentSolver::solve(&gbnf).expect("solve");

    // 1. Mesh slice L159 to get exact L159 contours
    let (mut triangles, _) = vectra_cli::ingest_and_autocenter_mesh(&stl_bytes).expect("ingest");
    triangles.sort_unstable_by_key(|t| t.z_min_um());

    let h = profile.layer_height_mm as f64;
    let mut horizon = ActiveSweepPlaneHorizon::new();

    let mut l159_contours = Vec::new();
    for l in 0..=160 {
        let z = (l as f64 + 1.0) * h;
        let segments = horizon.advance_and_slice(&triangles, z);
        let contours = stitch_segments_topological_fixed_point(&segments);
        if l == 159 {
            l159_contours = contours;
        }
    }
    assert!(!l159_contours.is_empty(), "L159 must have contours");

    // 2. Slice full job to get L160 emitted beads
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let report =
        vectra_cli::run_stl_to_vectra_ir_slice_job_streaming(&stl_bytes, intent, None::<fn(&str)>)
            .expect("slice benchy");

    let l160_data = report
        .layer_beads
        .iter()
        .find(|lb| lb.layer_index == 160)
        .expect("layer 160 must exist in slice report");

    let parity = ContourParityClassifier::new(&l159_contours);

    // 3. Verify Invariant L6 on Layer 160 toolpaths
    let violations = unsupported_run_violations(&l160_data.beads, &parity);
    assert_eq!(
        violations, 0,
        "L160 must have 0 unsupported run violations against L159 parity, got {violations}"
    );

    // 4. Verify 0 skin stubs < 1.0 mm ending in air
    let mut short_air_stubs = 0usize;
    for bead in &l160_data.beads {
        if !bead.role_tag.starts_with("Skin::") || bead.is_closed_loop || bead.vertices.len() < 2 {
            continue;
        }
        let vertices = bead.vertices.materialized(&Default::default());
        let (p0, p1) = (&vertices[0], &vertices[vertices.len() - 1]);
        let len = sqrt_f64((p1.x - p0.x) * (p1.x - p0.x) + (p1.y - p0.y) * (p1.y - p0.y));
        if len < 1.0 {
            let start_air = !parity.is_supported([p0.x, p0.y]);
            let end_air = !parity.is_supported([p1.x, p1.y]);
            if start_air || end_air {
                short_air_stubs += 1;
            }
        }
    }
    assert_eq!(
        short_air_stubs, 0,
        "L160 must have 0 stubs < 1.0 mm ending in air, got {short_air_stubs}"
    );
}

/// (e) Layer 0 solid skin anchoring: every solid bottom skin line must connect
///     end-to-end to an inner wall, outer wall, or hole perimeter wall.
///     No solid skin line may stop in mid-air leaving filament hanging.
#[test]
fn test_benchy_layer0_solid_skin_connects_to_walls() {
    let repo_root = std::env::var("CARGO_MANIFEST_DIR")
        .unwrap_or_else(|_| "/home/fff/vectrafw-tesseraslice/crates/tessera-slicer".to_string());
    let stl_path = Path::new(&repo_root).join("../../tests/fixtures/3d_benchy.stl");
    let stl_bytes = fs::read(&stl_path).expect("read benchy fixture");

    let intent = "supportless, fast prototype, structural";
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let report =
        vectra_cli::run_stl_to_vectra_ir_slice_job_streaming(&stl_bytes, intent, None::<fn(&str)>)
            .expect("slice benchy");

    let l0_data = report
        .layer_beads
        .iter()
        .find(|lb| lb.layer_index == 0)
        .expect("layer 0 must exist in slice report");

    // Collect all perimeter segments on layer 0
    let mut wall_segments = Vec::new();
    for bead in &l0_data.beads {
        if bead.role_tag.starts_with("Perimeter::") && bead.vertices.len() >= 2 {
            let n = bead.vertices.len();
            let seg_count = if bead.is_closed_loop { n } else { n - 1 };
            let vertices = bead.vertices.materialized(&Default::default());
            for i in 0..seg_count {
                let p0 = [vertices[i].x, vertices[i].y];
                let p1 = [
                    vertices[if i + 1 == n { 0 } else { i + 1 }].x,
                    vertices[if i + 1 == n { 0 } else { i + 1 }].y,
                ];
                wall_segments.push((p0, p1, bead.role_tag));
            }
        }
    }
    assert!(!wall_segments.is_empty(), "layer 0 must have wall segments");

    let dist_to_segment = |p: [f64; 2], s0: [f64; 2], s1: [f64; 2]| -> f64 {
        let dx = s1[0] - s0[0];
        let dy = s1[1] - s0[1];
        let len_sq = dx * dx + dy * dy;
        if len_sq < 1e-9 {
            return sqrt_f64((p[0] - s0[0]) * (p[0] - s0[0]) + (p[1] - s0[1]) * (p[1] - s0[1]));
        }
        let t = (((p[0] - s0[0]) * dx + (p[1] - s0[1]) * dy) / len_sq).clamp(0.0, 1.0);
        let proj = [s0[0] + t * dx, s0[1] + t * dy];
        sqrt_f64((p[0] - proj[0]) * (p[0] - proj[0]) + (p[1] - proj[1]) * (p[1] - proj[1]))
    };

    let mut unconnected_ends = 0usize;
    let mut solid_skin_count = 0usize;
    let mut max_dist = 0.0f64;
    // Allow clearance up to 0.42 mm (within one 0.42 mm wall bead extrusion width)
    let max_allowed_wall_dist = 0.42;

    for bead in &l0_data.beads {
        if bead.role_tag != "Skin::SolidBottom" || bead.is_closed_loop || bead.vertices.len() < 2 {
            continue;
        }
        solid_skin_count += 1;
        let vertices = bead.vertices.materialized(&Default::default());
        let p_start = [vertices[0].x, vertices[0].y];
        let p_end = [
            vertices[vertices.len() - 1].x,
            vertices[vertices.len() - 1].y,
        ];

        let min_d_start = wall_segments
            .iter()
            .map(|&(s0, s1, _)| dist_to_segment(p_start, s0, s1))
            .fold(f64::MAX, f64::min);
        let min_d_end = wall_segments
            .iter()
            .map(|&(s0, s1, _)| dist_to_segment(p_end, s0, s1))
            .fold(f64::MAX, f64::min);

        if min_d_start > max_dist {
            max_dist = min_d_start;
        }
        if min_d_end > max_dist {
            max_dist = min_d_end;
        }

        if min_d_start > max_allowed_wall_dist {
            unconnected_ends += 1;
            eprintln!(
                "Solid bottom start at ({:.2},{:.2}) is {:.3} mm away from any wall!",
                p_start[0], p_start[1], min_d_start
            );
        }
        if min_d_end > max_allowed_wall_dist {
            unconnected_ends += 1;
            eprintln!(
                "Solid bottom end at ({:.2},{:.2}) is {:.3} mm away from any wall!",
                p_end[0], p_end[1], min_d_end
            );
        }
    }
    eprintln!(
        "Layer 0 solid skin count: {}, max dist to wall: {:.3} mm, unconnected ends: {}",
        solid_skin_count, max_dist, unconnected_ends
    );
    assert_eq!(
        unconnected_ends, 0,
        "Every solid bottom skin line must connect to a wall! Found {unconnected_ends} unconnected ends."
    );
}
