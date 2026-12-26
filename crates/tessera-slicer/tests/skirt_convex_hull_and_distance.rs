//! Regression tests for Issue 2:
//! Skirt rubber-band convex hull, concave angle exclusion, and standoff distance.
//!
//! Invariants:
//! 1. The skirt must form a smooth rubber-band envelope around the model
//!    without tracing concave crevices (convex hull property: cross product >= 0).
//! 2. The skirt must maintain at least `skirt_distance_mm` (default 4.0 mm) clearance
//!    from all outer wall vertices on layer 0.
//! 3. The skirt must not attach to or intersect the outer wall, inner walls, or support trunks.

use tessera_slicer::adhesion::{AdhesionConfig, AdhesionKind, AdhesionPass};
use tessera_slicer::mesh_slicer::PolygonContour2D;
use tessera_slicer::polygon_clipper::min_dist_sq_to_polygon_boundary;

fn cross_2d(ox: f64, oy: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    (ax - ox) * (by - oy) - (ay - oy) * (bx - ox)
}

#[test]
fn skirt_smooth_rubber_band_ignores_concave_angles() {
    // U-shaped contour with a deep concave indentation:
    // Outer bounding box: [0, 0] to [100, 100]
    // The concave valley dips from y=100 down to y=20 between x=30 and x=70.
    let u_contour = PolygonContour2D {
        vertices: vec![
            [0.0, 0.0],
            [100.0, 0.0],
            [100.0, 100.0],
            [70.0, 100.0],
            [70.0, 20.0], // Deep concave corner
            [30.0, 20.0], // Deep concave corner
            [30.0, 100.0],
            [0.0, 100.0],
        ],
        signed_area_mm2: 10000.0 - (40.0 * 80.0), // 6800.0 mm^2
    };

    let cfg = AdhesionConfig {
        kind: AdhesionKind::Skirt,
        skirt_loops: 2,
        skirt_distance_mm: 4.0,
        ..AdhesionConfig::new_default()
    };
    let pass = AdhesionPass::new(cfg);
    let beads = pass.generate_skirt(&[u_contour.clone()], 0.20, 0.20, 0.42);

    assert_eq!(beads.len(), 2, "must generate exactly 2 skirt loops");

    for (loop_idx, bead) in beads.iter().enumerate() {
        assert!(bead.is_closed_loop);
        assert_eq!(bead.role_tag, "Adhesion::Skirt");
        let n = bead.vertices.len();
        assert!(
            n >= 4,
            "closed polygon needs at least 4 vertices (3 + closing)"
        );

        // Invariant 1: Smooth rubber band (strictly convex hull)
        // All adjacent edge turns must have non-negative 2D cross product.
        let vertices = bead.vertices.materialized(&Default::default());
        for i in 0..(n - 2) {
            let p0 = vertices[i];
            let p1 = vertices[i + 1];
            let p2 = vertices[i + 2];
            let cp = cross_2d(p0.x, p0.y, p1.x, p1.y, p2.x, p2.y);
            assert!(
                cp >= -1e-4,
                "skirt loop {} is concave at vertex {}: cross product = {}",
                loop_idx,
                i + 1,
                cp
            );
        }

        // Invariant 2: Does not enter the concave valley (y >= 20 in the slot x in [30, 70])
        let vertices = bead.vertices.materialized(&Default::default());
        for v in &vertices {
            if v.x > 32.0 && v.x < 68.0 {
                // In the valley region, the skirt must NOT dip down into the slot
                assert!(
                    v.y > 95.0 || v.y < -3.0,
                    "skirt loop {} dipped into the concave slot at ({:.2}, {:.2})",
                    loop_idx,
                    v.x,
                    v.y
                );
            }
        }

        // Invariant 3: Clearance >= skirt_distance_mm (4.0 mm) from all contour points
        let vertices = bead.vertices.materialized(&Default::default());
        for v in &vertices {
            let dist_sq = min_dist_sq_to_polygon_boundary(v.x, v.y, &u_contour.vertices);
            let dist = dist_sq.sqrt();
            assert!(
                dist >= 3.99,
                "skirt vertex at ({:.2}, {:.2}) too close to part: {:.3} mm < 4.0 mm",
                v.x,
                v.y,
                dist
            );
        }
    }
}

#[test]
fn skirt_star_shape_convexity() {
    // 5-pointed star contour (highly concave)
    let mut star_pts = Vec::new();
    let r_outer = 40.0;
    let r_inner = 15.0;
    for i in 0..10 {
        let angle = i as f64 * std::f64::consts::PI / 5.0;
        let r = if i % 2 == 0 { r_outer } else { r_inner };
        star_pts.push([50.0 + r * angle.cos(), 50.0 + r * angle.sin()]);
    }
    let area = PolygonContour2D::compute_signed_area(&star_pts);
    let star_contour = PolygonContour2D {
        vertices: star_pts,
        signed_area_mm2: area,
    };

    let cfg = AdhesionConfig {
        kind: AdhesionKind::Skirt,
        skirt_loops: 1,
        skirt_distance_mm: 5.0,
        ..AdhesionConfig::new_default()
    };
    let pass = AdhesionPass::new(cfg);
    let beads = pass.generate_skirt(&[star_contour], 0.20, 0.20, 0.42);

    assert_eq!(beads.len(), 1);
    let bead = &beads[0];
    let n = bead.vertices.len();

    // Convexity check: skirt around the star must be a smooth convex envelope
    let vertices = bead.vertices.materialized(&Default::default());
    for i in 0..(n - 2) {
        let p0 = vertices[i];
        let p1 = vertices[i + 1];
        let p2 = vertices[i + 2];
        let cp = cross_2d(p0.x, p0.y, p1.x, p1.y, p2.x, p2.y);
        assert!(cp >= -1e-4, "star skirt must be convex at v{}", i + 1);
    }
}
