//! Infill layer support invariant test.
//!
//! Ensures that every infill bead (role code 4) on layer `L > 0` has physical
//! support on layer `L - 1` immediately below it — catching missing/skipped
//! infill layers and floating unsupported infill segments.
//!
//! Hard-fails with per-layer diagnostics (layer index, Z height, layer L-1
//! infill/skin/total counts, unsupported bead count, worst XY gap, and sample
//! coordinates) so defects can be iterated and fixed.

use std::path::Path;
use tessera_export::vir_container::open_prefix;
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

const ROLE_SKIN: u8 = 3;
const ROLE_INFILL: u8 = 4;
const ROLE_BRIDGE: u8 = 5;

/// Maximum allowed XY overhang (mm) for ANY point along an infill bead relative
/// to supporting extrusion on layer `L - 1`.
///
/// For a 0.42 mm nozzle and 0.228 mm layer height, a 60° overhang is
/// `0.228 * tan(60°) = 0.395 mm` and ~1.3x bead width is `0.55 mm`. Any point
/// on an infill bead further than `0.55 mm` from every bead on `L - 1` is an
/// unsupported angled overhang printing into mid-air.
const MAX_OVERHANG_GAP_MM: f64 = 0.55;

#[derive(Copy, Clone)]
struct Seg2D {
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
}

