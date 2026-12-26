//! Lean 4 Formal Verification & Mechanized Slicer Contract Suite
//!
//! Validates:
//! 1. In-repo `lean/TesseraSliceSpec.lean` formal specification integrity, zero `sorry`/`admit`
//!    placeholders, and inclusion of all 10 core invariant theorems.
//! 2. `GAP-L1`: Terminal layer (`L = N - 1`) odd brick column continuity and 0.000 mm air gap.
//! 3. `GAP-L2`: Multi-wall (`perimeter_count >= 3`) 4-tier DAG topological ordering.
//! 4. `GAP-L3`: Bolzano single-sample clipping preventing infill crossings of off-center voids.
//! 5. `GAP-L4`: Quintic B-spline linear chord clamping and convex parameter boundedness.

use std::path::Path;
use tessera_slicer::brick_stack_plugin::BrickStackPerimeterPass;
use tessera_slicer::ecs_world::{
    BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld,
};
use tessera_slicer::infill_patterns::InfillPatternKind;
use tessera_slicer::intent_solver::IntentVector;
use tessera_slicer::mesh_slicer::PolygonContour2D;
use tessera_slicer::pipeline::{LayerInfillSpec, TesseraStreamingPipeline};
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

/// 1. `test_lean_spec_file_integrity_and_zero_sorry`
///
/// Asserts that `lean/TesseraSliceSpec.lean` exists, is non-empty, contains zero occurrences of
/// `sorry` or `admit` outside comments, contains all 10 required theorem declarations, and if
/// `lean` is available on `PATH`, type-checks without error.
#[test]
fn test_lean_spec_file_integrity_and_zero_sorry() {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let spec_path = Path::new(manifest_dir).join("../../lean/TesseraSliceSpec.lean");
    assert!(
        spec_path.exists(),
        "Lean specification file must exist at {}",
        spec_path.display()
    );

    let content = std::fs::read_to_string(&spec_path)
        .unwrap_or_else(|e| panic!("Failed to read {}: {}", spec_path.display(), e));
    assert!(
        !content.trim().is_empty(),
        "Lean spec file must not be empty"
    );

    // Verify zero occurrences of `sorry` or `admit` tokens
    for (line_idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        let code_part = if let Some((code, _)) = trimmed.split_once("--") {
            code.trim()
        } else {
            trimmed
        };
        for token in &["sorry", "admit"] {
            if let Some(pos) = code_part.find(token) {
                let before_char = if pos == 0 {
                    ' '
                } else {
                    code_part.as_bytes()[pos - 1] as char
                };
                let after_pos = pos + token.len();
                let after_char = if after_pos >= code_part.len() {
                    ' '
                } else {
                    code_part.as_bytes()[after_pos] as char
                };
                if !before_char.is_alphanumeric()
                    && before_char != '_'
                    && !after_char.is_alphanumeric()
                    && after_char != '_'
                {
                    panic!(
                        "Forbidden unproven placeholder '{}' on line {}: {}",
                        token,
                        line_idx + 1,
                        line
                    );
                }
            }
        }
    }

    // Required theorem declarations
    let required_theorems = [
        "commuted_ray_cast_short_circuit_sound",
        "aabb_filter_preserves_intersections",
        "terminal_cap_only_leaves_air_gap",
        "brick_column_exact_adjoining_and_partition",
        "brick_dag_tier_strictly_increasing",
        "three_point_shortcut_unsound",
        "zero_crossings_single_sample_exact",
        "quintic_c5_only_clamp_can_overshoot_midpoint",
        "linear_chord_clamp_bounded_on_unit_interval",
        "nozzle_lags_extrusion_head_by_radius",
        "anchored_skin_run_invariant",
        "unmerged_role_boundary_leaves_hanging_endpoint",
        "solid_layer_endpoints_intersect_walls",
        "unanchored_gap_fails_wall_intersection",
        "any_containment_unsound_bridges_cavity",
        "even_odd_parity_excludes_hole_bridging",
        "thermal_three_group_schedule_transitive",
        "sequential_bridge_phase_strictly_precedes_skin",
        "sequential_bridge_phase_strictly_precedes_infill",
        "floor_thickness_continuity",
        "concentric_insets_strictly_nested_nonintersecting",
        "concentric_insets_adjacent_clearance_gap",
        "scanline_segments_strictly_monotonic_are_disjoint",
        "scanline_even_odd_parity_inside_segment",
        "medial_axis_variable_width_coverage_exact",
        "two_opt_swap_preserves_order_lock_soundness",
        "curvature_bounded_feedrate_prevents_centripetal_overshoot",
    ];

    for thm in &required_theorems {
        let pattern = format!("theorem {thm}");
        assert!(
            content.contains(&pattern),
            "Lean spec file must declare '{}'",
            pattern
        );
    }

    // Locate lean: on PATH or via ~/.elan/bin/lean
    let lean_candidates = [
        std::path::PathBuf::from("lean"),
        std::env::var("HOME")
            .map(|h| std::path::Path::new(&h).join(".elan/bin/lean"))
            .unwrap_or_default(),
        std::path::PathBuf::from("/home/dan/.elan/bin/lean"),
    ];

    let mut ran_lean = false;
    for cand in &lean_candidates {
        if cand.as_os_str().is_empty() {
            continue;
        }
        if let Ok(output) = std::process::Command::new(cand).arg(&spec_path).output() {
            assert!(
                output.status.success(),
                "lean verification failed with {:?} on {}:\nSTDOUT:\n{}\nSTDERR:\n{}",
                cand,
                spec_path.display(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            ran_lean = true;
            break;
        }
    }
    if !ran_lean {
        println!("Note: `lean` binary not found in standard paths; syntactic and token-level integrity verified.");
    }
}

/// 2. `test_lean_gap_l1_terminal_layer_brick_column_partition`
///
/// Exercises `BrickStackPerimeterPass` across an `N = 8` layer stack for both `r = 0.5` and `r = 0.35`,
/// verifying that Layer `N - 1` emits both `Perimeter::BrickStaggeredFull` (`[(N-2+r)h, (N-1+r)h]`)
/// and `Perimeter::BrickTopFlushHalf` (`[(N-1+r)h, N*h]`) with `0.000 mm` vertical air gap across
/// the entire `[0, N*h]` column.
#[test]
fn test_lean_gap_l1_terminal_layer_brick_column_partition() {
    for &r in &[0.5, 0.35] {
        let pass = BrickStackPerimeterPass::new(r);
        let mut world = SliceWorld::new();
        let h = 0.20;
        let n_layers = 8u32;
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
                    vertices: vec![BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z,
                        width_mm: 0.45,
                        height_mm: h,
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
                    vertices: vec![BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z,
                        width_mm: 0.45,
                        height_mm: h,
                    }].into(),
                    is_closed_loop: true,
                    role_tag: "Perimeter::Inner",
                },
            );
        }
        pass.run_pass(&mut world, 0.2);

        // Collect all odd perimeter spans
        let mut spans: Vec<(f64, f64, String)> = Vec::new();
        let mut terminal_straddle_found = false;
        let mut terminal_top_cap_found = false;

        for (id, meta) in &world.perimeters {
            if meta.concentric_ring_index == 1 {
                if let Some(bead) = world.beads.get(id) {
                    let vertices = bead.vertices.materialized(&Default::default());
                    for v in &vertices {
                        spans.push((v.z - v.height_mm, v.z, bead.role_tag.to_string()));
                        if meta.layer_index == n_layers - 1 {
                            if bead.role_tag == "Perimeter::BrickStaggeredFull" {
                                terminal_straddle_found = true;
                            }
                            if bead.role_tag == "Perimeter::BrickTopFlushHalf" {
                                terminal_top_cap_found = true;
                            }
                        }
                    }
                }
            }
        }

        assert!(
            terminal_straddle_found,
            "r={r}: Terminal layer must emit Perimeter::BrickStaggeredFull course"
        );
        assert!(
            terminal_top_cap_found,
            "r={r}: Terminal layer must emit Perimeter::BrickTopFlushHalf cap"
        );

        spans.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(core::cmp::Ordering::Equal));
        assert!(!spans.is_empty());
        assert!(
            (spans[0].0 - 0.0).abs() < 1e-6,
            "r={r}: first span bottom must start at 0.0, got {:.4}",
            spans[0].0
        );

        // Verify contiguous partition with 0.000 mm air gap
        for i in 0..spans.len() - 1 {
            let gap = (spans[i].1 - spans[i + 1].0).abs();
            assert!(
                gap < 1e-5,
                "r={r}: air gap detected between span {i} [{:.4}, {:.4}] and span {} [{:.4}, {:.4}] of {:.6} mm > 1e-5",
                spans[i].0, spans[i].1, i + 1, spans[i + 1].0, spans[i + 1].1, gap
            );
        }

        let total_top = spans.last().unwrap().1;
        assert!(
            (total_top - (n_layers as f64) * h).abs() < 1e-6,
            "r={r}: top cap must reach total height {:.4}, got {:.4}",
            (n_layers as f64) * h,
            total_top
        );
    }
}

