//! Enclosed-void area audit (Q5 measurement, read-only).
//!
//! Slices the raw mesh at 6 layer-mid planes `z = h*(i+1)` (default `h=0.2mm`),
//! stitches contours, and reports per-layer enclosed voids defined as
//! depth-odd contours (odd nesting depth = hole inside solid under even-odd
//! parity). Void area = `abs(signed_area_mm2)`.
//!
//! Touches no slicing code: it only calls the public ingest + sweep-plane +
//! stitch + point-in-polygon APIs, exactly like `support_audit` / `audit_layer`.
//!
//! Usage:
//!   cargo run -p vectra-cli --example void_audit -- <stl> [h_mm] [layers]

use std::fs;

use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon,
};
use tessera_slicer::polygon_clipper::point_in_polygon_vertices;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: void_audit -- <stl> [h_mm] [layers]");
        std::process::exit(2);
    }
    let h: f64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0.2);
    let layers: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(6);
    if !(h > 0.0 && h <= 2.0) {
        eprintln!("error: h_mm must be in (0, 2.0]");
        std::process::exit(2);
    }
    if layers == 0 || layers > 512 {
        eprintln!("error: layers must be in 1..=512");
        std::process::exit(2);
    }

    let stl_bytes = fs::read(&args[1]).unwrap_or_else(|e| {
        eprintln!("error: cannot read {}: {}", args[1], e);
        std::process::exit(2);
    });
    let (mut triangles, _) =
        vectra_cli::ingest_and_autocenter_mesh(&stl_bytes).unwrap_or_else(|e| {
            eprintln!("error: ingest failed: {}", e);
            std::process::exit(2);
        });
    triangles.sort_unstable_by_key(|t| t.z_min_um());

    let mut horizon = ActiveSweepPlaneHorizon::new();
    let mut global_min = f64::MAX;
    let mut global_max = 0.0f64;
    let mut global_count = 0usize;

    let mut void_areas: Vec<f64> = Vec::new();
    for i in 0..layers {
        let z = h * (i as f64 + 1.0);
        let segs = horizon.advance_and_slice(&triangles, z);
        let contours = stitch_segments_topological_fixed_point(&segs);

        // Nesting depth of contour k = # of *other* contours containing its
        // first vertex. Depth-odd => enclosed hole/void under even-odd parity.
        void_areas.clear();
        for (k, c) in contours.iter().enumerate() {
            if c.vertices.is_empty() {
                continue;
            }
            let (px, py) = (c.vertices[0][0], c.vertices[0][1]);
            let mut depth = 0usize;
            for (j, other) in contours.iter().enumerate() {
                if j == k {
                    continue;
                }
                if point_in_polygon_vertices(px, py, &other.vertices) {
                    depth += 1;
                }
            }
            if depth % 2 == 1 {
                void_areas.push(c.signed_area_mm2.abs());
            }
        }
        void_areas.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
        let total_raw: f64 = void_areas.iter().sum();
        let total = if total_raw == 0.0 { 0.0 } else { total_raw };
        global_count += void_areas.len();
        for a in &void_areas {
            global_min = global_min.min(*a);
            global_max = global_max.max(*a);
        }
        let areas_str = if void_areas.is_empty() {
            "-".to_string()
        } else {
            void_areas
                .iter()
                .map(|a| format!("{:.3}", a))
                .collect::<Vec<_>>()
                .join(",")
        };
        println!(
            "layer {} z={:.3} contours={} voids={} areas_mm2=[{}] total_void_mm2={:.3}",
            i,
            z,
            contours.len(),
            void_areas.len(),
            areas_str,
            total
        );
    }
    if global_count == 0 {
        println!(
            "void_audit: no enclosed voids on {} layers (h={:.3})",
            layers, h
        );
    } else {
        println!(
            "void_audit: voids_total={} min_area={:.3} max_area={:.3} (h={:.3}, layers={})",
            global_count, global_min, global_max, h, layers
        );
    }
}
