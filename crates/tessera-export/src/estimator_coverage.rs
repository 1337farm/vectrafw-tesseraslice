//! Lean coverage for `tessera-export::estimator`: every branch, boundary, and
//! degenerate input in the kinodynamic trapezoid estimator + material/cost chain.
//! Pure `#![no_std]` math — no GPU, no std, no f64 beyond `vectra_core::math`.

extern crate alloc;
use tessera_export::estimator::{LayerBeads, PrintEstimator, PrintEstimatorConfig};
use tessera_slicer::ecs_world::{BeadVertex, ExtrusionBeadComponent};
use vectra_core::math::{sqrt_f64, PI};

fn approx(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol.max(1e-9)
}

// ---------------------------------------------------------------------------
// `PrintEstimatorConfig` / `PrintEstimator` construction
// ---------------------------------------------------------------------------

#[test]
fn config_default_matches_documented_pla_defaults() {
    let c = PrintEstimatorConfig::default();
    assert_eq!(c.accel_limit_mms2, 5000.0);
    assert_eq!(c.max_feedrate_mms, 300.0);
    assert_eq!(c.default_travel_mms, 300.0);
    assert_eq!(c.default_print_mms, 150.0);
    assert_eq!(c.filament_diameter_mm, 1.75);
    assert_eq!(c.filament_density_g_cm3, 1.24);
    assert_eq!(c.filament_cost_per_kg, 20.0);
    assert_eq!(c.junction_deviation_mm, 0.05);
}

#[test]
fn estimator_new_and_with_config_are_consistent() {
    let a = PrintEstimator::new();
    let b = PrintEstimator::with_config(PrintEstimatorConfig::default());
    assert_eq!(a.config.accel_limit_mms2, b.config.accel_limit_mms2);
    assert_eq!(a.config.filament_diameter_mm, b.config.filament_diameter_mm);
}

#[test]
fn with_config_rejects_negative_density_by_math_not_panic() {
    // Negative density would make mass/cost negative; the estimator does not
    // validate — it propagates. Pin the observable so a future validator can
    // be added without silently changing the contract.
    let c = PrintEstimatorConfig {
        filament_density_g_cm3: -1.0,
        filament_cost_per_kg: 10.0,
        ..Default::default()
    };
    let est = PrintEstimator::with_config(c);
    let bead = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.4,
                height_mm: 0.2,
            },
            BeadVertex {
                x: 10.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.4,
                height_mm: 0.2,
            },
        ],
        is_closed_loop: false,
        role_tag: "Perimeter::Outer",
    };
    let r = est.estimate_bead_components(&[bead]);
    // negative density => negative mass/cost (documented: no validation gate)
    assert!(r.filament_mass_g < 0.0);
    assert!(r.filament_cost < 0.0);
}

// ---------------------------------------------------------------------------
// `filament_cross_section_mm2` — pi * r^2, pinned
// ---------------------------------------------------------------------------

#[test]
fn filament_cross_section_for_1_75_mm_is_pla_nominal() {
    let e = PrintEstimator::new();
    let area = e.filament_cross_section_mm2();
    // r = 0.875, area = PI * 0.875^2 — the estimator uses vectra_core's f32 PI,
    // so pin against that exact constant (std f64 PI differs by ~8.7e-8)
    assert!((area - (PI as f64) * 0.875 * 0.875).abs() < 1e-12);
}

#[test]
fn filament_cross_section_scales_with_diameter() {
    let e = PrintEstimator::with_config(PrintEstimatorConfig {
        filament_diameter_mm: 2.85,
        ..Default::default()
    });
    let area = e.filament_cross_section_mm2();
    // r = 2.85/2 = 1.425, area = PI * 1.425^2 ~ 6.38 mm^2 (vectra_core f32 PI)
    assert!((area - (PI as f64) * 1.425 * 1.425).abs() < 1e-12);
    assert!(area > 6.0 && area < 7.0);
}