fn point_to_seg_dist2(px: f64, py: f64, s: Seg2D) -> f64 {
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

fn packet_to_segs(pkt: &VectraIrQuinticSplinePacket) -> [Seg2D; 2] {
    let p0 = pkt.eval_position(0.0);
    let pm = pkt.eval_position(0.5);
    let p1 = pkt.eval_position(1.0);
    [
        Seg2D {
            ax: p0[0] as f64,
            ay: p0[1] as f64,
            bx: pm[0] as f64,
            by: pm[1] as f64,
        },
        Seg2D {
            ax: pm[0] as f64,
            ay: pm[1] as f64,
            bx: p1[0] as f64,
            by: p1[1] as f64,
        },
    ]
}

/// Worst (maximum) XY distance from sampled points along `pkt` to the nearest
/// supporting segment on layer `L - 1`. Returns `(worst_dist_mm, worst_xy)`.
fn max_overhang_to_layer_below(pkt: &VectraIrQuinticSplinePacket, below: &[Seg2D]) -> (f64, [f32; 2]) {
    if below.is_empty() {
        let p = pkt.eval_position(0.5);
        return (f64::INFINITY, [p[0], p[1]]);
    }
    let samples = [0.0f32, 0.25, 0.5, 0.75, 1.0];
    let mut worst_d = 0.0f64;
    let mut worst_pt = [0.0f32; 2];
    for u in samples {
        let p = pkt.eval_position(u);
        let px = p[0] as f64;
        let py = p[1] as f64;
        let mut best_d2 = f64::INFINITY;
        for &s in below {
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
            worst_pt = [p[0], p[1]];
        }
    }
    (worst_d, worst_pt)
}

fn assert_infill_layers_supported(vir_path: &Path) {
    let bytes = std::fs::read(vir_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", vir_path.display()));
    let prefix = open_prefix(&bytes)
        .unwrap_or_else(|e| panic!("failed to open {}: {e:?}", vir_path.display()));
    let n_layers = prefix.layer_count();
    assert!(n_layers > 1, "expected multi-layer .vir, got {n_layers}");

    let mut prev_segs: Vec<Seg2D> = Vec::new();
    let mut prev_infill_count = 0usize;
    let mut prev_skin_count = 0usize;
    let mut prev_bridge_count = 0usize;
    let mut prev_total_extrude = 0usize;

    let mut failures: Vec<String> = Vec::new();
    let mut total_infill_layers = 0usize;
    let mut total_infill_beads = 0usize;

    for layer in 0..n_layers {
        let pkts = prefix
            .packets_for(layer)
            .unwrap_or_else(|e| panic!("packets_for({layer}) failed: {e:?}"));

        let mut cur_segs: Vec<Seg2D> = Vec::with_capacity(pkts.len() * 2);
        let mut cur_infill: Vec<&VectraIrQuinticSplinePacket> = Vec::new();
        let mut cur_skin = 0usize;
        let mut cur_bridge = 0usize;

        for pkt in &pkts {
            let role = pkt.reserved_pad;
            if (1..=12).contains(&role) {
                let s = packet_to_segs(pkt);
                cur_segs.push(s[0]);
                cur_segs.push(s[1]);
                if role == ROLE_INFILL {
                    cur_infill.push(pkt);
                } else if role == ROLE_SKIN {
                    cur_skin += 1;
                } else if role == ROLE_BRIDGE {
                    cur_bridge += 1;
                }
            }
        }

        if layer > 0 && !cur_infill.is_empty() {
            total_infill_layers += 1;
            total_infill_beads += cur_infill.len();

            let z_mm = prefix
                .layer_entry(layer)
                .map(|e| e.z_nm as f32 / 1_000_000.0)
                .unwrap_or(f32::NAN);

            // Check 1: layer L-1 must have extrusion below if layer L has infill.
            let missing_below_layer = prev_total_extrude == 0;

            // Check 2: EVERY sampled point along each infill bead on layer L must be
            // within MAX_OVERHANG_GAP_MM of at least one supporting extrusion segment
            // on layer L-1 (no unsupported angled overhangs).
            let mut unsupported_count = 0usize;
            let mut worst_gap = 0.0f64;
            let mut worst_sample: Option<[f32; 2]> = None;

            for pkt in &cur_infill {
                let (gap, pt) = max_overhang_to_layer_below(pkt, &prev_segs);
                if gap > MAX_OVERHANG_GAP_MM {
                    unsupported_count += 1;
                    if gap > worst_gap {
                        worst_gap = gap;
                        worst_sample = Some(pt);
                    }
                }
            }

            if missing_below_layer || unsupported_count > 0 {
                let sample_str = match worst_sample {
                    Some(pt) => format!("worst_pt=({:.2},{:.2}) overhang={:.2}mm", pt[0], pt[1], worst_gap),
                    None => format!("overhang<={MAX_OVERHANG_GAP_MM:.2}mm"),
                };
                failures.push(format!(
                    "layer {layer} (z={z_mm:.3}mm): infill_beads={} unsupported={}/{} \
                     missing_below_layer={} | layer {} below: infill={} skin={} bridge={} total_extrude={} | {}",
                    cur_infill.len(),
                    unsupported_count,
                    cur_infill.len(),
                    missing_below_layer,
                    layer - 1,
                    prev_infill_count,
                    prev_skin_count,
                    prev_bridge_count,
                    prev_total_extrude,
                    sample_str,
                ));
            }
        }

        prev_segs = cur_segs;
        prev_infill_count = cur_infill.len();
        prev_skin_count = cur_skin;
        prev_bridge_count = cur_bridge;
        prev_total_extrude = prev_segs.len() / 2;
    }

    assert!(
        total_infill_layers > 0,
        "{} had 0 infill layers — test did not exercise infill",
        vir_path.display()
    );

    if !failures.is_empty() {
        panic!(
            "INFILL LAYER SUPPORT FAILURE in {} ({} failing layer(s) out of {} infill layers, {} infill beads):\n  {}",
            vir_path.display(),
            failures.len(),
            total_infill_layers,
            total_infill_beads,
            failures.join("\n  ")
        );
    }
}

#[test]
fn benchy_every_infill_layer_has_supporting_layer_below() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let vir_path = repo_root.join("target/benchy.vir");
    assert!(
        vir_path.exists(),
        "expected sliced benchy at {} (run validate.sh or vectra-cli first)",
        vir_path.display()
    );
    assert_infill_layers_supported(&vir_path);
}
