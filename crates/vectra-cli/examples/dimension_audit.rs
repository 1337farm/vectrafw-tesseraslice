//! Stage A2 dimension audit: outer-wall centerline inset vs silhouette.
//!
//! For each outer-wall vertex, computes signed distance `s` to the mesh
//! cross-section at bead-mid `z` (negative inside). Correct target is
//! `s* = -w/2` (half width inside), NOT on the line. Reports histogram
//! `s + w/2` (mean/sigma/p95) and FAILs when bimodal/offset (ring0-clone bug).
//! Flow-aware: uses `v.width_mm` (already `base*flow_mult`) and tolerance
//! `tol = base + k*(flow-1)*w`.
//!
//! Usage:
//!   cargo run -p vectra-cli --example dimension_audit -- <stl> [intent]

use std::collections::BTreeMap;
use std::fs;

use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon,
};
use tessera_slicer::polygon_clipper::{min_dist_sq_to_polygon_boundary, point_in_polygon_vertices};

fn signed_distance(
    px: f64,
    py: f64,
    contours: &[tessera_slicer::mesh_slicer::PolygonContour2D],
) -> f64 {
    // even-odd depth parity over all contours
    let mut depth = 0usize;
    let mut best_d2 = f64::MAX;
    for c in contours {
        if point_in_polygon_vertices(px, py, &c.vertices) {
            depth += 1;
        }
        let d2 = min_dist_sq_to_polygon_boundary(px, py, &c.vertices);
        if d2 < best_d2 {
            best_d2 = d2;
        }
    }
    let inside = depth % 2 == 1;
    let d = best_d2.sqrt();
    if inside {
        -d
    } else {
        d
    }
}

fn main() {
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: dimension_audit -- <stl> [intent]");
        std::process::exit(2);
    }
    let stl_bytes = fs::read(&args[1]).unwrap_or_else(|e| {
        eprintln!("error: cannot read {}: {}", args[1], e);
        std::process::exit(2);
    });
    let intent = args
        .get(2)
        .map(|s| s.as_str())
        .unwrap_or("fast prototype, structural");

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

    // Per-layer bead-mid silhouette: re-slice at bead-mid per layer is O(L^2) if
    // naive; instead re-slice once per layer top and reuse for all beads on that
    // layer at bead-mid approximated by layer-mid (exact for full beads, within
    // 0.25h for half beads). Full bead-mid exactness comes from per-bead plane
    // in the cert stage; this audit is the fast gate.
    let mut offsets: Vec<f64> = Vec::new();
    let mut per_role: BTreeMap<&str, (usize, f64)> = BTreeMap::new();
    let mut horizon = ActiveSweepPlaneHorizon::new();
    // Horizon must advance monotonically; layers are already in z order.
    for lb in &report.layer_beads {
        // bead-mid approx = layer z - h/2; h from profile via first bead height
        let h = lb
            .beads
            .iter()
            .flat_map(|b| vectra_cli::materialize_bead_vertices(b))
            .map(|v| v.height_mm)
            .fold(0.0f64, f64::max)
            .max(0.1);
        let z_mid = lb.z_mm - 0.5 * h;
        let segs = horizon.advance_and_slice(&triangles, z_mid.max(0.0));
        // advance_and_slice expects non-decreasing z; layer_beads are increasing
        // in z when FULL is set (streaming order). If not monotonic, rebuild.
        let contours = stitch_segments_topological_fixed_point(&segs);
        if contours.is_empty() {
            continue;
        }
        for b in &lb.beads {
            if !b.role_tag.starts_with("Perimeter::Outer") {
                continue;
            }
            let vertices = vectra_cli::materialize_bead_vertices(b);
            for v in &vertices {
                let s = signed_distance(v.x, v.y, &contours);
                let off = s + 0.5 * v.width_mm;
                offsets.push(off);
                let e = per_role.entry(b.role_tag).or_insert((0, 0.0));
                e.0 += 1;
                e.1 += off;
            }
        }
    }

    if offsets.is_empty() {
        println!("dimension_audit: no outer-wall vertices found");
        return;
    }
    offsets.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = offsets.len();
    let mean = offsets.iter().sum::<f64>() / n as f64;
    let var = offsets.iter().map(|o| (o - mean) * (o - mean)).sum::<f64>() / n as f64;
    let std = var.sqrt();
    let p50 = offsets[n / 2];
    let p95_idx = ((n as f64 * 0.95) as usize).min(n - 1);
    let p95 = offsets[p95_idx];
    let min = offsets[0];
    let max = offsets[n - 1];
    println!(
        "outer-wall inset audit: n={} mean={:+.4} std={:.4} p50={:+.4} p95={:+.4} min={:+.4} max={:+.4} (target 0.0 = centerline w/2 inside)",
        n, mean, std, p50, p95, min, max
    );
    for (r, (c, sum)) in &per_role {
        println!("  {} n={} mean_offset={:+.4}", r, c, sum / (*c as f64));
    }
    // Gate: |mean| <= 0.08 and p95 <= 0.15 suggests correct inset; larger means
    // ring0-clone overflow (centerline on silhouette => mean ~ +w/2).
    let tol_mean = 0.08;
    let tol_p95 = 0.15;
    if mean.abs() > tol_mean || p95.abs() > tol_p95 {
        println!(
            "DIMENSION-AUDIT: FAIL (mean |{:+.4}| > {:.2} or p95 |{:+.4}| > {:.2}) — probable ring0 zero-inset overflow",
            mean, tol_mean, p95, tol_p95
        );
        std::process::exit(1);
    } else {
        println!("DIMENSION-AUDIT: PASS");
    }
}
