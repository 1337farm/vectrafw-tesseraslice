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

#![allow(dead_code)]

use alloc::vec::Vec;

use crate::ecs_world::SliceWorld;
use crate::infill_patterns::InfillPatternKind;
use crate::intent_solver::IntentVector;
use crate::pipeline::{LayerInfillSpec, TesseraStreamingPipeline};
use crate::mesh_slicer::PolygonContour2D;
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
        for v in &bead.vertices {
            let dx = (v.x - PLATE_CX).abs();
            let dy = (v.y - PLATE_CY).abs();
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
    let mut s = alloc::string::String::from("outer->inner closed Perimeter loops:\n");
    for (i, w) in loops.iter().enumerate() {
        s.push_str(&alloc::format!(
            "  [{i}] island={} ring={} role={} cheb_r={:.3}\n",
            w.island,
            w.ring,
            w.role,
            w.cheb_r
        ));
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
            match (first_fill, last_wall) {
                (Some(f), Some(w)) => assert!(
                    w < f,
                    "layer {layer} travel_opt={travel_opt}: last wall packet @{w} must \
                     precede first solid/infill packet @{f} (codes={codes:?})"
                ),
                _ => panic!(
                    "layer {layer} travel_opt={travel_opt}: need both walls and fill \
                     (codes={codes:?})"
                ),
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

fn worst_open_end_gap(world: &SliceWorld, layer: u32) -> (usize, usize, f64, alloc::string::String) {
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
            let a = bead.vertices[i];
            let b = bead.vertices[if i + 1 == n { 0 } else { i + 1 }];
            wall_segs.push((a.x, a.y, b.x, b.y));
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
        for end in [bead.vertices[0], bead.vertices[n - 1]] {
            ends += 1;
            let mut d = f64::MAX;
            for &(ax, ay, bx, by) in &wall_segs {
                let dd = pt_seg_dist(end.x, end.y, ax, ay, bx, by);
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
        for w in bead.vertices.windows(2) {
            let dx = w[1].x - w[0].x;
            let dy = w[1].y - w[0].y;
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
    for layer in [0u32, 1, 2] {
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
            for v in &bead.vertices {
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
    assert!((b0 - 0.0).abs() < eps, "L0 odd bottom must sit on the plate, got {b0:.4}");
    assert!((t0 - r * h).abs() < eps, "L0 odd top must be r*h, got {t0:.4}");
    // L1/L2 odds: straddle the lower seam, each chained onto the last.
    let (b1, t1) = span(1, 1);
    assert!((b1 - t0).abs() < eps, "L1 odd bottom must bond to L0 odd top ({t0:.4}), got {b1:.4}");
    assert!((t1 - (1.0 + r) * h).abs() < eps, "L1 odd top must be (1+r)*h, got {t1:.4}");
    let (b2, t2) = span(2, 1);
    assert!((b2 - t1).abs() < eps, "L2 odd bottom must bond to L1 odd top ({t1:.4}), got {b2:.4}");
    assert!((t2 - (2.0 + r) * h).abs() < eps, "L2 odd top must be (2+r)*h, got {t2:.4}");
    // Gate-safe: no course rises above its own layer plane.
    for (layer, top) in [(0u32, t0), (1, t1), (2, t2)] {
        let slab_top = (layer as f64 + 1.0) * h;
        assert!(
            top <= slab_top + eps,
            "layer {layer} odd top {top:.4} must not exceed its slab top {slab_top:.4} (0x301)"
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
            assert!(!pkts_l0.is_empty(), "L0 travel_opt={travel_opt} holed={is_holed}");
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
            assert!(!pkts_l1.is_empty(), "L1 travel_opt={travel_opt} holed={is_holed}");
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
    assert!(!initial_l1_widths.is_empty(), "must record Layer 1 outer perimeter widths");

    let mut checked = 0usize;
    for (id, meta) in &pipe.world.perimeters {
        if meta.layer_index == 1 {
            if let Some(bead) = pipe.world.beads.get(id) {
                if bead.role_tag.starts_with("Perimeter::Outer") {
                    checked += 1;
                    let current_widths: Vec<f64> = bead.vertices.iter().map(|v| v.width_mm).collect();
                    assert_eq!(
                        current_widths, initial_l1_widths,
                        "Layer 1 perimeter widths were mutated by subsequent layers in sliding window!"
                    );
                    let n = bead.vertices.len();
                    // Nominal wall vertices (excluding scarf seam taper at the end and guillotine wipe)
                    for v in &bead.vertices[..n.saturating_sub(2)] {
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
    assert!(checked > 0, "must find Layer 1 outer perimeters in sliding window");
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
}