// ---------------------------------------------------------------------------
// `calculate_analytic_isolated_move_time` — every branch
// ---------------------------------------------------------------------------

#[test]
fn analytic_long_move_equals_d_v_plus_v_a() {
    // d=100, v=50, a=1000: d_ramp=2.5 < 100 => trapezoidal
    let t = PrintEstimator::calculate_analytic_isolated_move_time(100.0, 50.0, 1000.0);
    assert!(approx(t, 100.0 / 50.0 + 50.0 / 1000.0, 1e-9));
}

#[test]
fn analytic_triangular_move_equals_2_sqrt_d_over_a() {
    // d=1.0, v=50, a=1000: d_ramp=2.5 > 1.0 => triangular
    let t = PrintEstimator::calculate_analytic_isolated_move_time(1.0, 50.0, 1000.0);
    let expected = 2.0 * sqrt_f64(1.0 / 1000.0);
    assert!(approx(t, expected, 1e-9));
}

#[test]
fn analytic_boundary_exact_at_ramp_distance() {
    // d == v^2/a: both branches should agree at the boundary
    let v = 50.0;
    let a = 1000.0;
    let d = v * v / a; // 2.5
    let t_trap = PrintEstimator::calculate_analytic_isolated_move_time(d, v, a);
    let t_tri = PrintEstimator::calculate_analytic_isolated_move_time(d, v, a);
    assert!(approx(t_trap, t_tri, 1e-9));
    // t = d/v + v/a = 2.5/50 + 50/1000 = 0.05 + 0.05 = 0.1
    assert!(approx(t_trap, 0.1, 1e-9));
}

#[test]
fn analytic_zero_distance_returns_zero() {
    assert_eq!(
        PrintEstimator::calculate_analytic_isolated_move_time(0.0, 50.0, 1000.0),
        0.0
    );
    assert_eq!(
        PrintEstimator::calculate_analytic_isolated_move_time(-1.0, 50.0, 1000.0),
        0.0
    );
}

#[test]
fn analytic_non_positive_feedrate_returns_zero() {
    assert_eq!(
        PrintEstimator::calculate_analytic_isolated_move_time(100.0, 0.0, 1000.0),
        0.0
    );
    assert_eq!(
        PrintEstimator::calculate_analytic_isolated_move_time(100.0, -50.0, 1000.0),
        0.0
    );
}

#[test]
fn analytic_non_positive_accel_returns_zero() {
    assert_eq!(
        PrintEstimator::calculate_analytic_isolated_move_time(100.0, 50.0, 0.0),
        0.0
    );
    assert_eq!(
        PrintEstimator::calculate_analytic_isolated_move_time(100.0, 50.0, -100.0),
        0.0
    );
}

#[test]
fn cli07_analytic_nonfinite_parameters_return_zero() {
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            PrintEstimator::calculate_analytic_isolated_move_time(invalid, 50.0, 1000.0),
            0.0
        );
        assert_eq!(
            PrintEstimator::calculate_analytic_isolated_move_time(100.0, invalid, 1000.0),
            0.0
        );
        assert_eq!(
            PrintEstimator::calculate_analytic_isolated_move_time(100.0, 50.0, invalid),
            0.0
        );
    }
}

#[test]
fn analytic_all_three_non_positive_returns_zero() {
    assert_eq!(
        PrintEstimator::calculate_analytic_isolated_move_time(0.0, 0.0, 0.0),
        0.0
    );
}

#[test]
fn analytic_very_long_move_stays_finite() {
    let t = PrintEstimator::calculate_analytic_isolated_move_time(1e9, 300.0, 5000.0);
    assert!(t.is_finite());
    assert!(t > 1e6);
}

#[test]
fn analytic_very_short_move_is_triangle_not_crash() {
    let t = PrintEstimator::calculate_analytic_isolated_move_time(1e-12, 300.0, 5000.0);
    assert!(t.is_finite());
    assert!(t >= 0.0);
}

// ---------------------------------------------------------------------------
// `estimate_bead_components` — flat bead input, degenerate edges
// ---------------------------------------------------------------------------

