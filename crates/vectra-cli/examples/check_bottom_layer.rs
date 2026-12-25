//! Lean bottom-layer wall prover (BROKEN-007 checker).
//!
//! Loads a `.vir` container, takes layer 0 (or `--layer N`), separates wall
//! loops into outer / inner categories by role code (1 outer, 2 inner,
//! 7 overhang wall, 11 hole wall, 12 brick), measures presence, closure and
//! continuity of each loop, and prints a PASS/FAIL verdict with quantitative
//! evidence (wall counts, total wall length, open-loop gap locations, and the
//! fraction of solid-fill endpoints that touch a same-layer wall).
//!
//! Usage: check_bottom_layer <file.vir> [--layer N] [--json]
//! Exit: 0 = PASS (outer wall present, all wall loops closed), 1 = FAIL,
//!       2 = usage / unreadable input.
//!
//! Pure std + workspace crates; deterministic; plain-text + optional JSON line.

use std::process::exit;
use tessera_export::VirReader;
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

const ROLE_OUTER: u8 = 1;
const ROLE_INNER: u8 = 2;
const ROLE_SOLID: u8 = 3;
const ROLE_OVERHANG_WALL: u8 = 7;
const ROLE_HOLE_WALL: u8 = 11;
const ROLE_BRICK: u8 = 12;

fn is_wall(role: u8) -> bool {
    matches!(
        role,
        ROLE_OUTER | ROLE_INNER | ROLE_OVERHANG_WALL | ROLE_HOLE_WALL | ROLE_BRICK
    )
}

/// One wall loop reconstructed from the packet stream of a single bead:
/// packets are chained segments of one bead, so a closed bead's last endpoint
/// equals its first.
struct WallLoop {
    role: u8,
    closed: bool,
    #[allow(dead_code)] // recorded for diagnostics; not read by the summary printer
    length_mm: f64,
    start: [f32; 3],
    end: [f32; 3],
}

/// Arc length of one packet = 8x eval_position samples (analyzer convention).
#[allow(dead_code)] // retained as the reference definition of bead arc length
fn packet_len_mm(p: &VectraIrQuinticSplinePacket) -> f64 {
    let mut len = 0.0f64;
    let mut prev = p.eval_position(0.0);
    for k in 1..=8 {
        let cur = p.eval_position(k as f32 / 8.0);
        len += ((cur[0] - prev[0]) as f64).hypot((cur[1] - prev[1]) as f64);
        prev = cur;
    }
    len
}

/// Segment endpoints of a packet (start = p(0), end = p(1) = sum of coeffs).
fn seg_ends(p: &VectraIrQuinticSplinePacket) -> ([f32; 3], [f32; 3]) {
    (p.eval_position(0.0), p.eval_position(1.0))
}

/// Distance from point p to segment ab (2D, XY plane).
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

struct Verdict {
    layer: u32,
    total_packets: usize,
    outer_walls: usize,
    inner_walls: usize,
    wall_loops: Vec<WallLoop>,
    open_loops: usize,
    wall_len_mm: f64,
    solid_segments: usize,
    solid_ends_touching_wall: usize,
    wall_coverage_ratio: f64,
}

