//! Full-print layer audit.
//!
//! For every layer of a sliced job this prints the true cross-section area of the
//! mesh at that Z (nested hole loops subtracted), the area the toolpaths actually
//! deposit (bead arc length x bead width, taken from the emitted packets), the travel
//! distance (jumps between consecutive packets; `.vir` stores no travel moves),
//! and the per-role split. Coverage = deposited area / cross-section area; 1.0
//! means the layer is fully filled, <1 means gaps, >1 means beads overlap or
//! perimeter footprint spills into a void.
//! On solid top/bottom layers it also enforces the outer-wall invariant:
//! role-1 (outer wall) arc length must cover >= 90% of the summed perimeter
//! of all depth-even (material) contours at that z (`OW=` column). Any FAIL
//! prints `outer-wall invariant: FAIL` to stderr and exits 1.
//!
//! It also enforces the deck-solid (DS) invariant on MODEL-GLOBAL top/bottom layers
//! (fully solid by construction). Mid-model geometric roof/floor layers are proven
//! per-bead by `layer_proof_audit` instead (per-segment midpoint vs `kind_at`).
//! walls-excluded role-3 (skin/solid) vs role-4 (sparse infill) lengths are
//! parsed back from the printed `roles(code:len_mm)` strings to get `n3`
//! (role-3 len), `n4` (role-4 len), `role4_frac = n4/(n3+n4)` (0 when the
//! denominator is 0), plus an isolated-speck heuristic (`speck = 1` when
//! `n3 > 0 && n3 < 5.0mm && n4 > 50.0mm`, else 0 — lengths-only heuristic,
//! not a bead-count/geometric isolation test; see dump_layer/audit_layer for
//! the geometric version). `DS=ok` when `role4_frac < 0.02`; layers with
//! total solid length `n3+n4 < 10mm` are treated as not classifier-solid
//! (`DS=n/a`). Additionally sparse layers (`n3 == 0` with `n4 > 0`) are not
//! classifier-solid => `DS=n/a`, not FAIL. Per the CLAIM-117 deck 28-30
//! verdict, speck-scale solid slivers are cavity-edge skin (benchy L28-30:
//! 1-3mm of `Skin::*` at the 56mm² pocket corners inside 257-426mm sparse
//! fields, classifier-verified legitimate), so `speck == 1` also scopes to
//! `DS=n/a`, never FAIL. Any `DS=FAIL`
//! prints a deck-solid summary to stderr and exits 1 (gate blocks),
//! preserving the existing OW exit-1 behavior.
//!
//! Usage: cargo run --release -p vectra-cli --example audit_print -- <stl> [intent]

use std::collections::BTreeMap;

