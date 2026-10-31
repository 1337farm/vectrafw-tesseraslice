//! Full-print layer audit.
//!
//! For every layer of a sliced job this prints the true cross-section area of the
//! mesh at that Z (nested hole loops subtracted), the area the toolpaths actually
//! deposit (bead chord x bead width, taken from the emitted packets), the travel
//! distance (jumps between consecutive packets; `.vir` stores no travel moves),
//! and the per-role split. Coverage = deposited area / cross-section area; 1.0
//! means the layer is fully filled, <1 means gaps, >1 means beads overlap or
//! perimeter footprint spills into a void.
//!
//! Usage: cargo run --release -p vectra-cli --example audit_print -- <stl> [intent]

use std::collections::BTreeMap;

use tessera_slicer::gyroid_infill::point_in_polygon;
use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon,
};

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(stl_path) = args.next() else {
        eprintln!("usage: audit_print <stl> [intent]");
        std::process::exit(2);
    };
    let intent = args
        .next()
        .unwrap_or_else(|| "fast prototype, structural".to_string());
    let stl_path = std::path::Path::new(&stl_path);

    let gbnf = vectra_cli::SlmGbnfCompiler::compile_natural_language_to_json(&intent);
    let (_iv, profile) = vectra_cli::TwoStageIntentSolver::solve(&gbnf).expect("intent");
    let h = profile.layer_height_mm as f64;

    eprintln!(
        "profile: layer_h={:.3} outer_w={:.2} inner_w={:.2} perimeters={} brick={} top={} bottom={}",
        profile.layer_height_mm,
        profile.outer_wall_width_mm,
        profile.inner_wall_width_mm,
        profile.perimeter_count,
        profile.enable_brick_stacking,
        profile.solid_layers_top,
        profile.solid_layers_bottom
    );

    let report =
        vectra_cli::run_stl_to_vectra_ir_slice_job_from_path(stl_path, &intent).expect("slice job");

    let (mut triangles, _) =
        vectra_cli::ingest_and_autocenter_mesh_from_path(stl_path).expect("ingest");
    triangles.sort_unstable_by_key(|t| t.z_min_um());
    let mut horizon = ActiveSweepPlaneHorizon::new();

    // Per-role bead width samples, to show which widths the walls really use.
    let mut widths: BTreeMap<u8, (f64, f64, f64, usize)> = BTreeMap::new();

    println!(
        "layer\tz_mm\tarea_mm2\tdep_area_mm2\tcoverage\text_mm\ttravel_mm\troles(code:len_mm)"
    );
    // Jump distance from the end of the previous packet to the start of the next
    // one, including the layer change. The `.vir` carries no travel packets, so
    // this is the only way to see repositioning moves.
    let mut prev_end: Option<[f64; 3]> = None;

    for (idx, span) in report.vir_layers.iter().enumerate() {
        let z = span.z_nm as f64 / 1_000_000.0;
        let segments = horizon.advance_and_slice(&triangles, z);
        let contours = stitch_segments_topological_fixed_point(&segments);
        // Contours are all emitted with positive orientation, so nesting depth
        // (not winding) decides whether a loop is material or a hole.
        let area: f64 = contours
            .iter()
            .enumerate()
            .map(|(i, contour)| {
                let depth = contours
                    .iter()
                    .enumerate()
                    .filter(|(j, other)| {
                        *j != i && contour.vertices.iter().all(|v| point_in_polygon(*v, other))
                    })
                    .count();
                let magnitude = contour.signed_area_mm2.abs();
                if depth.is_multiple_of(2) {
                    magnitude
                } else {
                    -magnitude
                }
            })
            .sum::<f64>()
            .abs();

        let mut dep = 0.0f64;
        let mut ext = 0.0f64;
        let mut trav = 0.0f64;
        let mut roles: BTreeMap<u8, f64> = BTreeMap::new();

        let end = span.first_packet + span.packet_count;
        for pkt in &report.spline_packets[span.first_packet..end] {
            let x0 = pkt.poly_x[0] as f64;
            let y0 = pkt.poly_y[0] as f64;
            let z0 = pkt.poly_z[0] as f64;
            let x1: f64 = pkt.poly_x.iter().map(|v| *v as f64).sum();
            let y1: f64 = pkt.poly_y.iter().map(|v| *v as f64).sum();
            let z1: f64 = pkt.poly_z.iter().map(|v| *v as f64).sum();
            let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2) + (z1 - z0).powi(2)).sqrt();

            if let Some(prev) = prev_end {
                trav += ((x0 - prev[0]).powi(2) + (y0 - prev[1]).powi(2) + (z0 - prev[2]).powi(2))
                    .sqrt();
            }
            prev_end = Some([x1, y1, z1]);

            let area0 = pkt.area_poly[0] as f64;
            let area1 = area0 + pkt.area_poly[1] as f64;
            let bead_area = 0.5 * (area0 + area1);
            if bead_area <= 1e-6 {
                trav += len;
                continue;
            }
            let width = bead_area / h;
            dep += len * width;
            ext += len;
            *roles.entry(pkt.reserved_pad).or_default() += len;

            let w = widths
                .entry(pkt.reserved_pad)
                .or_insert((f64::MAX, 0.0, 0.0, 0));
            w.0 = w.0.min(width);
            w.1 = w.1.max(width);
            w.2 += width;
            w.3 += 1;
        }

        let role_str: Vec<String> = roles
            .iter()
            .map(|(k, v)| format!("{}:{:.0}", k, v))
            .collect();
        println!(
            "{}\t{:.3}\t{:.2}\t{:.2}\t{:.3}\t{:.1}\t{:.1}\t{}",
            idx,
            z,
            area,
            dep,
            if area > 0.0 { dep / area } else { 0.0 },
            ext,
            trav,
            role_str.join(",")
        );
    }

    eprintln!("role width stats (code: min/mean/max mm, packets):");
    for (k, (min, max, sum, n)) in widths {
        eprintln!(
            "  {}: {:.3} / {:.3} / {:.3}  ({} packets)",
            k,
            min,
            sum / n as f64,
            max,
            n
        );
    }
}
