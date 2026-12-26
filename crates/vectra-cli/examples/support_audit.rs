//! Support discipline audit (Q5 foundation): supports in shadow voids only.
//!
//! For each `Support::` bead midpoint at its layer-mid plane:
//! - must be OUTSIDE solid (even parity depth) — inside solid is a defect,
//! - must be within `bleed_mm` of solid (overhang shadow band) — far open air is a defect,
//! - letter-size enclosed voids are reported separately (area rule TBD by Q5 measurement).
//!
//! Usage:
//!   cargo run -p vectra-cli --example support_audit -- <stl> [bleed_mm] [intent] [min_void_area_mm2]

use std::fs;

use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon, PolygonContour2D,
};
use tessera_slicer::polygon_clipper::{min_dist_sq_to_polygon_boundary, point_in_polygon_vertices};

fn main() {
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: support_audit -- <stl> [bleed_mm] [intent] [min_void_area_mm2]");
        std::process::exit(2);
    }
    let bleed: f64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let intent = args
        .get(3)
        .map(|s| s.as_str())
        .unwrap_or("fast prototype, structural");
    if !(bleed > 0.0 && bleed <= 10.0) {
        eprintln!("error: bleed_mm must be in (0, 10]");
        std::process::exit(2);
    }
    // 4th arg: tiny enclosed voids below this area are self-bridging by design,
    // not support territory. Default 1.0mm² per void_audit recommendation
    // (smallest real void 3.136mm², hole 78.007mm²).
    let min_void_area: f64 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    if !(min_void_area >= 0.0 && min_void_area <= 1000.0) {
        eprintln!("error: min_void_area_mm2 must be in [0, 1000]");
        std::process::exit(2);
    }

    let stl_bytes = fs::read(&args[1]).unwrap_or_else(|e| {
        eprintln!("error: cannot read {}: {}", args[1], e);
        std::process::exit(2);
    });
    let report =
        vectra_cli::run_stl_to_vectra_ir_slice_job(&stl_bytes, intent).unwrap_or_else(|e| {
            eprintln!("error: slice failed: {}", e);
            std::process::exit(2);
        });
    let (mut triangles, _) =
        vectra_cli::ingest_and_autocenter_mesh(&stl_bytes).unwrap_or_else(|e| {
            eprintln!("error: ingest failed: {}", e);
            std::process::exit(2);
        });
    triangles.sort_unstable_by_key(|t| t.z_min_um());

    let mut horizon = ActiveSweepPlaneHorizon::new();
    let mut inside_solid = 0usize;
    let mut far_air = 0usize;
    let mut ok = 0usize;
    let mut total = 0usize;
    let mut tiny_void_skipped = 0usize;
    let mut tiny_void_idx: Vec<usize> = Vec::new();
    for lb in &report.layer_beads {
        let h = lb
            .beads
            .iter()
            .flat_map(|b| vectra_cli::materialize_bead_vertices(b))
            .map(|v| v.height_mm)
            .fold(0.0f64, f64::max)
            .max(0.1);
        let z_mid = (lb.z_mm - 0.5 * h).max(0.0);
        let segs = horizon.advance_and_slice(&triangles, z_mid);
        let contours = stitch_segments_topological_fixed_point(&segs);
        // Classify enclosed voids cheaply from the already-computed layer-mid
        // contours: a contour nested at odd depth is a void (hole in solid);
        // voids with area < min_void_area are tiny letter voids, self-bridging
        // by design, not support territory.
        tiny_void_idx.clear();
        for (i, ci) in contours.iter().enumerate() {
            if ci.vertices.len() < 3 {
                continue;
            }
            let rep = ci.vertices[0];
            let mut depth = 0usize;
            for (j, cj) in contours.iter().enumerate() {
                if i == j || cj.vertices.len() < 3 {
                    continue;
                }
                if point_in_polygon_vertices(rep[0], rep[1], &cj.vertices) {
                    depth += 1;
                }
            }
            if depth % 2 == 1 {
                let area = PolygonContour2D::compute_signed_area(&ci.vertices).abs();
                if area < min_void_area {
                    tiny_void_idx.push(i);
                }
            }
        }
        for b in &lb.beads {
            if !b.role_tag.starts_with("Support::") {
                continue;
            }
            let n = b.vertices.len();
            if n == 0 {
                continue;
            }
            let vertices = vectra_cli::materialize_bead_vertices(b);
            let segs_n = if b.is_closed_loop {
                n
            } else {
                n.saturating_sub(1).max(1)
            };
            for i in 0..segs_n {
                let a = &vertices[i];
                let c = &vertices[if i + 1 == n { 0 } else { i + 1 }];
                if !b.is_closed_loop && i + 1 >= n {
                    break;
                }
                let mx = 0.5 * (a.x + c.x);
                let my = 0.5 * (a.y + c.y);
                total += 1;
                // Midpoints inside a tiny void are neither ok nor defect.
                let mut in_tiny_void = false;
                for &vi in &tiny_void_idx {
                    if point_in_polygon_vertices(mx, my, &contours[vi].vertices) {
                        in_tiny_void = true;
                        break;
                    }
                }
                if in_tiny_void {
                    tiny_void_skipped += 1;
                    continue;
                }
                let depth = contours
                    .iter()
                    .filter(|cc| point_in_polygon_vertices(mx, my, &cc.vertices))
                    .count();
                if depth % 2 == 1 {
                    inside_solid += 1;
                    continue;
                }
                let d2 = contours
                    .iter()
                    .map(|cc| min_dist_sq_to_polygon_boundary(mx, my, &cc.vertices))
                    .fold(f64::MAX, f64::min);
                if d2.sqrt() > bleed {
                    far_air += 1;
                    continue;
                }
                ok += 1;
            }
        }
    }

    println!(
        "support audit: total={} ok={} inside_solid={} far_air(>{:.2}mm)={} tiny_skipped(<{:.3}mm2)={}",
        total, ok, inside_solid, bleed, far_air, min_void_area, tiny_void_skipped
    );
    if inside_solid > 0 {
        println!(
            "SUPPORT-AUDIT: FAIL ({} samples inside solid; {} tiny-void-skipped <{:.3}mm2 ignored)",
            inside_solid, tiny_void_skipped, min_void_area
        );
        std::process::exit(1);
    } else if far_air > 0 {
        println!(
            "SUPPORT-AUDIT: WARN ({} samples beyond shadow band; tune bleed; {} tiny-void-skipped <{:.3}mm2 ignored)",
            far_air, tiny_void_skipped, min_void_area
        );
    } else if total == 0 {
        println!(
            "SUPPORT-AUDIT: PASS (no support beads — model may be support-free; {} tiny-void-skipped <{:.3}mm2 ignored)",
            tiny_void_skipped, min_void_area
        );
    } else {
        println!(
            "SUPPORT-AUDIT: PASS ({} tiny-void-skipped <{:.3}mm2 ignored)",
            tiny_void_skipped, min_void_area
        );
    }
}
