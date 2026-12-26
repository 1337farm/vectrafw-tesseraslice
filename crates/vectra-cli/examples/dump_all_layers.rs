//! Dump EVERY layer's beads (role, closed flag, vertices) as one TSV, for
//! full-print diffing against a reference slicer (scripts/diff_print_vs_prusa.py).
//!
//! Columns: layer, z_mm, bead_idx, role_tag, is_closed, vertex_count, "x,y x,y ..."
//!
//! Usage: cargo run --release -p vectra-cli --example dump_all_layers -- <stl> [intent]

use std::fs;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Full bead sample for every layer (bounded-sample default would hide most layers).
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let a: Vec<String> = std::env::args().collect();
    let stl = fs::read(&a[1])?;
    let intent = a
        .get(2)
        .map(|s| s.as_str())
        .unwrap_or("fast prototype, structural");
    let gbnf = vectra_cli::SlmGbnfCompiler::compile_natural_language_to_json(intent);
    let (_iv, profile) = vectra_cli::TwoStageIntentSolver::solve(&gbnf).map_err(|e| format!("intent: {e:?}"))?;
    eprintln!(
        "profile: layer_h={:.3} outer_w={:.2} inner_w={:.2} perimeters={} solid_top={} solid_bottom={}",
        profile.layer_height_mm,
        profile.outer_wall_width_mm,
        profile.inner_wall_width_mm,
        profile.perimeter_count,
        profile.solid_layers_top,
        profile.solid_layers_bottom
    );
    let r = vectra_cli::run_stl_to_vectra_ir_slice_job_streaming(&stl, intent, None::<fn(&str)>)
        ?;
    eprintln!(
        "layers={} layer_beads={}",
        r.layer_count,
        r.layer_beads.len()
    );
    for lb in &r.layer_beads {
        for (i, b) in lb.beads.iter().enumerate() {
            print!(
                "{}\t{:.3}\t{}\t{}\t{}\t{}\t",
                lb.layer_index,
                lb.z_mm,
                i,
                b.role_tag,
                b.is_closed_loop,
                b.vertices.len()
            );
            for (vi, v) in vectra_cli::materialize_bead_vertices(b).iter().enumerate() {
                if vi > 0 {
                    print!(" ");
                }
                print!("{:.3},{:.3}", v.x, v.y);
            }
            println!();
        }
    }
    Ok(())
}
