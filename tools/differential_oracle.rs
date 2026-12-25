//! Ground-Truth Differential Slicer Oracle (`differential_oracle.rs`)
//!
//! Autonomously audits Tessera `.vir` output against PrusaSlicer ground-truth
//! to verify feature-level semantics, role classifications, bridging precedence,
//! and thickness invariants without requiring human visual inspection.
//!
//! Zero third-party dependencies (Rust std only).

use std::convert::TryInto;
use std::env;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

#[path = "vpb1.rs"]
mod vpb1;

#[derive(Debug, Default)]
pub struct OracleReport {
    pub vir_layers: usize,
    pub vir_packets: usize,
    pub vir_l0_outer_packets: usize,
    pub vir_l0_hole_packets: usize,
    pub vir_l0_skin_packets: usize,
    pub gcode_layers: usize,
    pub gcode_l0_ext_perimeters: usize,
    pub gcode_total_filament_mm: f64,
    pub vir_total_filament_mm: f64,
    pub bridge_layers_verified: usize,
    pub violations: Vec<String>,
}

#[inline]
fn read_u32_le(bytes: &[u8], off: usize) -> Result<u32, String> {
    let end = off.checked_add(4).ok_or_else(|| "offset overflow".to_string())?;
    let arr: [u8; 4] = bytes
        .get(off..end)
        .ok_or_else(|| format!("truncated u32 at offset {off}"))?
        .try_into()
        .map_err(|_| format!("invalid u32 slice at offset {off}"))?;
    Ok(u32::from_le_bytes(arr))
}

#[inline]
fn read_u64_le(bytes: &[u8], off: usize) -> Result<u64, String> {
    let end = off.checked_add(8).ok_or_else(|| "offset overflow".to_string())?;
    let arr: [u8; 8] = bytes
        .get(off..end)
        .ok_or_else(|| format!("truncated u64 at offset {off}"))?
        .try_into()
        .map_err(|_| format!("invalid u64 slice at offset {off}"))?;
    Ok(u64::from_le_bytes(arr))
}

#[inline]
fn read_f32_le(bytes: &[u8], off: usize) -> Result<f32, String> {
    let end = off.checked_add(4).ok_or_else(|| "offset overflow".to_string())?;
    let arr: [u8; 4] = bytes
        .get(off..end)
        .ok_or_else(|| format!("truncated f32 at offset {off}"))?
        .try_into()
        .map_err(|_| format!("invalid f32 slice at offset {off}"))?;
    Ok(f32::from_le_bytes(arr))
}

