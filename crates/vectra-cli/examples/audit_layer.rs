//! Independent layer audit (BROKEN-005): does any *model* extrusion midpoint land
//! in a void or outside the part's hull?
//!
//! Cross-sections are rebuilt from the mesh, so this does not trust the pipeline's
//! wall classification. Off-part roles (support, bridge, adhesion skirt/brim/raft,
//! fins, aero, purge) are reported but never counted as defects — they are generated
//! around the part or across voids by design (same predicate as the generating-pass
//! veto and the 3D audit).
//!
//! Usage:
//!   cargo run -p vectra-cli --example audit_layer -- <stl> <layer> [intent]
//!   cargo run -p vectra-cli --example audit_layer -- <stl> all   [intent]
//!
//! `all` exits 1 when a model role has a midpoint in a void or outside the hull.

use std::{env, fs};

use vectra_cli::layer_audit::{audit_stl, is_off_part_role};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    let stl_bytes = fs::read(&args[1])?;
    let want = args.get(2).ok_or("layer number or 'all'")?.clone();
    let intent = args
        .get(3)
        .map(|s| s.as_str())
        .unwrap_or("fast prototype, structural");

    let only = if want == "all" {
        None
    } else {
        Some(
            want.parse::<u32>()
                .map_err(|_| "layer must be a number or 'all'")?,
        )
    };
    let all = only.is_none();

    let summary = audit_stl(&stl_bytes, intent, only)?;

    println!(
        "layers_audited={} in_void={:?} outside_hull={:?}",
        summary.layers_audited, summary.in_void, summary.outside_hull
    );
    let model_in_void: Vec<_> = summary
        .in_void
        .iter()
        .filter(|(r, _)| !is_off_part_role(r))
        .collect();
    let model_outside: Vec<_> = summary
        .outside_hull
        .iter()
        .filter(|(r, _)| !is_off_part_role(r))
        .collect();
    println!("model roles in_void={model_in_void:?} outside_hull={model_outside:?}");
    for e in &summary.examples {
        println!("  {e}");
    }

    if !all {
        return Ok(());
    }

    let (in_void, outside) = summary.model_totals();
    if in_void == 0 && outside == 0 {
        println!("BROKEN-005-AUDIT PASS");
    } else {
        println!("BROKEN-005-AUDIT FAIL model_midpoints_in_void={in_void} outside_hull={outside}");
        std::process::exit(1);
    }
    Ok(())
}
