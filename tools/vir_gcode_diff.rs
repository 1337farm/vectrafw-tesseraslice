use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let repo = "/home/fff/vectrafw-tesseraslice";
    let stl = format!("{}/tests/fixtures/3d_benchy.stl", repo);
    let gcode = format!("{}/tests/fixtures/3d_benchy_prusa_no_skirt.gcode", repo);
    // Run slicer
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let report = vectra_cli::run_stl_to_vectra_ir_slice_job_from_path(
        Path::new(&stl),
        "fast prototype, structural",
    )
    ?;
    // Load gcode points per Z (keyed by microns as i64 to avoid f32 Eq/Hash issues)
    let mut gcode_by_z: HashMap<i64, Vec<(f64, f64)>> = HashMap::new();
    let file = File::open(&gcode)?;
    let reader = BufReader::new(file);
    let mut cur_x = 0.0f64;
    let mut cur_y = 0.0f64;
    let mut cur_z = 0.0f64;
    for line in reader.lines() {
        let l = line?;
        let l = l.trim();
        if l.starts_with(';') || l.is_empty() {
            continue;
        }
        let parts = l.split_whitespace().collect::<Vec<&str>>();
        if parts.is_empty() {
            continue;
        }
        if parts[0] == "G1" {
            let mut e_opt = None;
            for p in &parts[1..] {
                if p.starts_with('X') {
                    cur_x = p[1..].parse().unwrap_or(cur_x);
                } else if p.starts_with('Y') {
                    cur_y = p[1..].parse().unwrap_or(cur_y);
                } else if p.starts_with('Z') {
                    cur_z = p[1..].parse().unwrap_or(cur_z);
                } else if p.starts_with('E') {
                    e_opt = Some(p[1..].parse().unwrap_or(0.0));
                }
            }
            if let Some(e) = e_opt {
                if e > 0.0 && cur_z >= 0.35 {
                    let z_key_microns = (cur_z * 1000.0).round() as i64;
                    gcode_by_z
                        .entry(z_key_microns)
                        .or_default()
                        .push((cur_x, cur_y));
                }
            }
        }
    }
    // Align gcode to mesh by center
    // Compute mesh bbox
    let (tris, _) = vectra_cli::ingest_and_autocenter_mesh_from_path(Path::new(&stl))?;
    let mut minx = f64::INFINITY;
    let mut maxx = f64::NEG_INFINITY;
    let mut miny = f64::INFINITY;
    let mut maxy = f64::NEG_INFINITY;
    for tri in &tris {
        for v in [tri.v0, tri.v1, tri.v2] {
            let x = v[0] as f64 * 0.004;
            let y = v[1] as f64 * 0.004;
            minx = minx.min(x);
            maxx = maxx.max(x);
            miny = miny.min(y);
            maxy = maxy.max(y);
        }
    }
    let mesh_cx = (minx + maxx) / 2.0;
    let mesh_cy = (miny + maxy) / 2.0;
    // Compute gcode center from all points
    let mut gx_sum = 0.0;
    let mut gy_sum = 0.0;
    let mut gc = 0.0;
    for v in gcode_by_z.values() {
        for (x, y) in v {
            gx_sum += x;
            gy_sum += y;
            gc += 1.0;
        }
    }
    let gcx = gx_sum / gc;
    let gcy = gy_sum / gc;
    let dx = mesh_cx - gcx;
    let dy = mesh_cy - gcy;
    println!("Alignment dx={:.3} dy={:.3}", dx, dy);
    // Compare per layer
    let mut max_delta = 0.0;
    let mut vir_pts = Vec::new();
    for (li, layer) in report.vir_layers.iter().enumerate() {
        let z_mm = layer.z_nm as f64 / 1_000_000.0;
        let z_key_microns = (z_mm * 1000.0).round() as i64;
        // Find nearest gcode z
        let gz = gcode_by_z
            .keys()
            .copied()
            .min_by(|a, b| {
                let da = (*a as f64 - z_key_microns as f64).abs();
                let db = (*b as f64 - z_key_microns as f64).abs();
                da.total_cmp(&db)
            })
            .unwrap_or(z_key_microns);
        if let Some(pts) = gcode_by_z.get(&gz) {
            let start = layer.first_packet as usize;
            let end = start + layer.packet_count as usize;
            vir_pts.clear();
            for pkt in &report.spline_packets[start..end] {
                for i in 0..=8 {
                    let u = i as f32 / 8.0;
                    let p = pkt.eval_position(u);
                    vir_pts.push((p[0] as f64, p[1] as f64));
                }
            }
            // Simple bbox diff
            if vir_pts.is_empty() {
                continue;
            }
            let mut vminx = f64::INFINITY;
            let mut vmaxx = f64::NEG_INFINITY;
            let mut vminy = f64::INFINITY;
            let mut vmaxy = f64::NEG_INFINITY;
            for (x, y) in &vir_pts {
                vminx = vminx.min(*x);
                vmaxx = vmaxx.max(*x);
                vminy = vminy.min(*y);
                vmaxy = vmaxy.max(*y);
            }
            let mut gminx = f64::INFINITY;
            let mut gmaxx = f64::NEG_INFINITY;
            let mut gminy = f64::INFINITY;
            let mut gmaxy = f64::NEG_INFINITY;
            for (x, y) in pts {
                let ax = x + dx;
                let ay = y + dy;
                gminx = gminx.min(ax);
                gmaxx = gmaxx.max(ax);
                gminy = gminy.min(ay);
                gmaxy = gmaxy.max(ay);
            }
            let dx1 = (vminx - gminx).abs().max((vmaxx - gmaxx).abs());
            let dy1 = (vminy - gminy).abs().max((vmaxy - gmaxy).abs());
            let d = dx1.max(dy1);
            if d > max_delta {
                max_delta = d;
            }
            if li < 5 || d > 0.5 {
                println!(
                    "Layer {} z={:.3} VIR X [{:.3},{:.3}] GCODE X [{:.3},{:.3}] delta {:.3}",
                    li, z_mm, vminx, vmaxx, gminx, gmaxx, d
                );
            }
        }
    }
    println!("Max layer bbox delta {:.3} mm", max_delta);
    Ok(())
}