fn analyze(layer: u32, packets: &[VectraIrQuinticSplinePacket]) -> Verdict {
    let mut v = Verdict {
        layer,
        total_packets: packets.len(),
        outer_walls: 0,
        inner_walls: 0,
        wall_loops: Vec::new(),
        open_loops: 0,
        wall_len_mm: 0.0,
        solid_segments: 0,
        solid_ends_touching_wall: 0,
        wall_coverage_ratio: 0.0,
    };
    // Group packets into wall loops: a wall bead is a contiguous run of wall-role
    // packets; closure = last end ≈ first start of the run.
    let mut wall_segs: Vec<([f32; 3], [f32; 3], u8)> = Vec::new();
    let mut solid_ends: Vec<[f64; 2]> = Vec::new();
    for p in packets {
        let (a, b) = seg_ends(p);
        if is_wall(p.reserved_pad) {
            wall_segs.push((a, b, p.reserved_pad));
        } else if p.reserved_pad == ROLE_SOLID {
            v.solid_segments += 1;
            solid_ends.push([a[0] as f64, a[1] as f64]);
            solid_ends.push([b[0] as f64, b[1] as f64]);
        }
    }
    // Reconstruct loops greedily: start a loop at each wall segment, chain while
    // the next segment starts where the current ends.
    let mut used = vec![false; wall_segs.len()];
    for i in 0..wall_segs.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let (start, mut end, role) = (wall_segs[i].0, wall_segs[i].1, wall_segs[i].2);
        let mut chain_len = 0.0f64;
        // walk the chain
        loop {
            let mut extended = false;
            for j in 0..wall_segs.len() {
                if used[j] || wall_segs[j].2 != role {
                    continue;
                }
                let (a, b, _) = wall_segs[j];
                if (a[0] - end[0]).abs() < 1e-3 && (a[1] - end[1]).abs() < 1e-3 {
                    used[j] = true;
                    chain_len += ((b[0] - a[0]) as f64).hypot((b[1] - a[1]) as f64);
                    end = b;
                    extended = true;
                    break;
                }
            }
            if !extended {
                break;
            }
        }
        let closed = (start[0] - end[0]).abs() < 1e-3 && (start[1] - end[1]).abs() < 1e-3;
        if role == ROLE_OUTER {
            v.outer_walls += 1;
        } else {
            v.inner_walls += 1;
        }
        if !closed {
            v.open_loops += 1;
        }
        v.wall_len_mm += chain_len;
        v.wall_loops.push(WallLoop {
            role,
            closed,
            length_mm: chain_len,
            start,
            end,
        });
    }
    // Coverage: fraction of solid-segment endpoints within 0.25 mm of any wall segment.
    const TOUCH_TOL_MM: f64 = 0.25;
    for e in &solid_ends {
        let mut best = f64::MAX;
        for (a, b, _) in &wall_segs {
            let d = pt_seg_dist(*e, [a[0] as f64, a[1] as f64], [b[0] as f64, b[1] as f64]);
            if d < best {
                best = d;
            }
        }
        if best <= TOUCH_TOL_MM {
            v.solid_ends_touching_wall += 1;
        }
    }
    if !solid_ends.is_empty() {
        v.wall_coverage_ratio = v.solid_ends_touching_wall as f64 / solid_ends.len() as f64;
    } else {
        v.wall_coverage_ratio = 1.0;
    }
    v
}