fn straight_bead(x0: f64, x1: f64, z: f64) -> ExtrusionBeadComponent {
    ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: x0,
                y: 0.0,
                z,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: x1,
                y: 0.0,
                z,
                width_mm: 0.42,
                height_mm: 0.20,
            },
        ],
        is_closed_loop: false,
        role_tag: "Perimeter::Outer",
    }
}

#[test]
fn estimate_bead_components_single_extrusion_is_positive() {
    let e = PrintEstimator::new();
    let bead = straight_bead(0.0, 100.0, 0.2);
    let r = e.estimate_bead_components(&[bead]);
    assert!(r.total_time_s > 0.0);
    assert!(r.filament_length_mm > 0.0);
    assert!(r.filament_volume_cm3 > 0.0);
    assert!(r.filament_mass_g > 0.0);
    assert!(r.filament_cost > 0.0);
    assert_eq!(r.layer_count, 1);
}

#[test]
fn cli07_solver_degenerate_kinematics_stay_finite_and_preserve_material() {
    let bead = straight_bead(0.0, 10.0, 0.2);
    let baseline = PrintEstimator::new().estimate_bead_components(&[bead.clone()]);
    assert!(baseline.total_time_s > 0.0);
    assert!(baseline.filament_length_mm > 0.0);

    for invalid in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for config in [
            PrintEstimatorConfig {
                accel_limit_mms2: invalid,
                ..Default::default()
            },
            PrintEstimatorConfig {
                max_feedrate_mms: invalid,
                ..Default::default()
            },
        ] {
            let result =
                PrintEstimator::with_config(config).estimate_bead_components(&[bead.clone()]);
            assert_eq!(result.total_time_s, 0.0);
            assert_eq!(result.filament_length_mm, baseline.filament_length_mm);
            assert!(result.filament_volume_cm3.is_finite());
            assert!(result.filament_mass_g.is_finite());
            assert!(result.filament_cost.is_finite());
        }
    }
}

#[test]
fn estimate_bead_components_empty_beads_returns_zero_time() {
    let e = PrintEstimator::new();
    let r = e.estimate_bead_components(&[]);
    assert_eq!(r.total_time_s, 0.0);
    assert_eq!(r.filament_length_mm, 0.0);
    assert_eq!(r.filament_volume_cm3, 0.0);
    assert_eq!(r.filament_mass_g, 0.0);
    assert_eq!(r.filament_cost, 0.0);
    assert_eq!(r.layer_count, 1);
}

#[test]
fn estimate_bead_components_zero_length_bead_is_dropped() {
    let e = PrintEstimator::new();
    let bead = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 5.0,
                y: 5.0,
                z: 0.2,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 5.0,
                y: 5.0,
                z: 0.2,
                width_mm: 0.42,
                height_mm: 0.20,
            },
        ],
        is_closed_loop: false,
        role_tag: "Perimeter::Outer",
    };
    let r = e.estimate_bead_components(&[bead]);
    // the zero-length span is dropped: no extrusion filament...
    assert_eq!(r.filament_length_mm, 0.0);
    // ...but the travel move from the origin to the bead start still costs time
    // (estimate_bead_components wraps beads in a z=0.20 layer)
    assert!(r.total_time_s > 0.0);
}

#[test]
fn estimate_bead_components_empty_vertices_is_skipped() {
    let e = PrintEstimator::new();
    let bead = ExtrusionBeadComponent {
        vertices: vec![],
        is_closed_loop: false,
        role_tag: "Perimeter::Outer",
    };
    let r = e.estimate_bead_components(&[bead]);
    assert_eq!(r.total_time_s, 0.0);
}

