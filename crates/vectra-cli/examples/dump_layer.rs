//! Debug tool: slice an STL and dump one layer's beads (role, closed flag, vertices) as TSV.
//! Usage: cargo run --release -p vectra-cli --example dump_layer -- <stl> <layer> [intent]
use std::fs;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let stl = fs::read(&a[1]).expect("read stl");
    let want: u32 = a[2].parse().unwrap();
    let intent = a.get(3).map(|s| s.as_str()).unwrap_or("fast prototype, structural");
    let r = vectra_cli::run_stl_to_vectra_ir_slice_job_streaming(&stl, intent, None::<fn(&str)>).expect("slice");
    eprintln!("layers={} layer_beads={}", r.layer_count, r.layer_beads.len());
    for lb in &r.layer_beads {
        let mut counts: std::collections::BTreeMap<&str, usize> = Default::default();
        for b in &lb.beads { *counts.entry(b.role_tag).or_default() += 1; }
        eprintln!("layer {} z={:.2}: {:?}", lb.layer_index, lb.z_mm, counts);
        if lb.layer_index != want { continue; }
        for (i, b) in lb.beads.iter().enumerate() {
            let pts: Vec<String> = b.vertices.iter().map(|v| format!("{:.2},{:.2}", v.x, v.y)).collect();
            println!("{}\t{}\t{}\t{}\t{}", i, b.role_tag, b.is_closed_loop, b.vertices.len(), pts.join(" "));
        }
    }
}