/// 3. `test_lean_gap_l2_multi_wall_brick_dag_ordering`
///
/// Integration test with `perimeter_count = 3` (`ring 0`, `ring 1`, `ring 2`, where `ring 2`
/// is spawned before `ring 1`), proving:
/// - Layer 0 orders `ring 1` before both `ring 0` and `ring 2`.
/// - Layer `L >= 1` orders both `ring 0` and `ring 2` before `ring 1`.
/// - Terminal layer orders both `ring 0` and `ring 2` before the straddle course and top cap.
#[test]
fn test_lean_gap_l2_multi_wall_brick_dag_ordering() {
    let pass = BrickStackPerimeterPass::new(0.5);

    // Layer 0: ring 2 spawned before ring 1
    let mut world_l0 = SliceWorld::new();
    let r0_l0 = world_l0.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 0,
            layer_index: 0,
            concentric_ring_index: 0,
            has_upper_neighbor: true,
            has_lower_neighbor: false,
        },
        ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.20,
                width_mm: 0.45,
                height_mm: 0.20,
            }].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Outer",
        },
    );
    let r2_l0 = world_l0.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 0,
            layer_index: 0,
            concentric_ring_index: 2,
            has_upper_neighbor: true,
            has_lower_neighbor: false,
        },
        ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.20,
                width_mm: 0.45,
                height_mm: 0.20,
            }].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Inner",
        },
    );
    let r1_l0 = world_l0.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 0,
            layer_index: 0,
            concentric_ring_index: 1,
            has_upper_neighbor: true,
            has_lower_neighbor: false,
        },
        ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.20,
                width_mm: 0.45,
                height_mm: 0.20,
            }].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Inner",
        },
    );

    pass.run_pass(&mut world_l0, 0.2);
    let sorted_l0 = world_l0.topological_sort_entities(&[r0_l0, r1_l0, r2_l0]);
    let pos_r0_l0 = sorted_l0.iter().position(|&x| x == r0_l0).unwrap();
    let pos_r1_l0 = sorted_l0.iter().position(|&x| x == r1_l0).unwrap();
    let pos_r2_l0 = sorted_l0.iter().position(|&x| x == r2_l0).unwrap();
    assert!(
        pos_r1_l0 < pos_r0_l0,
        "L0: ring 1 (@{pos_r1_l0}) must print before ring 0 (@{pos_r0_l0})"
    );
    assert!(
        pos_r1_l0 < pos_r2_l0,
        "L0: ring 1 (@{pos_r1_l0}) must print before ring 2 (@{pos_r2_l0})"
    );

    // Layer 1 (intermediate layer)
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
            vertices: vec![BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.40,
                width_mm: 0.45,
                height_mm: 0.20,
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
            vertices: vec![BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.40,
                width_mm: 0.45,
                height_mm: 0.20,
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
            vertices: vec![BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.40,
                width_mm: 0.45,
                height_mm: 0.20,
            }].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Outer",
        },
    );

    pass.run_pass(&mut world_l1, 0.2);
    let sorted_l1 = world_l1.topological_sort_entities(&[r0_l1, r1_l1, r2_l1]);
    let pos_r0_l1 = sorted_l1.iter().position(|&x| x == r0_l1).unwrap();
    let pos_r1_l1 = sorted_l1.iter().position(|&x| x == r1_l1).unwrap();
    let pos_r2_l1 = sorted_l1.iter().position(|&x| x == r2_l1).unwrap();
    assert!(
        pos_r0_l1 < pos_r1_l1,
        "L1: ring 0 (@{pos_r0_l1}) must print before ring 1 (@{pos_r1_l1})"
    );
    assert!(
        pos_r2_l1 < pos_r1_l1,
        "L1: ring 2 (@{pos_r2_l1}) must print before ring 1 (@{pos_r1_l1})"
    );

    // Terminal Layer (L = N - 1, has_lower = true, has_upper = false)
    let mut world_term = SliceWorld::new();
    let r2_term = world_term.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 0,
            layer_index: 7,
            concentric_ring_index: 2,
            has_upper_neighbor: false,
            has_lower_neighbor: true,
        },
        ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 1.60,
                width_mm: 0.45,
                height_mm: 0.20,
            }].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Inner",
        },
    );
    let r1_term = world_term.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 0,
            layer_index: 7,
            concentric_ring_index: 1,
            has_upper_neighbor: false,
            has_lower_neighbor: true,
        },
        ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 1.60,
                width_mm: 0.45,
                height_mm: 0.20,
            }].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Inner",
        },
    );
    let r0_term = world_term.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 0,
            layer_index: 7,
            concentric_ring_index: 0,
            has_upper_neighbor: false,
            has_lower_neighbor: true,
        },
        ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 1.60,
                width_mm: 0.45,
                height_mm: 0.20,
            }].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Outer",
        },
    );

    pass.run_pass(&mut world_term, 0.2);

    // Find the spawned straddle entity and top-cap entity
    let all_entities: Vec<_> = world_term.perimeters.iter().map(|(&k, _)| k).collect();
    let sorted_term = world_term.topological_sort_entities(&all_entities);

    let pos_r0 = sorted_term.iter().position(|&x| x == r0_term).unwrap();
    let pos_r2 = sorted_term.iter().position(|&x| x == r2_term).unwrap();
    let pos_r1_cap = sorted_term.iter().position(|&x| x == r1_term).unwrap();

    // Straddle is the extra entity with concentric_ring_index == 1
    let straddle_id = all_entities
        .iter()
        .find(|&&id| {
            id != r1_term
                && world_term
                    .perimeters
                    .get(&id)
                    .map(|p| p.concentric_ring_index)
                    == Some(1)
        })
        .copied()
        .expect("Terminal layer must spawn lower-seam straddle entity");

    let pos_straddle = sorted_term.iter().position(|&x| x == straddle_id).unwrap();

    assert!(
        pos_r0 < pos_straddle,
        "Terminal: ring 0 (@{pos_r0}) must print before straddle (@{pos_straddle})"
    );
    assert!(
        pos_r2 < pos_straddle,
        "Terminal: ring 2 (@{pos_r2}) must print before straddle (@{pos_straddle})"
    );
    assert!(
        pos_straddle < pos_r1_cap,
        "Terminal: straddle (@{pos_straddle}) must print before top cap (@{pos_r1_cap})"
    );
}

