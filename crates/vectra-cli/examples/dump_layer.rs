//! Debug tool: slice an STL and dump one layer's beads (role, closed flag, vertices) as TSV.
//! Usage: cargo run --release -p vectra-cli --example dump_layer -- <stl> <layer> [intent]
use std::fs;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Return ALL layers in report.layer_beads (not just the bounded sample)
    // so middle layers can be dumped too.
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let a: Vec<String> = std::env::args().collect();
    let stl = fs::read(&a[1])?;
    let want: u32 = a[2].parse()?;
    let intent = a
        .get(3)
        .map(|s| s.as_str())
        .unwrap_or("fast prototype, structural");
    let gbnf = vectra_cli::SlmGbnfCompiler::compile_natural_language_to_json(intent);
    let (_iv, profile) = vectra_cli::TwoStageIntentSolver::solve(&gbnf).map_err(|e| format!("intent: {e:?}"))?;
    eprintln!(
        "profile: layer_h={:.3} outer_w={:.2} inner_w={:.2} perimeters={} brick={} solid_top={} solid_bottom={}",
        profile.layer_height_mm,
        profile.outer_wall_width_mm,
        profile.inner_wall_width_mm,
        profile.perimeter_count,
        profile.enable_brick_stacking,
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
    let mut found = false;
    for lb in &r.layer_beads {
        let mut counts: std::collections::BTreeMap<&str, usize> = Default::default();
        for b in &lb.beads {
            *counts.entry(b.role_tag).or_default() += 1;
        }
        eprintln!("layer {} z={:.2}: {:?}", lb.layer_index, lb.z_mm, counts);
        if lb.layer_index != want {
            continue;
        }
        found = true;
        for (i, b) in lb.beads.iter().enumerate() {
            print!(
                "{}\t{}\t{}\t{}\t",
                i,
                b.role_tag,
                b.is_closed_loop,
                b.vertices.len()
            );
            for (vi, v) in vectra_cli::materialize_bead_vertices(b).iter().enumerate() {
                if vi > 0 {
                    print!(" ");
                }
                print!("{:.2},{:.2}", v.x, v.y);
            }
            println!();
        }
    }
    if !found {
        eprintln!(
            "error: layer {want} not found (layers={} beads={}); slice produced no toolpaths there or index out of range",
            r.layer_count,
            r.layer_beads.len()
        );
        std::process::exit(2);
    }
    Ok(())
}
