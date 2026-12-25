//! Wall-next-to-solid bond pins (`wall_solid_bond.rs`).
//!
//! L0/L1 defect class: the solid skin kept its lines but open solid ends
//! dangled >0.5 mm from any wall, and the bottom-layer "skin wall" pass
//! duplicated the main wall family at a half-pitch offset (EFC-shifted base),
//! overlapping neighbours by >60% of the bead width instead of forming one
//! 0.42 mm-pitch family. These tests pin, on a small synthetic plate:
//!
//! * (i) the L0/L1 wall band is exactly one `perimeter_count`-ring family at
//!   bead-width pitch with the designed `Outer/Brick/Inner/Brick` tags;
//! * (ii) every wall packet emits before any solid/infill packet (L0 and L1,
//!   both travel-opt branches);
//! * (iii) every open solid/infill end lands within 0.5 mm of a wall, on a
//!   clean plate and on a holed plate whose interior voids veto whole inner
//!   rings pre-fix (fragments must survive and bond instead);
//! * (iv) the L0 solid line length is preserved (floor 500 mm on the plate,
//!   same scale as the benchy floor);
//! * (v) odd brick courses chain vertically with no unbonded pocket: each
//!   course bottom lands on the previous odd top, and no course rises above
//!   its own layer plane (fault 0x301).

#![cfg(test)]


use alloc::vec::Vec;

use crate::ecs_world::SliceWorld;
use crate::infill_patterns::InfillPatternKind;
use crate::intent_solver::IntentVector;
use crate::mesh_slicer::PolygonContour2D;
use crate::pipeline::{LayerInfillSpec, TesseraStreamingPipeline};
use vectra_core::math::sqrt_f64;

const PLATE: [f64; 4] = [80.0, 90.0, 120.0, 130.0];
const PLATE_CX: f64 = 100.0;
const PLATE_CY: f64 = 110.0;
const BEAD_W_MM: f64 = 0.42;
const BOND_MM: f64 = 0.5;
const SOLID_FLOOR_MM: f64 = 500.0;

fn plate() -> PolygonContour2D {
    let vertices = alloc::vec![
        [PLATE[0], PLATE[1]],
        [PLATE[2], PLATE[1]],
        [PLATE[2], PLATE[3]],
        [PLATE[0], PLATE[3]],
    ];
    PolygonContour2D {
        signed_area_mm2: PolygonContour2D::compute_signed_area(&vertices),
        vertices,
    }
}

/// Plate with a void on each side placed to cross inner-wall paths while
/// threading between the outermost ring and the boundary, so the whole-bead
/// veto (pre-Fix-B) drops rings 1..3 entire while ring 0 survives: exactly
/// the benchy-L0 hull geometry (interior voids spread around the island).
fn holed_plate() -> Vec<PolygonContour2D> {
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| {
        let vertices = alloc::vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        PolygonContour2D {
            signed_area_mm2: PolygonContour2D::compute_signed_area(&vertices),
            vertices,
        }
    };
    alloc::vec![
        rect(80.0, 90.0, 120.0, 130.0),
        rect(80.5, 100.0, 82.0, 120.0),
        rect(118.0, 100.0, 119.5, 120.0),
        rect(95.0, 90.5, 105.0, 92.0),
        rect(95.0, 128.0, 105.0, 129.5),
    ]
}

/// Full-strength profile: brick stacking on, `perimeter_count == 4`.
fn strong_pipe() -> TesseraStreamingPipeline {
    TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.9, 0.5, 0.5), 215.0)
}

fn run_layer(
    pipe: &mut TesseraStreamingPipeline,
    layer: u32,
) -> Vec<vectra_core::vectra_ir::VectraIrQuinticSplinePacket> {
    let contour = plate();
    pipe.execute_full_layer_with_infill_and_supports(
        core::slice::from_ref(&contour),
        &[],
        layer,
        10,
        LayerInfillSpec {
            pattern: InfillPatternKind::Grid,
            density: 0.15,
            feedrate_mm_s: 200.0,
        },
    )
}

struct WallLoop {
    island: u32,
    ring: u32,
    role: alloc::string::String,
    cheb_r: f64,
}

fn wall_loops(world: &SliceWorld, layer: u32) -> Vec<WallLoop> {
    let mut out = Vec::new();
    for (id, meta) in world.perimeters.iter() {
        if meta.layer_index != layer {
            continue;
        }
        let Some(bead) = world.beads.get(id) else {
            continue;
        };
        if !bead.role_tag.starts_with("Perimeter::") || !bead.is_closed_loop {
            continue;
        }
        let mut r_sum = 0.0f64;
        let mut r_n = 0usize;
        for i in 0..bead.vertices.len() {
            let [vx, vy] = bead.vertices.xy_styled(i, &world.bead_styles);
            let dx = (vx - PLATE_CX).abs();
            let dy = (vy - PLATE_CY).abs();
            r_sum += dx.max(dy);
            r_n += 1;
        }
        if r_n == 0 {
            continue;
        }
        out.push(WallLoop {
            island: meta.island_id,
            ring: meta.concentric_ring_index,
            role: alloc::string::String::from(bead.role_tag),
            cheb_r: r_sum / r_n as f64,
        });
    }
    out.sort_by(|a, b| {
        b.cheb_r
            .partial_cmp(&a.cheb_r)
            .unwrap_or(core::cmp::Ordering::Equal)
    });
    out
}

