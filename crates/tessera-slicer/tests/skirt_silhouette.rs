//! BROKEN-002 integration tests — skirt = outer silhouette of ALL layer-0
//! contours (union outer hull), per
//! `docs/audit/BROKEN-002_SILHOUETTE_DESIGN.md` (RECOMMENDED Option A:
//! bbox-chaining union hull) as implemented in `adhesion.rs::generate_skirt`
//! with the `polygon_clipper.rs` helpers `outermost_contours` +
//! `union_outer_hull_bbox_chain`.
//!
//! Invariants asserted here:
//! - two separated (nearby) boxes on the board get ONE skirt around both
//!   (bead count == `skirt_loops`, not `islands * skirt_loops`), and the
//!   innermost loop wraps the inter-island gap;
//! - a box with a hole gets NO skirt around the hole (bead count ==
//!   `skirt_loops`, and no loop inside the void), including the depth-2
//!   counter-island case when the raw contour set (hole + nested solid) is
//!   passed straight to `generate_skirt` without any caller pre-filter;
//! - no skirt segment midpoint lies inside ANY layer-0 contour (checked with
//!   `gyroid_infill::point_in_polygon`, as the rest of the repo does), and
//!   every midpoint keeps at least `skirt_distance_mm` clearance to every
//!   contour boundary (`polygon_clipper::min_dist_sq_to_polygon_boundary`).

use tessera_slicer::adhesion::{AdhesionConfig, AdhesionKind, AdhesionPass};
use tessera_slicer::ecs_world::ExtrusionBeadComponent;
use tessera_slicer::gyroid_infill::point_in_polygon;
use tessera_slicer::mesh_slicer::PolygonContour2D;
use tessera_slicer::polygon_clipper::{
    contour_bbox_mm, min_dist_sq_to_polygon_boundary, point_in_polygon_vertices,
};

const Z_MM: f64 = 0.23;
const LAYER_H_MM: f64 = 0.228;
const WIDTH_MM: f64 = 0.42;

/// CCW axis-aligned rectangle (positive signed area = solid outer contour).
fn ccw_rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PolygonContour2D {
    let vertices = vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    let signed_area_mm2 = PolygonContour2D::compute_signed_area(&vertices);
    assert!(signed_area_mm2 > 0.0);
    PolygonContour2D {
        vertices,
        signed_area_mm2,
    }
}

/// CW axis-aligned rectangle (negative signed area = hole / void contour).
fn cw_rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PolygonContour2D {
    let vertices = vec![[x0, y0], [x0, y1], [x1, y1], [x1, y0]];
    let signed_area_mm2 = PolygonContour2D::compute_signed_area(&vertices);
    assert!(signed_area_mm2 < 0.0);
    PolygonContour2D {
        vertices,
        signed_area_mm2,
    }
}

fn skirt_pass(skirt_loops: usize, skirt_distance_mm: f64) -> AdhesionPass {
    let cfg = AdhesionConfig {
        kind: AdhesionKind::Skirt,
        skirt_loops,
        skirt_distance_mm,
        ..AdhesionConfig::new_default()
    };
    AdhesionPass::new(cfg)
}

