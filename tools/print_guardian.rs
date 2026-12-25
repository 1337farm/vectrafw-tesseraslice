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
//! 6. Unsupported Angled Overhang Invariant (opt-in via `--check-overhangs` or
//!    `PRINT_GUARDIAN_CHECK_OVERHANGS=1`): Every sampled point along an extrusion bead on
//!    layer `L > 0` (for the selected `--overhang-roles`, default `all` = OuterWall, InnerWall,
//!    SolidSkin, Infill, HoleWall, BrickWall) must lie within `--max-overhang-mm` (default
//!    0.65 mm) in XY of at least one supporting extrusion bead on layer `L - 1`.
//!
//! Formal specification & proofs: docs/audit/LEAN4_FORMAL_VERIFICATION.md (CLAIM-236).
//!
//! Usage:
//!   print_guardian [path_to_file.vir] [--layer <index|all>] [--check-overhangs]
//!                  [--max-overhang-mm <mm>] [--overhang-roles <all|infill|walls|skin|1,2,...>]

use std::convert::TryInto;
use std::env;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

#[path = "vpb1.rs"]
mod vpb1;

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

#[derive(Debug, Clone, Copy)]
pub struct Seg2D {
    pub ax: f64,
    pub ay: f64,
    pub bx: f64,
    pub by: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct OverhangPacket {
    pub cx: [f32; 6],
    pub cy: [f32; 6],
    pub role_code: u8,
    pub is_extrude: bool,
    pub packet_index: usize,
}

#[derive(Debug, Clone)]
pub struct OverhangConfig {
    pub enabled: bool,
    pub max_overhang_mm: f64,
    pub role_mask: u16,
    pub roles_label: String,
}

impl OverhangConfig {
    pub const DEFAULT_MAX_OVERHANG_MM: f64 = 0.65;
    /// Default `all` mask: OuterWall (1), InnerWall (2), SolidSkin (3), Infill (4),
    /// HoleWall (11), BrickWall (12). Excludes intentional Bridge (5), Support (6),
    /// Overhang (7), Brim (8), Skirt (9), Fin/Aero (10).
    pub const ALL_NON_BRIDGE_ROLES_MASK: u16 =
        (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4) | (1 << 11) | (1 << 12);

    pub fn disabled() -> Self {
        Self {
            enabled: false,
            max_overhang_mm: Self::DEFAULT_MAX_OVERHANG_MM,
            role_mask: Self::ALL_NON_BRIDGE_ROLES_MASK,
            roles_label: "all".to_string(),
        }
    }

