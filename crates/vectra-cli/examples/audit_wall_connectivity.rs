//! Brute-force same-layer wall connectivity validator.
//!
//! For every layer of a `.vir` container, every solid-layer (role 3) and top
//! surface segment endpoint must coincide with / touch / overlap a wall
//! structure (roles 1 outer, 2 inner, 7 overhang wall, 11 hole wall, 12 brick)
//! **on the exact same layer index** — never a different layer.
//!
//! Exhaustive over performance: all endpoints × all same-layer wall segments,
//! with a uniform grid over the layer bbox only to keep runtime practical on
//! large prints. Tolerance is configurable (`--tol`, default 0.25 mm).
//!
//! Usage: audit_wall_connectivity <file.vir> [--tol MM] [--json] [--max-report N]
//! Exit: 0 = PASS (no unconnected endpoints), 1 = FAIL, 2 = usage/input error.

use std::process::exit;
use tessera_export::VirReader;
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

const ROLE_SOLID: u8 = 3;
const DEFAULT_TOL_MM: f64 = 0.25;
const MAX_REPORT_DEFAULT: usize = 50;

fn is_wall(role: u8) -> bool {
    matches!(role, 1 | 2 | 7 | 11 | 12)
}

fn seg_ends(p: &VectraIrQuinticSplinePacket) -> ([f32; 2], [f32; 2]) {
    let a = p.eval_position(0.0);
    let b = p.eval_position(1.0);
    ([a[0], a[1]], [b[0], b[1]])
}

fn pt_seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let l2 = dx * dx + dy * dy;
    if l2 < 1e-12 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0);
    (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy))
}

/// Uniform grid over a layer's wall segments for practical brute force.
struct WallGrid {
    cell: f64,
    min: [f64; 2],
    buckets: std::collections::HashMap<(i64, i64), Vec<usize>>,
    segs: Vec<([f64; 2], [f64; 2])>,
}

impl WallGrid {
    fn new(segs: Vec<([f64; 2], [f64; 2])>, cell: f64) -> Self {
        let mut min = [f64::MAX; 2];
        let mut max = [f64::MIN; 2];
        for (a, b) in &segs {
            for p in [a, b] {
                min[0] = min[0].min(p[0]);
                min[1] = min[1].min(p[1]);
                max[0] = max[0].max(p[0]);
                max[1] = max[1].max(p[1]);
            }
        }
        if !min[0].is_finite() {
            min = [0.0; 2];
            // `max` is write-only after this point (buckets use f64::max on
            // coordinates directly), so resetting it here is dead — omit.
        }
        let cell = cell.max(1e-6);
        let mut buckets: std::collections::HashMap<(i64, i64), Vec<usize>> = std::collections::HashMap::new();
        for (i, (a, b)) in segs.iter().enumerate() {
            let x0 = ((a[0].min(b[0]) - min[0]) / cell).floor() as i64;
            let x1 = ((a[0].max(b[0]) - min[0]) / cell).floor() as i64;
            let y0 = ((a[1].min(b[1]) - min[1]) / cell).floor() as i64;
            let y1 = ((a[1].max(b[1]) - min[1]) / cell).floor() as i64;
            for x in x0..=x1 {
                for y in y0..=y1 {
                    buckets.entry((x, y)).or_default().push(i);
                }
            }
        }
        Self {
            cell,
            min,
            buckets,
            segs,
        }
    }

    fn nearest_wall_dist(&self, p: [f64; 2], tol: f64) -> f64 {
        if self.segs.is_empty() {
            return f64::MAX;
        }
        let cx = ((p[0] - self.min[0]) / self.cell).floor() as i64;
        let cy = ((p[1] - self.min[1]) / self.cell).floor() as i64;
        // search expanding rings until the ring distance exceeds the best found
        let mut best = f64::MAX;
        let max_r = ((tol / self.cell).ceil() as i64).max(1) + 1;
        let mut r = 0i64;
        loop {
            let mut any = false;
            for dx in -r..=r {
                for dy in -r..=r {
                    if dx.abs() != r && dy.abs() != r {
                        continue;
                    }
                    if let Some(list) = self.buckets.get(&(cx + dx, cy + dy)) {
                        any = true;
                        for &i in list {
                            let (a, b) = self.segs[i];
                            let d = pt_seg_dist(p, a, b);
                            if d < best {
                                best = d;
                            }
                        }
                    }
                }
            }
            if best <= tol {
                return best;
            }
            if r as f64 * self.cell >= best || r > max_r {
                // ring radius already exceeds best distance: no need to go further
                if r > max_r || (!any && r > max_r) {
                    break;
                }
                if r as f64 * self.cell >= best {
                    break;
                }
            }
            r += 1;
            if r > 4096 {
                break; // safety bound for pathological inputs
            }
        }
        // exhaustive fallback if grid search missed (empty neighborhoods)
        if best > tol {
            for (a, b) in &self.segs {
                let d = pt_seg_dist(p, *a, *b);
                if d < best {
                    best = d;
                }
            }
        }
        best
    }
}