/// Every segment midpoint of every skirt bead (closing edge included) must lie
/// outside ALL layer-0 `contours` and keep >= `clearance_mm` to every contour
/// boundary. Uses `point_in_polygon` from `gyroid_infill` exactly like
/// `infill_patterns.rs` / `gyroid_infill.rs` do.
fn assert_no_skirt_midpoint_inside_contours(
    beads: &[ExtrusionBeadComponent],
    contours: &[PolygonContour2D],
    clearance_mm: f64,
) {
    assert!(!beads.is_empty(), "fixture must produce skirt beads");
    let limit_sq = clearance_mm * clearance_mm;
    for bead in beads {
        assert_eq!(bead.role_tag, "Adhesion::Skirt");
        assert!(bead.is_closed_loop);
        let n = bead.vertices.len();
        assert!(n >= 4, "closed loop needs >= 3 distinct vertices");
        let vertices = bead.vertices.materialized(&Default::default());
        for i in 0..n - 1 {
            let a = vertices[i];
            let b = vertices[i + 1];
            let mid = [0.5 * (a.x + b.x), 0.5 * (a.y + b.y)];
            for c in contours {
                assert!(
                    !point_in_polygon(mid, c),
                    "skirt segment midpoint {mid:?} lies inside layer-0 contour (area {})",
                    c.signed_area_mm2
                );
                assert!(
                    !point_in_polygon_vertices(mid[0], mid[1], &c.vertices),
                    "skirt segment midpoint {mid:?} inside contour via point_in_polygon_vertices"
                );
                let d2 = min_dist_sq_to_polygon_boundary(mid[0], mid[1], &c.vertices);
                assert!(
                    d2 >= limit_sq - 1e-9,
                    "skirt midpoint {mid:?} only {:.4} mm from contour boundary (need >= {clearance_mm})",
                    d2.sqrt(),
                );
            }
        }
    }
}

/// Bbox over all vertices of a bead, as `[min_x, min_y, max_x, max_y]`.
fn bead_bbox(bead: &ExtrusionBeadComponent) -> [f64; 4] {
    contour_bbox_mm(&PolygonContour2D {
        vertices: bead.vertices.materialized(&Default::default()).iter().map(|v| [v.x, v.y]).collect(),
        signed_area_mm2: 0.0,
    })
    .unwrap()
}

#[test]
fn two_separated_boxes_get_single_skirt_around_both() {
    // Two 10x10 boxes with a 2 mm gap: their innermost skirt footprints
    // (offset D + 0.5*W = 1.0 + 0.21 = 1.21 mm each) overlap, so the
    // bbox-chain (tightness W) must merge them into ONE hull loop.
    let box_a = ccw_rect(0.0, 0.0, 10.0, 10.0);
    let box_b = ccw_rect(12.0, 0.0, 22.0, 10.0);
    let contours = vec![box_a.clone(), box_b.clone()];

    let pass = skirt_pass(2, 1.0);
    let beads = pass.generate_skirt(&contours, Z_MM, LAYER_H_MM, WIDTH_MM);

    // Single skirt around BOTH boxes: exactly skirt_loops beads, not
    // 2 islands x skirt_loops.
    assert_eq!(
        beads.len(),
        2,
        "two chained boxes must share one skirt ({} loops), got {} beads",
        2,
        beads.len()
    );

    // The merged hull must enclose both boxes (plus the gap): every bead bbox
    // spans past both boxes, and the innermost loop wraps the inter-box gap
    // point (11, 5) — a per-island skirt could never contain it.
    for bead in &beads {
        let bb = bead_bbox(bead);
        assert!(
            bb[0] < 0.0 && bb[2] > 22.0,
            "skirt bbox {bb:?} misses a box"
        );
        assert!(
            bb[1] < 0.0 && bb[3] > 10.0,
            "skirt bbox {bb:?} misses a box"
        );
    }
    let innermost = &beads[0];
    let loop_pts: Vec<[f64; 2]> = innermost.vertices.materialized(&Default::default()).iter().map(|v| [v.x, v.y]).collect();
    assert!(
        point_in_polygon_vertices(11.0, 5.0, &loop_pts),
        "innermost skirt loop must wrap the gap between the two boxes"
    );
    // ... and both box centers must NOT be skirt-interior in a per-island way:
    // the gap point being inside proves a single enclosing silhouette.

    // No skirt segment midpoint inside any layer-0 contour, clearance >= D.
    assert_no_skirt_midpoint_inside_contours(&beads, &contours, 1.0);
}

