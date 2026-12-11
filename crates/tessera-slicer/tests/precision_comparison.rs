use std::collections::BTreeMap;
use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

/// Center-line tolerance tightened from 0.50 mm -> 0.41 mm (CLAIM-200 / CLAIM-1135).
const CENTERLINE_TOL_MM: f64 = 0.41;
/// Maximum allowed Z gap when pairing a VIR layer to a PrusaSlicer G-code layer (CLAIM-197/201).
const MAX_Z_MATCH_GAP_MM: f64 = 0.25;

#[derive(Clone, Copy, Debug)]
struct Bbox2D {
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
}

impl Bbox2D {
    fn empty() -> Self {
        Self {
            min_x: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            min_y: f64::INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }

    fn include(&mut self, x: f64, y: f64) {
        self.min_x = self.min_x.min(x);
        self.max_x = self.max_x.max(x);
        self.min_y = self.min_y.min(y);
        self.max_y = self.max_y.max(y);
    }

    fn is_valid(&self) -> bool {
        self.min_x <= self.max_x && self.min_y <= self.max_y
    }

    fn shifted(&self, dx: f64, dy: f64) -> Self {
        Self {
            min_x: self.min_x + dx,
            max_x: self.max_x + dx,
            min_y: self.min_y + dy,
            max_y: self.max_y + dy,
        }
    }

    fn max_edge_delta(&self, other: &Self) -> f64 {
        (self.min_x - other.min_x)
            .abs()
            .max((self.max_x - other.max_x).abs())
            .max((self.min_y - other.min_y).abs())
            .max((self.max_y - other.max_y).abs())
    }
}

#[derive(Clone, Debug)]
struct LayerDrift {
    layer_index: usize,
    z_mm: f64,
    gcode_z_mm: f64,
    delta_mm: f64,
    vir: Bbox2D,
    gcode: Bbox2D,
}

fn find_nearest_gcode_layer(
    gcode_by_z: &BTreeMap<i64, Bbox2D>,
    z_mm: f64,
    max_gap_mm: f64,
) -> Option<(f64, Bbox2D)> {
    let target_um = (z_mm * 1000.0).round() as i64;
    let max_gap_um = (max_gap_mm * 1000.0).round() as i64;
    let before = gcode_by_z.range(..=target_um).next_back();
    let after = gcode_by_z.range(target_um..).next();
    let best = match (before, after) {
        (Some((&zb, &bb)), Some((&za, &ba))) => {
            if (target_um - zb).abs() <= (za - target_um).abs() {
                Some((zb, bb))
            } else {
                Some((za, ba))
            }
        }
        (Some((&zb, &bb)), None) => Some((zb, bb)),
        (None, Some((&za, &ba))) => Some((za, ba)),
        (None, None) => None,
    }?;
    if (best.0 - target_um).abs() <= max_gap_um {
        Some((best.0 as f64 / 1000.0, best.1))
    } else {
        None
    }
}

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
    let mut vir_layer_bboxes: Vec<(usize, f64, Bbox2D)> = Vec::new();
    for (li, layer) in report.vir_layers.iter().enumerate() {
        let start = layer.first_packet as usize;
        let end = start + layer.packet_count as usize;
        let mut l_bbox = Bbox2D::empty();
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
                l_bbox.include(x, y);
                vir_min_x = vir_min_x.min(x);
                vir_max_x = vir_max_x.max(x);
                vir_min_y = vir_min_y.min(y);
                vir_max_y = vir_max_y.max(y);
                vir_min_z = vir_min_z.min(z);
                vir_max_z = vir_max_z.max(z);
            }
        }
        if l_bbox.is_valid() {
            let z_mm = layer.z_nm as f64 / 1_000_000.0;
            vir_layer_bboxes.push((li, z_mm, l_bbox));
            if li < 5
                || l_bbox.min_x < min_x - 0.1
                || l_bbox.max_x > max_x + 0.1
                || l_bbox.min_y < min_y - 0.1
                || l_bbox.max_y > max_y + 0.1
            {
                println!("Layer {}: VIR X [{:.3},{:.3}] Y [{:.3},{:.3}]  Mesh X [{:.3},{:.3}] Y [{:.3},{:.3}]  dXmin {:.3} dXmax {:.3} dYmin {:.3} dYmax {:.3}",
                    li, l_bbox.min_x, l_bbox.max_x, l_bbox.min_y, l_bbox.max_y, min_x, max_x, min_y, max_y,
                    l_bbox.min_x - min_x, max_x - l_bbox.max_x, l_bbox.min_y - min_y, max_y - l_bbox.max_y);
            }
        }
    }

    // PrusaSlicer G-code bbox (global + per-Z for CLAIM-197 per-layer max-delta report)
    let mut gcode_min_x = f64::INFINITY;
    let mut gcode_max_x = f64::NEG_INFINITY;
    let mut gcode_min_y = f64::INFINITY;
    let mut gcode_max_y = f64::NEG_INFINITY;
    let mut gcode_min_z = f64::INFINITY;
    let mut gcode_max_z = f64::NEG_INFINITY;
    let mut gcode_by_z: BTreeMap<i64, Bbox2D> = BTreeMap::new();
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
                        let z_um = (cur_z * 1000.0).round() as i64;
                        gcode_by_z
                            .entry(z_um)
                            .or_insert_with(Bbox2D::empty)
                            .include(cur_x, cur_y);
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

        // Per-layer maximum-delta reporting (CLAIM-197): identify worst VIR-vs-Prusa drift layers
        let mut drifts: Vec<LayerDrift> = Vec::new();
        for &(li, z_mm, vir_bb) in &vir_layer_bboxes {
            if let Some((gz_mm, g_bb)) =
                find_nearest_gcode_layer(&gcode_by_z, z_mm, MAX_Z_MATCH_GAP_MM)
            {
                let g_aligned = g_bb.shifted(dx, dy);
                let delta_mm = vir_bb.max_edge_delta(&g_aligned);
                drifts.push(LayerDrift {
                    layer_index: li,
                    z_mm,
                    gcode_z_mm: gz_mm,
                    delta_mm,
                    vir: vir_bb,
                    gcode: g_aligned,
                });
            }
        }
        drifts.sort_by(|a, b| {
            b.delta_mm
                .partial_cmp(&a.delta_mm)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        assert!(
            !drifts.is_empty(),
            "per-layer drift report must match at least one VIR/Prusa layer"
        );
        println!(
            "\n=== Top {} worst VIR vs Prusa per-layer bbox drift (matched {} layers, max Z gap {:.2} mm) ===",
            drifts.len().min(10),
            drifts.len(),
            MAX_Z_MATCH_GAP_MM
        );
        for d in drifts.iter().take(10) {
            println!(
                "  Layer {:3} z={:6.3} (gcode z={:6.3}): max_delta={:.3} mm | VIR X[{:.2},{:.2}] Y[{:.2},{:.2}] vs GCODE X[{:.2},{:.2}] Y[{:.2},{:.2}]",
                d.layer_index,
                d.z_mm,
                d.gcode_z_mm,
                d.delta_mm,
                d.vir.min_x,
                d.vir.max_x,
                d.vir.min_y,
                d.vir.max_y,
                d.gcode.min_x,
                d.gcode.max_x,
                d.gcode.min_y,
                d.gcode.max_y
            );
        }
    }

    // Collect ALL violations instead of panicking on first — gives a complete
    // picture of drift across layers for debugging (BROKEN-004, CLAIM-200).
    let tol = CENTERLINE_TOL_MM;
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

    // Basic sanity: VIR must stay within mesh + 0.41 mm center-line tolerance (CLAIM-200)
    assert!(
        violations.is_empty(),
        "VIR out of mesh bounds: {} violations outside +/- {:.2} mm (see details above)",
        violations.len(),
        tol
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

#[test]
fn per_layer_drift_helpers_respect_z_gap_and_edge_deltas() {
    let mut gcode_by_z = BTreeMap::new();
    let mut b1 = Bbox2D::empty();
    b1.include(10.0, 20.0);
    b1.include(30.0, 40.0);
    gcode_by_z.insert(1_000, b1); // z = 1.000 mm
    let mut b2 = Bbox2D::empty();
    b2.include(12.0, 22.0);
    b2.include(28.0, 38.0);
    gcode_by_z.insert(2_000, b2); // z = 2.000 mm

    // Nearest within 0.25 mm matches z = 1.000 mm
    let (gz, bb) = find_nearest_gcode_layer(&gcode_by_z, 1.10, 0.25).expect("must match");
    assert!((gz - 1.0).abs() < 1e-9);
    assert!((bb.max_edge_delta(&b1)).abs() < 1e-9);

    // Midpoint 1.50 mm exceeds 0.25 mm gap -> None (prevents roof/chimney cross-match)
    assert!(find_nearest_gcode_layer(&gcode_by_z, 1.50, 0.25).is_none());

    // Shifted bbox delta measures worst of all 4 edges
    let shifted = b1.shifted(0.35, -0.15);
    assert!((shifted.max_edge_delta(&b1) - 0.35).abs() < 1e-9);
}