struct LayerReport {
    layer: u32,
    solid_segments: usize,
    endpoints: usize,
    unconnected: Vec<(usize, [f64; 2], f64)>, // (segment idx, endpoint, nearest wall dist)
}

/// Chain solid packets into beads (contiguous runs where each packet starts
/// where the previous ended) so only true bead endpoints are tested — interior
/// packet joints are mid-bead, not segment ends.
fn chain_beads(segs: Vec<([f64; 2], [f64; 2])>) -> Vec<([f64; 2], [f64; 2])> {
    let mut used = vec![false; segs.len()];
    let mut beads = Vec::new();
    for i in 0..segs.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let (start, mut end) = segs[i];
        loop {
            let mut extended = false;
            for j in 0..segs.len() {
                if used[j] {
                    continue;
                }
                let (a, b) = segs[j];
                if (a[0] - end[0]).abs() < 1e-3 && (a[1] - end[1]).abs() < 1e-3 {
                    used[j] = true;
                    end = b;
                    extended = true;
                    break;
                }
            }
            if !extended {
                break;
            }
        }
        beads.push((start, end));
    }
    beads
}

fn audit_layer(layer: u32, packets: &[VectraIrQuinticSplinePacket], tol: f64) -> LayerReport {
    let mut wall_segs = Vec::new();
    let mut solid_segs: Vec<([f64; 2], [f64; 2])> = Vec::new();
    for p in packets {
        let (a, b) = seg_ends(p);
        if is_wall(p.reserved_pad) {
            wall_segs.push(([a[0] as f64, a[1] as f64], [b[0] as f64, b[1] as f64]));
        } else if p.reserved_pad == ROLE_SOLID {
            solid_segs.push(([a[0] as f64, a[1] as f64], [b[0] as f64, b[1] as f64]));
        }
    }
    let solid = chain_beads(solid_segs);
    // grid cell ~ 4x tolerance keeps each endpoint probe O(1) buckets
    let grid = WallGrid::new(wall_segs, (tol * 4.0).max(0.5));
    let mut unconnected = Vec::new();
    let mut endpoints = 0;
    for (i, (a, b)) in solid.iter().enumerate() {
        for e in [*a, *b] {
            endpoints += 1;
            let d = grid.nearest_wall_dist(e, tol);
            if d > tol {
                unconnected.push((i, e, d));
            }
        }
    }
    LayerReport {
        layer,
        solid_segments: solid.len(),
        endpoints,
        unconnected,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut path = None;
    let mut tol = DEFAULT_TOL_MM;
    let mut json = false;
    let mut max_report = MAX_REPORT_DEFAULT;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--tol" => {
                i += 1;
                tol = args.get(i).and_then(|s| s.parse().ok()).unwrap_or_else(|| {
                    eprintln!("error: --tol needs a positive f64");
                    exit(2);
                });
                if tol.is_nan() || tol <= 0.0 {
                    eprintln!("error: --tol must be > 0");
                    exit(2);
                }
            }
            "--json" => json = true,
            "--max-report" => {
                i += 1;
                max_report = args.get(i).and_then(|s| s.parse().ok()).unwrap_or_else(|| {
                    eprintln!("error: --max-report needs a usize");
                    exit(2);
                });
            }
            "-h" | "--help" => {
                println!("usage: audit_wall_connectivity <file.vir> [--tol MM] [--json] [--max-report N]");
                exit(0);
            }
            s if path.is_none() => path = Some(s.to_owned()),
            _ => {
                eprintln!("error: unexpected argument {:?}", args[i]);
                exit(2);
            }
        }
        i += 1;
    }
    let path = match path {
        Some(p) => p,
        None => {
            eprintln!("error: missing input .vir path");
            exit(2);
        }
    };
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            exit(2);
        }
    };
    let reader = match VirReader::open(&bytes) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: malformed .vir {path}: {e:?}");
            exit(2);
        }
    };
    if !reader.verify() {
        eprintln!("error: .vir {path} fails container CRC verification");
        exit(2);
    }
    let layer_count = reader.layer_count();
    let mut reports = Vec::new();
    for layer in 0..layer_count {
        match reader.packets_from(layer) {
            Ok(pk) => reports.push(audit_layer(layer, &pk, tol)),
            Err(e) => {
                eprintln!("error: layer {layer} unreadable: {e:?}");
                exit(2);
            }
        }
    }
    let total_unconnected: usize = reports.iter().map(|r| r.unconnected.len()).sum();
    let total_endpoints: usize = reports.iter().map(|r| r.endpoints).sum();
    let ok = total_unconnected == 0;
    if json {
        let mut per_layer = String::new();
        for r in &reports {
            if !r.unconnected.is_empty() {
                let _ = std::fmt::Write::write_fmt(&mut per_layer, format_args!(
                    "{{\"layer\":{},\"solid_segments\":{},\"endpoints\":{},\"unconnected\":{}}},",
                    r.layer,
                    r.solid_segments,
                    r.endpoints,
                    r.unconnected.len()
                ));
            }
        }
        println!(
            "{{\"file\":\"{}\",\"tol_mm\":{},\"layers\":{},\"endpoints\":{},\"unconnected\":{},\"verdict\":\"{}\",\"bad_layers\":[{}]}}",
            path, tol, layer_count, total_endpoints, total_unconnected,
            if ok { "PASS" } else { "FAIL" }, per_layer.trim_end_matches(',')
        );
    } else {
        println!("same-layer wall connectivity audit: {path} (tol {tol} mm, {layer_count} layers)");
        for r in &reports {
            if !r.unconnected.is_empty() {
                println!(
                    "  layer {}: {} solid segments, {} endpoints, {} UNCONNECTED",
                    r.layer,
                    r.solid_segments,
                    r.endpoints,
                    r.unconnected.len()
                );
                for (k, (si, e, d)) in r.unconnected.iter().take(max_report).enumerate() {
                    println!(
                        "    #{k} seg {si} end=({:.3},{:.3}) nearest_wall={:.4} mm",
                        e[0], e[1], d
                    );
                }
                if r.unconnected.len() > max_report {
                    println!(
                        "    ... {} more (raise --max-report)",
                        r.unconnected.len() - max_report
                    );
                }
            }
        }
        println!("total endpoints checked: {total_endpoints}, unconnected: {total_unconnected}");
        println!("VERDICT: {}", if ok { "PASS" } else { "FAIL" });
    }
    exit(if ok { 0 } else { 1 });
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectra_core::vectra_ir::FeedforwardEventFlags;

    fn mk(role: u8, x0: f32, y0: f32, x1: f32, y1: f32) -> VectraIrQuinticSplinePacket {
        let mut p = VectraIrQuinticSplinePacket {
            poly_x: [x0, x1 - x0, 0.0, 0.0, 0.0, 0.0],
            poly_y: [y0, y1 - y0, 0.0, 0.0, 0.0, 0.0],
            poly_z: [0.228, 0.0, 0.0, 0.0, 0.0, 0.0],
            area_poly: [0.09, 0.0, 0.0, 0.0],
            duration_ticks: 4,
            target_extruder_mm: 0.0,
            target_hotend_temp_c: 210.0,
            part_fan_pwm: 0,
            reserved_pad: role,
            feedforward_flags: FeedforwardEventFlags::NONE,
            crc32c: 0,
        };
        p.seal();
        p
    }

    /// Connected sample: solid segment endpoint lies on the wall → PASS.
    #[test]
    fn connected_endpoint_passes() {
        let pk = vec![
            mk(1, 0.0, 0.0, 2.0, 0.0), // wall
            mk(1, 2.0, 0.0, 2.0, 2.0),
            mk(3, 0.5, 0.0, 1.5, 0.0), // solid endpoint ON the wall line
        ];
        let r = audit_layer(0, &pk, 0.25);
        assert_eq!(r.unconnected.len(), 0);
    }

    /// Artificially disconnected endpoint (5 mm away from any wall) → flagged.
    #[test]
    fn disconnected_endpoint_flagged() {
        let pk = vec![
            mk(1, 0.0, 0.0, 2.0, 0.0),
            mk(3, 5.0, 5.0, 6.0, 5.0), // dangling solid segment
        ];
        let r = audit_layer(0, &pk, 0.25);
        assert_eq!(r.unconnected.len(), 2);
        assert!(r.unconnected.iter().all(|(_, _, d)| *d > 4.0));
    }

    /// Wall on a DIFFERENT layer must not count: same-layer-only semantics.
    #[test]
    fn cross_layer_wall_does_not_count() {
        // audit_layer only receives one layer's packets; emulate the cross-layer
        // hazard by putting the wall in a separate call — the endpoint on the
        // solid-only layer must be unconnected.
        let solid_only = vec![mk(3, 5.0, 5.0, 6.0, 5.0)];
        let r = audit_layer(1, &solid_only, 0.25);
        assert_eq!(r.unconnected.len(), 2);
        let wall_layer = vec![mk(1, 5.0, 5.0, 6.0, 5.0)];
        let r2 = audit_layer(0, &wall_layer, 0.25);
        assert_eq!(
            r2.endpoints, 0,
            "walls alone have no solid endpoints to check"
        );
    }

    /// Tolerance boundary: endpoint exactly tol away counts as connected.
    #[test]
    fn tolerance_boundary() {
        let pk = vec![
            mk(1, 0.0, 0.0, 2.0, 0.0),
            mk(3, 0.5, 0.25, 1.5, 0.25), // endpoints exactly 0.25 mm from wall
        ];
        let r = audit_layer(0, &pk, 0.25);
        assert_eq!(r.unconnected.len(), 0);
        let r2 = audit_layer(0, &pk, 0.249);
        assert_eq!(r2.unconnected.len(), 2);
    }
}
