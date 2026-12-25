//! Diagnostic: for one layer, report per-contour nesting depth and how the hole
//! perimeter generator behaves for each void contour.
//!
//! Usage: cargo run -p vectra-cli --example diag_holes -- <stl> <layer>

use std::fs;

use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon, PolygonContour2D,
};
use tessera_slicer::polygon_clipper::{
    generate_multiwall_perimeters_around_hole, min_dist_sq_to_polygon_boundary,
    point_in_polygon_vertices,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Request the full bead stream so any layer can be diagnosed; without this
    // only the first 16 layers plus the final one are retained.
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let args: Vec<String> = std::env::args().collect();
    let stl_bytes = fs::read(&args[1])?;
    let want: u32 = args[2].parse()?;

    let report =
        vectra_cli::run_stl_to_vectra_ir_slice_job(&stl_bytes, "fast prototype, structural")
            ?;
    // With VECTRA_FULL_LAYER_BEADS=1 every sliced layer is present; a miss means
    // the layer genuinely has no toolpaths. Do not interpolate Z: the old
    // neighbour-interpolation silently drifted with adaptive heights.
    let z = match report.layer_beads.iter().find(|l| l.layer_index == want) {
        Some(layer) => layer.z_mm,
        None => {
            eprintln!(
                "error: layer {want} not found ({} bead layers); no toolpaths there?",
                report.layer_beads.len()
            );
            std::process::exit(2);
        }
    };
    println!("layer {want} z={z}");

    let (mut triangles, _) = vectra_cli::ingest_and_autocenter_mesh(&stl_bytes)?;
    triangles.sort_unstable_by_key(|t| t.z_min_um());
    let mut horizon = ActiveSweepPlaneHorizon::new();
    let segments = horizon.advance_and_slice(&triangles, z);
    let contours = stitch_segments_topological_fixed_point(&segments);
    println!("contours: {}", contours.len());

    let mut parents: Vec<Option<usize>> = vec![None; contours.len()];
    for i in 0..contours.len() {
        let area_i = contours[i].signed_area_mm2.abs();
        let mut best = (f64::MAX, None);
        for j in 0..contours.len() {
            if i == j || contours[j].signed_area_mm2.abs() <= area_i + 1e-9 {
                continue;
            }
            if contours[i]
                .vertices
                .iter()
                .all(|v| point_in_polygon_vertices(v[0], v[1], &contours[j].vertices))
                && contours[j].signed_area_mm2.abs() < best.0
            {
                best = (contours[j].signed_area_mm2.abs(), Some(j));
            }
        }
        parents[i] = best.1;
    }
    let depths: Vec<usize> = (0..contours.len())
        .map(|i| {
            let (mut d, mut p) = (0usize, parents[i]);
            while let Some(pp) = p {
                d += 1;
                p = parents[pp];
            }
            d
        })
        .collect();

    let intrudes = |poly: &PolygonContour2D, other: &PolygonContour2D| -> bool {
        let inside = |p: [f64; 2]| {
            point_in_polygon_vertices(p[0], p[1], &other.vertices)
                && min_dist_sq_to_polygon_boundary(p[0], p[1], &other.vertices) > 1e-6
        };
        let n = poly.vertices.len();
        (0..n).any(|i| {
            let a = poly.vertices[i];
            let b = poly.vertices[if i + 1 == n { 0 } else { i + 1 }];
            inside(a) || inside([0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])])
        })
    };

    let efc = tessera_slicer::adhesion::ElephantFootCompensator::new_robust_default()
        .compute_layer_shrink_mm(want);
    println!("efc_shrink_mm={efc}");

    let leaves_parent = |poly: &PolygonContour2D, parent: &PolygonContour2D| -> bool {
        poly.vertices
            .iter()
            .any(|v| !point_in_polygon_vertices(v[0], v[1], &parent.vertices))
    };

    if std::env::var_os("DIAG_DUMP_CONTOURS").is_some() {
        let mut pts_buf = String::new();
        for (i, c) in contours.iter().enumerate() {
            pts_buf.clear();
            for (vi, v) in c.vertices.iter().enumerate() {
                if vi > 0 {
                    pts_buf.push(' ');
                }
                let _ = std::fmt::Write::write_fmt(&mut pts_buf, format_args!("{:.4},{:.4}", v[0], v[1]));
            }
            println!(
                "{}\tContour::Depth{}\tfalse\t{}\t{}",
                i,
                depths[i],
                c.vertices.len(),
                pts_buf
            );
        }
    }

    let mut overlaps: Vec<usize> = Vec::new();
    for (i, c) in contours.iter().enumerate() {
        if depths[i].is_multiple_of(2) {
            continue;
        }
        // Replicate the pipeline: elephant-foot shift, then the intrusion filters.
        let eff_opt = if efc > 1e-4 {
            c.offset_inward(-efc)
        } else {
            None
        };
        let eff = eff_opt.as_ref().unwrap_or(c);
        let (eff_rings, _) = generate_multiwall_perimeters_around_hole(eff, 5, 0.4);
        let (mut perimeters, _) = if eff_rings.is_empty() && efc > 1e-4 {
            generate_multiwall_perimeters_around_hole(c, 5, 0.4)
        } else {
            (eff_rings, None)
        };
        let eff_rings_probe = generate_multiwall_perimeters_around_hole(&eff, 5, 0.4).0;
        if let Some(r0) = eff_rings_probe.first() {
            let inside = r0
                .vertices
                .iter()
                .filter(|v| {
                    point_in_polygon_vertices(v[0], v[1], &eff.vertices)
                        && min_dist_sq_to_polygon_boundary(v[0], v[1], &eff.vertices) > 1e-6
                })
                .count();
            let min_d = r0
                .vertices
                .iter()
                .map(|v| min_dist_sq_to_polygon_boundary(v[0], v[1], &eff.vertices).sqrt())
                .fold(f64::MAX, f64::min);
            let other_void_hits: Vec<usize> = contours
                .iter()
                .enumerate()
                .filter(|(j, other)| *j != i && depths[*j] % 2 == 1 && intrudes(r0, other))
                .map(|(j, _)| j)
                .collect();
            println!(
                "    eff ring0 vs eff: inside_verts={inside}/{} min_dist={min_d:.4} other_voids={other_void_hits:?}",
                r0.vertices.len()
            );
        } else {
            println!("    eff ring0: generator returned no ring (offset collapsed)");
        }
        perimeters.retain(|ring| {
            if intrudes(ring, &eff) {
                return false;
            }
            if let Some(p) = parents[i] {
                if leaves_parent(ring, &contours[p]) {
                    return false;
                }
            }
            true
        });
        println!(
            "  pipeline survivors after EFC+filters: {}",
            perimeters.len()
        );

        let (rings, _) = generate_multiwall_perimeters_around_hole(c, 5, 0.4);
        println!(
            "void {i}: depth={} n={} area={:.2} parent={:?} -> {} rings",
            depths[i],
            c.vertices.len(),
            c.signed_area_mm2,
            parents[i],
            rings.len()
        );
        for (k, ring) in rings.iter().enumerate() {
            let bad_self = intrudes(ring, c);
            overlaps.clear();
            for (j, other) in contours.iter().enumerate() {
                if j == i {
                    continue;
                }
                if depths[j] % 2 == 1 && intrudes(ring, other) {
                    overlaps.push(j);
                }
            }
            let leaves_parent = parents[i]
                .map(|p| {
                    ring.vertices
                        .iter()
                        .any(|v| !point_in_polygon_vertices(v[0], v[1], &contours[p].vertices))
                })
                .unwrap_or(false);
            println!(
                "    ring {k}: n={} area={:.2} self_intrudes={bad_self} overlaps_voids={overlaps:?} leaves_parent={leaves_parent}",
                ring.vertices.len(),
                ring.signed_area_mm2
            );
        }
    }
    Ok(())
}
