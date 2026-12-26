//! Debug probe for the BROKEN-004 skin-vs-classifier mismatch (read-only analysis aid).
//!
//! For one layer of an STL it prints:
//!   1. profile facts (h, solid_layers_top/bottom, perimeter_count, wall width);
//!   2. plane check: production z grid (z_min from the ingested triangles +
//!      (i+1)*h, vectra-cli lib.rs:1146-1149,726) vs the audit's recovered
//!      z grid (layer_proof_audit.rs:222-236) — do the classifier planes match?;
//!   3. classifier agreement: audit-style stacks (above_planes/below_planes over
//!      top-plane slices) vs pipeline-style stacks (next/prev_contours_stack,
//!      vectra-cli lib.rs:803-836) — kind_at at every infill-region bead segment
//!      midpoint; any disagreement would mean the stacks differ;
//!   4. for each mismatching skin segment of the target layer: kind_at at both
//!      endpoints, midpoint, quarter points, and at the pipeline's own sample
//!      grid step (0.20 mm, solid_layers.rs:752) along the segment — shows
//!      whether the skin pass's SAMPLED predicate (solid_layers.rs:811-861)
//!      emitted a segment whose interior was never classified solid;
//!   5. even-odd depth vs any-containment of the above[0] plane at the
//!      midpoint (contains vs contains_solid, solid_layers.rs:296-323);
//!   6. a re-run of the pipeline's own skin pass
//!      (generate_classified_infill_multilayer_with on the reconstructed
//!      infill_poly) followed by an exact-midpoint kind_at check on every
//!      emitted skin bead — reproduces the mismatch inside the pipeline.
//!
//! Usage: cargo run --release -p vectra-cli --example debug_skin_mismatch -- <stl> [layer]

use std::process::ExitCode;

use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon, PolygonContour2D,
};
use tessera_slicer::polygon_clipper::{generate_multiwall_perimeters, point_in_polygon_vertices};
use tessera_slicer::solid_layers::{InfillRegionKind, SolidLayersConfig, SolidLayersPass};

fn is_solid_skin_role(role: &str) -> bool {
    role.starts_with("Skin::") || role.starts_with("Infill::Solid") || role.starts_with("Ironing")
}

fn is_sparse_infill_role(role: &str) -> bool {
    role.starts_with("Infill::") && !role.starts_with("Infill::Solid")
}

fn kind_str(k: InfillRegionKind) -> &'static str {
    match k {
        InfillRegionKind::TopSurface => "TopSurface",
        InfillRegionKind::SolidTop => "SolidTop",
        InfillRegionKind::SolidBottom => "SolidBottom",
        InfillRegionKind::SparseInternal => "SPARSE",
    }
}