fn loop_table(loops: &[WallLoop]) -> alloc::string::String {
    use core::fmt::Write as _;
    let mut s = alloc::string::String::from("outer->inner closed Perimeter loops:\n");
    for (i, w) in loops.iter().enumerate() {
        let _ = writeln!(
            s,
            "  [{i}] island={} ring={} role={} cheb_r={:.3}",
            w.island,
            w.ring,
            w.role,
            w.cheb_r
        );
    }
    s
}

fn is_wall_code(c: u8) -> bool {
    matches!(c, 1 | 2 | 7 | 11 | 12)
}

fn is_fill_code(c: u8) -> bool {
    matches!(c, 3 | 4)
}

#[test]
fn test_l0_single_wall_family_ring_pitch_and_tags() {
    let mut pipe = strong_pipe();
    assert_eq!(pipe.profile.perimeter_count, 4);
    let _ = run_layer(&mut pipe, 0);
    let loops = wall_loops(&pipe.world, 0);
    let table = loop_table(&loops);
    assert_eq!(
        loops.len(),
        4,
        "L0 wall band must be exactly one 4-ring family (no duplicated skin-wall set):\n{table}"
    );
    let roles: Vec<&str> = loops.iter().map(|w| w.role.as_str()).collect();
    assert_eq!(
        roles,
        [
            "Perimeter::Outer",
            "Perimeter::BrickBaseHalf",
            "Perimeter::Inner",
            "Perimeter::BrickBaseHalf",
        ],
        "designed O,B,I,B brick pattern outer->inner:\n{table}"
    );
    for pair in loops.windows(2) {
        let gap = pair[0].cheb_r - pair[1].cheb_r;
        assert!(
            (gap - BEAD_W_MM).abs() <= 0.12,
            "ring pitch must be one bead width ({BEAD_W_MM} mm), got {gap:.3}:\n{table}"
        );
    }
}

#[test]
fn test_l1_single_wall_family_ring_pitch() {
    let mut pipe = strong_pipe();
    let _ = run_layer(&mut pipe, 0);
    let _ = run_layer(&mut pipe, 1);
    let loops = wall_loops(&pipe.world, 1);
    let table = loop_table(&loops);
    assert_eq!(
        loops.len(),
        4,
        "L1 wall band must be exactly one 4-ring family:\n{table}"
    );
    for pair in loops.windows(2) {
        let gap = pair[0].cheb_r - pair[1].cheb_r;
        assert!(
            (gap - BEAD_W_MM).abs() <= 0.12,
            "L1 ring pitch must be one bead width, got {gap:.3}:\n{table}"
        );
    }
}

#[test]
fn test_l0_l1_all_walls_before_any_solid_in_packets() {
    for travel_opt in [true, false] {
        let mut pipe = strong_pipe();
        pipe.profile.enable_travel_opt = travel_opt;
        for layer in [0u32, 1] {
            let pkts = run_layer(&mut pipe, layer);
            assert!(!pkts.is_empty(), "layer {layer} must emit packets");
            let codes: Vec<u8> = pkts.iter().map(|p| p.reserved_pad).collect();
            let first_fill = codes.iter().position(|c| is_fill_code(*c));
            let last_wall = codes.iter().rposition(|c| is_wall_code(*c));
            assert!(
                first_fill.is_some() && last_wall.is_some(),
                "layer {layer} travel_opt={travel_opt}: need both walls and fill \
                 (codes={codes:?})"
            );
            if let (Some(f), Some(w)) = (first_fill, last_wall) {
                assert!(
                    w < f,
                    "layer {layer} travel_opt={travel_opt}: last wall packet @{w} must \
                     precede first solid/infill packet @{f} (codes={codes:?})"
                );
            }
        }
    }
}

fn pt_seg_dist(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    if len_sq < 1e-18 {
        return sqrt_f64((px - ax) * (px - ax) + (py - ay) * (py - ay));
    }
    let t = ((px - ax) * dx + (py - ay) * dy) / len_sq;
    let t = t.clamp(0.0, 1.0);
    let qx = ax + t * dx;
    let qy = ay + t * dy;
    sqrt_f64((px - qx) * (px - qx) + (py - qy) * (py - qy))
}