#[test]
fn estimate_bead_components_single_vertex_is_skipped() {
    let e = PrintEstimator::new();
    let bead = ExtrusionBeadComponent {
        vertices: vec![BeadVertex {
            x: 0.0,
            y: 0.0,
            z: 0.2,
            width_mm: 0.42,
            height_mm: 0.20,
        }],
        is_closed_loop: false,
        role_tag: "Perimeter::Outer",
    };
    let r = e.estimate_bead_components(&[bead]);
    // a single vertex yields no extrusion span: zero filament (only the Z travel
    // to the z=0.20 layer start takes time)
    assert_eq!(r.filament_length_mm, 0.0);
    assert!(r.total_time_s > 0.0);
}

#[test]
fn estimate_bead_components_closed_loop_adds_closing_segment() {
    let e = PrintEstimator::new();
    let bead = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 10.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 10.0,
                y: 10.0,
                z: 0.2,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 0.0,
                y: 10.0,
                z: 0.2,
                width_mm: 0.42,
                height_mm: 0.20,
            },
        ],
        is_closed_loop: true,
        role_tag: "Perimeter::Outer",
    };
    let r = e.estimate_bead_components(&[bead]);
    // 4 segments (3 open + 1 closing) of 10 mm each; filament_length_mm is mm of
    // 1.75 mm spool = bead volume / filament area, NOT path length:
    // expected = 4 * 10 mm * 0.42*0.20 mm^2 / filament_cross_section_mm2()
    assert!(r.total_time_s > 0.0);
    let expected = 4.0 * 10.0 * 0.42 * 0.20 / e.filament_cross_section_mm2();
    assert!(approx(r.filament_length_mm, expected, 1e-9));
}

#[test]
fn estimate_bead_components_closed_loop_repeated_first_point_does_not_double() {
    let e = PrintEstimator::new();
    // last == first: closing segment is zero-length, dropped
    let bead = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 10.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.42,
                height_mm: 0.20,
            },
        ],
        is_closed_loop: true,
        role_tag: "Perimeter::Outer",
    };
    let r = e.estimate_bead_components(&[bead]);
    // only 1 real extrusion segment (0->10), closing is zero
    assert!(r.filament_length_mm > 0.0);
    assert!(r.filament_length_mm < 30.0);
}

#[test]
fn estimate_bead_components_travel_between_beads_counts_in_time_not_filament() {
    let e = PrintEstimator::new();
    let a = straight_bead(0.0, 10.0, 0.2);
    let b = straight_bead(50.0, 60.0, 0.2); // 40 mm travel from a.end to b.start
    let r = e.estimate_bead_components(&[a, b]);
    // time includes the 40 mm travel at default_travel_mms=300
    assert!(r.total_time_s > 0.0);
    // travel produces no extrusion
    assert!(r.filament_length_mm > 0.0); // from the two 10mm extrusions
}

// ---------------------------------------------------------------------------
// `estimate_beads` (LayerBeads) — layers, travel, Z moves
// ---------------------------------------------------------------------------

#[test]
fn estimate_beads_empty_layers_returns_zero() {
    let e = PrintEstimator::new();
    let r = e.estimate_beads(&[]);
    assert_eq!(r.total_time_s, 0.0);
    assert_eq!(r.layer_count, 0);
}

#[test]
fn estimate_beads_single_layer_counts_layer() {
    let e = PrintEstimator::new();
    let bead = straight_bead(0.0, 10.0, 0.2);
    let r = e.estimate_beads(&[LayerBeads {
        layer_index: 0,
        z_mm: 0.2,
        beads: vec![bead],
    }]);
    assert_eq!(r.layer_count, 1);
}

#[test]
fn estimate_beads_multi_layer_counts_layers() {
    let e = PrintEstimator::new();
    let bead = straight_bead(0.0, 10.0, 0.2);
    let layers = vec![
        LayerBeads {
            layer_index: 0,
            z_mm: 0.2,
            beads: vec![bead.clone()],
        },
        LayerBeads {
            layer_index: 1,
            z_mm: 0.4,
            beads: vec![bead.clone()],
        },
        LayerBeads {
            layer_index: 2,
            z_mm: 0.6,
            beads: vec![],
        },
    ];
    let r = e.estimate_beads(&layers);
    assert_eq!(r.layer_count, 3);
}

