//! Census audit (telemetry only): mesh watertight summary, never fails the slice.
//!
//! Usage:
//!   cargo run -p vectra-cli --example census_audit -- <stl>
//!
//! Reads STL bytes, ingests via `vectra_cli::ingest_and_autocenter_mesh`,
//! runs `tessera_slicer::census::census_triangles`, and prints the census
//! summary plus the repair mode for the default skin width (0.42 mm).
//! Telemetry only: always exits 0 on success, even for open / soup meshes.
//! Missing file or unreadable / bad STL exits 2.

use std::fs;
use std::process::ExitCode;

use tessera_slicer::census::{census_triangles, mode_for};

/// Default skin width (mm) used for the mode verdict.
const SKIN_WIDTH_MM: f64 = 0.42;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: census_audit -- <stl>");
        return ExitCode::from(2);
    }
    let stl_path = &args[1];
    let stl_bytes = fs::read(stl_path).unwrap_or_else(|e| {
        eprintln!("error: cannot read {stl_path}: {e}");
        std::process::exit(2);
    });

    let (triangles, _offset) =
        vectra_cli::ingest_and_autocenter_mesh(&stl_bytes).unwrap_or_else(|e| {
            eprintln!("error: ingest failed for {stl_path}: {e}");
            std::process::exit(2);
        });

    let census = census_triangles(&triangles);
    let mode = mode_for(&census, SKIN_WIDTH_MM);
    println!(
        "triangles={} undirected_edges={} open_edges={} nonmanifold_edges={} degenerate_tris={} mode={}",
        census.triangles,
        census.undirected_edges,
        census.open_edges,
        census.nonmanifold_edges,
        census.degenerate_tris,
        mode,
    );
    ExitCode::SUCCESS
}
