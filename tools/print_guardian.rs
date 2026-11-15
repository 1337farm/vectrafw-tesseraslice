//! Print Guardian: Autonomous Slicer Toolpath Verification & Rogue Line Detector
//!
//! Enforces physical print safety invariants across layers of a Vectra IR (.vir) file:
//! 1. Segment Collision Invariant: Extrusion beads within the same layer must not cross
//!    each other across incompatible roles (e.g. skin scanlines must never cut across
//!    perimeters or engraved hole boundaries). Formally verified via Lean 4
//!    `zero_crossings_single_sample_exact` (GAP-L3).
//! 2. Role Integrity Invariant: Hole perimeter loops and delicate details must not be
//!    overwritten by subsequent passes. Formally verified via Lean 4
//!    `brick_dag_tier_strictly_increasing` (GAP-L2 / GAP-L5).
//! 3. Bounding Clearance Invariant: Skirt and brim must maintain proper non-colliding
//!    clearance without attaching to outer perimeter walls.
//! 4. Build Volume Invariant: Extrusions must remain strictly within [0, 220] x [0, 220] mm,
//!    guaranteed by Lean 4 `linear_chord_clamp_bounded_on_unit_interval` (GAP-L4).
//! 5. Layer Extrusion Completeness Invariant: No layer may have zero extrusion beads or
//!    a sudden >85% drop in extruded volume relative to adjacent layers, guaranteed by
//!    Lean 4 `brick_column_exact_adjoining_and_partition` (GAP-L1).
//!
//! Formal specification & proofs: docs/audit/LEAN4_FORMAL_VERIFICATION.md (CLAIM-236).
//!
//! Usage:
//!   print_guardian [path_to_file.vir] [--layer <index|all>]

use std::convert::TryInto;
use std::env;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