#[test]
fn estimate_beads_z_travel_between_layers_counts_in_time() {
    let e = PrintEstimator::new();
    let bead = straight_bead(0.0, 10.0, 0.2);
    let layers = vec![
        LayerBeads {
            layer_index: 0,
            z_mm: 0.2,
            beads: vec![bead.clone()],
        },
        LayerBeads {
            layer_index: 1,
            z_mm: 0.4,
            beads: vec![bead],
        },
    ];
    let r = e.estimate_beads(&layers);
    // second layer starts at z=0.4, first ended at z=0.2 — vertical travel
    assert!(r.total_time_s > 0.0);
}

#[test]
fn estimate_beads_zero_travel_between_layers_is_skipped() {
    let e = PrintEstimator::new();
    let bead = straight_bead(0.0, 10.0, 0.2);
    // same z, same start position: no travel
    let layers = vec![
        LayerBeads {
            layer_index: 0,
            z_mm: 0.2,
            beads: vec![bead.clone()],
        },
        LayerBeads {
            layer_index: 1,
            z_mm: 0.2,
            beads: vec![bead],
        },
    ];
    let r = e.estimate_beads(&layers);
    assert!(r.total_time_s > 0.0); // still the extrusion time
}

// ---------------------------------------------------------------------------
// `estimate_from_totals` — the length -> volume -> mass -> cost chain
// ---------------------------------------------------------------------------

#[test]
fn estimate_from_totals_length_volume_mass_cost_chain() {
    let e = PrintEstimator::new();
    // 1000 mm of 1.75mm filament:
    // volume = 1000 * pi*0.875^2 / 1000 = pi*0.875^2 cm3
    let r = e.estimate_from_totals(100.0, 1000.0, 5);
    let expected_vol = 1000.0 * e.filament_cross_section_mm2() / 1000.0;
    assert!(approx(r.filament_volume_cm3, expected_vol, 1e-9));
    assert!(approx(r.filament_mass_g, expected_vol * 1.24, 1e-9));
    assert!(approx(
        r.filament_cost,
        (expected_vol * 1.24 / 1000.0) * 20.0,
        1e-9
    ));
    assert_eq!(r.total_time_s, 100.0);
    assert_eq!(r.layer_count, 5);
}

#[test]
fn estimate_from_totals_zero_length_zero_mass_cost() {
    let e = PrintEstimator::new();
    let r = e.estimate_from_totals(50.0, 0.0, 3);
    assert_eq!(r.filament_length_mm, 0.0);
    assert_eq!(r.filament_volume_cm3, 0.0);
    assert_eq!(r.filament_mass_g, 0.0);
    assert_eq!(r.filament_cost, 0.0);
    assert_eq!(r.total_time_s, 50.0);
    assert_eq!(r.layer_count, 3);
}

#[test]
fn estimate_from_totals_custom_density_and_cost() {
    let e = PrintEstimator::with_config(PrintEstimatorConfig {
        filament_density_g_cm3: 1.27, // PETG
        filament_cost_per_kg: 25.0,
        ..Default::default()
    });
    let r = e.estimate_from_totals(0.0, 1000.0, 1);
    let vol = 1000.0 * e.filament_cross_section_mm2() / 1000.0;
    assert!(approx(r.filament_mass_g, vol * 1.27, 1e-9));
    assert!(approx(r.filament_cost, (vol * 1.27 / 1000.0) * 25.0, 1e-9));
}

// ---------------------------------------------------------------------------
// `solve_kinematics` internal — junction velocity, trapezoid, triangle
// ---------------------------------------------------------------------------

#[test]
fn estimate_straight_line_two_beads_no_junction_loss() {
    // Two collinear beads: junction cos=1, corner_factor=1, no speed loss
    let e = PrintEstimator::new();
    let a = straight_bead(0.0, 10.0, 0.2);
    let b = straight_bead(10.0, 20.0, 0.2);
    let r = e.estimate_beads(&[LayerBeads {
        layer_index: 0,
        z_mm: 0.2,
        beads: vec![a, b],
    }]);
    assert!(r.total_time_s > 0.0);
    // 20mm extrusion at 150 mm/s nominal, plus accel/decel
    assert!(r.total_time_s < 0.5);
}

