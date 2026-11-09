use std::time::Instant;
use tessera_slicer::infill_patterns::MultiPatternInfillGenerator;
use tessera_slicer::mesh_slicer::PolygonContour2D;
use tessera_slicer::polygon_clipper::{convex_hull_2d, offset_polygon_contour};

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PolygonContour2D {
    PolygonContour2D {
        vertices: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
        signed_area_mm2: (x1 - x0) * (y1 - y0),
    }
}

fn main() {
    println!("=== TESSERA-SLICER HOT PATH MICROBENCHMARKS ===");

    // 1. Benchmark 2D Convex Hull (CLAIM-220)
    let mut complex_pts = Vec::new();
    for i in 0..1000 {
        let theta = (i as f64) * 0.05;
        let r = 50.0 + 10.0 * (theta * 3.0).sin();
        complex_pts.push([r * theta.cos(), r * theta.sin()]);
    }

    let t0 = Instant::now();
    let iters_hull = 10_000;
    for _ in 0..iters_hull {
        let _ = convex_hull_2d(&complex_pts);
    }
    let d_hull = t0.elapsed();
    println!(
        "Convex Hull (1000 pts x {} iters): total {:?}, {:.2} µs/op",
        iters_hull,
        d_hull,
        (d_hull.as_nanos() as f64) / (iters_hull as f64 * 1000.0)
    );

    // 2. Benchmark Polygon Outward/Inward Offset (CLAIM-220 / CLAIM-221)
    let base_rect = rect(50.0, 50.0, 110.0, 80.0);
    let t1 = Instant::now();
    let iters_offset = 20_000;
    for _ in 0..iters_offset {
        let _ = offset_polygon_contour(&base_rect, 0.42, 2.0);
    }
    let d_offset = t1.elapsed();
    println!(
        "Polygon Offset (rect x {} iters):   total {:?}, {:.2} µs/op",
        iters_offset,
        d_offset,
        (d_offset.as_nanos() as f64) / (iters_offset as f64 * 1000.0)
    );

    // 3. Benchmark Monotonic Solid Skin with Holes (CLAIM-221)
    let outer_hull = rect(50.0, 50.0, 110.0, 80.0);
    let mut holes = Vec::new();
    for i in 0..5 {
        let x = 60.0 + (i as f64) * 8.0;
        holes.push(rect(x, 60.0, x + 4.0, 70.0));
    }

    let t2 = Instant::now();
    let iters_skin = 1_000;
    for _ in 0..iters_skin {
        let _ = MultiPatternInfillGenerator::generate_monotonic_solid_skin_with_holes(
            &outer_hull,
            &holes,
            0.228,
            0,
            0.228,
            0.42,
            "Skin::SolidBottom",
        );
    }
    let d_skin = t2.elapsed();
    println!(
        "Solid Skin with 5 Holes ({} iters): total {:?}, {:.2} µs/op",
        iters_skin,
        d_skin,
        (d_skin.as_nanos() as f64) / (iters_skin as f64 * 1000.0)
    );
}