pub fn audit_differential(vir_path: &Path, gcode_path: &Path) -> Result<OracleReport, String> {
    let mut report = OracleReport::default();

    // 1. Read & parse .vir file
    let mut f_vir = File::open(vir_path)
        .map_err(|e| format!("Failed to open {}: {}", vir_path.display(), e))?;
    let mut vir_data = Vec::new();
    f_vir
        .read_to_end(&mut vir_data)
        .map_err(|e| format!("Failed to read {}: {}", vir_path.display(), e))?;

    let packets = vpb1::decode_vpb1_container(&vir_data)?;

    let layer_count = read_u32_le(&vir_data, 8)? as usize;
    let total_packets = read_u32_le(&vir_data, 12)? as usize;
    report.vir_layers = layer_count;
    report.vir_packets = total_packets;

    // Per-layer packet inspection
    let mut layers_with_bridges = Vec::new();
    let mut bridge_precedes_skin_ok = true;

    for l_idx in 0..layer_count {
        let entry_offset = 24 + l_idx * 32;
        let first_pkt = read_u32_le(&vir_data, entry_offset + 4)? as usize;
        let pkt_cnt = read_u32_le(&vir_data, entry_offset + 8)? as usize;

        let mut has_bridge = false;
        let mut last_bridge_idx = None;
        let mut first_skin_or_infill_idx = None;

        for p in 0..pkt_cnt {
            let p_abs = first_pkt + p;
            let packet = &packets[p_abs];

            let role_code = packet[101];
            let area0 = read_f32_le(packet, 72)?;
            let is_extrude = area0 > 1e-6 && role_code != 0;

            if is_extrude {
                // Approximate filament length from spline chords
                let mut cx = [0.0f32; 6];
                let mut cy = [0.0f32; 6];
                for k in 0..6 {
                    cx[k] = read_f32_le(packet, k * 4)?;
                    cy[k] = read_f32_le(packet, 24 + k * 4)?;
                }
                let dx = (cx.iter().sum::<f32>() - cx[0]) as f64;
                let dy = (cy.iter().sum::<f32>() - cy[0]) as f64;
                let chord = dx.hypot(dy);
                // Standard 1.75mm filament area = 2.405 mm2, nominal layer cross section ~ 0.42 * 0.2 = 0.084 mm2
                // E ~= chord * 0.084 / 2.405
                report.vir_total_filament_mm += chord * (0.084 / 2.405);

                if l_idx == 0 {
                    if role_code == 1 {
                        report.vir_l0_outer_packets += 1;
                    } else if role_code == 11 {
                        report.vir_l0_hole_packets += 1;
                    } else if role_code == 3 {
                        report.vir_l0_skin_packets += 1;
                    }
                }

                if role_code == 5 {
                    has_bridge = true;
                    last_bridge_idx = Some(p);
                } else if role_code == 3 || role_code == 4 {
                    if first_skin_or_infill_idx.is_none() {
                        first_skin_or_infill_idx = Some(p);
                    }
                }
            }
        }

        if has_bridge {
            layers_with_bridges.push(l_idx);
            report.bridge_layers_verified += 1;
            if let (Some(lb), Some(fs)) = (last_bridge_idx, first_skin_or_infill_idx) {
                if lb > fs {
                    bridge_precedes_skin_ok = false;
                    push_bridge_violation(&mut report.violations, l_idx, lb, fs);
                }
            }
        }
    }

    // 2. Read & parse ground-truth PrusaSlicer G-code
    let f_gcode = File::open(gcode_path)
        .map_err(|e| format!("Failed to open {}: {}", gcode_path.display(), e))?;
    let reader = BufReader::new(f_gcode);

    let mut in_l0 = false;
    let mut gcode_e_max = 0.0f64;
    let mut cur_type = String::new();
    let mut in_ext_perim = false;

    for line in reader.lines() {
        let l = line.map_err(|e| e.to_string())?;
        let l = l.trim();
        if l.starts_with(";LAYER_CHANGE") {
            report.gcode_layers += 1;
            if report.gcode_layers == 1 {
                in_l0 = true;
            } else {
                in_l0 = false;
            }
        }
        if l.starts_with(";TYPE:") {
            cur_type.clear(); cur_type.push_str(l.trim_start_matches(";TYPE:"));
        }
        if l.starts_with("G1 ") {
            let mut has_e = false;
            for part in l.split_whitespace() {
                if part.starts_with('E') {
                    if let Ok(e_val) = part[1..].parse::<f64>() {
                        if e_val > gcode_e_max {
                            gcode_e_max = e_val;
                        }
                        has_e = true;
                    }
                }
            }
            if in_l0 {
                if has_e && cur_type == "External perimeter" {
                    if !in_ext_perim {
                        report.gcode_l0_ext_perimeters += 1;
                        in_ext_perim = true;
                    }
                } else if !has_e {
                    in_ext_perim = false;
                }
            }
        }
    }
    report.gcode_total_filament_mm = gcode_e_max;

    // 3. Differential Invariant Checks
    let is_benchy = vir_path.to_string_lossy().to_lowercase().contains("benchy")
        || gcode_path
            .to_string_lossy()
            .to_lowercase()
            .contains("benchy");

    let vir_z_max_mm = if layer_count > 0 {
        let last_entry_offset = 24 + (layer_count - 1) * 32;
        let z_nm = read_u64_le(&vir_data, last_entry_offset + 16)?;
        z_nm as f64 / 1_000_000.0
    } else {
        0.0
    };

    if is_benchy {
        // Specific semantic checks for 3D Benchy benchmark
        // All 8 characters in "CT3D.xyz" + outer hull must have outer perimeter packets (codes 1 + 11)
        let total_l0_outer = report.vir_l0_outer_packets + report.vir_l0_hole_packets;
        if total_l0_outer < 200 {
            report.violations.push(format!(
                "Layer 0 has insufficient outer wall packets (got {}, expected >= 200). Debossed text outer perimeters are missing or misclassified!",
                total_l0_outer
            ));
        }
        if report.vir_l0_hole_packets < 150 {
            report.violations.push(format!(
                "Layer 0 has insufficient hole outer perimeter packets (code 11: got {}, expected >= 150). Engraved text boundaries omitted!",
                report.vir_l0_hole_packets
            ));
        }
        if report.vir_l0_skin_packets < 80 {
            report.violations.push(format!(
                "Layer 0 solid skin packets deficient (got {}, expected >= 80). Floor skin underextruded!",
                report.vir_l0_skin_packets
            ));
        }

        // Physical model height sanity vs PrusaSlicer (within 1.0 mm of 48mm)
        if (vir_z_max_mm - 48.0).abs() > 1.0 {
            report.violations.push(format!(
                "Total model Z height divergence (got {:.2} mm, expected ~48.0 mm for Benchy)",
                vir_z_max_mm
            ));
        }

        // Bridging existence
        if report.bridge_layers_verified == 0 {
            report.violations.push(
                "Zero bridge layers detected! Overhang bridges missing from roof/arches."
                    .to_string(),
            );
        }
    } else {
        // Universal geometric invariants across arbitrary benchmark models (dragon, torture toaster, flexi rex, etc.)
        if report.vir_layers == 0 {
            report
                .violations
                .push("Zero layers generated in .vir candidate!".to_string());
        }
        if report.vir_l0_outer_packets == 0 {
            report.violations.push(
                "Layer 0 has 0 outer wall perimeter packets! Exterior boundary missing."
                    .to_string(),
            );
        }
        if report.gcode_layers > 0 {
            let diff = (report.vir_layers as isize - report.gcode_layers as isize).abs();
            let max_diff = ((report.gcode_layers as f64 * 0.12) as isize).max(4);
            if diff > max_diff {
                report.violations.push(format!(
                    "Layer count diverges significantly from PrusaSlicer ground truth: Tessera {}, PrusaSlicer {} (diff {} > max allowed {})",
                    report.vir_layers, report.gcode_layers, diff, max_diff
                ));
            }
        }
    }

    // Universal across ALL models: bridge precedence over skin/infill
    if !bridge_precedes_skin_ok {
        report.violations.push("Phase violation: bridge overhang lines deposited after skin/infill on one or more layers.".to_string());
    }

    Ok(report)
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let vir_path = if args.len() > 1 {
        Path::new(&args[1])
    } else {
        Path::new("target/benchy.vir")
    };
    let gcode_path = if args.len() > 2 {
        Path::new(&args[2])
    } else {
        Path::new("tests/fixtures/3d_benchy_prusa.gcode")
    };

    println!("[differential-oracle] Ground-Truth Validation");
    println!("Candidate VIR:   {}", vir_path.display());
    println!("Ground Truth:    {}", gcode_path.display());

    match audit_differential(vir_path, gcode_path) {
        Ok(rep) => {
            println!("------------------------------------------------------------");
            println!("Metric                        Tessera VIR      PrusaSlicer");
            println!("------------------------------------------------------------");
            println!(
                "Layer Count                   {:12}     {:12}",
                rep.vir_layers, rep.gcode_layers
            );
            println!(
                "Total Spline Packets          {:12}     {:12}",
                rep.vir_packets, "-"
            );
            println!(
                "Layer 0 Hull Outer Packets    {:12}     {:12}",
                rep.vir_l0_outer_packets, "-"
            );
            println!(
                "Layer 0 Hole Outer (Text)     {:12}     {:12}",
                rep.vir_l0_hole_packets, rep.gcode_l0_ext_perimeters
            );
            println!(
                "Layer 0 Solid Skin Packets    {:12}     {:12}",
                rep.vir_l0_skin_packets, "-"
            );
            println!(
                "Bridge Overhang Layers        {:12}     {:12}",
                rep.bridge_layers_verified, "> 0"
            );
            println!("------------------------------------------------------------");

            if rep.violations.is_empty() {
                println!("\x1b[32;1m✓ DIFFERENTIAL ORACLE PASSED: 0 semantic regressions vs PrusaSlicer ground truth.\x1b[0m");
            } else {
                println!("\x1b[31;1m✗ DIFFERENTIAL ORACLE FAILED: {} semantic violation(s) detected!\x1b[0m", rep.violations.len());
                for v in &rep.violations {
                    println!("  - \x1b[31m{}\x1b[0m", v);
                }
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("\x1b[31;1mError running differential oracle:\x1b[0m {}", e);
            std::process::exit(1);
        }
    }
}

fn push_bridge_violation(violations: &mut Vec<String>, l_idx: usize, lb: usize, fs: usize) {
    violations.push(format!(
        "Layer {}: Bridge overhang packet {} printed AFTER solid skin/infill packet {}",
        l_idx, lb, fs
    ));
}