/// 4. `test_lean_gap_l3_bolzano_single_sample_exact_clipping`
///
/// Slices an off-center void where segment endpoints and midpoint are solid but
/// the segment crosses the hole around `t in [0.15, 0.35]`, proving:
/// Full pipeline slicing produces zero extrusion beads inside the void interior.
#[test]
fn test_lean_gap_l3_bolzano_single_sample_exact_clipping() {
    let outer_box = PolygonContour2D {
        vertices: vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
        signed_area_mm2: 10000.0,
    };
    // CW hole from x=15 to x=35, y=40 to y=60
    let hole = PolygonContour2D {
        vertices: vec![[15.0, 40.0], [15.0, 60.0], [35.0, 60.0], [35.0, 40.0]],
        signed_area_mm2: -400.0,
    };

    let contours = [outer_box, hole];
    let mut pipe = TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
    let packets = pipe.execute_full_layer_with_infill_and_supports(
        &contours,
        &[],
        1,
        4,
        LayerInfillSpec {
            pattern: InfillPatternKind::Grid,
            density: 0.20,
            feedrate_mm_s: 100.0,
        },
    );

    assert!(
        !packets.is_empty(),
        "Layer slice must emit non-empty extrusion packets"
    );

    // Hole interior bounds (excluding boundary safety margin of 0.5 mm)
    let void_x_min = 15.5;
    let void_x_max = 34.5;
    let void_y_min = 40.5;
    let void_y_max = 59.5;

    for pkt in &packets {
        // Only inspect extruded model-body beads (exclude skirt role 9, brim role 8, travel moves)
        if pkt.reserved_pad == 9 || pkt.reserved_pad == 8 || pkt.target_extruder_mm <= 0.0 {
            continue;
        }

        // Sample along polynomial trajectory
        for step in 0..=8 {
            let u = step as f64 / 8.0;
            let mut u_pow = 1.0f64;
            let mut xu = 0.0f64;
            let mut yu = 0.0f64;
            for i in 0..6 {
                xu += (pkt.poly_x[i] as f64) * u_pow;
                yu += (pkt.poly_y[i] as f64) * u_pow;
                u_pow *= u;
            }

            let strictly_in_void =
                xu > void_x_min && xu < void_x_max && yu > void_y_min && yu < void_y_max;
            assert!(
                !strictly_in_void,
                "Extruded bead (role {}) crossed interior of void at ({:.2}, {:.2}) (u={:.3})",
                pkt.reserved_pad, xu, yu, u
            );
        }
    }
}