fn pass(v: &Verdict) -> bool {
    // PASS requires at least one closed outer wall and no open wall loops.
    v.outer_walls >= 1 && v.open_loops == 0
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut path: Option<&str> = None;
    let mut layer = 0u32;
    let mut json = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--layer" => {
                i += 1;
                layer = args.get(i).and_then(|s| s.parse().ok()).unwrap_or_else(|| {
                    eprintln!("error: --layer needs a u32, got {:?}", args.get(i));
                    exit(2);
                });
            }
            "--json" => json = true,
            "-h" | "--help" => {
                println!("usage: check_bottom_layer <file.vir> [--layer N] [--json]");
                exit(0);
            }
            s if path.is_none() => path = Some(s),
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
    let packets = match reader.packets_from(layer) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: layer {layer} absent from {path}: {e:?}");
            exit(2);
        }
    };
    let v = analyze(layer, &packets);
    let ok = pass(&v);
    if json {
        println!(
            "{{\"layer\":{},\"packets\":{},\"outer_walls\":{},\"inner_walls\":{},\"open_loops\":{},\"wall_len_mm\":{:.4},\"solid_segments\":{},\"solid_ends_touching_wall\":{},\"wall_coverage_ratio\":{:.4},\"verdict\":\"{}\"}}",
            v.layer, v.total_packets, v.outer_walls, v.inner_walls, v.open_loops,
            v.wall_len_mm, v.solid_segments, v.solid_ends_touching_wall,
            v.wall_coverage_ratio, if ok { "PASS" } else { "FAIL" }
        );
    } else {
        println!("bottom-layer wall check: {path} layer {layer}");
        println!("  packets on layer:        {}", v.total_packets);
        println!("  outer wall loops:        {}", v.outer_walls);
        println!("  inner/hole/brick loops:  {}", v.inner_walls);
        println!("  open (unclosed) loops:   {}", v.open_loops);
        println!("  total wall length:       {:.4} mm", v.wall_len_mm);
        println!("  solid segments:          {}", v.solid_segments);
        println!(
            "  solid ends touching wall: {}/{} (ratio {:.4})",
            v.solid_ends_touching_wall,
            v.solid_segments * 2,
            v.wall_coverage_ratio
        );
        for (k, w) in v.wall_loops.iter().enumerate() {
            if !w.closed {
                println!(
                    "  GAP loop {k}: role={} start=({:.3},{:.3}) end=({:.3},{:.3}) gap={:.4} mm",
                    w.role,
                    w.start[0],
                    w.start[1],
                    w.end[0],
                    w.end[1],
                    ((w.start[0] - w.end[0]) as f64).hypot((w.start[1] - w.end[1]) as f64)
                );
            }
        }
        println!("VERDICT: {}", if ok { "PASS" } else { "FAIL" });
    }
    exit(if ok { 0 } else { 1 });
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

    fn mk_packet(role: u8, x0: f32, y0: f32, x1: f32, y1: f32) -> VectraIrQuinticSplinePacket {
        // straight segment: p(u) = p0 + u*(p1-p0)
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
            feedforward_flags: vectra_core::vectra_ir::FeedforwardEventFlags::NONE,
            crc32c: 0,
        };
        p.seal();
        p
    }

    /// A closed outer wall square + a solid fill segment touching it → PASS.
    #[test]
    fn closed_outer_wall_passes() {
        let pk = vec![
            mk_packet(ROLE_OUTER, 0.0, 0.0, 1.0, 0.0),
            mk_packet(ROLE_OUTER, 1.0, 0.0, 1.0, 1.0),
            mk_packet(ROLE_OUTER, 1.0, 1.0, 0.0, 1.0),
            mk_packet(ROLE_OUTER, 0.0, 1.0, 0.0, 0.0),
            mk_packet(ROLE_SOLID, 0.2, 0.2, 0.8, 0.2),
        ];
        let v = analyze(0, &pk);
        assert_eq!(v.outer_walls, 1);
        assert_eq!(v.open_loops, 0);
        assert!(pass(&v));
        assert!(v.wall_coverage_ratio > 0.99);
    }

    /// No walls at all (the old BROKEN-007 dot output) → FAIL.
    #[test]
    fn no_walls_fails() {
        let pk = vec![
            mk_packet(9, 5.0, 5.0, 6.0, 5.0), // skirt
            mk_packet(ROLE_SOLID, 0.2, 0.2, 0.8, 0.2),
        ];
        let v = analyze(0, &pk);
        assert_eq!(v.outer_walls, 0);
        assert!(!pass(&v));
    }

    /// An open wall loop (gap) → FAIL with the gap reported.
    #[test]
    fn open_wall_loop_fails() {
        let pk = vec![
            mk_packet(ROLE_OUTER, 0.0, 0.0, 1.0, 0.0),
            mk_packet(ROLE_OUTER, 1.0, 0.0, 1.0, 1.0),
            // missing closing edges
        ];
        let v = analyze(0, &pk);
        assert_eq!(v.outer_walls, 1);
        assert_eq!(v.open_loops, 1);
        assert!(!pass(&v));
    }
}