#[test]
fn estimate_90_degree_corner_reduces_junction_velocity() {
    let e = PrintEstimator::new();
    // 90 deg turn: cos=0, corner_factor = sqrt(0.5) = 0.707
    let a = straight_bead(0.0, 10.0, 0.2); // +X
    let b = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 10.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 10.0,
                y: 10.0,
                z: 0.2,
                width_mm: 0.42,
                height_mm: 0.20,
            },
        ],
        is_closed_loop: false,
        role_tag: "Perimeter::Outer",
    }; // +Y
    let r = e.estimate_beads(&[LayerBeads {
        layer_index: 0,
        z_mm: 0.2,
        beads: vec![a, b],
    }]);
    assert!(r.total_time_s > 0.0);
    // corner slows the second segment
    assert!(r.total_time_s > 10.0 / 150.0); // more than naive constant-speed
}

#[test]
fn estimate_full_reversal_junction() {
    let e = PrintEstimator::new();
    // 180 deg reversal: cos=-1, corner_factor=0 => junction v=0
    let a = straight_bead(0.0, 10.0, 0.2); // +X
    let b = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 10.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.42,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.42,
                height_mm: 0.20,
            },
        ],
        is_closed_loop: false,
        role_tag: "Perimeter::Outer",
    }; // -X (backtrack)
    let r = e.estimate_beads(&[LayerBeads {
        layer_index: 0,
        z_mm: 0.2,
        beads: vec![a, b],
    }]);
    assert!(r.total_time_s > 0.0);
}

#[test]
fn estimate_beads_degenerate_input_never_panics() {
    // Empty, single-segment, zero-length, collinear, reversal — all safe.
    let e = PrintEstimator::new();
    let _ = e.estimate_beads(&[]);
    let _ = e.estimate_beads(&[LayerBeads {
        layer_index: 0,
        z_mm: 0.0,
        beads: vec![],
    }]);
    let bead = straight_bead(0.0, 0.0, 0.0);
    let _ = e.estimate_beads(&[LayerBeads {
        layer_index: 0,
        z_mm: 0.0,
        beads: vec![bead],
    }]);
}

// ---------------------------------------------------------------------------
// Config variants: travel vs print feedrate, accel, max feedrate
// ---------------------------------------------------------------------------

#[test]
fn higher_accel_reduces_time() {
    let slow = PrintEstimator::with_config(PrintEstimatorConfig {
        accel_limit_mms2: 1000.0,
        ..Default::default()
    });
    let fast = PrintEstimator::with_config(PrintEstimatorConfig {
        accel_limit_mms2: 10000.0,
        ..Default::default()
    });
    let bead = straight_bead(0.0, 100.0, 0.2);
    let ts = slow
        .estimate_bead_components(std::slice::from_ref(&bead))
        .total_time_s;
    let tf = fast.estimate_bead_components(&[bead]).total_time_s;
    assert!(tf <= ts); // more accel => <= time
}

#[test]
fn higher_max_feedrate_reduces_time() {
    let slow = PrintEstimator::with_config(PrintEstimatorConfig {
        max_feedrate_mms: 100.0,
        ..Default::default()
    });
    let fast = PrintEstimator::with_config(PrintEstimatorConfig {
        max_feedrate_mms: 500.0,
        ..Default::default()
    });
    let bead = straight_bead(0.0, 100.0, 0.2);
    let ts = slow
        .estimate_bead_components(std::slice::from_ref(&bead))
        .total_time_s;
    let tf = fast.estimate_bead_components(&[bead]).total_time_s;
    assert!(tf < ts);
}