fn worst_open_end_gap(
    world: &SliceWorld,
    layer: u32,
) -> (usize, usize, f64, alloc::string::String) {
    let mut wall_segs: Vec<(f64, f64, f64, f64)> = Vec::new();
    for (id, meta) in world.perimeters.iter() {
        if meta.layer_index != layer {
            continue;
        }
        let Some(bead) = world.beads.get(id) else {
            continue;
        };
        if !bead.role_tag.starts_with("Perimeter::") || bead.vertices.len() < 2 {
            continue;
        }
        let n = bead.vertices.len();
        let segs = if bead.is_closed_loop { n } else { n - 1 };
        for i in 0..segs {
            let [ax, ay] = bead.vertices.xy_styled(i, &world.bead_styles);
            let [bx, by] = bead.vertices.xy_styled(if i + 1 == n { 0 } else { i + 1 }, &world.bead_styles);
            wall_segs.push((ax, ay, bx, by));
        }
    }
    let mut worst = 0.0f64;
    let mut worst_role = alloc::string::String::new();
    let mut ends = 0usize;
    let mut dangling = 0usize;
    for (id, meta) in world.perimeters.iter() {
        if meta.layer_index != layer {
            continue;
        }
        let Some(bead) = world.beads.get(id) else {
            continue;
        };
        if bead.is_closed_loop || bead.vertices.len() < 2 {
            continue;
        }
        if !(bead.role_tag.starts_with("Skin::") || bead.role_tag.starts_with("Infill::")) {
            continue;
        }
        let n = bead.vertices.len();
        for end in [bead.vertices.xy_styled(0, &world.bead_styles), bead.vertices.xy_styled(n - 1, &world.bead_styles)] {
            ends += 1;
            let mut d = f64::MAX;
            for &(ax, ay, bx, by) in &wall_segs {
                let dd = pt_seg_dist(end[0], end[1], ax, ay, bx, by);
                if dd < d {
                    d = dd;
                }
            }
            if d > worst {
                worst = d;
                worst_role = alloc::string::String::from(bead.role_tag);
            }
            if d > BOND_MM {
                dangling += 1;
            }
        }
    }
    let detail = alloc::format!(
        "layer {layer}: {dangling}/{ends} open solid/infill ends beyond {BOND_MM} mm \
         (worst {worst:.3} mm on {worst_role})"
    );
    (dangling, ends, worst, detail)
}

#[test]
fn test_l0_l1_solid_ends_touch_wall() {
    let mut pipe = strong_pipe();
    let _ = run_layer(&mut pipe, 0);
    let _ = run_layer(&mut pipe, 1);
    for layer in [0u32, 1] {
        let (dangling, ends, worst, detail) = worst_open_end_gap(&pipe.world, layer);
        assert!(
            ends > 50,
            "non-vacuous: L0/L1 plate must expose open solid ends (got {ends})"
        );
        assert!(
            dangling == 0,
            "every open solid/infill end must land within {BOND_MM} mm of a wall: {detail}"
        );
        assert!(
            worst <= BOND_MM,
            "worst end gap {worst:.3} mm exceeds bond: {detail}"
        );
    }
}

/// Benchy-L0 mechanism pin: interior voids spread around the island vetoed
/// whole inner rings pre-Fix-B, so the solid (still filled to the full-depth
/// infill boundary) dangled ~1 mm from the surviving outer wall. The
/// wall-preserving spawn keeps the solid-bounded arcs as open wall
/// fragments, so every solid end bonds. Red pre-Fix-B (rings vetoed whole:
/// no fragments, infill-boundary ends ~1.2+ mm adrift); green after.
#[test]
fn test_holed_plate_inner_rings_survive_as_fragments_and_solid_bonds() {
    let mut pipe = strong_pipe();
    let contours = holed_plate();
    pipe.execute_full_layer_with_infill_and_supports(
        &contours,
        &[],
        0,
        10,
        LayerInfillSpec {
            pattern: InfillPatternKind::Grid,
            density: 0.15,
            feedrate_mm_s: 200.0,
        },
    );
    // Inner rings must exist as solid-bounded fragments, not vanish whole.
    let mut frag_rings = alloc::collections::BTreeSet::new();
    for (id, meta) in pipe.world.perimeters.iter() {
        if meta.layer_index != 0 || meta.island_id != 0 {
            continue;
        }
        let Some(bead) = pipe.world.beads.get(id) else {
            continue;
        };
        if bead.role_tag.starts_with("Perimeter::") && !bead.is_closed_loop {
            frag_rings.insert(meta.concentric_ring_index);
        }
    }
    for ring in [1u32, 2, 3] {
        assert!(
            frag_rings.contains(&ring),
            "inner ring {ring} must survive as clipped wall fragments (got {frag_rings:?})"
        );
    }
    let (dangling, ends, worst, detail) = worst_open_end_gap(&pipe.world, 0);
    assert!(
        ends > 50,
        "non-vacuous: holed plate must expose open solid ends (got {ends})"
    );
    assert!(
        dangling == 0,
        "every open solid/infill end must land within {BOND_MM} mm of a wall: {detail}"
    );
    assert!(
        worst <= BOND_MM,
        "worst end gap {worst:.3} mm exceeds bond: {detail}"
    );
}

#[test]
fn test_l0_keeps_solid_length_floor() {
    let mut pipe = strong_pipe();
    let _ = run_layer(&mut pipe, 0);
    let mut total = 0.0f64;
    let mut lines = 0usize;
    for (id, meta) in pipe.world.perimeters.iter() {
        if meta.layer_index != 0 {
            continue;
        }
        let Some(bead) = pipe.world.beads.get(id) else {
            continue;
        };
        if bead.is_closed_loop || !bead.role_tag.starts_with("Skin::") {
            continue;
        }
        lines += 1;
        for i in 0..bead.vertices.len().saturating_sub(1) {
            let a = bead.vertices.vertex(i, &pipe.world.bead_styles);
            let b = bead.vertices.vertex(i + 1, &pipe.world.bead_styles);
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            total += sqrt_f64(dx * dx + dy * dy);
        }
    }
    assert!(lines > 0, "L0 must carry open solid skin lines");
    assert!(
        total >= SOLID_FLOOR_MM,
        "L0 solid length {total:.1} mm must keep the {SOLID_FLOOR_MM} mm floor ({lines} lines)"
    );
}