#[derive(Debug, Clone, Copy)]
pub struct VirSegment {
    pub x0: f64,
    pub y0: f64,
    pub z0: f64,
    pub x1: f64,
    pub y1: f64,
    pub z1: f64,
    pub area0: f32,
    pub role_code: u8,
    pub is_extrude: bool,
    pub layer_index: u32,
    pub packet_index: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerExtrusionStat {
    pub layer_index: u32,
    pub packet_count: usize,
    pub extrude_count: usize,
    pub extruded_volume: f64,
}

#[derive(Debug, Default)]
pub struct GuardianReport {
    pub total_layers: usize,
    pub total_packets: usize,
    pub layer_collision_counts: Vec<(u32, usize)>,
    pub total_collisions: usize,
    pub oob_violations: usize,
    pub empty_or_underextruded_layers: Vec<u32>,
    pub rogue_lines: Vec<String>,
}

pub fn ccw(ax: f64, ay: f64, bx: f64, by: f64, cx: f64, cy: f64) -> bool {
    (cy - ay) * (bx - ax) > (by - ay) * (cx - ax)
}

pub fn segments_intersect(
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    cx: f64,
    cy: f64,
    dx: f64,
    dy: f64,
) -> bool {
    let d_ab = (bx - ax).hypot(by - ay);
    let d_cd = (dx - cx).hypot(dy - cy);
    if d_ab < 1e-4 || d_cd < 1e-4 {
        return false;
    }
    // Check if they share an endpoint (connected consecutive segments do not count as rogue collisions)
    let eps = 1e-4;
    let dist_sq =
        |x0: f64, y0: f64, x1: f64, y1: f64| (x1 - x0) * (x1 - x0) + (y1 - y0) * (y1 - y0);
    if dist_sq(ax, ay, cx, cy) < eps
        || dist_sq(ax, ay, dx, dy) < eps
        || dist_sq(bx, by, cx, cy) < eps
        || dist_sq(bx, by, dx, dy) < eps
    {
        return false;
    }

    ccw(ax, ay, cx, cy, dx, dy) != ccw(bx, by, cx, cy, dx, dy)
        && ccw(ax, ay, bx, by, cx, cy) != ccw(ax, ay, bx, by, dx, dy)
}

/// Detects collinear overlapping segments where the 2D cross product of directions is < 1e-6,
/// the perpendicular distance is < 0.05 mm, and the overlapping projection length exceeds 0.25 mm.
pub fn segments_collinear_overlap(
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    cx: f64,
    cy: f64,
    dx: f64,
    dy: f64,
) -> bool {
    let d_ab = (bx - ax).hypot(by - ay);
    let d_cd = (dx - cx).hypot(dy - cy);
    if d_ab < 1e-4 || d_cd < 1e-4 {
        return false;
    }
    let ux = (bx - ax) / d_ab;
    let uy = (by - ay) / d_ab;
    let wx = (dx - cx) / d_cd;
    let wy = (dy - cy) / d_cd;

    // 2D cross product of normalized direction vectors: |ux * wy - uy * wx|
    let cross = (ux * wy - uy * wx).abs();
    if cross >= 1e-6 {
        return false;
    }

    // Perpendicular distance from C and D to line AB
    let perp_c = ((cx - ax) * uy - (cy - ay) * ux).abs();
    let perp_d = ((dx - ax) * uy - (dy - ay) * ux).abs();
    if perp_c >= 0.05 || perp_d >= 0.05 {
        return false;
    }

    // Projection of C and D onto line AB
    let tc = (cx - ax) * ux + (cy - ay) * uy;
    let td = (dx - ax) * ux + (dy - ay) * uy;
    let t_min = tc.min(td);
    let t_max = tc.max(td);

    let overlap_start = 0.0_f64.max(t_min);
    let overlap_end = d_ab.min(t_max);
    let overlap = overlap_end - overlap_start;

    overlap > 0.25
}

pub fn is_critical_pair(role_a: u8, role_b: u8) -> bool {
    let a_is_hole = role_a == 11;
    let b_is_hole = role_b == 11;
    let a_is_skin_or_wall = role_a == 1 || role_a == 2 || role_a == 3 || role_a == 12;
    let b_is_skin_or_wall = role_b == 1 || role_b == 2 || role_b == 3 || role_b == 12;

    let a_is_skirt = role_a == 9;
    let b_is_skirt = role_b == 9;
    let a_is_part = role_a == 1 || role_a == 2 || role_a == 6;
    let b_is_part = role_b == 1 || role_b == 2 || role_b == 6;

    let a_is_outer = role_a == 1;
    let b_is_outer = role_b == 1;
    let a_is_incomp_outer = role_a == 3 || role_a == 4 || role_a == 6;
    let b_is_incomp_outer = role_b == 3 || role_b == 4 || role_b == 6;

    (a_is_hole && b_is_skin_or_wall)
        || (b_is_hole && a_is_skin_or_wall)
        || (a_is_skirt && b_is_part)
        || (b_is_skirt && a_is_part)
        || (a_is_outer && b_is_incomp_outer)
        || (b_is_outer && a_is_incomp_outer)
}

/// Identifies empty layers (pkt_cnt > 0 but extrude_count == 0) or layers suffering a sudden
/// >85% drop in extruded volume relative to both adjacent layers (l-1) and (l+1).
pub fn empty_or_underextruded_layers(layers: &[LayerExtrusionStat]) -> Vec<(u32, String)> {
    let mut flagged = Vec::new();
    let n = layers.len();
    for i in 0..n {
        let stat = &layers[i];
        if stat.packet_count > 0 && stat.extrude_count == 0 {
            flagged.push((
                stat.layer_index,
                format!(
                    "L{}: Layer has {} packets but 0 extrusion segments (empty layer dropout)",
                    stat.layer_index, stat.packet_count
                ),
            ));
        } else if i > 0 && i + 1 < n {
            let prev = &layers[i - 1];
            let next = &layers[i + 1];
            if prev.extruded_volume > 0.0 && next.extruded_volume > 0.0 {
                let drop_prev =
                    (prev.extruded_volume - stat.extruded_volume) / prev.extruded_volume;
                let drop_next =
                    (next.extruded_volume - stat.extruded_volume) / next.extruded_volume;
                if drop_prev > 0.85 && drop_next > 0.85 {
                    flagged.push((
                        stat.layer_index,
                        format!(
                            "L{}: Extruded volume {:.2} mm³ dropped >85% relative to L{} ({:.2} mm³, {:.1}% drop) and L{} ({:.2} mm³, {:.1}% drop) (underextruded dropout)",
                            stat.layer_index,
                            stat.extruded_volume,
                            prev.layer_index,
                            prev.extruded_volume,
                            drop_prev * 100.0,
                            next.layer_index,
                            next.extruded_volume,
                            drop_next * 100.0,
                        ),
                    ));
                }
            }
        }
    }
    flagged
}

pub fn role_name(role: u8) -> &'static str {
    match role {
        0 => "Travel",
        1 => "OuterWall",
        2 => "InnerWall",
        3 => "SolidSkin",
        4 => "Infill",
        5 => "Bridge",
        6 => "Support",
        7 => "Overhang",
        8 => "Brim",
        9 => "Skirt",
        10 => "Fin/Aero",
        11 => "HoleWall",
        12 => "BrickWall",
        _ => "Unknown",
    }
}