#[test]
fn far_apart_boxes_keep_per_island_skirts() {
    // Design doc §4 default rule: islands whose footprints do NOT come within
    // one bead width W of each other keep their own per-island loops
    // (K x skirt_loops beads) — no regression for normal multi-part plates.
    let box_a = ccw_rect(0.0, 0.0, 10.0, 10.0);
    let box_b = ccw_rect(100.0, 0.0, 110.0, 10.0);
    let contours = vec![box_a, box_b];

    let pass = skirt_pass(2, 1.0);
    let beads = pass.generate_skirt(&contours, Z_MM, LAYER_H_MM, WIDTH_MM);

    assert_eq!(beads.len(), 4, "far-apart islands: 2 islands x 2 loops");
    assert_no_skirt_midpoint_inside_contours(&beads, &contours, 1.0);
}

#[test]
fn box_with_hole_gets_no_skirt_around_hole() {
    // 20x20 box with a 10x10 CW hole; plus a depth-2 counter island (positive
    // area, inside the void) passed in the SAME raw contour set to prove
    // `generate_skirt` itself filters nesting (no caller pre-filter here).
    let outer = ccw_rect(0.0, 0.0, 20.0, 20.0);
    let hole = cw_rect(5.0, 5.0, 15.0, 15.0);
    let counter = ccw_rect(8.0, 8.0, 12.0, 12.0);
    let contours = vec![outer.clone(), hole.clone(), counter];

    let pass = skirt_pass(2, 2.0);
    let beads = pass.generate_skirt(&contours, Z_MM, LAYER_H_MM, WIDTH_MM);

    // Exactly skirt_loops beads: the hole and the nested counter island get
    // none (a per-contour skirt would emit 3 contours x 2 loops = 6).
    assert_eq!(
        beads.len(),
        2,
        "hole + counter island must not receive skirt loops"
    );

    // Explicitly: no skirt segment midpoint inside the hole void.
    for bead in &beads {
        let n = bead.vertices.len();
        let vertices = bead.vertices.materialized(&Default::default());
        for i in 0..n - 1 {
            let a = vertices[i];
            let b = vertices[i + 1];
            let mid = [0.5 * (a.x + b.x), 0.5 * (a.y + b.y)];
            assert!(
                !point_in_polygon(mid, &hole),
                "skirt midpoint {mid:?} inside the hole void"
            );
        }
    }

    // Outer silhouette only, clearance >= skirt distance, outside every
    // layer-0 contour (outer AND hole).
    assert_no_skirt_midpoint_inside_contours(&beads, &contours, 2.0);

    // The skirt still wraps the whole part: the hole center (10,10) — inside
    // the outer contour but inside the void — must be enclosed by the
    // innermost skirt loop (it is outside every solid footprint, the skirt
    // goes around the OUTER hull, not around the hole).
    let loop_pts: Vec<[f64; 2]> = beads[0].vertices.materialized(&Default::default()).iter().map(|v| [v.x, v.y]).collect();
    assert!(point_in_polygon_vertices(10.0, 10.0, &loop_pts));
    // Sanity: the hole center is inside the outer contour (fixture check).
    assert!(point_in_polygon([10.0, 10.0], &outer));
}

#[test]
fn single_box_skirt_matches_legacy_loop_distances() {
    // Baseline non-regression: one solid box -> skirt_loops beads, innermost
    // loop at D + 0.5*W from the contour, each further loop one W out.
    let box_c = ccw_rect(100.0, 100.0, 120.0, 120.0);
    let contours = vec![box_c];
    let d = 4.0;
    let pass = skirt_pass(3, d);
    let beads = pass.generate_skirt(&contours, Z_MM, LAYER_H_MM, WIDTH_MM);
    assert_eq!(beads.len(), 3);

    // Innermost bead left edge should sit at x = 100 - (D + 0.5*W) = 95.79.
    let bb0 = bead_bbox(&beads[0]);
    assert!((bb0[0] - (100.0 - d - 0.5 * WIDTH_MM)).abs() < 1e-6);
    let bb2 = bead_bbox(&beads[2]);
    assert!((bb2[0] - (100.0 - d - 2.5 * WIDTH_MM)).abs() < 1e-6);

    assert_no_skirt_midpoint_inside_contours(&beads, &contours, d);
}