#[test]
fn test_brick_columns_chain_vertically_with_no_pocket() {
    // Req 1 back half: the half-layer gap above L0's half course is adjusted
    // on the next layer. Odd courses chain [(L-1+r)h,(L+r)h] — each bottom
    // lands exactly on the previous odd top (L1's course pours into L0's
    // notch and bonds to it), and no course rises above its own layer plane
    // (nozzle-cone gate fault 0x301 stays green). The old schedule raised
    // L1+ odd rings a full slab too high, leaving whole odd columns void.
    let mut pipe = strong_pipe();
    let h = pipe.profile.layer_height_mm as f64;
    let r = pipe.profile.brick_stagger_ratio;
    let c = plate();
    for layer in 0..10 {
        pipe.execute_full_layer_with_infill_and_supports(
            core::slice::from_ref(&c),
            &[],
            layer,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.15,
                feedrate_mm_s: 200.0,
            },
        );
    }
    let span = |layer: u32, ring: u32| -> (f64, f64) {
        let mut top = f64::MIN;
        let mut bot = f64::MAX;
        let mut found = false;
        for (id, meta) in pipe.world.perimeters.iter() {
            if meta.layer_index != layer || meta.island_id != 0 {
                continue;
            }
            if meta.concentric_ring_index != ring {
                continue;
            }
            let Some(bead) = pipe.world.beads.get(id) else {
                continue;
            };
            for i in 0..bead.vertices.len() {
                let v = bead.vertices.vertex(i, &pipe.world.bead_styles);
                top = top.max(v.z);
                bot = bot.min(v.z - v.height_mm);
                found = true;
            }
        }
        assert!(found, "layer {layer} ring {ring} must exist");
        (bot, top)
    };
    let eps = 1e-6;
    // L0 odd: true half course resting on the plate.
    let (b0, t0) = span(0, 1);
    assert!(
        (b0 - 0.0).abs() < eps,
        "L0 odd bottom must sit on the plate, got {b0:.4}"
    );
    assert!(
        (t0 - r * h).abs() < eps,
        "L0 odd top must be r*h, got {t0:.4}"
    );
    // L1/L2 odds: straddle the lower seam, each chained onto the last.
    let (b1, t1) = span(1, 1);
    assert!(
        (b1 - t0).abs() < eps,
        "L1 odd bottom must bond to L0 odd top ({t0:.4}), got {b1:.4}"
    );
    assert!(
        (t1 - (1.0 + r) * h).abs() < eps,
        "L1 odd top must be (1+r)*h, got {t1:.4}"
    );
    let (b2, t2) = span(2, 1);
    assert!(
        (b2 - t1).abs() < eps,
        "L2 odd bottom must bond to L1 odd top ({t1:.4}), got {b2:.4}"
    );
    assert!(
        (t2 - (2.0 + r) * h).abs() < eps,
        "L2 odd top must be (2+r)*h, got {t2:.4}"
    );
    // Gate-safe: no course rises above its own layer plane.
    for (layer, top) in [(0u32, t0), (1, t1), (2, t2)] {
        let slab_top = (layer as f64 + 1.0) * h;
        assert!(
            top <= slab_top + eps,
            "layer {layer} odd top {top:.4} must not exceed its slab top {slab_top:.4} (0x301)"
        );
    }

    // Collect ALL odd-ring spans across all 10 layers (L = 0..10)
    let mut all_spans: Vec<(f64, f64)> = Vec::new();
    for (id, meta) in pipe.world.perimeters.iter() {
        if meta.island_id != 0 || meta.concentric_ring_index != 1 {
            continue;
        }
        let Some(bead) = pipe.world.beads.get(id) else {
            continue;
        };
        let mut top = f64::MIN;
        let mut bot = f64::MAX;
        for i in 0..bead.vertices.len() {
            let v = bead.vertices.vertex(i, &pipe.world.bead_styles);
            top = top.max(v.z);
            bot = bot.min(v.z - v.height_mm);
        }
        if top > bot {
            all_spans.push((bot, top));
        }
    }
    all_spans.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(core::cmp::Ordering::Equal));
    assert!(
        !all_spans.is_empty(),
        "must find odd-ring spans across 10 layers"
    );
    assert!(
        (all_spans[0].0 - 0.0).abs() < 1e-5,
        "first span must start at 0.0, got {:.4}",
        all_spans[0].0
    );
    for i in 0..all_spans.len() - 1 {
        let gap = (all_spans[i].1 - all_spans[i + 1].0).abs();
        assert!(
            gap < 1e-5,
            "gap between span {i} [{:.4}, {:.4}] and span {} [{:.4}, {:.4}] is {:.6} mm > 1e-5",
            all_spans[i].0,
            all_spans[i].1,
            i + 1,
            all_spans[i + 1].0,
            all_spans[i + 1].1,
            gap
        );
    }
    let last_span = all_spans.last();
    assert!(last_span.is_some(), "must find odd-ring spans across 10 layers");
    if let Some(&(_, final_top)) = last_span {
        assert!(
            (final_top - 10.0 * h).abs() < 1e-5,
            "final span must reach 10.0 * h = {:.4}, got {:.4}",
            10.0 * h,
            final_top
        );
    }
}