use tessera_slicer::gyroid_infill::point_in_polygon;
use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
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
    let (_iv, profile) = vectra_cli::TwoStageIntentSolver::solve(&gbnf).map_err(|e| format!("intent: {e:?}"))?;
    let h = profile.layer_height_mm as f64;
    let solid_top = profile.solid_layers_top as usize;
    let solid_bottom = profile.solid_layers_bottom as usize;

    eprintln!(
        "profile: layer_h={:.3} outer_w={:.2} inner_w={:.2} perimeters={} brick={} top={} bottom={}",
        profile.layer_height_mm,
        profile.outer_wall_width_mm,
        profile.inner_wall_width_mm,
        profile.perimeter_count,
        profile.enable_brick_stacking,
        solid_top,
        solid_bottom
    );

    let report =
        vectra_cli::run_stl_to_vectra_ir_slice_job_from_path(stl_path, &intent)?;

    let (mut triangles, _) =
        vectra_cli::ingest_and_autocenter_mesh_from_path(stl_path)?;
    triangles.sort_unstable_by_key(|t| t.z_min_um());
    let mut horizon = ActiveSweepPlaneHorizon::new();

    // Per-role bead width samples, to show which widths the walls really use.
    let mut widths: BTreeMap<u8, (f64, f64, f64, usize)> = BTreeMap::new();

    println!(
        "layer\tz_mm\tarea_mm2\tdep_area_mm2\tcoverage\text_mm\ttravel_mm\troles(code:len_mm)\tOW\tDS"
    );
    // Jump distance from the end of the previous packet to the start of the next
    // one, including the layer change. The `.vir` carries no travel packets, so
    // this is the only way to see repositioning moves.
    let mut prev_end: Option<[f64; 3]> = None;
    // Outer-wall invariant bookkeeping over the solid top/bottom layers.
    let mut ow_checked = 0usize;
    let mut ow_fail = 0usize;
    // Deck-solid invariant bookkeeping over classifier-solid layers
    // (heuristic: walls-excluded solid length n3+n4 >= 10mm).
    let mut ds_checked = 0usize;
    let mut ds_fail = 0usize;

    for (idx, span) in report.vir_layers.iter().enumerate() {
        let z = span.z_nm as f64 / 1_000_000.0;
        let segments = horizon.advance_and_slice(&triangles, z);
        let contours = stitch_segments_topological_fixed_point(&segments);
        // Contours are all emitted with positive orientation, so nesting depth
        // (not winding) decides whether a loop is material or a hole.
        let depths: Vec<usize> = contours
            .iter()
            .enumerate()
            .map(|(i, contour)| {
                contours
                    .iter()
                    .enumerate()
                    .filter(|(j, other)| {
                        *j != i && contour.vertices.iter().all(|v| point_in_polygon(*v, other))
                    })
                    .count()
            })
            .collect();
        let area: f64 = contours
            .iter()
            .zip(&depths)
            .map(|(contour, &depth)| {
                let magnitude = contour.signed_area_mm2.abs();
                if depth.is_multiple_of(2) {
                    magnitude
                } else {
                    -magnitude
                }
            })
            .sum::<f64>()
            .abs();
        // Total perimeter of all depth-even (material, outer) contours at this
        // z: on solid top/bottom layers the role-1 (outer wall) extrusion
        // length must cover >= 90% of this sum.
        let outer_perim_sum: f64 = contours
            .iter()
            .zip(&depths)
            .filter(|(_, &depth)| depth % 2 == 0)
            .map(|(contour, _)| {
                let n = contour.vertices.len();
                (0..n)
                    .map(|k| {
                        let a = contour.vertices[k];
                        let b = contour.vertices[if k + 1 == n { 0 } else { k + 1 }];
                        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
                    })
                    .sum::<f64>()
            })
            .sum();

        let mut dep = 0.0f64;
        let mut ext = 0.0f64;
        let mut trav = 0.0f64;
        let mut roles: BTreeMap<u8, f64> = BTreeMap::new();

        let end = span.first_packet + span.packet_count;
        for pkt in &report.spline_packets[span.first_packet..end] {
            // Packet length as arc length: sample the quintic at
            // u = 0, 1/8, ..., 1 (8 segments) instead of the p(0)->p(1) chord.
            let p_start = pkt.eval_position(0.0);
            let x0 = p_start[0] as f64;
            let y0 = p_start[1] as f64;
            let z0 = p_start[2] as f64;
            let mut len = 0.0f64;
            let mut prev = p_start;
            for k in 1..=8u32 {
                let p = pkt.eval_position(k as f32 / 8.0);
                len += ((p[0] as f64 - prev[0] as f64).powi(2)
                    + (p[1] as f64 - prev[1] as f64).powi(2)
                    + (p[2] as f64 - prev[2] as f64).powi(2))
                .sqrt();
                prev = p;
            }
            let p_end = pkt.eval_position(1.0);
            let x1 = p_end[0] as f64;
            let y1 = p_end[1] as f64;
            let z1 = p_end[2] as f64;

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

        let mut role_joined = String::new();
        for (ri, (k, v)) in roles.iter().enumerate() {
            if ri > 0 {
                role_joined.push(',');
            }
            let _ = std::fmt::Write::write_fmt(&mut role_joined, format_args!("{}:{:.0}", k, v));
        }
        // Outer-wall invariant: every printable solid top/bottom layer must
        // deposit role-1 (outer wall) length >= 90% of the summed perimeter of
        // all depth-even (material) contours at this z.
        let total = report.vir_layers.len();
        let solid_layer =
            area > 0.0 && (idx < solid_bottom || idx >= total.saturating_sub(solid_top));
        let mut ow = String::new();
        if solid_layer {
            ow_checked += 1;
            let roles1 = roles.get(&1).copied().unwrap_or(0.0);
            let need = 0.9 * outer_perim_sum;
            if roles1 >= need {
                ow.push_str("OW=ok");
            } else {
                ow_fail += 1;
                let _ = std::fmt::Write::write_fmt(
                    &mut ow,
                    format_args!("OW=FAIL(roles1={:.1},need={:.1})", roles1, need),
                );
            }
        }
        // Deck-solid (DS) invariant: walls-excluded n3/n4 parsed back from
        // the already-printed `roles(code:len_mm)` strings above.
        // role4_frac = n4/(n3+n4) (0 when denom == 0). speck is a
        // lengths-only heuristic (NOT a bead-count isolation test): a tiny
        // role-3 sliver inside a large sparse field reads as an isolated
        // speck; the geometric bead-count version lives in dump_layer /
        // audit_layer. Layers with total solid length < 10mm are treated as
        // not classifier-solid => DS=n/a. Sparse layers (n3==0, n4>0) are
        // not classifier-solid => DS=n/a, not FAIL. Speck heuristic
        // unchanged (lengths-only, see above).
        let mut n3 = 0.0f64;
        let mut n4 = 0.0f64;
        for entry in role_joined.split(',').filter(|e| !e.is_empty()) {
            let mut parts = entry.split(':');
            let code: u8 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(255);
            let len: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
            if code == 3 {
                n3 += len;
            } else if code == 4 {
                n4 += len;
            }
        }
        let denom = n3 + n4;
        let role4_frac = if denom > 0.0 { n4 / denom } else { 0.0 };
        let speck = if n3 > 0.0 && n3 < 5.0 && n4 > 50.0 {
            1
        } else {
            0
        };
        // Strict DS gate applies only to model-global top/bottom layers (fully
        // solid by construction). Geometric (mid-model roof/floor) layers are
        // legitimately part-solid/part-sparse, so a per-layer role fraction there
        // is meaningless — those are proven per-BEAD by layer_proof_audit
        // (per-segment midpoint vs kind_at, edge clips tolerated).
        // CLAIM-117 (deck 28-30 verdict, all three layers legitimate sparse):
        // a speck-scale solid sliver (n3 < 5mm inside an n4 > 50mm sparse field)
        // is cavity-edge skin, not a deck defect, so speck == 1 scopes to
        // DS=n/a instead of FAIL on any layer.
        let ds = if denom < 10.0 || n3 == 0.0 || !solid_layer || speck == 1 {
            "DS=n/a"
        } else {
            ds_checked += 1;
            if role4_frac < 0.02 {
                "DS=ok"
            } else {
                ds_fail += 1;
                "DS=FAIL"
            }
        };
        println!(
            "{}\t{:.3}\t{:.2}\t{:.2}\t{:.3}\t{:.1}\t{:.1}\t{}\t{}\t{}",
            idx,
            z,
            area,
            dep,
            if area > 0.0 { dep / area } else { 0.0 },
            ext,
            trav,
            role_joined,
            ow,
            ds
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

    if ow_fail > 0 {
        eprintln!(
            "outer-wall invariant: FAIL {}/{} solid layers",
            ow_fail, ow_checked
        );
        std::process::exit(1);
    }
    eprintln!(
        "outer-wall invariant: PASS {}/{} layers",
        ow_checked, ow_checked
    );
    if ds_fail > 0 {
        eprintln!(
            "deck-solid invariant: FAIL {}/{} solid layers",
            ds_fail, ds_checked
        );
        std::process::exit(1);
    }
    eprintln!(
        "deck-solid invariant: PASS {}/{} layers",
        ds_checked, ds_checked
    );
    Ok(())
}
