use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

#[test]
fn vir_vs_mesh_prusa_vs_mesh_vir_vs_prusa_benchy() {
    let repo_root = env::var("CARGO_MANIFEST_DIR")
        .unwrap_or_else(|_| "/home/fff/vectrafw-tesseraslice".to_string());
    let stl_path = Path::new(&repo_root).join("../../tests/fixtures/3d_benchy.stl");
    let gcode_path =
        Path::new(&repo_root).join("../../tests/fixtures/3d_benchy_prusa_no_skirt.gcode");

    // Mesh bbox
    let (triangles, _) =
        vectra_cli::ingest_and_autocenter_mesh_from_path(&stl_path).expect("ingest");
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut min_z = f64::INFINITY;
    let mut max_z = f64::NEG_INFINITY;
    for tri in &triangles {
        let v0 = tri.v0;
        let v1 = tri.v1;
        let v2 = tri.v2;
        for v in [v0, v1, v2] {
            let x = v[0] as f64 * 0.004;
            let y = v[1] as f64 * 0.004;
            let z = v[2] as f64 * 0.004;
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
            min_z = min_z.min(z);
            max_z = max_z.max(z);
        }
    }

    // VIR bbox
    let intent = "fast prototype, structural";
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let report =
        vectra_cli::run_stl_to_vectra_ir_slice_job_from_path(&stl_path, intent).expect("slice");
    let mut vir_min_x = f64::INFINITY;
    let mut vir_max_x = f64::NEG_INFINITY;
    let mut vir_min_y = f64::INFINITY;
    let mut vir_max_y = f64::NEG_INFINITY;
    let mut vir_min_z = f64::INFINITY;
    let mut vir_max_z = f64::NEG_INFINITY;
    for (li, layer) in report.vir_layers.iter().enumerate() {
        let start = layer.first_packet as usize;
        let end = start + layer.packet_count as usize;
        let mut l_min_x = f64::INFINITY;
        let mut l_max_x = f64::NEG_INFINITY;
        let mut l_min_y = f64::INFINITY;
        let mut l_max_y = f64::NEG_INFINITY;
        for (_pi, pkt) in report.spline_packets[start..end].iter().enumerate() {
            let role = pkt.reserved_pad;
            if role == 6 || role == 8 || role == 9 || role == 10 {
                continue;
            }
            for i in 0..=8 {
                let u = i as f32 / 8.0;
                let p = pkt.eval_position(u);
                let x = p[0] as f64;
                let y = p[1] as f64;
                let z = p[2] as f64;
                l_min_x = l_min_x.min(x);
                l_max_x = l_max_x.max(x);
                l_min_y = l_min_y.min(y);
                l_max_y = l_max_y.max(y);
                vir_min_x = vir_min_x.min(x);
                vir_max_x = vir_max_x.max(x);
                vir_min_y = vir_min_y.min(y);
                vir_max_y = vir_max_y.max(y);
                vir_min_z = vir_min_z.min(z);
                vir_max_z = vir_max_z.max(z);
            }
        }
        if li < 5
            || l_min_x < min_x - 0.1
            || l_max_x > max_x + 0.1
            || l_min_y < min_y - 0.1
            || l_max_y > max_y + 0.1
        {
            println!("Layer {}: VIR X [{:.3},{:.3}] Y [{:.3},{:.3}]  Mesh X [{:.3},{:.3}] Y [{:.3},{:.3}]  dXmin {:.3} dXmax {:.3} dYmin {:.3} dYmax {:.3}",
                li, l_min_x, l_max_x, l_min_y, l_max_y, min_x, max_x, min_y, max_y,
                l_min_x - min_x, max_x - l_max_x, l_min_y - min_y, max_y - l_max_y);
        }
    }

    // PrusaSlicer G-code bbox - we now have a generated fixture
    let mut gcode_min_x = f64::INFINITY;
    let mut gcode_max_x = f64::NEG_INFINITY;
    let mut gcode_min_y = f64::INFINITY;
    let mut gcode_max_y = f64::NEG_INFINITY;
    let mut gcode_min_z = f64::INFINITY;
    let mut gcode_max_z = f64::NEG_INFINITY;
    if gcode_path.exists() {
        let file = File::open(&gcode_path).expect("open gcode");
        let reader = BufReader::new(file);
        let mut cur_x = 0.0f64;
        let mut cur_y = 0.0f64;
        let mut cur_z = 0.0f64;
        for line in reader.lines() {
            let l = line.unwrap();
            let l = l.trim();
            if l.starts_with(';') || l.is_empty() {
                continue;
            }
            let parts: Vec<&str> = l.split_whitespace().collect();
            if parts[0] == "G1" {
                let mut e_val: Option<f64> = None;
                for p in &parts[1..] {
                    if let Some(v) = p.strip_prefix('E') {
                        e_val = v.parse().ok();
                    }
                    if let Some(v) = p.strip_prefix('X') {
                        cur_x = v.parse().unwrap_or(cur_x);
                    }
                    if let Some(v) = p.strip_prefix('Y') {
                        cur_y = v.parse().unwrap_or(cur_y);
                    }
                    if let Some(v) = p.strip_prefix('Z') {
                        cur_z = v.parse().unwrap_or(cur_z);
                    }
                }
                if let Some(e) = e_val {
                    if e > 0.0 && cur_z >= 0.35 {
                        gcode_min_x = gcode_min_x.min(cur_x);
                        gcode_max_x = gcode_max_x.max(cur_x);
                        gcode_min_y = gcode_min_y.min(cur_y);
                        gcode_max_y = gcode_max_y.max(cur_y);
                        gcode_min_z = gcode_min_z.min(cur_z);
                        gcode_max_z = gcode_max_z.max(cur_z);
                    }
                }
            }
        }
    }

    // Print deltas
    println!(
        "Mesh bbox: X [{:.3},{:.3}] Y [{:.3},{:.3}] Z [{:.3},{:.3}]",
        min_x, max_x, min_y, max_y, min_z, max_z
    );
    println!(
        "VIR  bbox: X [{:.3},{:.3}] Y [{:.3},{:.3}] Z [{:.3},{:.3}]",
        vir_min_x, vir_max_x, vir_min_y, vir_max_y, vir_min_z, vir_max_z
    );
    if gcode_path.exists() {
        // Align G-code bbox to mesh origin by matching centers
        let mesh_cx = (min_x + max_x) / 2.0;
        let mesh_cy = (min_y + max_y) / 2.0;
        let gcode_cx = (gcode_min_x + gcode_max_x) / 2.0;
        let gcode_cy = (gcode_min_y + gcode_max_y) / 2.0;
        let dx = mesh_cx - gcode_cx;
        let dy = mesh_cy - gcode_cy;
        let gcode_min_x_aligned = gcode_min_x + dx;
        let gcode_max_x_aligned = gcode_max_x + dx;
        let gcode_min_y_aligned = gcode_min_y + dy;
        let gcode_max_y_aligned = gcode_max_y + dy;
        println!(
            "GCODE bbox: X [{:.3},{:.3}] Y [{:.3},{:.3}] Z [{:.3},{:.3}]",
            gcode_min_x, gcode_max_x, gcode_min_y, gcode_max_y, gcode_min_z, gcode_max_z
        );
        println!(
            "GCODE bbox aligned to mesh origin: X [{:.3},{:.3}] Y [{:.3},{:.3}]",
            gcode_min_x_aligned, gcode_max_x_aligned, gcode_min_y_aligned, gcode_max_y_aligned
        );
        let mesh_w = max_x - min_x;
        let vir_w = vir_max_x - vir_min_x;
        let gcode_w = gcode_max_x - gcode_min_x;
        println!(
            "Width Mesh: {:.3} mm, VIR: {:.3} mm, GCODE: {:.3} mm",
            mesh_w, vir_w, gcode_w
        );
        let vir_vs_mesh_x = (vir_min_x - min_x).abs().max((max_x - vir_max_x).abs());
        let vir_vs_gcode_x = ((vir_min_x - gcode_min_x_aligned).abs()
            + (vir_max_x - gcode_max_x_aligned).abs())
            / 2.0;
        println!("Delta VIR vs Mesh X edge: {:.3} mm", vir_vs_mesh_x);
        println!(
            "Delta VIR vs GCODE X edge aligned: {:.3} mm",
            vir_vs_gcode_x
        );
    }

    // Collect ALL violations instead of panicking on first — gives a complete
    // picture of drift across layers for debugging (BROKEN-004).
    let tol = 0.5;
    let mut violations: Vec<(u32, f64, f64, f64, f64, f64, usize)> = Vec::new();
    for (li, layer) in report.vir_layers.iter().enumerate() {
        let start = layer.first_packet as usize;
        let end = start + layer.packet_count as usize;
        for (pi, pkt) in report.spline_packets[start..end].iter().enumerate() {
            // Skirt (role 9) and Brim (role 8) intentionally print outside the part mesh
            let role = pkt.reserved_pad;
            if role == 6 || role == 8 || role == 9 || role == 10 {
                continue;
            }
            for i in 0..=8 {
                let u = i as f32 / 8.0;
                let p = pkt.eval_position(u);
                let x = p[0] as f64;
                let y = p[1] as f64;
                let z = p[2] as f64;
                if x < min_x - tol || x > max_x + tol || y < min_y - tol || y > max_y + tol {
                    violations.push((li as u32, x, y, z, min_x, max_x, pi));
                }
            }
        }
    }

    if !violations.is_empty() {
        println!(
            "\n=== {} VIR violations outside mesh +/- {:.1} mm tolerance ===",
            violations.len(),
            tol
        );
        for (l, x, y, z, mnx, mxx, pi) in &violations {
            let dx_min = (mnx - x).abs();
            let dx_max = (mxx - x).abs();
            println!("  Layer {} pkt {}: x={:.4} y={:.4} z={:.4}  mesh X[{:.3},{:.3}]  dx_min={:.4} dx_max={:.4}",
                l, pi, x, y, z, mnx, mxx, dx_min, dx_max);
        }
    }

    // Basic sanity: VIR should stay within mesh + 0.5 mm tolerance
    assert!(
        violations.is_empty(),
        "VIR out of mesh bounds: {} violations (see details above)",
        violations.len()
    );
    assert!(
        vir_min_x >= min_x - tol && vir_max_x <= max_x + tol,
        "VIR X out of mesh bounds"
    );
    assert!(
        vir_min_y >= min_y - tol && vir_max_y <= max_y + tol,
        "VIR Y out of mesh bounds"
    );
}