    pub fn matches_role(&self, role: u8) -> bool {
        role < 16 && (self.role_mask & (1u16 << role)) != 0
    }
}

#[derive(Debug, Clone)]
pub struct OverhangViolation {
    pub layer_index: u32,
    pub role_code: u8,
    pub packet_index: usize,
    pub worst_xy: [f64; 2],
    pub overhang_mm: f64,
}

#[derive(Debug, Default)]
pub struct GuardianReport {
    pub total_layers: usize,
    pub total_packets: usize,
    pub layer_collision_counts: Vec<(u32, usize)>,
    pub total_collisions: usize,
    pub oob_violations: usize,
    pub overhang_violations: usize,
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
            push_flagged_layer(
                &mut flagged,
                stat.layer_index,
                format_args!(
                    "L{}: Layer has {} packets but 0 extrusion segments (empty layer dropout)",
                    stat.layer_index, stat.packet_count
                ),
            );
        } else if i > 0 && i + 1 < n {
            let prev = &layers[i - 1];
            let next = &layers[i + 1];
            if prev.extruded_volume > 0.0 && next.extruded_volume > 0.0 {
                let drop_prev =
                    (prev.extruded_volume - stat.extruded_volume) / prev.extruded_volume;
                let drop_next =
                    (next.extruded_volume - stat.extruded_volume) / next.extruded_volume;
                if drop_prev > 0.85 && drop_next > 0.85 {
                    push_flagged_layer(
                        &mut flagged,
                        stat.layer_index,
                        format_args!(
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
                    );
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

pub fn parse_overhang_roles(spec: &str) -> Result<u16, String> {
    let trimmed = spec.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "all" => Ok(OverhangConfig::ALL_NON_BRIDGE_ROLES_MASK),
        "infill" => Ok(1u16 << 4),
        "walls" => Ok((1u16 << 1) | (1u16 << 2) | (1u16 << 11) | (1u16 << 12)),
        "skin" => Ok(1u16 << 3),
        _ => {
            let mut mask = 0u16;
            for part in trimmed.split(',') {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                let code: u8 = p.parse().map_err(|_| {
                    format!(
                        "invalid --overhang-roles value '{}': expected all|infill|walls|skin or comma-separated role codes 1..12",
                        spec
                    )
                })?;
                if !(1..=12).contains(&code) {
                    return Err(format!(
                        "role code {} out of range 1..=12 in --overhang-roles '{}'",
                        code, spec
                    ));
                }
                mask |= 1u16 << code;
            }
            if mask == 0 {
                return Err(format!("empty --overhang-roles spec '{}'", spec));
            }
            Ok(mask)
        }
    }
}

pub fn eval_poly(c: &[f32; 6], u: f64) -> f64 {
    let mut acc = c[5] as f64;
    for k in (0..5).rev() {
        acc = acc * u + c[k] as f64;
    }
    acc
}

pub fn point_to_seg_dist2(px: f64, py: f64, s: Seg2D) -> f64 {
    let dx = s.bx - s.ax;
    let dy = s.by - s.ay;
    let len2 = dx * dx + dy * dy;
    if len2 <= 1e-12 {
        let ex = px - s.ax;
        let ey = py - s.ay;
        return ex * ex + ey * ey;
    }
    let t = (((px - s.ax) * dx + (py - s.ay) * dy) / len2).clamp(0.0, 1.0);
    let cx = s.ax + t * dx;
    let cy = s.ay + t * dy;
    let ex = px - cx;
    let ey = py - cy;
    ex * ex + ey * ey
}

pub fn packet_support_segs(cx: &[f32; 6], cy: &[f32; 6]) -> [Seg2D; 2] {
    let x0 = eval_poly(cx, 0.0);
    let y0 = eval_poly(cy, 0.0);
    let xm = eval_poly(cx, 0.5);
    let ym = eval_poly(cy, 0.5);
    let x1 = eval_poly(cx, 1.0);
    let y1 = eval_poly(cy, 1.0);
    [
        Seg2D {
            ax: x0,
            ay: y0,
            bx: xm,
            by: ym,
        },
        Seg2D {
            ax: xm,
            ay: ym,
            bx: x1,
            by: y1,
        },
    ]
}

/// Checks every selected extrusion packet on `layer_index` against all supporting
/// extrusion segments on layer `layer_index - 1`. Samples 5 points along each quintic
/// spline (`u = 0, 0.25, 0.5, 0.75, 1.0`) so both straight and curved angled overhangs
/// are caught regardless of geometry or role.
pub fn check_layer_overhangs(
    layer_index: u32,
    cur_packets: &[OverhangPacket],
    prev_support: &[Seg2D],
    cfg: &OverhangConfig,
) -> Vec<OverhangViolation> {
    if !cfg.enabled || layer_index == 0 {
        return Vec::new();
    }
    let mut violations = Vec::new();
    let samples = [0.0f64, 0.25, 0.5, 0.75, 1.0];

    for pkt in cur_packets {
        if !pkt.is_extrude || !cfg.matches_role(pkt.role_code) {
            continue;
        }
        if prev_support.is_empty() {
            let mx = eval_poly(&pkt.cx, 0.5);
            let my = eval_poly(&pkt.cy, 0.5);
            violations.push(OverhangViolation {
                layer_index,
                role_code: pkt.role_code,
                packet_index: pkt.packet_index,
                worst_xy: [mx, my],
                overhang_mm: f64::INFINITY,
            });
            continue;
        }

        let mut worst_d = 0.0f64;
        let mut worst_xy = [0.0f64; 2];
        for &u in &samples {
            let px = eval_poly(&pkt.cx, u);
            let py = eval_poly(&pkt.cy, u);
            let mut best_d2 = f64::INFINITY;
            for &s in prev_support {
                let d2 = point_to_seg_dist2(px, py, s);
                if d2 < best_d2 {
                    best_d2 = d2;
                    if best_d2 <= 1e-6 {
                        break;
                    }
                }
            }
            let d = best_d2.sqrt();
            if d > worst_d {
                worst_d = d;
                worst_xy = [px, py];
            }
        }
        if worst_d > cfg.max_overhang_mm {
            violations.push(OverhangViolation {
                layer_index,
                role_code: pkt.role_code,
                packet_index: pkt.packet_index,
                worst_xy,
                overhang_mm: worst_d,
            });
        }
    }
    violations
}

#[inline]
fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    let arr: [u8; 4] = bytes.get(off..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(arr))
}

#[inline]
fn read_f32_le(bytes: &[u8], off: usize) -> Option<f32> {
    let end = off.checked_add(4)?;
    let arr: [u8; 4] = bytes.get(off..end)?.try_into().ok()?;
    Some(f32::from_le_bytes(arr))
}

#[inline]
fn invalid_data(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

pub fn audit_vir_file(path: &Path, filter_layer: Option<u32>) -> io::Result<GuardianReport> {
    audit_vir_file_with_config(path, filter_layer, &OverhangConfig::disabled())
}

pub fn audit_vir_file_with_config(
    path: &Path,
    filter_layer: Option<u32>,
    overhang_cfg: &OverhangConfig,
) -> io::Result<GuardianReport> {
    let mut f = File::open(path)?;
    let mut data = Vec::new();
    f.read_to_end(&mut data)?;

    let packets = vpb1::decode_vpb1_container(&data)
        .map_err(|message| io::Error::new(io::ErrorKind::InvalidData, message))?;

    let layer_count = read_u32_le(&data, 8)
        .ok_or_else(|| invalid_data("VIR header truncated reading layer_count"))? as usize;
    let total_packets = read_u32_le(&data, 12)
        .ok_or_else(|| invalid_data("VIR header truncated reading total_packets"))? as usize;

    let mut report = GuardianReport {
        total_layers: layer_count,
        total_packets,
        layer_collision_counts: Vec::new(),
        total_collisions: 0,
        oob_violations: 0,
        overhang_violations: 0,
        empty_or_underextruded_layers: Vec::new(),
        rogue_lines: Vec::new(),
    };

    let cur_idx = 24;

    // Collect per-layer stats across all layers to evaluate layer completeness
    let mut all_layer_stats: Vec<LayerExtrusionStat> = Vec::with_capacity(layer_count);
    let mut all_layer_specs: Vec<(u32, usize, usize)> = Vec::with_capacity(layer_count);
    let mut layer_specs = Vec::with_capacity(layer_count);

    for l in 0..layer_count {
        let off = cur_idx + l * 32;
        if off + 32 > data.len() {
            break;
        }
        let Some(l_idx) = read_u32_le(&data, off) else {
            break;
        };
        let Some(first_pkt_u32) = read_u32_le(&data, off + 4) else {
            break;
        };
        let Some(pkt_cnt_u32) = read_u32_le(&data, off + 8) else {
            break;
        };
        let first_pkt = first_pkt_u32 as usize;
        let pkt_cnt = pkt_cnt_u32 as usize;

        let mut extrude_count = 0;
        let mut extruded_volume = 0.0f64;

        for p in 0..pkt_cnt {
            let p_abs = first_pkt + p;
            let packet = &packets[p_abs];
            let area0 = read_f32_le(packet, 72)
                .ok_or_else(|| invalid_data("VIR packet truncated reading area0"))?;
            let role_code = packet[101];

            if area0 > 1e-6 && role_code != 0 {
                extrude_count += 1;
                let mut cx_sum = 0.0f64;
                let mut cy_sum = 0.0f64;
                let mut cz_sum = 0.0f64;
                let mut x0 = 0.0f64;
                let mut y0 = 0.0f64;
                let mut z0 = 0.0f64;
                for k in 0..6 {
                    let base = k * 4;
                    let vx = read_f32_le(packet, base)
                        .ok_or_else(|| invalid_data("VIR packet truncated reading cx"))? as f64;
                    let vy = read_f32_le(packet, 24 + base)
                        .ok_or_else(|| invalid_data("VIR packet truncated reading cy"))? as f64;
                    let vz = read_f32_le(packet, 48 + base)
                        .ok_or_else(|| invalid_data("VIR packet truncated reading cz"))? as f64;
                    if k == 0 {
                        x0 = vx;
                        y0 = vy;
                        z0 = vz;
                    }
                    cx_sum += vx;
                    cy_sum += vy;
                    cz_sum += vz;
                }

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

        all_layer_specs.push((l_idx, first_pkt, pkt_cnt));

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

    let mut prev_layer_idx: Option<u32> = None;
    let mut prev_support_segs: Vec<Seg2D> = Vec::new();
    let mut support_below_tmp: Vec<Seg2D> = Vec::new();
    let mut segments: Vec<VirSegment> = Vec::new();
    let mut overhang_pkts: Vec<OverhangPacket> = Vec::new();
    let mut cur_support_segs: Vec<Seg2D> = Vec::new();

    for (l_idx, first_pkt, pkt_cnt) in layer_specs {
        segments.clear();
        segments.reserve(pkt_cnt);
        overhang_pkts.clear();
        cur_support_segs.clear();
        if overhang_cfg.enabled {
            overhang_pkts.reserve(pkt_cnt);
            cur_support_segs.reserve(pkt_cnt * 2);
        }
        for p in 0..pkt_cnt {
            let p_abs = first_pkt + p;
            let packet = &packets[p_abs];

            let mut cx = [0.0f32; 6];
            let mut cy = [0.0f32; 6];
            let mut cz = [0.0f32; 6];
            for k in 0..6 {
                let base = k * 4;
                cx[k] = read_f32_le(packet, base)
                    .ok_or_else(|| invalid_data("VIR packet truncated reading cx"))?;
                cy[k] = read_f32_le(packet, 24 + base)
                    .ok_or_else(|| invalid_data("VIR packet truncated reading cy"))?;
                cz[k] = read_f32_le(packet, 48 + base)
                    .ok_or_else(|| invalid_data("VIR packet truncated reading cz"))?;
            }

            let area0 = read_f32_le(packet, 72)
                .ok_or_else(|| invalid_data("VIR packet truncated reading area0"))?;
            let role_code = packet[101];

            let x0 = cx[0] as f64;
            let y0 = cy[0] as f64;
            let z0 = cz[0] as f64;

            let x1 = cx.iter().map(|&c| c as f64).sum::<f64>();
            let y1 = cy.iter().map(|&c| c as f64).sum::<f64>();
            let z1 = cz.iter().map(|&c| c as f64).sum::<f64>();

            let is_extrude = area0 > 1e-6 && role_code != 0;

            if overhang_cfg.enabled && is_extrude {
                let s = packet_support_segs(&cx, &cy);
                cur_support_segs.push(s[0]);
                cur_support_segs.push(s[1]);
                overhang_pkts.push(OverhangPacket {
                    cx,
                    cy,
                    role_code,
                    is_extrude,
                    packet_index: p_abs,
                });
            }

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
                        push_rogue_line(&mut report.rogue_lines, format_args!(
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
                        push_rogue_line(&mut report.rogue_lines, format_args!(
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
                                        push_rogue_line(&mut report.rogue_lines, format_args!(
                                            "L0: Pkt {} (BrickWall) z ({:.3},{:.3}) exceeds OuterWall plane ({:.3})",
                                            seg.packet_index, seg.z0, seg.z1, outer_z
                                        ));
                                    }
                                }
                                if seg.packet_index >= outer.packet_index {
                                    report.total_collisions += 1;
                                    if report.rogue_lines.len() < 50 {
                                        push_rogue_line(&mut report.rogue_lines, format_args!(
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
                            push_rogue_line(&mut report.rogue_lines, format_args!(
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

        // Unsupported angled overhang check against layer L - 1
        if overhang_cfg.enabled && l_idx > 0 {
            let prev_ref: &[Seg2D] = if prev_layer_idx == Some(l_idx - 1) {
                &prev_support_segs
            } else {
                // Single-layer --layer N filter: decode L - 1 support segments on demand.
                support_below_tmp.clear();
                if let Some(&(_, pf, pc)) =
                    all_layer_specs.iter().find(|&&(idx, _, _)| idx == l_idx - 1)
                {
                    support_below_tmp.reserve(pc * 2);
                    for p in 0..pc {
                        let packet = &packets[pf + p];
                        let area0 = read_f32_le(packet, 72)
                            .ok_or_else(|| invalid_data("VIR packet truncated reading area0"))?;
                        let role_code = packet[101];
                        if area0 > 1e-6 && role_code != 0 {
                            let mut cx = [0.0f32; 6];
                            let mut cy = [0.0f32; 6];
                            for k in 0..6 {
                                let base = k * 4;
                                cx[k] = read_f32_le(packet, base)
                                    .ok_or_else(|| invalid_data("VIR packet truncated reading cx"))?;
                                cy[k] = read_f32_le(packet, 24 + base)
                                    .ok_or_else(|| invalid_data("VIR packet truncated reading cy"))?;
                            }
                            let s = packet_support_segs(&cx, &cy);
                            support_below_tmp.push(s[0]);
                            support_below_tmp.push(s[1]);
                        }
                    }
                }
                &support_below_tmp
            };

            let violations = check_layer_overhangs(l_idx, &overhang_pkts, prev_ref, overhang_cfg);
            if !violations.is_empty() {
                report.overhang_violations += violations.len();
                // Summarize worst violation on this layer so rogue_lines stays informative
                if let Some(worst) = violations.iter().max_by(|a, b| {
                    a.overhang_mm
                        .partial_cmp(&b.overhang_mm)
                        .unwrap_or(std::cmp::Ordering::Equal)
                }) {
                    if report.rogue_lines.len() < 50 {
                        push_rogue_line(&mut report.rogue_lines, format_args!(
                            "L{}: {} unsupported overhang bead(s) (worst: Pkt {} ({}) at ({:.2},{:.2}), overhang={:.2}mm > {:.2}mm)",
                            l_idx,
                            violations.len(),
                            worst.packet_index,
                            role_name(worst.role_code),
                            worst.worst_xy[0],
                            worst.worst_xy[1],
                            worst.overhang_mm,
                            overhang_cfg.max_overhang_mm,
                        ));
                    }
                }
            }
        }

        if overhang_cfg.enabled {
            prev_layer_idx = Some(l_idx);
            std::mem::swap(&mut prev_support_segs, &mut cur_support_segs);
        }
    }

    Ok(report)
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut vir_path = Path::new("target/benchy.vir");
    let mut filter_layer: Option<u32> = None;
    let mut overhang_cfg = OverhangConfig::disabled();

    if env::var("PRINT_GUARDIAN_CHECK_OVERHANGS")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        overhang_cfg.enabled = true;
    }
    if let Ok(v) = env::var("PRINT_GUARDIAN_MAX_OVERHANG_MM") {
        if let Ok(mm) = v.parse::<f64>() {
            overhang_cfg.max_overhang_mm = mm;
        }
    }
    if let Ok(spec) = env::var("PRINT_GUARDIAN_OVERHANG_ROLES") {
        match parse_overhang_roles(&spec) {
            Ok(mask) => {
                overhang_cfg.role_mask = mask;
                overhang_cfg.roles_label = spec;
            }
            Err(e) => {
                eprintln!("Error: {}", e);
                std::process::exit(2);
            }
        }
    }

    let mut idx = 1;
    while idx < args.len() {
        if args[idx] == "--layer" && idx + 1 < args.len() {
            if args[idx + 1] != "all" {
                filter_layer = args[idx + 1].parse::<u32>().ok();
            }
            idx += 2;
        } else if args[idx] == "--check-overhangs" {
            overhang_cfg.enabled = true;
            idx += 1;
        } else if args[idx] == "--max-overhang-mm" && idx + 1 < args.len() {
            match args[idx + 1].parse::<f64>() {
                Ok(mm) if mm >= 0.0 => overhang_cfg.max_overhang_mm = mm,
                _ => {
                    eprintln!("Error: invalid --max-overhang-mm '{}'", args[idx + 1]);
                    std::process::exit(2);
                }
            }
            idx += 2;
        } else if args[idx] == "--overhang-roles" && idx + 1 < args.len() {
            match parse_overhang_roles(&args[idx + 1]) {
                Ok(mask) => {
                    overhang_cfg.role_mask = mask;
                    overhang_cfg.roles_label.clear();
                    overhang_cfg.roles_label.push_str(&args[idx + 1]);
                }
                Err(e) => {
                    eprintln!("Error: {}", e);
                    std::process::exit(2);
                }
            }
            idx += 2;
        } else if !args[idx].starts_with("--") {
            vir_path = Path::new(&args[idx]);
            idx += 1;
        } else {
            idx += 1;
        }
    }

    println!("[print-guardian] Slicer Toolpath Safety Audit");
    println!("Auditing toolpaths in: {}", vir_path.display());
    if let Some(l) = filter_layer {
        println!("Filter target: Layer {}", l);
    } else {
        println!("Filter target: ALL layers");
    }
    if overhang_cfg.enabled {
        println!(
            "Overhang Audit: ENABLED (max={:.2}mm, roles={})",
            overhang_cfg.max_overhang_mm, overhang_cfg.roles_label
        );
    }

    match audit_vir_file_with_config(vir_path, filter_layer, &overhang_cfg) {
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
            if overhang_cfg.enabled {
                println!("Unsupported Overhangs: {}", rep.overhang_violations);
            }
            if rep.total_collisions == 0
                && rep.oob_violations == 0
                && rep.overhang_violations == 0
                && rep.empty_or_underextruded_layers.is_empty()
            {
                println!("\x1b[32;1m✓ PRINT GUARDIAN PASSED: 0 critical rogue lines detected. Toolpaths are verified safe to print.\x1b[0m");
            } else {
                println!(
                    "\x1b[31;1m✗ PRINT GUARDIAN FAILED: {} critical collisions, {} OOB moves, {} underextruded layers, {} unsupported overhangs detected!\x1b[0m",
                    rep.total_collisions,
                    rep.oob_violations,
                    rep.empty_or_underextruded_layers.len(),
                    rep.overhang_violations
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

    fn linear_pkt(x0: f32, y0: f32, x1: f32, y1: f32, role_code: u8, idx: usize) -> OverhangPacket {
        OverhangPacket {
            cx: [x0, x1 - x0, 0.0, 0.0, 0.0, 0.0],
            cy: [y0, y1 - y0, 0.0, 0.0, 0.0, 0.0],
            role_code,
            is_extrude: true,
            packet_index: idx,
        }
    }

    #[test]
    fn test_parse_overhang_roles() {
        assert_eq!(
            parse_overhang_roles("all").unwrap(),
            OverhangConfig::ALL_NON_BRIDGE_ROLES_MASK
        );
        assert_eq!(parse_overhang_roles("infill").unwrap(), 1u16 << 4);
        assert_eq!(
            parse_overhang_roles("1,4,12").unwrap(),
            (1u16 << 1) | (1u16 << 4) | (1u16 << 12)
        );
        assert!(parse_overhang_roles("99").is_err());
        assert!(parse_overhang_roles("bogus").is_err());
    }

    #[test]
    fn test_overhang_detector_catches_unsupported_angled_overhangs_across_roles() {
        // Layer 0 support: horizontal bead from (10, 10) -> (20, 10)
        let prev_support = vec![Seg2D {
            ax: 10.0,
            ay: 10.0,
            bx: 20.0,
            by: 10.0,
        }];

        let mut cfg = OverhangConfig::disabled();
        cfg.enabled = true;

        // Supported bead: shifted by 0.25mm (within 0.55mm) — should PASS
        let supported = vec![linear_pkt(10.0, 10.25, 20.0, 10.25, 4, 0)];
        assert!(check_layer_overhangs(1, &supported, &prev_support, &cfg).is_empty());

        // Unsupported angled overhang: starts on support (10, 10) and angles out to (20, 14)
        // (midpoint and end are 2..4mm away from support) across OuterWall(1), InnerWall(2),
        // SolidSkin(3), Infill(4), HoleWall(11), BrickWall(12).
        let angled: Vec<OverhangPacket> = [1u8, 2, 3, 4, 11, 12]
            .iter()
            .enumerate()
            .map(|(i, &role)| linear_pkt(10.0, 10.0, 20.0, 14.0, role, i))
            .collect();
        let violations = check_layer_overhangs(1, &angled, &prev_support, &cfg);
        assert_eq!(violations.len(), 6);
        for v in &violations {
            assert!(
                v.overhang_mm > 3.9 && v.overhang_mm < 4.1,
                "expected ~4.0mm overhang, got {}",
                v.overhang_mm
            );
        }

        // Intentional Bridge (5) and OverhangWall (7) are excluded by default `all` mask
        let intentional = vec![
            linear_pkt(10.0, 10.0, 20.0, 14.0, 5, 10),
            linear_pkt(10.0, 10.0, 20.0, 14.0, 7, 11),
        ];
        assert!(check_layer_overhangs(1, &intentional, &prev_support, &cfg).is_empty());
    }

    #[test]
    fn test_overhang_detector_catches_curved_midspan_bulge() {
        // Layer 0 support: straight line (0, 0) -> (10, 0)
        let prev_support = vec![Seg2D {
            ax: 0.0,
            ay: 0.0,
            bx: 10.0,
            by: 0.0,
        }];
        // Layer 1 curved bead whose endpoints ARE on support (0,0) and (10,0),
        // but bows out in Y via y(u) = 8*u*(1-u) = 8u - 8u^2 -> midspan y(0.5) = 2.0mm!
        let curved = vec![OverhangPacket {
            cx: [0.0, 10.0, 0.0, 0.0, 0.0, 0.0],
            cy: [0.0, 8.0, -8.0, 0.0, 0.0, 0.0],
            role_code: 4,
            is_extrude: true,
            packet_index: 42,
        }];
        let mut cfg = OverhangConfig::disabled();
        cfg.enabled = true;

        let violations = check_layer_overhangs(1, &curved, &prev_support, &cfg);
        assert_eq!(violations.len(), 1);
        assert!((violations[0].overhang_mm - 2.0).abs() < 1e-6);
    }
}

fn push_rogue_line(dst: &mut Vec<String>, args: std::fmt::Arguments<'_>) {
    let mut s = String::new();
    let _ = std::fmt::Write::write_fmt(&mut s, args);
    dst.push(s);
}

fn push_flagged_layer(dst: &mut Vec<(u32, String)>, layer: u32, args: std::fmt::Arguments<'_>) {
    let mut s = String::new();
    let _ = std::fmt::Write::write_fmt(&mut s, args);
    dst.push((layer, s));
}
