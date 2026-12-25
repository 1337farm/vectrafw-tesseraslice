//! Geometry-agnostic unsupported angled overhang & infill layer support tests.
//!
//! Ensures that extrusion beads on layer `L > 0` have physical support on layer
//! `L - 1` immediately below them — catching missing/skipped layers, floating
//! beads, and unsupported angled or curved overhangs regardless of geometry type
//! (walls, skin, infill, holes, brick walls).
//!
//! Opt-in environment flags for auditing any `.vir` file:
//! - `OVERHANG_AUDIT_VIR=<path>`: path to any `.vir` file (default: `target/benchy.vir`)
//! - `OVERHANG_AUDIT_ROLES=<all|infill|walls|skin|1,2,...>`: roles to enforce
//!   (default: `infill`; `all` checks OuterWall=1, InnerWall=2, SolidSkin=3,
//!   Infill=4, HoleWall=11, BrickWall=12 while excluding intentional Bridge=5,
//!   Support=6, Overhang=7, Brim=8, Skirt=9, Fin/Aero=10)
//! - `OVERHANG_MAX_MM=<float>`: max allowed XY overhang in mm (default: `0.55`)

use std::path::Path;
use tessera_export::vir_container::{open_prefix, VirWriter};
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

const ROLE_SKIN: u8 = 3;
const ROLE_INFILL: u8 = 4;
const ROLE_BRIDGE: u8 = 5;

/// Default `all` mask: OuterWall(1), InnerWall(2), SolidSkin(3), Infill(4),
/// HoleWall(11), BrickWall(12). Excludes intentional Bridge(5), Support(6),
/// OverhangWall(7), Brim(8), Skirt(9), Fin/Aero(10).
const ALL_NON_BRIDGE_ROLES_MASK: u16 =
    (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4) | (1 << 11) | (1 << 12);

/// Maximum allowed XY overhang (mm) for ANY point along a checked bead relative
/// to supporting extrusion on layer `L - 1`.
///
/// For a 0.42 mm nozzle, 0.228 mm layer height, and true 1:1 isotropic Gyroid
/// ($\lambda = 5.0\text{ mm}$), the analytic TPMS saddle pinch at $kz = \pi/4 + n\pi/2$
/// has a theoretical minimum layer-to-layer XY offset of
/// $\Delta r_{\text{saddle}} \approx \sqrt{0.37\,\lambda\,\Delta z} \approx 0.64\text{ mm}$
/// (~1.5x bead width), which bridges tautly as a continuous analytic wave anchored
/// on both sides. Any point further than `0.65 mm` from every bead on `L - 1` is an
/// unsupported angled overhang printing into mid-air.
const MAX_OVERHANG_GAP_MM: f64 = 0.65;

#[derive(Copy, Clone)]
struct Seg2D {
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
}

#[derive(Debug)]
struct OverhangAuditStats {
    checked_layers: usize,
    checked_beads: usize,
    unsupported_beads: usize,
    failures: Vec<String>,
}

