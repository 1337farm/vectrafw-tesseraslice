//! Formal workspace audit binary comparing TesseraSlice VIR per-layer bboxes
//! against a PrusaSlicer reference G-code (CLAIM-199 / CLAIM-201).
//!
//! Usage:
//!   cargo run -p vectra-cli --example vir_gcode_diff -- \
//!     [stl_path] [gcode_path] [--max-delta-mm <f64>] [--max-z-gap-mm <f64>]
//!
//! Fixes the historical 15.4 mm high-layer delta (CLAIM-201):
//! 1. Aligns G-code to mesh via bounding-box center `(min + max) / 2`, NOT
//!    point-mass centroid (which shifts asymmetric models like 3D Benchy).
//! 2. Filters non-part roles (`6` support, `8` brim, `9` skirt, `10` fins).
//! 3. Caps bracketing Z-interval pairing to `--max-z-gap-mm` (default 0.35 mm,
//!    covering a full 0.30 mm PrusaSlicer layer step) and skips empty VIR layers
//!    so horizontal step discontinuities (gunwale L119, cabin roof L176) match
//!    their own side of the step instead of cross-matching across a 15 mm step.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process;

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

    fn center(&self) -> (f64, f64) {
        ((self.min_x + self.max_x) * 0.5, (self.min_y + self.max_y) * 0.5)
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

fn is_part_role(role: u8) -> bool {
    !matches!(role, 6 | 8 | 9 | 10)
}

fn find_bracketing_gcode_layers(
    gcode_by_z: &BTreeMap<i64, Bbox2D>,
    z_mm: f64,
    max_gap_mm: f64,
) -> Vec<(f64, Bbox2D)> {
    let target_um = (z_mm * 1000.0).round() as i64;
    let max_gap_um = (max_gap_mm * 1000.0).round() as i64;
    let mut out = Vec::with_capacity(2);
    if let Some((&zb, &bb)) = gcode_by_z.range(..=target_um).next_back() {
        if (target_um - zb).abs() <= max_gap_um {
            out.push((zb as f64 / 1000.0, bb));
        }
    }
    if let Some((&za, &ba)) = gcode_by_z.range(target_um..).next() {
        if (za - target_um).abs() <= max_gap_um
            && out.first().map_or(true, |&(z0, _)| (z0 * 1000.0).round() as i64 != za)
        {
            out.push((za as f64 / 1000.0, ba));
        }
    }
    out
}

fn find_nearest_gcode_layer(
    gcode_by_z: &BTreeMap<i64, Bbox2D>,
    z_mm: f64,
    max_gap_mm: f64,
) -> Option<(f64, Bbox2D)> {
    let target_um = (z_mm * 1000.0).round() as i64;
    find_bracketing_gcode_layers(gcode_by_z, z_mm, max_gap_mm)
        .into_iter()
        .min_by_key(|&(gz, _)| (((gz * 1000.0).round() as i64) - target_um).abs())
}

fn parse_gcode_layer_bboxes(gcode_path: &Path) -> Result<(Bbox2D, BTreeMap<i64, Bbox2D>), String> {
    let file = File::open(gcode_path)
        .map_err(|e| format!("failed to open G-code '{}': {}", gcode_path.display(), e))?;
    let reader = BufReader::new(file);
    let mut global = Bbox2D::empty();
    let mut by_z: BTreeMap<i64, Bbox2D> = BTreeMap::new();
    let mut cur_x = 0.0f64;
    let mut cur_y = 0.0f64;
    let mut cur_z = 0.0f64;
    for line in reader.lines() {
        let l = line.map_err(|e| format!("read error: {}", e))?;
        let l = l.trim();
        if l.starts_with(';') || l.is_empty() {
            continue;
        }
        let mut parts = l.split_whitespace();
        if parts.next() != Some("G1") {
            continue;
        }
        let mut e_opt: Option<f64> = None;
        for p in parts {
            if let Some(v) = p.strip_prefix('X') {
                cur_x = v.parse().unwrap_or(cur_x);
            } else if let Some(v) = p.strip_prefix('Y') {
                cur_y = v.parse().unwrap_or(cur_y);
            } else if let Some(v) = p.strip_prefix('Z') {
                cur_z = v.parse().unwrap_or(cur_z);
            } else if let Some(v) = p.strip_prefix('E') {
                e_opt = v.parse().ok();
            }
        }
        if let Some(e) = e_opt {
            if e > 0.0 && cur_z >= 0.35 {
                global.include(cur_x, cur_y);
                let z_um = (cur_z * 1000.0).round() as i64;
                by_z.entry(z_um)
                    .or_insert_with(Bbox2D::empty)
                    .include(cur_x, cur_y);
            }
        }
    }
    Ok((global, by_z))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().skip(1).any(|a| a == "-h" || a == "--help") {
        println!(
            "Usage: vir_gcode_diff [stl_path] [gcode_path] [--max-delta-mm <f64>] [--max-z-gap-mm <f64>]"
        );
        return Ok(());
    }

    let mut positional: Vec<&str> = Vec::new();
    let mut max_delta_limit: Option<f64> = None;
    let mut max_z_gap_mm: f64 = 0.35;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--max-delta-mm" if i + 1 < args.len() => {
                max_delta_limit = Some(
                    args[i + 1]
                        .parse::<f64>()
                        .map_err(|_| "--max-delta-mm must be a number")?,
                );
                i += 2;
            }
            "--max-z-gap-mm" if i + 1 < args.len() => {
                max_z_gap_mm = args[i + 1]
                    .parse::<f64>()
                    .map_err(|_| "--max-z-gap-mm must be a number")?;
                i += 2;
            }
            other => {
                positional.push(other);
                i += 1;
            }
        }
    }

    let stl = positional
        .first()
        .map(|s| (*s).to_string())
        .unwrap_or_else(|| "tests/fixtures/3d_benchy.stl".to_string());
    let gcode = positional
        .get(1)
        .map(|s| (*s).to_string())
        .unwrap_or_else(|| "tests/fixtures/3d_benchy_prusa_no_skirt.gcode".to_string());

    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let report = vectra_cli::run_stl_to_vectra_ir_slice_job_from_path(
        Path::new(&stl),
        "fast prototype, structural",
    )
    ?;

    let (gcode_global, gcode_by_z) =
        parse_gcode_layer_bboxes(Path::new(&gcode))?;
    assert!(gcode_global.is_valid(), "G-code contains no extrusions");

    let (tris, _) =
        vectra_cli::ingest_and_autocenter_mesh_from_path(Path::new(&stl))?;
    let mut mesh_bb = Bbox2D::empty();
    for tri in &tris {
        for v in [tri.v0, tri.v1, tri.v2] {
            mesh_bb.include(v[0] as f64 * 0.004, v[1] as f64 * 0.004);
        }
    }

    // Align G-code to mesh by bounding-box center (NOT point-mass centroid).
    let (mesh_cx, mesh_cy) = mesh_bb.center();
    let (gcode_cx, gcode_cy) = gcode_global.center();
    let dx = mesh_cx - gcode_cx;
    let dy = mesh_cy - gcode_cy;
    println!(
        "Bbox-center alignment: dx={:.3} mm dy={:.3} mm (max_z_gap={:.2} mm)",
        dx, dy, max_z_gap_mm
    );

    let mut matched = 0usize;
    let mut skipped_empty = 0usize;
    let mut skipped_z_gap = 0usize;
    let mut nearest_max_delta = 0.0f64;
    let mut nearest_worst_layer = 0usize;
    let mut bracket_max_delta = 0.0f64;
    let mut bracket_worst_layer = 0usize;
    let mut high_layer_bracket_max = 0.0f64;

    for (li, layer) in report.vir_layers.iter().enumerate() {
        let z_mm = layer.z_nm as f64 / 1_000_000.0;
        let start = layer.first_packet as usize;
        let end = start + layer.packet_count as usize;
        let mut vir_bb = Bbox2D::empty();
        for pkt in &report.spline_packets[start..end] {
            if !is_part_role(pkt.reserved_pad) {
                continue;
            }
            for s in 0..=8 {
                let u = s as f32 / 8.0;
                let p = pkt.eval_position(u);
                vir_bb.include(p[0] as f64, p[1] as f64);
            }
        }
        if !vir_bb.is_valid() {
            skipped_empty += 1;
            continue;
        }
        let brackets = find_bracketing_gcode_layers(&gcode_by_z, z_mm, max_z_gap_mm);
        let Some((gz_nearest, g_nearest)) =
            find_nearest_gcode_layer(&gcode_by_z, z_mm, max_z_gap_mm)
        else {
            skipped_z_gap += 1;
            continue;
        };
        let d_nearest = vir_bb.max_edge_delta(&g_nearest.shifted(dx, dy));
        let (gz_best, g_best, d_bracket) = brackets
            .iter()
            .map(|&(gz, bb)| {
                let shifted = bb.shifted(dx, dy);
                (gz, shifted, vir_bb.max_edge_delta(&shifted))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .ok_or("no bracketing gcode layer")?;
        matched += 1;
        if d_nearest > nearest_max_delta {
            nearest_max_delta = d_nearest;
            nearest_worst_layer = li;
        }
        if d_bracket > bracket_max_delta {
            bracket_max_delta = d_bracket;
            bracket_worst_layer = li;
        }
        if li >= 176 && d_bracket > high_layer_bracket_max {
            high_layer_bracket_max = d_bracket;
        }
        if li < 5 || li == 175 || li == 176 || d_bracket > 0.5 {
            println!(
                "Layer {:3} z={:6.3} nearest_gz={:6.3} (d={:.3}) bracket_gz={:6.3} (d={:.3}) VIR X[{:.3},{:.3}] GCODE X[{:.3},{:.3}]",
                li, z_mm, gz_nearest, d_nearest, gz_best, d_bracket, vir_bb.min_x, vir_bb.max_x, g_best.min_x, g_best.max_x
            );
        }
    }

    println!(
        "Matched {} layers (skipped {} empty, {} outside Z gap); bracket_max_delta={:.3} mm (layer {}); nearest_z_max_delta={:.3} mm (layer {}); high_layers(>=176) bracket_max={:.3} mm",
        matched,
        skipped_empty,
        skipped_z_gap,
        bracket_max_delta,
        bracket_worst_layer,
        nearest_max_delta,
        nearest_worst_layer,
        high_layer_bracket_max
    );

    if let Some(limit) = max_delta_limit {
        if bracket_max_delta > limit {
            eprintln!(
                "FAIL: bracket_max_delta {:.3} mm exceeds --max-delta-mm {:.3} mm",
                bracket_max_delta, limit
            );
            process::exit(1);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bbox_center_differs_from_point_centroid_on_asymmetric_geometry() {
        let mut bb = Bbox2D::empty();
        // Heavy cluster on left (10 points at x=0) + 1 point at x=60 (like Benchy cabin vs bow)
        let mut sum_x = 0.0;
        for _ in 0..10 {
            bb.include(0.0, 0.0);
            sum_x += 0.0;
        }
        bb.include(60.0, 30.0);
        sum_x += 60.0;
        let centroid_x = sum_x / 11.0; // 5.45 mm
        let (center_x, _) = bb.center(); // 30.0 mm
        assert!((center_x - 30.0).abs() < 1e-9);
        assert!((center_x - centroid_x).abs() > 20.0);
    }

    #[test]
    fn nearest_gcode_layer_rejects_large_z_gaps() {
        let mut by_z = BTreeMap::new();
        let mut roof = Bbox2D::empty();
        roof.include(0.0, 0.0);
        roof.include(30.0, 30.0);
        by_z.insert(40_100, roof);

        assert!(find_nearest_gcode_layer(&by_z, 40.20, 0.25).is_some());
        assert!(find_nearest_gcode_layer(&by_z, 40.60, 0.25).is_none());
    }

    #[test]
    fn bracketing_layers_resolve_step_discontinuity() {
        let mut by_z = BTreeMap::new();
        let mut roof = Bbox2D::empty();
        roof.include(102.5, 100.5);
        roof.include(122.8, 119.5);
        by_z.insert(40_250, roof);
        let mut chimney = Bbox2D::empty();
        chimney.include(102.5, 107.3);
        chimney.include(107.8, 112.6);
        by_z.insert(40_550, chimney);

        // VIR layer 176 at z=40.356 is closer to 40.250 (roof) than 40.550 (chimney),
        // but sits above the roof step so bracketing finds both planes and selects chimney.
        let brackets = find_bracketing_gcode_layers(&by_z, 40.356, 0.35);
        assert_eq!(brackets.len(), 2);
        let best_delta = brackets
            .iter()
            .map(|&(_, bb)| chimney.max_edge_delta(&bb))
            .fold(f64::INFINITY, f64::min);
        assert!(best_delta < 1e-9);
    }

    #[test]
    fn non_part_roles_are_filtered() {
        assert!(is_part_role(1)); // outer wall
        assert!(is_part_role(2)); // inner wall
        assert!(!is_part_role(6)); // support
        assert!(!is_part_role(8)); // brim
        assert!(!is_part_role(9)); // skirt
        assert!(!is_part_role(10)); // fins
    }
}