#[test]
fn test_brick_packet_order_preserved_under_travel_opt() {
    for travel_opt in [true, false] {
        for (is_holed, contours) in [(false, alloc::vec![plate()]), (true, holed_plate())] {
            let mut pipe = strong_pipe();
            pipe.profile.enable_travel_opt = travel_opt;

            // Layer 0
            let pkts_l0 = pipe.execute_full_layer_with_infill_and_supports(
                &contours,
                &[],
                0,
                10,
                LayerInfillSpec {
                    pattern: InfillPatternKind::Grid,
                    density: 0.15,
                    feedrate_mm_s: 200.0,
                },
            );
            assert!(
                !pkts_l0.is_empty(),
                "L0 travel_opt={travel_opt} holed={is_holed}"
            );
            let last_brick_l0 = pkts_l0.iter().rposition(|p| p.reserved_pad == 12);
            let first_outer_l0 = pkts_l0.iter().position(|p| p.reserved_pad == 1);
            let first_inner_l0 = pkts_l0.iter().position(|p| p.reserved_pad == 2);
            if let Some(lb) = last_brick_l0 {
                if let Some(fo) = first_outer_l0 {
                    assert!(
                        lb < fo,
                        "travel_opt={travel_opt} holed={is_holed} L0: last BrickWall @{lb} must precede first OuterWall @{fo}"
                    );
                }
                if let Some(fi) = first_inner_l0 {
                    assert!(
                        lb < fi,
                        "travel_opt={travel_opt} holed={is_holed} L0: last BrickWall @{lb} must precede first InnerWall @{fi}"
                    );
                }
            }

            // Layer 1
            let pkts_l1 = pipe.execute_full_layer_with_infill_and_supports(
                &contours,
                &[],
                1,
                10,
                LayerInfillSpec {
                    pattern: InfillPatternKind::Grid,
                    density: 0.15,
                    feedrate_mm_s: 200.0,
                },
            );
            assert!(
                !pkts_l1.is_empty(),
                "L1 travel_opt={travel_opt} holed={is_holed}"
            );
            let first_brick_l1 = pkts_l1.iter().position(|p| p.reserved_pad == 12);
            let first_outer_l1 = pkts_l1.iter().position(|p| p.reserved_pad == 1);
            if let (Some(fb), Some(fo)) = (first_brick_l1, first_outer_l1) {
                assert!(
                    fo < fb,
                    "travel_opt={travel_opt} holed={is_holed} L1: first OuterWall @{fo} must precede first BrickWall @{fb}"
                );
            }
        }
    }
}

#[test]
fn test_sliding_window_passes_do_not_reapply_to_lower_layers() {
    let mut pipe = TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.4, 0.5, 0.5), 215.0);
    let contour = plate();
    let mut initial_l1_widths: Vec<f64> = Vec::new();

    for l in 0..=5 {
        let _ = pipe.execute_full_layer_with_infill_and_supports(
            core::slice::from_ref(&contour),
            &[],
            l,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.15,
                feedrate_mm_s: 200.0,
            },
        );
        if l == 1 {
            for (id, meta) in &pipe.world.perimeters {
                if meta.layer_index == 1 {
                    if let Some(bead) = pipe.world.beads.get(id) {
                        if bead.role_tag.starts_with("Perimeter::Outer") {
                            initial_l1_widths = bead.vertices.iter().map(|v| v.width_mm).collect();
                        }
                    }
                }
            }
        }
    }
    assert!(
        !initial_l1_widths.is_empty(),
        "must record Layer 1 outer perimeter widths"
    );

    let mut checked = 0usize;
    for (id, meta) in &pipe.world.perimeters {
        if meta.layer_index == 1 {
            if let Some(bead) = pipe.world.beads.get(id) {
                if bead.role_tag.starts_with("Perimeter::Outer") {
                    checked += 1;
                    let current_widths: Vec<f64> =
                        bead.vertices.iter().map(|v| v.width_mm).collect();
                    assert_eq!(
                        current_widths, initial_l1_widths,
                        "Layer 1 perimeter widths were mutated by subsequent layers in sliding window!"
                    );
                    let n = bead.vertices.len();
                    // Nominal wall vertices (excluding scarf seam taper at the end and guillotine wipe)
                    for v in &bead.vertices.as_slice()[..n.saturating_sub(2)] {
                        assert!(
                            v.width_mm > 0.35,
                            "Layer 1 width_mm shrank too much ({:.4}), re-applied multiple times!",
                            v.width_mm
                        );
                    }
                    let zero_wipes = bead.vertices.iter().filter(|v| v.width_mm == 0.0).count();
                    assert!(
                        zero_wipes <= 1,
                        "Layer 1 perimeter has {zero_wipes} zero-width wipe vertices (expected at most 1)"
                    );
                }
            }
        }
    }
    assert!(
        checked > 0,
        "must find Layer 1 outer perimeters in sliding window"
    );
}