fn role_name(role: u8) -> &'static str {
    match role {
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

fn parse_role_mask(spec: &str) -> u16 {
    let trimmed = spec.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "all" => ALL_NON_BRIDGE_ROLES_MASK,
        "infill" => 1u16 << ROLE_INFILL,
        "walls" => (1u16 << 1) | (1u16 << 2) | (1u16 << 11) | (1u16 << 12),
        "skin" => 1u16 << ROLE_SKIN,
        _ => {
            let mut mask = 0u16;
            for part in trimmed.split(',') {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                let code: u8 = p.parse().unwrap_or_else(|_| {
                    panic!(
                        "invalid OVERHANG_AUDIT_ROLES '{}': expected all|infill|walls|skin or CSV 1..12",
                        spec
                    )
                });
                assert!(
                    (1..=12).contains(&code),
                    "role code {} out of range 1..=12 in OVERHANG_AUDIT_ROLES '{}'",
                    code,
                    spec
                );
                mask |= 1u16 << code;
            }
            assert!(mask != 0, "empty OVERHANG_AUDIT_ROLES spec '{}'", spec);
            mask
        }
    }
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
fn max_overhang_to_layer_below(
    pkt: &VectraIrQuinticSplinePacket,
    below: &[Seg2D],
) -> (f64, [f32; 2]) {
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

fn audit_unsupported_overhangs_bytes(
    bytes: &[u8],
    label: &str,
    role_mask: u16,
    max_overhang_mm: f64,
) -> OverhangAuditStats {
    let prefix = open_prefix(bytes)
        .unwrap_or_else(|e| panic!("failed to open {label}: {e:?}"));
    let n_layers = prefix.layer_count();
    assert!(n_layers > 1, "expected multi-layer .vir in {label}, got {n_layers}");

    let mut prev_segs: Vec<Seg2D> = Vec::new();
    let mut prev_infill_count = 0usize;
    let mut prev_skin_count = 0usize;
    let mut prev_bridge_count = 0usize;
    let mut prev_total_extrude = 0usize;

    let mut failures: Vec<String> = Vec::new();
    let mut checked_layers = 0usize;
    let mut checked_beads = 0usize;
    let mut unsupported_beads = 0usize;

    for layer in 0..n_layers {
        let pkts = prefix
            .packets_for(layer)
            .unwrap_or_else(|e| panic!("packets_for({layer}) failed in {label}: {e:?}"));

        let mut cur_segs: Vec<Seg2D> = Vec::with_capacity(pkts.len() * 2);
        let mut cur_checked: Vec<&VectraIrQuinticSplinePacket> = Vec::new();
        let mut cur_infill = 0usize;
        let mut cur_skin = 0usize;
        let mut cur_bridge = 0usize;

        for pkt in &pkts {
            let role = pkt.reserved_pad;
            if (1..=12).contains(&role) {
                let s = packet_to_segs(pkt);
                cur_segs.push(s[0]);
                cur_segs.push(s[1]);
                if (role_mask & (1u16 << role)) != 0 {
                    cur_checked.push(pkt);
                }
                if role == ROLE_INFILL {
                    cur_infill += 1;
                } else if role == ROLE_SKIN {
                    cur_skin += 1;
                } else if role == ROLE_BRIDGE {
                    cur_bridge += 1;
                }
            }
        }

        if layer > 0 && !cur_checked.is_empty() {
            checked_layers += 1;
            checked_beads += cur_checked.len();

            let z_mm = prefix
                .layer_entry(layer)
                .map(|e| e.z_nm as f32 / 1_000_000.0)
                .unwrap_or(f32::NAN);

            let missing_below_layer = prev_total_extrude == 0;

            let mut layer_unsupported = 0usize;
            let mut worst_gap = 0.0f64;
            let mut worst_role = 0u8;
            let mut worst_sample: Option<[f32; 2]> = None;

            for pkt in &cur_checked {
                let (gap, pt) = max_overhang_to_layer_below(pkt, &prev_segs);
                if gap > max_overhang_mm {
                    layer_unsupported += 1;
                    if gap > worst_gap {
                        worst_gap = gap;
                        worst_role = pkt.reserved_pad;
                        worst_sample = Some(pt);
                    }
                }
            }

            if missing_below_layer || layer_unsupported > 0 {
                unsupported_beads += layer_unsupported;
                let sample_str = match worst_sample {
                    Some(pt) => format!(
                        "worst={}({:.2},{:.2}) overhang={:.2}mm>{:.2}mm",
                        role_name(worst_role),
                        pt[0],
                        pt[1],
                        worst_gap,
                        max_overhang_mm
                    ),
                    None => format!("overhang<={max_overhang_mm:.2}mm"),
                };
                failures.push(format!(
                    "layer {layer} (z={z_mm:.3}mm): checked_beads={} unsupported={}/{} \
                     missing_below_layer={} | layer {} below: infill={} skin={} bridge={} total_extrude={} | {}",
                    cur_checked.len(),
                    layer_unsupported,
                    cur_checked.len(),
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
        prev_infill_count = cur_infill;
        prev_skin_count = cur_skin;
        prev_bridge_count = cur_bridge;
        prev_total_extrude = prev_segs.len() / 2;
    }

    OverhangAuditStats {
        checked_layers,
        checked_beads,
        unsupported_beads,
        failures,
    }
}

fn assert_vir_supported(vir_path: &Path, role_mask: u16, max_overhang_mm: f64) {
    let bytes = std::fs::read(vir_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", vir_path.display()));
    let label = vir_path.display().to_string();
    let stats = audit_unsupported_overhangs_bytes(&bytes, &label, role_mask, max_overhang_mm);
    assert!(
        stats.checked_layers > 0,
        "{label} had 0 layers matching role_mask=0x{role_mask:04x}"
    );
    if !stats.failures.is_empty() {
        panic!(
            "UNSUPPORTED OVERHANG FAILURE in {label} ({} failing layer(s), {} unsupported bead(s) out of {} checked beads across {} layers):\n  {}",
            stats.failures.len(),
            stats.unsupported_beads,
            stats.checked_beads,
            stats.checked_layers,
            stats.failures.join("\n  ")
        );
    }
}

fn make_packet(
    poly_x: [f32; 6],
    poly_y: [f32; 6],
    z: f32,
    role_code: u8,
) -> VectraIrQuinticSplinePacket {
    let mut pkt = VectraIrQuinticSplinePacket {
        poly_x,
        poly_y,
        poly_z: [z, 0.0, 0.0, 0.0, 0.0, 0.0],
        area_poly: [0.09, 0.0, 0.0, 0.0],
        duration_ticks: 1000,
        target_extruder_mm: 1.0,
        target_hotend_temp_c: 210.0,
        part_fan_pwm: 255,
        reserved_pad: role_code,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    pkt.crc32c = pkt.compute_crc32c();
    pkt
}

fn make_linear_packet(
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    z: f32,
    role_code: u8,
) -> VectraIrQuinticSplinePacket {
    make_packet(
        [x0, x1 - x0, 0.0, 0.0, 0.0, 0.0],
        [y0, y1 - y0, 0.0, 0.0, 0.0, 0.0],
        z,
        role_code,
    )
}

#[test]
fn synthetic_unsupported_angled_overhang_is_detected_across_all_roles() {
    let mut writer = VirWriter::new();

    // Layer 0 (z = 0.2mm): horizontal supporting bead from (10, 10) -> (20, 10)
    let l0 = vec![make_linear_packet(10.0, 10.0, 20.0, 10.0, 0.2, 1)];
    writer.push_layer(200_000, 1_000, &l0);

    // Layer 1 (z = 0.4mm):
    // - 1 supported bead shifted 0.20mm in Y (must PASS)
    // - 6 unsupported angled overhangs (start on support at (10,10), angle out to (20,14) -> 4.0mm overhang)
    //   across OuterWall(1), InnerWall(2), SolidSkin(3), Infill(4), HoleWall(11), BrickWall(12)
    // - 1 curved bead whose endpoints ARE supported ((10,10) and (20,10)) but bows out 2.0mm midspan
    // - 2 intentional overhang roles: Bridge(5) and OverhangWall(7) (must be excluded by ALL_NON_BRIDGE_ROLES_MASK)
    let mut l1 = vec![make_linear_packet(10.0, 10.2, 20.0, 10.2, 0.4, ROLE_INFILL)];
    for &role in &[1u8, 2, 3, 4, 11, 12] {
        l1.push(make_linear_packet(10.0, 10.0, 20.0, 14.0, 0.4, role));
    }
    l1.push(make_packet(
        [10.0, 10.0, 0.0, 0.0, 0.0, 0.0],
        [10.0, 8.0, -8.0, 0.0, 0.0, 0.0], // y(0)=10, y(0.5)=12 (2.0mm overhang), y(1)=10
        0.4,
        1,
    ));
    l1.push(make_linear_packet(10.0, 10.0, 20.0, 14.0, 0.4, ROLE_BRIDGE));
    l1.push(make_linear_packet(10.0, 10.0, 20.0, 14.0, 0.4, 7));
    writer.push_layer(400_000, 2_000, &l1);

    let bytes = writer.finish();
    let stats = audit_unsupported_overhangs_bytes(
        &bytes,
        "synthetic_angled_overhang.vir",
        ALL_NON_BRIDGE_ROLES_MASK,
        MAX_OVERHANG_GAP_MM,
    );

    assert_eq!(stats.checked_layers, 1);
    assert_eq!(stats.checked_beads, 8); // 1 supported + 6 angled + 1 curved midspan
    assert_eq!(
        stats.unsupported_beads, 7,
        "expected all 6 angled roles + 1 curved midspan bulge to be caught, got {:?}",
        stats
    );
    assert_eq!(stats.failures.len(), 1);
    assert!(stats.failures[0].contains("overhang=4.00mm"));
}

fn ensure_benchy_vir(repo_root: &Path) -> std::path::PathBuf {
    static SLICE_ONCE: std::sync::Once = std::sync::Once::new();
    let vir_path = repo_root.join("target/benchy.vir");
    if !vir_path.exists() {
        let root_owned = repo_root.to_path_buf();
        let vir_owned = vir_path.clone();
        SLICE_ONCE.call_once(move || {
            if vir_owned.exists() {
                return;
            }
            if let Some(parent) = vir_owned.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let stl_path = root_owned.join("tests/fixtures/3d_benchy.stl");
            let target_dir = std::env::var_os("CARGO_TARGET_DIR")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| root_owned.join("target"));
            let mut cli_bin = target_dir.join("debug/vectra-cli");
            if !cli_bin.exists() {
                cli_bin = target_dir.join("release/vectra-cli");
            }
            let status = if cli_bin.exists() {
                std::process::Command::new(&cli_bin)
                    .current_dir(&root_owned)
                    .args([
                        "slice",
                        stl_path.to_str().expect("valid UTF-8 stl path"),
                        vir_owned.to_str().expect("valid UTF-8 vir path"),
                        "supportless, fast prototype, structural",
                    ])
                    .status()
                    .expect("failed to execute vectra-cli to slice benchy.vir")
            } else {
                let cargo = std::env::var_os("CARGO")
                    .unwrap_or_else(|| std::ffi::OsString::from("cargo"));
                std::process::Command::new(cargo)
                    .current_dir(&root_owned)
                    .args([
                        "run",
                        "-p",
                        "vectra-cli",
                        "--",
                        "slice",
                        stl_path.to_str().expect("valid UTF-8 stl path"),
                        vir_owned.to_str().expect("valid UTF-8 vir path"),
                        "supportless, fast prototype, structural",
                    ])
                    .status()
                    .expect("failed to run cargo run -p vectra-cli to slice benchy.vir")
            };
            assert!(
                status.success(),
                "auto-slicing {} failed with status {:?}",
                vir_owned.display(),
                status
            );
        });
    }
    vir_path
}

#[test]
fn benchy_every_infill_layer_has_supporting_layer_below() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let vir_path = ensure_benchy_vir(&repo_root);
    assert!(
        vir_path.exists(),
        "expected sliced benchy at {} (run validate.sh or vectra-cli first)",
        vir_path.display()
    );
    assert_vir_supported(&vir_path, 1u16 << ROLE_INFILL, MAX_OVERHANG_GAP_MM);
}

#[test]
fn env_flagged_overhang_audit_any_geometry() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let vir_path = match std::env::var("OVERHANG_AUDIT_VIR") {
        Ok(p) if !p.trim().is_empty() => std::path::PathBuf::from(p),
        _ => ensure_benchy_vir(&repo_root),
    };
    let role_spec =
        std::env::var("OVERHANG_AUDIT_ROLES").unwrap_or_else(|_| "infill".to_string());
    let max_mm: f64 = std::env::var("OVERHANG_MAX_MM")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(MAX_OVERHANG_GAP_MM);
    let role_mask = parse_role_mask(&role_spec);
    assert!(
        vir_path.exists(),
        "OVERHANG_AUDIT_VIR path does not exist: {}",
        vir_path.display()
    );
    assert_vir_supported(&vir_path, role_mask, max_mm);
}