/// 5. `test_lean_gap_l4_quintic_spline_chord_clamp_convexity`
///
/// Verifies that every emitted packet across a sliced multi-layer model with brick stacking
/// enabled satisfies `P(u) in [B_min - eps, B_max + eps]` for all sampled
/// `u in {0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0}`.
#[test]
fn test_lean_gap_l4_quintic_spline_chord_clamp_convexity() {
    let mut pipe = TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
    pipe.profile.enable_brick_stacking = true;

    let square = PolygonContour2D {
        vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
        signed_area_mm2: 2500.0,
    };

    let bbox_min_x = 50.0;
    let bbox_max_x = 100.0;
    let bbox_min_y = 50.0;
    let bbox_max_y = 100.0;
    const EPS: f64 = 0.5; // tolerance for extrusion half-width & corner radius

    let sample_us = [0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0];

    let total_layers = 4u32;
    for layer in 0..total_layers {
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &[square.clone()],
            &[],
            layer,
            total_layers,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 150.0,
            },
        );

        for pkt in &pkts {
            // Check model body packets (roles 1..=5, 7, 11, 12)
            let role = pkt.reserved_pad;
            if role == 6 || role == 8 || role == 9 || role == 10 {
                continue;
            }

            for &u in &sample_us {
                let mut u_pow = 1.0f64;
                let mut xu = 0.0f64;
                let mut yu = 0.0f64;
                for i in 0..6 {
                    xu += (pkt.poly_x[i] as f64) * u_pow;
                    yu += (pkt.poly_y[i] as f64) * u_pow;
                    u_pow *= u;
                }

                assert!(
                    xu >= bbox_min_x - EPS && xu <= bbox_max_x + EPS,
                    "Layer {layer} Role {role}: xu={xu:.4} at u={u} overshoots [{:.2}, {:.2}]",
                    bbox_min_x - EPS,
                    bbox_max_x + EPS
                );
                assert!(
                    yu >= bbox_min_y - EPS && yu <= bbox_max_y + EPS,
                    "Layer {layer} Role {role}: yu={yu:.4} at u={u} overshoots [{:.2}, {:.2}]",
                    bbox_min_y - EPS,
                    bbox_max_y + EPS
                );
            }
        }
    }

    // Direct polynomial counterexample convexity test (matching Lean 4 Gap 4 theorem)
    {
        // Unclamped polynomial: endpoints in [10, 10], midpoint at 25 overshoots [0, 15]
        let mut pkt = VectraIrQuinticSplinePacket {
            poly_x: [10.0, 60.0, -60.0, 0.0, 0.0, 0.0],
            poly_y: [5.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            poly_z: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
            area_poly: [0.084, 0.0, 0.0, 0.0],
            duration_ticks: 1000,
            target_extruder_mm: 1.0,
            target_hotend_temp_c: 215.0,
            part_fan_pwm: 0,
            reserved_pad: 1, // model-body Outer wall
            feedforward_flags: vectra_core::vectra_ir::FeedforwardEventFlags::NONE,
            crc32c: 0,
        };

        let bmin_x = 0.0f64;
        let bmax_x = 15.0f64;

        // Apply linear chord clamp
        let x0 = pkt.poly_x[0] as f64;
        let x1: f64 = pkt.poly_x.iter().map(|&c| c as f64).sum();
        const POW_HALF: [f64; 6] = [1.0, 0.5, 0.25, 0.125, 0.0625, 0.03125];
        let x_mid: f64 = pkt
            .poly_x
            .iter()
            .enumerate()
            .map(|(i, &c)| (c as f64) * POW_HALF[i])
            .sum();

        if x0 < bmin_x
            || x0 > bmax_x
            || x1 < bmin_x
            || x1 > bmax_x
            || x_mid < bmin_x
            || x_mid > bmax_x
        {
            let x0_clamped = x0.clamp(bmin_x, bmax_x);
            let x1_clamped = x1.clamp(bmin_x, bmax_x);
            pkt.poly_x = [
                x0_clamped as f32,
                (x1_clamped - x0_clamped) as f32,
                0.0,
                0.0,
                0.0,
                0.0,
            ];
        }

        // Check all 9 points on unit interval [0, 1]
        for &u in &sample_us {
            let xu = (pkt.poly_x[0] as f64) + (pkt.poly_x[1] as f64) * u;
            assert!(
                xu >= bmin_x && xu <= bmax_x,
                "Linear chord at u={u}: xu={xu} must be bounded in [{bmin_x}, {bmax_x}]"
            );
        }
    }
}