fn main() -> ExitCode {
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: debug_skin_mismatch <stl> [layer]");
        return ExitCode::from(2);
    }
    let stl_path = &args[1];
    let target: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(16);
    let intent = "fast prototype, structural";

    let stl_bytes = match std::fs::read(stl_path) { Ok(v) => v, Err(e) => { eprintln!("read stl: {e}"); return ExitCode::FAILURE; } };
    let report = match vectra_cli::run_stl_to_vectra_ir_slice_job(&stl_bytes, intent) { Ok(v) => v, Err(e) => { eprintln!("slice job: {e}"); return ExitCode::FAILURE; } };
    let (mut triangles, _offset) =
        match vectra_cli::ingest_and_autocenter_mesh(&stl_bytes) { Ok(v) => v, Err(e) => { eprintln!("ingest: {e}"); return ExitCode::FAILURE; } };
    triangles.sort_unstable_by_key(|t| t.z_min_um());

    let gbnf = vectra_cli::SlmGbnfCompiler::compile_natural_language_to_json(intent);
    let (_iv, profile) = match vectra_cli::TwoStageIntentSolver::solve(&gbnf) { Ok(v) => v, Err(e) => { eprintln!("intent: {e:?}"); return ExitCode::FAILURE; } };
    let h_mm = (profile.layer_height_mm as f64).max(0.1);
    let n_top = profile.solid_layers_top as usize;
    let n_bottom = profile.solid_layers_bottom as usize;
    println!(
        "profile: h={h_mm} solid_layers_top={n_top} solid_layers_bottom={n_bottom} \
         perimeter_count={} outer_wall_width={} enable_solid_skin_detection={} \
         monotonic_top={} report.layer_count={}",
        profile.perimeter_count,
        profile.outer_wall_width_mm,
        profile.enable_solid_skin_detection,
        profile.enable_monotonic_top_surface,
        report.layer_count
    );

    let z_min_prod = triangles
        .iter()
        .map(|t| t.z_min_um() as f64 / 1000.0)
        .fold(f64::INFINITY, f64::min);
    let z_max_prod = triangles
        .iter()
        .map(|t| t.z_max_um() as f64 / 1000.0)
        .fold(f64::NEG_INFINITY, f64::max);
    let total_prod = ((z_max_prod - z_min_prod).max(h_mm) / h_mm).ceil().max(1.0) as usize;
    println!(
        "production grid: z_min={z_min_prod:.6} z_max={z_max_prod:.6} total_layers(prod)={total_prod}"
    );

    let mut layers: Vec<&tessera_export::LayerBeads> = report.layer_beads.iter().collect();
    layers.sort_by(|a, b| {
        a.z_mm
            .partial_cmp(&b.z_mm)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let total_layers = report.layer_count as usize;
    let z_min_audit = layers[0].z_mm - (layers[0].layer_index as f64 + 1.0) * h_mm;
    println!(
        "audit grid: layers[0] idx={} z={:.6} -> recovered z_min={:.6} (delta vs prod = {:.6} mm)",
        layers[0].layer_index,
        layers[0].z_mm,
        z_min_audit,
        z_min_audit - z_min_prod
    );
    let mut z_by_index: Vec<f64> = (0..total_layers)
        .map(|i| z_min_audit + (i as f64 + 1.0) * h_mm)
        .collect();
    for l in &layers {
        let i = l.layer_index as usize;
        if i < total_layers {
            z_by_index[i] = l.z_mm;
        }
    }
    // Plane check: prod grid vs audit-pinned grid.
    let mut plane_diffs = 0usize;
    for (i, &z_audit) in z_by_index.iter().enumerate().take(total_layers) {
        let zp = z_min_prod + (i as f64 + 1.0) * h_mm;
        if (zp - z_audit).abs() > 1e-9 {
            plane_diffs += 1;
            if plane_diffs <= 5 {
                println!("  PLANE DIFF layer {i}: prod z={zp:.6} audit z={z_audit:.6}");
            }
        }
    }
    println!(
        "plane diffs (prod grid vs audit-pinned grid) over {total_layers} layers: {plane_diffs}"
    );

    // Top-plane contours (production classifier planes), sliced once, monotonic.
    let mut prod_contours: Vec<Vec<PolygonContour2D>> = Vec::with_capacity(total_layers);
    let mut horizon = ActiveSweepPlaneHorizon::new();
    for &z in z_by_index.iter().take(total_layers) {
        let segs = horizon.advance_and_slice(&triangles, z);
        prod_contours.push(stitch_segments_topological_fixed_point(&segs));
    }

    let solid_pass = SolidLayersPass::new(SolidLayersConfig::new(n_top, n_bottom));

    let Some(layer) = layers
        .iter()
        .find(|l| l.layer_index == target && !l.beads.is_empty())
    else {
        eprintln!("layer {target} not found / empty");
        return ExitCode::from(2);
    };
    let idx = target as usize;
    let z_top = layer.z_mm;
    println!(
        "\n=== layer {target} z_top={z_top:.4} beads={} contours={} ===",
        layer.beads.len(),
        prod_contours[idx].len()
    );

    // Pipeline-style stacks (vectra-cli lib.rs:803-836): above[k]=layer i+1+k, air past top.
    let mut above_stack: Vec<Vec<PolygonContour2D>> = Vec::with_capacity(n_top);
    for k in 1..=n_top.max(1) {
        let ni = idx + k;
        above_stack.push(if ni < prod_contours.len() {
            prod_contours[ni].to_vec()
        } else {
            Default::default()
        });
    }
    let mut below_stack: Vec<Vec<PolygonContour2D>> = Vec::with_capacity(n_bottom);
    for k in 1..=n_bottom.max(1) {
        below_stack.push(if idx >= k {
            prod_contours[idx - k].to_vec()
        } else {
            Default::default()
        });
    }
    let clf_pipe = solid_pass.build_classifier(&above_stack, &below_stack, target);

    // Audit-style stacks (layer_proof_audit.rs:259-277).
    let mut above_planes = prod_contours.clone();
    for _ in 0..n_top {
        above_planes.push(Default::default());
    }
    let below_len = total_layers + 2 * n_bottom;
    let mut below_planes: Vec<Vec<PolygonContour2D>> = Vec::with_capacity(below_len);
    for q in 0..below_len {
        let l = (total_layers + n_bottom) as isize - 1 - q as isize;
        below_planes.push(if l >= 0 && (l as usize) < total_layers {
            prod_contours[l as usize].to_vec()
        } else {
            Default::default()
        });
    }
    let above_audit = &above_planes[idx + 1..idx + 1 + n_top];
    let below_off = total_layers + n_bottom - idx;
    let below_audit = &below_planes[below_off..below_off + n_bottom];
    let clf_audit = solid_pass.build_classifier(above_audit, below_audit, target);

    // (3) classifier agreement + mismatch dump over every infill-region bead segment.
    let mut disagree = 0usize;
    let mut mismatches = 0usize;
    let mut shown = 0usize;
    println!("\n--- per-segment check on layer {target} (audit clf vs pipeline clf) ---");
    for bead in &layer.beads {
        let skin = is_solid_skin_role(bead.role_tag);
        let sparse = is_sparse_infill_role(bead.role_tag);
        if !skin && !sparse {
            continue;
        }
        let n = bead.vertices.len();
        if n < 2 {
            continue;
        }
        let segs = if bead.is_closed_loop { n } else { n - 1 };
        let vertices = vectra_cli::materialize_bead_vertices(bead);
        for i in 0..segs {
            let a = &vertices[i];
            let b = &vertices[if i + 1 == n { 0 } else { i + 1 }];
            let mid = [0.5 * (a.x + b.x), 0.5 * (a.y + b.y)];
            let ka = clf_audit.kind_at(mid);
            let kp = clf_pipe.kind_at(mid);
            if ka != kp {
                disagree += 1;
            }
            let region_solid = ka != InfillRegionKind::SparseInternal;
            let matches = !(skin && !region_solid) && !(sparse && region_solid);
            if !matches {
                mismatches += 1;
                if skin && shown < 6 {
                    shown += 1;
                    let len = ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
                    println!(
                        "\nmismatch: [{}] seg {i} a=({:.3},{:.3}) b=({:.3},{:.3}) len={len:.3} mid=({:.3},{:.3})",
                        bead.role_tag, a.x, a.y, b.x, b.y, mid[0], mid[1]
                    );
                    println!(
                        "  kind_at: a={} q1={} MID={} q3={} b={}",
                        kind_str(clf_pipe.kind_at([a.x, a.y])),
                        kind_str(
                            clf_pipe.kind_at([a.x + 0.25 * (b.x - a.x), a.y + 0.25 * (b.y - a.y)])
                        ),
                        kind_str(ka),
                        kind_str(
                            clf_pipe.kind_at([a.x + 0.75 * (b.x - a.x), a.y + 0.75 * (b.y - a.y)])
                        ),
                        kind_str(clf_pipe.kind_at([b.x, b.y])),
                    );
                    // pipeline's own sample grid along this segment: step 0.20 mm from `a`
                    let ux = (b.x - a.x) / len;
                    let uy = (b.y - a.y) / len;
                    let ds = (profile.outer_wall_width_mm as f64 * 0.5).clamp(0.05, 0.20);
                    let mut line = String::with_capacity(64); line.push_str("  samples@0.20mm: ");
                    let mut k = 0.0;
                    while k <= len + 1e-9 {
                        let p = [a.x + k * ux, a.y + k * uy];
                        let _ = std::fmt::Write::write_fmt(&mut line, format_args!("{:.2}:{} ", k, kind_str(clf_pipe.kind_at(p))));
                        k += ds;
                    }
                    println!("{line}");
                    // contains vs contains_solid on above[0] at the midpoint
                    if !above_stack.is_empty() && !above_stack[0].is_empty() {
                        let any = above_stack[0]
                            .iter()
                            .any(|c| point_in_polygon_vertices(mid[0], mid[1], &c.vertices));
                        let depth = above_stack[0]
                            .iter()
                            .filter(|c| point_in_polygon_vertices(mid[0], mid[1], &c.vertices))
                            .count();
                        println!(
                            "  above[0] (layer {}) at mid: any-contains={any} depth={depth} contains_solid={}",
                            idx + 1,
                            depth % 2 == 1
                        );
                    }
                    // above[k] containment profile at mid
                    let mut prof = String::with_capacity(64); prof.push_str("  above[k] contains_solid at mid: ");
                    for (k, plane) in above_stack.iter().enumerate() {
                        let depth = plane
                            .iter()
                            .filter(|c| point_in_polygon_vertices(mid[0], mid[1], &c.vertices))
                            .count();
                        let _ = std::fmt::Write::write_fmt(&mut prof, format_args!("k{k}={} ", depth % 2 == 1));
                    }
                    println!("{prof}");
                    let mut prof = String::with_capacity(64); prof.push_str("  below[k] contains_solid at mid: ");
                    for (k, plane) in below_stack.iter().enumerate() {
                        let empty = plane.is_empty();
                        let depth = plane
                            .iter()
                            .filter(|c| point_in_polygon_vertices(mid[0], mid[1], &c.vertices))
                            .count();
                        let _ = std::fmt::Write::write_fmt(&mut prof, format_args!(
                            "k{k}={} ",
                            if empty { false } else { depth % 2 == 1 }
                        ));
                    }
                    println!("{prof}");
                }
            }
        }
    }
    println!("\nclassifier disagreements (audit vs pipeline stacks) at midpoints: {disagree}");
    println!("skin/sparse bead-segment mismatches on layer {target}: {mismatches}");

    // (6) re-run the pipeline's own skin pass on the reconstructed infill_poly
    // (pipeline.rs:1486 infill_boundary from gen_walls(&eff_contour); EFC shrink
    // is 0 for layer >= 3, adhesion.rs:708-713 with l_input_layers=3).
    let efc = tessera_slicer::adhesion::ElephantFootCompensator::new_robust_default();
    let efc_shrink = efc.compute_layer_shrink_mm(target);
    println!("\n--- pipeline skin-pass re-run on layer {target} (efc_shrink={efc_shrink:.4}) ---");
    let width = profile.outer_wall_width_mm as f64;
    let mut emitted = 0usize;
    let mut emitted_mismatch = 0usize;
    for c in &prod_contours[idx] {
        if c.signed_area_mm2 <= 0.0 {
            continue; // hole contours get no skin in the pipeline (pipeline.rs:1447)
        }
        // crude depth-0 test: not contained in any strictly larger contour
        let inside_other = prod_contours[idx].iter().any(|o| {
            o.signed_area_mm2.abs() > c.signed_area_mm2.abs() + 1e-9
                && c.vertices
                    .iter()
                    .all(|v| point_in_polygon_vertices(v[0], v[1], &o.vertices))
        });
        if inside_other {
            continue;
        }
        let eff_opt = if efc_shrink > 1e-4 {
            c.offset_inward(efc_shrink)
        } else {
            None
        };
        let eff = eff_opt.as_ref().unwrap_or(c);
        let (_perims, infill_boundary) =
            generate_multiwall_perimeters(&eff, profile.perimeter_count as usize, width);
        let poly = infill_boundary.as_ref().unwrap_or(eff);
        let skin = solid_pass.generate_classified_infill_multilayer_with(
            &clf_pipe, &poly, z_top, target, h_mm, width,
        );
        for bead in &skin {
            emitted += 1;
            let n = bead.vertices.len();
            let segs = if bead.is_closed_loop { n } else { n - 1 };
            let vertices = vectra_cli::materialize_bead_vertices(bead);
            for i in 0..segs {
                let a = &vertices[i];
                let b = &vertices[if i + 1 == n { 0 } else { i + 1 }];
                let mid = [0.5 * (a.x + b.x), 0.5 * (a.y + b.y)];
                if clf_pipe.kind_at(mid) == InfillRegionKind::SparseInternal {
                    emitted_mismatch += 1;
                    if emitted_mismatch <= 5 {
                        println!(
                            "  emitted [{}] seg {i} mid=({:.3},{:.3}) kind_at(mid)=SPARSE  a=({:.3},{:.3}) b=({:.3},{:.3})",
                            bead.role_tag, mid[0], mid[1], a.x, a.y, b.x, b.y
                        );
                    }
                }
            }
        }
    }
    println!("pipeline re-run emitted skin beads: {emitted}, of which seg-midpoints classify SPARSE: {emitted_mismatch}");

    // Also: does the audit's mid-plane grid (all_contours) differ from prod grid
    // at this layer? (the Q4 census planes vs classifier planes)
    let z_mid = z_top - 0.5 * h_mm;
    let mut h_mid = ActiveSweepPlaneHorizon::new();
    // advance monotonic horizon to just below z_mid is not possible without
    // re-slicing all planes; just note the plane separation:
    println!("\nnote: audit Q4 census planes are mid-plane (z_top-0.5h={:.4}); classifier planes are top-plane z_top={:.4}", z_mid, z_top);
    let _ = &mut h_mid;

    ExitCode::SUCCESS
}