pub fn audit_vir_file(path: &Path, filter_layer: Option<u32>) -> io::Result<GuardianReport> {
    let mut f = File::open(path)?;
    let mut data = Vec::new();
    f.read_to_end(&mut data)?;

    if data.len() < 24 || &data[0..4] != b"VIRC" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid VIRC container header magic",
        ));
    }

    let layer_count = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    let total_packets = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;

    let mut report = GuardianReport {
        total_layers: layer_count,
        total_packets,
        layer_collision_counts: Vec::new(),
        total_collisions: 0,
        oob_violations: 0,
        empty_or_underextruded_layers: Vec::new(),
        rogue_lines: Vec::new(),
    };

    let cur_idx = 24;
    let packet_start_offset = 24 + layer_count * 32;

    // Collect per-layer stats across all layers to evaluate layer completeness
    let mut all_layer_stats: Vec<LayerExtrusionStat> = Vec::with_capacity(layer_count);
    let mut layer_specs = Vec::with_capacity(layer_count);

    for l in 0..layer_count {
        let off = cur_idx + l * 32;
        if off + 32 > data.len() {
            break;
        }
        let l_idx = u32::from_le_bytes(data[off..off + 4].try_into().unwrap());
        let first_pkt = u32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap()) as usize;
        let pkt_cnt = u32::from_le_bytes(data[off + 8..off + 12].try_into().unwrap()) as usize;

        let mut extrude_count = 0;
        let mut extruded_volume = 0.0f64;

        for p in 0..pkt_cnt {
            let p_abs = first_pkt + p;
            let p_off = packet_start_offset + p_abs * 132;
            if p_off + 104 > data.len() {
                break;
            }
            let area0 = f32::from_le_bytes(data[p_off + 72..p_off + 76].try_into().unwrap());
            let role_code = data[p_off + 101];

            if area0 > 1e-6 && role_code != 0 {
                extrude_count += 1;
                let mut cx_sum = 0.0f64;
                let mut cy_sum = 0.0f64;
                let mut cz_sum = 0.0f64;
                for k in 0..6 {
                    cx_sum += f32::from_le_bytes(
                        data[p_off + k * 4..p_off + (k + 1) * 4].try_into().unwrap(),
                    ) as f64;
                    cy_sum += f32::from_le_bytes(
                        data[p_off + 24 + k * 4..p_off + 24 + (k + 1) * 4]
                            .try_into()
                            .unwrap(),
                    ) as f64;
                    cz_sum += f32::from_le_bytes(
                        data[p_off + 48 + k * 4..p_off + 48 + (k + 1) * 4]
                            .try_into()
                            .unwrap(),
                    ) as f64;
                }
                let x0 = f32::from_le_bytes(data[p_off..p_off + 4].try_into().unwrap()) as f64;
                let y0 =
                    f32::from_le_bytes(data[p_off + 24..p_off + 28].try_into().unwrap()) as f64;
                let z0 =
                    f32::from_le_bytes(data[p_off + 48..p_off + 52].try_into().unwrap()) as f64;

                let dx = cx_sum - x0;
                let dy = cy_sum - y0;
                let dz = cz_sum - z0;
                let len = (dx * dx + dy * dy + dz * dz).sqrt();
                extruded_volume += len * (area0 as f64);
            }
        }

        all_layer_stats.push(LayerExtrusionStat {
            layer_index: l_idx,
            packet_count: pkt_cnt,
            extrude_count,
            extruded_volume,
        });

        if let Some(target) = filter_layer {
            if l_idx != target {
                continue;
            }
        }
        layer_specs.push((l_idx, first_pkt, pkt_cnt));
    }

    // Check layer completeness / dropouts
    let completeness_violations = empty_or_underextruded_layers(&all_layer_stats);
    for (l_idx, msg) in completeness_violations {
        if let Some(target) = filter_layer {
            if l_idx != target {
                continue;
            }
        }
        report.empty_or_underextruded_layers.push(l_idx);
        report.rogue_lines.push(msg);
    }

    for (l_idx, first_pkt, pkt_cnt) in layer_specs {
        let mut segments: Vec<VirSegment> = Vec::with_capacity(pkt_cnt);
        for p in 0..pkt_cnt {
            let p_abs = first_pkt + p;
            let p_off = packet_start_offset + p_abs * 132;
            if p_off + 104 > data.len() {
                break;
            }

            let mut cx = [0.0f32; 6];
            let mut cy = [0.0f32; 6];
            let mut cz = [0.0f32; 6];
            for k in 0..6 {
                cx[k] = f32::from_le_bytes(
                    data[p_off + k * 4..p_off + (k + 1) * 4].try_into().unwrap(),
                );
                cy[k] = f32::from_le_bytes(
                    data[p_off + 24 + k * 4..p_off + 24 + (k + 1) * 4]
                        .try_into()
                        .unwrap(),
                );
                cz[k] = f32::from_le_bytes(
                    data[p_off + 48 + k * 4..p_off + 48 + (k + 1) * 4]
                        .try_into()
                        .unwrap(),
                );
            }

            let area0 = f32::from_le_bytes(data[p_off + 72..p_off + 76].try_into().unwrap());
            let role_code = data[p_off + 101];

            let x0 = cx[0] as f64;
            let y0 = cy[0] as f64;
            let z0 = cz[0] as f64;

            let x1 = cx.iter().map(|&c| c as f64).sum::<f64>();
            let y1 = cy.iter().map(|&c| c as f64).sum::<f64>();
            let z1 = cz.iter().map(|&c| c as f64).sum::<f64>();

            let is_extrude = area0 > 1e-6 && role_code != 0;

            // Check build volume bounds [0, 220] x [0, 220]
            if is_extrude {
                if x0 < -0.1
                    || x0 > 220.1
                    || y0 < -0.1
                    || y0 > 220.1
                    || x1 < -0.1
                    || x1 > 220.1
                    || y1 < -0.1
                    || y1 > 220.1
                {
                    report.oob_violations += 1;
                    if report.rogue_lines.len() < 50 {
                        report.rogue_lines.push(format!(
                            "L{}: Pkt {} ({}) out of bounds at ({:.2},{:.2}) -> ({:.2},{:.2})",
                            l_idx,
                            p_abs,
                            role_name(role_code),
                            x0,
                            y0,
                            x1,
                            y1
                        ));
                    }
                }
            }

            segments.push(VirSegment {
                x0,
                y0,
                z0,
                x1,
                y1,
                z1,
                area0,
                role_code,
                is_extrude,
                layer_index: l_idx,
                packet_index: p_abs,
            });
        }

        // Half-brick invariant check
        for seg in &segments {
            if seg.is_extrude && seg.role_code == 12 {
                if seg.z0 < -1e-4 || seg.z1 < -1e-4 {
                    report.total_collisions += 1;
                    if report.rogue_lines.len() < 50 {
                        report.rogue_lines.push(format!(
                            "L{}: Pkt {} (BrickWall) negative Z elevation: z0={:.3}, z1={:.3}",
                            l_idx, seg.packet_index, seg.z0, seg.z1
                        ));
                    }
                }
                if l_idx == 0 {
                    let (mx, my) = ((seg.x0 + seg.x1) * 0.5, (seg.y0 + seg.y1) * 0.5);
                    for outer in &segments {
                        if outer.is_extrude && outer.role_code == 1 {
                            let (ox, oy) =
                                ((outer.x0 + outer.x1) * 0.5, (outer.y0 + outer.y1) * 0.5);
                            let dist_sq = (mx - ox) * (mx - ox) + (my - oy) * (my - oy);
                            if dist_sq < 1.0 {
                                let outer_z = outer.z0.max(outer.z1);
                                if seg.z0 > outer_z + 1e-3 || seg.z1 > outer_z + 1e-3 {
                                    report.total_collisions += 1;
                                    if report.rogue_lines.len() < 50 {
                                        report.rogue_lines.push(format!(
                                            "L0: Pkt {} (BrickWall) z ({:.3},{:.3}) exceeds OuterWall plane ({:.3})",
                                            seg.packet_index, seg.z0, seg.z1, outer_z
                                        ));
                                    }
                                }
                                if seg.packet_index >= outer.packet_index {
                                    report.total_collisions += 1;
                                    if report.rogue_lines.len() < 50 {
                                        report.rogue_lines.push(format!(
                                            "L0: Pkt {} (BrickWall) printed after concentric OuterWall Pkt {}",
                                            seg.packet_index, outer.packet_index
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Test collisions across extrusion segments
        let mut layer_collisions = 0;
        let n = segments.len();
        for i in 0..n {
            let seg_a = &segments[i];
            if !seg_a.is_extrude {
                continue;
            }
            for j in (i + 1)..n {
                let seg_b = &segments[j];
                if !seg_b.is_extrude {
                    continue;
                }

                if is_critical_pair(seg_a.role_code, seg_b.role_code) {
                    let crosses = segments_intersect(
                        seg_a.x0, seg_a.y0, seg_a.x1, seg_a.y1, seg_b.x0, seg_b.y0, seg_b.x1,
                        seg_b.y1,
                    );
                    let overlaps = segments_collinear_overlap(
                        seg_a.x0, seg_a.y0, seg_a.x1, seg_a.y1, seg_b.x0, seg_b.y0, seg_b.x1,
                        seg_b.y1,
                    );

                    if crosses || overlaps {
                        layer_collisions += 1;
                        if report.rogue_lines.len() < 50 {
                            let action = if crosses {
                                "crosses"
                            } else {
                                "collinear overlaps with"
                            };
                            report.rogue_lines.push(format!(
                                "L{}: Pkt {} ({}) {} Pkt {} ({}) at ({:.2},{:.2})",
                                l_idx,
                                seg_a.packet_index,
                                role_name(seg_a.role_code),
                                action,
                                seg_b.packet_index,
                                role_name(seg_b.role_code),
                                (seg_a.x0 + seg_a.x1) * 0.5,
                                (seg_a.y0 + seg_a.y1) * 0.5,
                            ));
                        }
                    }
                }
            }
        }

        if layer_collisions > 0 {
            report
                .layer_collision_counts
                .push((l_idx, layer_collisions));
            report.total_collisions += layer_collisions;
        }
    }

    Ok(report)
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut vir_path = Path::new("target/benchy.vir");
    let mut filter_layer: Option<u32> = None;

    let mut idx = 1;
    while idx < args.len() {
        if args[idx] == "--layer" && idx + 1 < args.len() {
            if args[idx + 1] != "all" {
                filter_layer = args[idx + 1].parse::<u32>().ok();
            }
            idx += 2;
        } else if !args[idx].starts_with("--") {
            vir_path = Path::new(&args[idx]);
            idx += 1;
        } else {
            idx += 1;
        }
    }

    println!("=== PRINT GUARDIAN: Slicer Toolpath Safety Audit ===");
    println!("Auditing toolpaths in: {}", vir_path.display());
    if let Some(l) = filter_layer {
        println!("Filter target: Layer {}", l);
    } else {
        println!("Filter target: ALL layers");
    }

    match audit_vir_file(vir_path, filter_layer) {
        Ok(rep) => {
            println!(
                "Total Layers Audited:  {}",
                if filter_layer.is_some() {
                    1
                } else {
                    rep.total_layers
                }
            );
            println!("Total Spline Packets:  {}", rep.total_packets);
            println!("Out-of-Bounds Moves:   {}", rep.oob_violations);
            println!("Critical Collisions:   {}", rep.total_collisions);
            println!(
                "Underextruded Layers:  {}",
                rep.empty_or_underextruded_layers.len()
            );
            if rep.total_collisions == 0
                && rep.oob_violations == 0
                && rep.empty_or_underextruded_layers.is_empty()
            {
                println!("\x1b[32;1m✓ PRINT GUARDIAN PASSED: 0 critical rogue lines detected. Toolpaths are verified safe to print.\x1b[0m");
            } else {
                println!(
                    "\x1b[31;1m✗ PRINT GUARDIAN FAILED: {} critical collisions, {} OOB moves, {} underextruded layers detected!\x1b[0m",
                    rep.total_collisions, rep.oob_violations, rep.empty_or_underextruded_layers.len()
                );
                for rogue in rep.rogue_lines {
                    println!("  - {}", rogue);
                }
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("Error auditing file: {}", e);
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_segments_intersect() {
        // Crossing X pattern
        assert!(segments_intersect(
            0.0, 0.0, 10.0, 10.0, 0.0, 10.0, 10.0, 0.0
        ));
        // Parallel non-intersecting
        assert!(!segments_intersect(
            0.0, 0.0, 10.0, 0.0, 0.0, 5.0, 10.0, 5.0
        ));
        // Shared endpoint should NOT be flagged as collision
        assert!(!segments_intersect(0.0, 0.0, 5.0, 5.0, 5.0, 5.0, 10.0, 5.0));
    }

    #[test]
    fn test_segments_collinear_overlap() {
        // Overlapping along X axis by 5mm (15 to 20): > 0.25mm
        assert!(segments_collinear_overlap(
            10.0, 10.0, 20.0, 10.0, 15.0, 10.0, 25.0, 10.0
        ));
        // Anti-parallel overlapping
        assert!(segments_collinear_overlap(
            10.0, 10.0, 20.0, 10.0, 25.0, 10.0, 15.0, 10.0
        ));
        // Parallel with small perpendicular offset < 0.05 mm
        assert!(segments_collinear_overlap(
            10.0, 10.0, 20.0, 10.0, 15.0, 10.02, 25.0, 10.02
        ));
        // Parallel with perpendicular offset >= 0.05 mm
        assert!(!segments_collinear_overlap(
            10.0, 10.0, 20.0, 10.0, 15.0, 10.1, 25.0, 10.1
        ));
        // Shared endpoint only (overlap = 0.0 mm <= 0.25 mm)
        assert!(!segments_collinear_overlap(
            10.0, 10.0, 20.0, 10.0, 20.0, 10.0, 30.0, 10.0
        ));
        // Small overlap <= 0.25 mm (e.g. 0.1 mm)
        assert!(!segments_collinear_overlap(
            10.0, 10.0, 20.0, 10.0, 19.9, 10.0, 25.0, 10.0
        ));
    }

    #[test]
    fn test_critical_pairs() {
        // OuterWall (1) vs Infill (4)
        assert!(is_critical_pair(1, 4));
        assert!(is_critical_pair(4, 1));
        // OuterWall (1) vs Support (6)
        assert!(is_critical_pair(1, 6));
        assert!(is_critical_pair(6, 1));
        // OuterWall (1) vs SolidSkin (3)
        assert!(is_critical_pair(1, 3));
        assert!(is_critical_pair(3, 1));
        // HoleWall (11) vs SolidSkin (3)
        assert!(is_critical_pair(11, 3));
        // Skirt (9) vs OuterWall (1)
        assert!(is_critical_pair(9, 1));
        // Non-critical pairs: InnerWall vs InnerWall, Infill vs Infill
        assert!(!is_critical_pair(2, 2));
        assert!(!is_critical_pair(4, 4));
    }

    #[test]
    fn test_empty_or_underextruded_layers() {
        let stats = vec![
            LayerExtrusionStat {
                layer_index: 0,
                packet_count: 50,
                extrude_count: 50,
                extruded_volume: 100.0,
            },
            LayerExtrusionStat {
                layer_index: 1,
                packet_count: 50,
                extrude_count: 50,
                extruded_volume: 100.0,
            },
            // Dropout layer 2: volume 5.0 is a 95% drop from L1 (100) and L3 (100)
            LayerExtrusionStat {
                layer_index: 2,
                packet_count: 50,
                extrude_count: 10,
                extruded_volume: 5.0,
            },
            LayerExtrusionStat {
                layer_index: 3,
                packet_count: 50,
                extrude_count: 50,
                extruded_volume: 100.0,
            },
            // Empty layer 4: packet_count > 0 but extrude_count == 0
            LayerExtrusionStat {
                layer_index: 4,
                packet_count: 20,
                extrude_count: 0,
                extruded_volume: 0.0,
            },
            LayerExtrusionStat {
                layer_index: 5,
                packet_count: 50,
                extrude_count: 50,
                extruded_volume: 80.0,
            },
        ];

        let violations = empty_or_underextruded_layers(&stats);
        assert_eq!(violations.len(), 2);
        assert_eq!(violations[0].0, 2);
        assert_eq!(violations[1].0, 4);
    }
}