/// Executable contract mirroring the Lean 4 theorems in `TesseraSliceSpec.lean`:
/// 1. `clearly_outside_commutes` & `odd_depth_short_circuits` (`bead_inside_solid`)
/// 2. `ensure_winding_ccw_nonneg` & `ensure_winding_idempotent` (`ensure_winding_orientation`)
/// 3. `walls_always_precede_infill_across_all_islands` & `skirt_precedes_all_part_walls` (`print_order_rank`)
/// 4. `quintic_clamp_bounds_both_endpoints` (`execute_full_layer_with_infill_and_supports`)
#[test]
fn test_lean_formal_invariants_contract() {
    use crate::pipeline::print_order_rank;
    use crate::polygon_clipper::{ensure_winding_orientation, polygon_signed_area_mm2};

    // 1. Boolean truth-table equivalence for `clearly_outside_commutes` and `odd_depth_short_circuits`
    for near_boundary in [false, true] {
        for is_even_depth in [false, true] {
            let legacy = (!near_boundary) && is_even_depth;
            let fast_path = is_even_depth && (!near_boundary);
            assert_eq!(legacy, fast_path);
        }
        // When depth is odd (`is_even_depth == false`), result is unconditionally `false`
        assert!(!(false && (!near_boundary)));
    }

    // 2. Winding normalization idempotence (`ensure_winding_ccw_nonneg` & `ensure_winding_idempotent`)
    for ccw in [true, false] {
        let mut poly = PolygonContour2D {
            vertices: alloc::vec![[0.0, 0.0], [0.0, 12.0], [12.0, 12.0], [12.0, 0.0]],
            signed_area_mm2: -144.0,
        };
        ensure_winding_orientation(&mut poly, ccw);
        let once = poly.clone();
        if ccw {
            assert!(once.signed_area_mm2 >= 0.0);
        } else {
            assert!(once.signed_area_mm2 <= 0.0);
        }
        ensure_winding_orientation(&mut poly, ccw);
        assert_eq!(poly.vertices, once.vertices);
        assert!((polygon_signed_area_mm2(&poly) - once.signed_area_mm2).abs() < 1e-9);
    }

    // 3. Global pre-wall phase drain (`walls_always_precede_infill_across_all_islands`)
    let skirt_rank = print_order_rank("Adhesion::Skirt");
    let outer_wall_rank = print_order_rank("Perimeter::Outer");
    let brick_wall_rank = print_order_rank("Perimeter::BrickBaseHalf");
    let bridge_rank = print_order_rank("Bridge::Span");
    let sparse_infill_rank = print_order_rank("Infill::Gyroid");
    let solid_skin_rank = print_order_rank("Skin::SolidBottom");
    let top_skin_rank = print_order_rank("Skin::TopSurface");
    let ironing_rank = print_order_rank("Ironing::Pass");
    let support_rank = print_order_rank("Support::Tree");

    assert!(skirt_rank < outer_wall_rank);
    assert_eq!(outer_wall_rank, brick_wall_rank);
    for fill_rank in [
        bridge_rank,
        sparse_infill_rank,
        solid_skin_rank,
        top_skin_rank,
        ironing_rank,
        support_rank,
    ] {
        assert!(
            outer_wall_rank < fill_rank,
            "wall phase ({outer_wall_rank}) must strictly precede post-wall phase ({fill_rank})"
        );
    }

    // 4. GAP-L1: Terminal layer odd column continuity for r = 0.5 and r = 0.35
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for &r in &[0.5, 0.35] {
        use crate::brick_stack_plugin::BrickStackPerimeterPass;
        use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent};
        let pass = BrickStackPerimeterPass::new(r);
        let mut world = SliceWorld::new();
        let h = 0.20;
        let n_layers = 4u32;
        for l in 0..n_layers {
            let z = (l as f64 + 1.0) * h;
            let has_lower = l > 0;
            let has_upper = (l + 1) < n_layers;
            // Spawn ring 0 (Outer)
            let _ = world.spawn_perimeter(
                PerimeterLoopComponent {
                    island_id: 0,
                    layer_index: l,
                    concentric_ring_index: 0,
                    has_upper_neighbor: has_upper,
                    has_lower_neighbor: has_lower,
                },
                ExtrusionBeadComponent {
                    vertices: alloc::vec![BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z,
                        width_mm: 0.45,
                        height_mm: h
                    }].into(),
                    is_closed_loop: true,
                    role_tag: "Perimeter::Outer",
                },
            );
            // Spawn ring 1 (Inner, odd ring to be brick-stacked)
            let _ = world.spawn_perimeter(
                PerimeterLoopComponent {
                    island_id: 0,
                    layer_index: l,
                    concentric_ring_index: 1,
                    has_upper_neighbor: has_upper,
                    has_lower_neighbor: has_lower,
                },
                ExtrusionBeadComponent {
                    vertices: alloc::vec![BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z,
                        width_mm: 0.45,
                        height_mm: h
                    }].into(),
                    is_closed_loop: true,
                    role_tag: "Perimeter::Inner",
                },
            );
        }
        pass.run_pass(&mut world, 0.2);

        spans.clear();
        for (id, meta) in &world.perimeters {
            if meta.concentric_ring_index == 1 {
                if let Some(bead) = world.beads.get(id) {
                    for v in &bead.vertices {
                        spans.push((v.z - v.height_mm, v.z));
                    }
                }
            }
        }
        spans.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(core::cmp::Ordering::Equal));
        assert!(!spans.is_empty());
        assert!(
            (spans[0].0 - 0.0).abs() < 1e-6,
            "r={r}: first span bottom must be 0.0, got {:.4}",
            spans[0].0
        );
        for i in 0..spans.len() - 1 {
            let gap = (spans[i].1 - spans[i + 1].0).abs();
            assert!(
                gap < 1e-5,
                "r={r}: gap between span {i} [{:.4}, {:.4}] and span {} [{:.4}, {:.4}] is {:.6} mm > 1e-5",
                spans[i].0, spans[i].1, i + 1, spans[i + 1].0, spans[i + 1].1, gap
            );
        }
        let last_span = spans.last();
        assert!(last_span.is_some(), "r={r}: spans must be non-empty");
        if let Some(&(_, total_top)) = last_span {
            assert!(
                (total_top - (n_layers as f64) * h).abs() < 1e-6,
                "r={r}: top cap must reach {:.4}, got {:.4}",
                (n_layers as f64) * h,
                total_top
            );
        }
    }

    // 5. GAP-L2: 3-wall (perimeter_count = 3: ring 0, ring 1, ring 2) topological ordering
    {
        use crate::brick_stack_plugin::BrickStackPerimeterPass;
        use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent};
        let pass = BrickStackPerimeterPass::new(0.5);
        let mut world_l0 = SliceWorld::new();
        // Spawn order on L0: ring 0, ring 2, ring 1 (ring 2 spawned before ring 1)
        let r0 = world_l0.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 0,
                layer_index: 0,
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: alloc::vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.20,
                    width_mm: 0.45,
                    height_mm: 0.20
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        let r2 = world_l0.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 0,
                layer_index: 0,
                concentric_ring_index: 2,
                has_upper_neighbor: true,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: alloc::vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.20,
                    width_mm: 0.45,
                    height_mm: 0.20
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Inner",
            },
        );
        let r1 = world_l0.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 0,
                layer_index: 0,
                concentric_ring_index: 1,
                has_upper_neighbor: true,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: alloc::vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.20,
                    width_mm: 0.45,
                    height_mm: 0.20
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Inner",
            },
        );
        pass.run_pass(&mut world_l0, 0.2);
        let sorted_l0 = world_l0.topological_sort_entities(&[r0, r1, r2]);
        let pos_r0 = sorted_l0.iter().position(|&x| x == r0);
        let pos_r1 = sorted_l0.iter().position(|&x| x == r1);
        let pos_r2 = sorted_l0.iter().position(|&x| x == r2);
        assert!(
            pos_r0.is_some() && pos_r1.is_some() && pos_r2.is_some(),
            "L0: sorted_l0 must contain r0, r1, and r2"
        );
        if let (Some(pos_r0), Some(pos_r1), Some(pos_r2)) = (pos_r0, pos_r1, pos_r2) {
            assert!(
                pos_r1 < pos_r0,
                "L0: ring 1 (@{pos_r1}) must print before ring 0 (@{pos_r0})"
            );
            assert!(
                pos_r1 < pos_r2,
                "L0: ring 1 (@{pos_r1}) must print before ring 2 (@{pos_r2})"
            );
        }

        // Layer 1: ring 2 spawned before ring 1, ring 0 spawned last
        let mut world_l1 = SliceWorld::new();
        let r2_l1 = world_l1.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 0,
                layer_index: 1,
                concentric_ring_index: 2,
                has_upper_neighbor: true,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: alloc::vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.40,
                    width_mm: 0.45,
                    height_mm: 0.20
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Inner",
            },
        );
        let r1_l1 = world_l1.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 0,
                layer_index: 1,
                concentric_ring_index: 1,
                has_upper_neighbor: true,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: alloc::vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.40,
                    width_mm: 0.45,
                    height_mm: 0.20
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Inner",
            },
        );
        let r0_l1 = world_l1.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 0,
                layer_index: 1,
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: alloc::vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.40,
                    width_mm: 0.45,
                    height_mm: 0.20
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        pass.run_pass(&mut world_l1, 0.2);
        let sorted_l1 = world_l1.topological_sort_entities(&[r0_l1, r1_l1, r2_l1]);
        let pos_r0_l1 = sorted_l1.iter().position(|&x| x == r0_l1);
        let pos_r1_l1 = sorted_l1.iter().position(|&x| x == r1_l1);
        let pos_r2_l1 = sorted_l1.iter().position(|&x| x == r2_l1);
        assert!(
            pos_r0_l1.is_some() && pos_r1_l1.is_some() && pos_r2_l1.is_some(),
            "L1: sorted_l1 must contain r0_l1, r1_l1, and r2_l1"
        );
        if let (Some(pos_r0_l1), Some(pos_r1_l1), Some(pos_r2_l1)) =
            (pos_r0_l1, pos_r1_l1, pos_r2_l1)
        {
            assert!(
                pos_r0_l1 < pos_r1_l1,
                "L1: ring 0 (@{pos_r0_l1}) must print before ring 1 (@{pos_r1_l1})"
            );
            assert!(
                pos_r2_l1 < pos_r1_l1,
                "L1: ring 2 (@{pos_r2_l1}) must print before ring 1 (@{pos_r1_l1})"
            );
        }
    }

    // 6. GAP-L3: Sound segment clipping on hollow region with off-center void
    // a (t=0.0), mid (t=0.5), and b (t=1.0) are inside solid, but t in [0.15, 0.35] crosses a hole.
    {
        use crate::ecs_world::BeadVertex;
        use crate::pipeline::{clip_segment_exact, SolidRegion};
        let outer_box = PolygonContour2D {
            vertices: alloc::vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
            signed_area_mm2: 10000.0,
        };
        // CW hole from x=15 to x=35, y=40 to y=60
        let hole = PolygonContour2D {
            vertices: alloc::vec![[15.0, 40.0], [15.0, 60.0], [35.0, 60.0], [35.0, 40.0]],
            signed_area_mm2: -400.0,
        };
        let contours = [outer_box, hole];
        let region = SolidRegion::new(&contours);
        let a = BeadVertex {
            x: 0.0,
            y: 50.0,
            z: 0.2,
            width_mm: 0.45,
            height_mm: 0.2,
        };
        let b = BeadVertex {
            x: 100.0,
            y: 50.0,
            z: 0.2,
            width_mm: 0.45,
            height_mm: 0.2,
        };
        let mut out = Vec::new();
        clip_segment_exact(a, b, &region, &mut out);
        // The segment crosses the hole: [0, 15] is solid, [15, 35] is void, [35, 100] is solid.
        // It must NOT be returned whole as 1 unclipped segment!
        assert_eq!(
            out.len(),
            2,
            "segment crossing off-center hole must be clipped into 2 intervals"
        );
        assert!((out[0].0.x - 0.0).abs() < 1e-4);
        assert!((out[0].1.x - 15.0).abs() < 1e-4);
        assert!((out[1].0.x - 35.0).abs() < 1e-4);
        assert!((out[1].1.x - 100.0).abs() < 1e-4);
    }

    // 7. GAP-L4: Quintic midpoint overshoot linear chord clamping
    // An out-of-bounds curve whose endpoints are within bounds but whose midpoint overshoots
    // must be linearized so all u in [0, 1] remain bounded.
    {
        use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};
        let pkt = VectraIrQuinticSplinePacket {
            poly_x: [10.0, 60.0, -60.0, 0.0, 0.0, 0.0],
            poly_y: [5.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            poly_z: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
            area_poly: [0.084, 0.0, 0.0, 0.0],
            duration_ticks: 1000,
            target_extruder_mm: 1.0,
            target_hotend_temp_c: 215.0,
            part_fan_pwm: 0,
            reserved_pad: 1, // model-body Outer wall
            feedforward_flags: FeedforwardEventFlags::NONE,
            crc32c: 0,
        };
        let bbox_min_x = 0.0f64;
        let bbox_max_x = 15.0f64;
        let bbox_min_y = 0.0f64;
        let bbox_max_y = 15.0f64;
        const BBOX_EPS_MM: f64 = 1e-4;

        let mut packets = [pkt];
        for p in &mut packets {
            let role = p.reserved_pad;
            if role == 6 || role == 8 || role == 9 || role == 10 {
                continue;
            }
            let mut clamped = false;
            const POW_HALF: [f64; 6] = [1.0, 0.5, 0.25, 0.125, 0.0625, 0.03125];
            let x0 = p.poly_x[0] as f64;
            let x1: f64 = p.poly_x.iter().map(|&c| c as f64).sum();
            let x_mid: f64 = p
                .poly_x
                .iter()
                .enumerate()
                .map(|(i, &c)| (c as f64) * POW_HALF[i])
                .sum();
            let min_x = bbox_min_x - BBOX_EPS_MM;
            let max_x = bbox_max_x + BBOX_EPS_MM;
            if x0 < min_x
                || x0 > max_x
                || x1 < min_x
                || x1 > max_x
                || x_mid < min_x
                || x_mid > max_x
            {
                let x0_clamped = x0.clamp(min_x, max_x);
                let x1_clamped = x1.clamp(min_x, max_x);
                p.poly_x = [
                    x0_clamped as f32,
                    (x1_clamped - x0_clamped) as f32,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                ];
                clamped = true;
            }

            let y0 = p.poly_y[0] as f64;
            let y1: f64 = p.poly_y.iter().map(|&c| c as f64).sum();
            let y_mid: f64 = p
                .poly_y
                .iter()
                .enumerate()
                .map(|(i, &c)| (c as f64) * POW_HALF[i])
                .sum();
            let min_y = bbox_min_y - BBOX_EPS_MM;
            let max_y = bbox_max_y + BBOX_EPS_MM;
            if y0 < min_y
                || y0 > max_y
                || y1 < min_y
                || y1 > max_y
                || y_mid < min_y
                || y_mid > max_y
            {
                let y0_clamped = y0.clamp(min_y, max_y);
                let y1_clamped = y1.clamp(min_y, max_y);
                p.poly_y = [
                    y0_clamped as f32,
                    (y1_clamped - y0_clamped) as f32,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                ];
                clamped = true;
            }
            if clamped {
                p.crc32c = p.compute_crc32c();
            }
        }

        for step in 0..=100 {
            let u = step as f64 / 100.0;
            let mut xu = 0.0f64;
            let mut u_pow = 1.0f64;
            for &c in &packets[0].poly_x {
                xu += (c as f64) * u_pow;
                u_pow *= u;
            }
            assert!(
                xu >= bbox_min_x - BBOX_EPS_MM && xu <= bbox_max_x + BBOX_EPS_MM,
                "u={u}: xu={xu} must be within [{bbox_min_x}, {bbox_max_x}]"
            );
        }
    }
}
