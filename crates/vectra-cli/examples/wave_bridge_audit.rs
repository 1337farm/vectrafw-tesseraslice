//! Wave-order (outside-in) bridge travel audit — measurement only.
//!
//! Slices an STL, collects every `Bridge::Line` bead, and reports per-layer
//! bridge span counts plus total bridge extrusion length (polyline chord sum).
//! It then compares two visit orders over the SAME beads without changing any
//! slicing behavior:
//!   - raster: as-sliced bead order,
//!   - wave:   `tessera_slicer::bridge_futures::order_outside_in(n)` order.
//! For each order it sums the travel distance between consecutive bead
//! endpoints (last point of one bead to first point of the next) and prints
//! both lengths plus the delta (wave − raster).
//!
//! Usage: `cargo run -p vectra-cli --example wave_bridge_audit -- <stl> [intent]`
//!
//! Exit codes: 0 on success (including the no-bridge case, which prints
//! zeros); 2 on bad args, STL read failure, or slice failure.

use tessera_slicer::bridge_futures::order_outside_in;
use tessera_slicer::ecs_world::BeadVertex;

/// Polyline chord sum of one bead's vertices (3D Euclidean), in mm.
fn chord_len_mm(verts: &[BeadVertex]) -> f64 {
    let mut len = 0.0;
    for w in verts.windows(2) {
        let dx = w[1].x - w[0].x;
        let dy = w[1].y - w[0].y;
        let dz = w[1].z - w[0].z;
        len += (dx * dx + dy * dy + dz * dz).sqrt();
    }
    len
}

/// (first point, last point) of a bead; `None` when the bead has no vertices.
fn endpoints(verts: &[BeadVertex]) -> Option<([f64; 3], [f64; 3])> {
    let first = verts.first()?;
    let last = verts.last()?;
    Some(([first.x, first.y, first.z], [last.x, last.y, last.z]))
}

fn dist_mm(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Travel over beads visited in `order` (indices into `ends`): sum of the
/// last-point[i] → first-point[i+1] hops. Fewer than 2 beads → 0.
fn travel_for_order(ends: &[([f64; 3], [f64; 3])], order: &[usize]) -> f64 {
    let mut total = 0.0;
    for w in order.windows(2) {
        let prev_last = ends[w[0]].1;
        let next_first = ends[w[1]].0;
        total += dist_mm(prev_last, next_first);
    }
    total
}

fn main() {
    // Return ALL layers in report.layer_beads (not just the bounded sample)
    // so bridge spans on middle layers are counted too.
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");

    let mut args = std::env::args().skip(1);
    let Some(stl_path) = args.next() else {
        eprintln!("usage: wave_bridge_audit <stl> [intent]");
        std::process::exit(2);
    };
    let intent = args
        .next()
        .unwrap_or_else(|| "fast prototype, structural".to_string());

    let stl_bytes = match std::fs::read(&stl_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("wave_bridge_audit: failed to read STL '{stl_path}': {e}");
            std::process::exit(2);
        }
    };

    let report = match vectra_cli::run_stl_to_vectra_ir_slice_job(&stl_bytes, &intent) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("wave_bridge_audit: slice failed: {e}");
            std::process::exit(2);
        }
    };

    println!("=== wave_bridge_audit ===");
    println!("stl: {stl_path}");
    println!("intent: {intent:?}");
    println!(
        "layers: {} layer_beads: {}",
        report.layer_count,
        report.layer_beads.len()
    );

    let mut total_spans: usize = 0;
    let mut total_len_mm = 0.0;
    let mut raster_total_mm = 0.0;
    let mut wave_total_mm = 0.0;
    let mut bridge_layers: usize = 0;

    for layer in &report.layer_beads {
        let bridges: Vec<_> = layer
            .beads
            .iter()
            .filter(|b| b.role_tag == "Bridge::Line")
            .collect();
        if bridges.is_empty() {
            continue;
        }
        bridge_layers += 1;
        let count = bridges.len();
        let mut len_mm = 0.0;
        let mut ends: Vec<([f64; 3], [f64; 3])> = Vec::with_capacity(count);
        for b in &bridges {
            let vertices = vectra_cli::materialize_bead_vertices(b);
            len_mm += chord_len_mm(&vertices);
            if let Some(e) = endpoints(&vertices) {
                ends.push(e);
            }
        }
        // Raster = as-sliced order; wave = outside-in reorder of the same beads.
        let raster: Vec<usize> = (0..ends.len()).collect();
        let wave = order_outside_in(ends.len());
        let raster_mm = travel_for_order(&ends, &raster);
        let wave_mm = travel_for_order(&ends, &wave.indices);
        println!(
            "layer {} z={:.3}: spans={} bridge_length_mm={:.3} raster_travel_mm={:.3} wave_travel_mm={:.3} delta_mm={:.3}",
            layer.layer_index,
            layer.z_mm,
            count,
            len_mm,
            raster_mm,
            wave_mm,
            wave_mm - raster_mm
        );
        total_spans += count;
        total_len_mm += len_mm;
        raster_total_mm += raster_mm;
        wave_total_mm += wave_mm;
    }

    println!("bridge_layers={bridge_layers}");
    println!("total_bridge_spans={total_spans}");
    println!("total_bridge_length_mm={total_len_mm:.3}");
    println!("raster_travel_mm={raster_total_mm:.3}");
    println!("wave_travel_mm={wave_total_mm:.3}");
    println!(
        "delta_mm={:.3} (wave - raster)",
        wave_total_mm - raster_total_mm
    );
    if total_spans == 0 {
        println!("no bridges found");
    }
}