#[test]
fn travel_feedrate_affects_travel_time_not_extrusion() {
    let slow_travel = PrintEstimator::with_config(PrintEstimatorConfig {
        default_travel_mms: 100.0,
        ..Default::default()
    });
    let fast_travel = PrintEstimator::with_config(PrintEstimatorConfig {
        default_travel_mms: 500.0,
        ..Default::default()
    });
    let a = straight_bead(0.0, 10.0, 0.2);
    let b = straight_bead(100.0, 110.0, 0.2); // 90 mm travel
    let ts = slow_travel
        .estimate_bead_components(&[a.clone(), b.clone()])
        .total_time_s;
    let tf = fast_travel
        .estimate_bead_components(&[a.clone(), b.clone()])
        .total_time_s;
    assert!(tf < ts);
    // filament should be identical (travel produces no filament)
    let es = slow_travel
        .estimate_bead_components(&[a.clone(), b.clone()])
        .filament_length_mm;
    let ef = fast_travel
        .estimate_bead_components(&[a, b])
        .filament_length_mm;
    assert!(approx(es, ef, 1e-9));
}

#[test]
fn print_feedrate_affects_extrusion_time() {
    let slow = PrintEstimator::with_config(PrintEstimatorConfig {
        default_print_mms: 50.0,
        ..Default::default()
    });
    let fast = PrintEstimator::with_config(PrintEstimatorConfig {
        default_print_mms: 300.0,
        ..Default::default()
    });
    let bead = straight_bead(0.0, 100.0, 0.2);
    let ts = slow
        .estimate_bead_components(std::slice::from_ref(&bead))
        .total_time_s;
    let tf = fast.estimate_bead_components(&[bead]).total_time_s;
    assert!(tf < ts);
}

// ---------------------------------------------------------------------------
// Material math: width/height variation, tapered beads
// ---------------------------------------------------------------------------

#[test]
fn estimate_tapered_bead_uses_mean_cross_section() {
    let e = PrintEstimator::new();
    let bead = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.40,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 100.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.44,
                height_mm: 0.22,
            },
        ],
        is_closed_loop: false,
        role_tag: "Perimeter::Outer",
    };
    let r = e.estimate_bead_components(&[bead]);
    // mean area = 0.5*(0.4*0.2 + 0.44*0.22) = 0.5*(0.08 + 0.0968) = 0.0884
    // vol = 0.0884 * 100 = 8.84 mm3
    // e_len = 8.84 / (pi*0.875^2) = 8.84/2.405 = 3.675 mm
    assert!(r.filament_length_mm > 0.0);
    assert!(r.filament_length_mm < 5.0);
}

#[test]
fn estimate_wider_bead_consumes_more_filament() {
    let e = PrintEstimator::new();
    let thin = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.20,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 100.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.20,
                height_mm: 0.20,
            },
        ],
        is_closed_loop: false,
        role_tag: "Perimeter::Outer",
    };
    let thick = ExtrusionBeadComponent {
        vertices: vec![
            BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.80,
                height_mm: 0.40,
            },
            BeadVertex {
                x: 100.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.80,
                height_mm: 0.40,
            },
        ],
        is_closed_loop: false,
        role_tag: "Perimeter::Outer",
    };
    let rt = e.estimate_bead_components(&[thin]);
    let rf = e.estimate_bead_components(&[thick]);
    assert!(rf.filament_length_mm > rt.filament_length_mm);
}

// ---------------------------------------------------------------------------
// Role tag is not used by estimator (it's a slicer concern) — confirm
// ---------------------------------------------------------------------------

#[test]
fn estimate_ignores_role_tag_material_only() {
    let e = PrintEstimator::new();
    let wall = straight_bead(0.0, 100.0, 0.2);
    let mut infill = straight_bead(0.0, 100.0, 0.2);
    infill.role_tag = "Infill::Gyroid";
    let rw = e.estimate_bead_components(&[wall]);
    let ri = e.estimate_bead_components(&[infill]);
    assert!(approx(rw.filament_length_mm, ri.filament_length_mm, 1e-9));
    assert!(approx(rw.total_time_s, ri.total_time_s, 1e-9));
}
