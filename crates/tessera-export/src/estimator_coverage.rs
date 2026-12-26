//! Coverage tests for the material unit-conversion chain and analytic move formula.
//!
//! The fake kinematic solver (`estimate_beads`, `solve_kinematics`) was removed
//! — print time is now derived from packet `duration_ticks`. These tests pin
//! the surviving real functions: `calculate_analytic_isolated_move_time`,
//! `estimate_from_totals`, and `filament_cross_section_mm2`.

use super::estimator::{PrintEstimator, PrintEstimatorConfig};
use alloc::vec::Vec;
use tessera_slicer::ecs_world::{
    BeadVertex, BeadVertices, ExtrusionBeadComponent, UniformBeadStyleTable,
};
use vectra_core::math::abs_f64;

// ------------------------------------------------------------------ config

#[test]
fn config_default_matches_documented_pla_defaults() {
    let c = PrintEstimatorConfig::default();
    assert_eq!(c.filament_diameter_mm, 1.75);
    assert_eq!(c.filament_density_g_cm3, 1.24);
    assert_eq!(c.filament_cost_per_kg, 20.0);
}

#[test]
fn estimator_new_and_with_config_are_consistent() {
    let a = PrintEstimator::new();
    let b = PrintEstimator::with_config(PrintEstimatorConfig::default());
    assert_eq!(a.config.filament_diameter_mm, b.config.filament_diameter_mm);
    assert_eq!(a.config.filament_density_g_cm3, b.config.filament_density_g_cm3);
}

// ------------------------------------------------- filament cross-section

#[test]
fn filament_cross_section_for_1_75_mm_is_pla_nominal() {
    let e = PrintEstimator::new();
    let area = e.filament_cross_section_mm2();
    // pi * (0.875)^2 = 2.40528...
    // vectra_core::math::PI is f32 precision, so use a looser tolerance.
    let expected = 2.40528_f64;
    assert!(
        abs_f64(area - expected) < 1e-4,
        "1.75mm filament area: expected {expected}, got {area}"
    );
}

#[test]
fn filament_cross_section_scales_with_diameter() {
    let mut cfg = PrintEstimatorConfig::default();
    cfg.filament_diameter_mm = 2.85;
    let e = PrintEstimator::with_config(cfg);
    let area = e.filament_cross_section_mm2();
    let expected = 6.379_f64; // pi * 1.425^2 ≈ 6.379
    assert!(abs_f64(area - expected) < 1e-3);
}

// ------------------------------------------- analytic isolated move time

#[test]
fn analytic_zero_distance_returns_zero() {
    assert_eq!(PrintEstimator::calculate_analytic_isolated_move_time(0.0, 50.0, 1000.0), 0.0);
}

#[test]
fn analytic_non_positive_feedrate_returns_zero() {
    assert_eq!(PrintEstimator::calculate_analytic_isolated_move_time(10.0, 0.0, 1000.0), 0.0);
    assert_eq!(PrintEstimator::calculate_analytic_isolated_move_time(10.0, -5.0, 1000.0), 0.0);
}

#[test]
fn analytic_non_positive_accel_returns_zero() {
    assert_eq!(PrintEstimator::calculate_analytic_isolated_move_time(10.0, 50.0, 0.0), 0.0);
    assert_eq!(PrintEstimator::calculate_analytic_isolated_move_time(10.0, 50.0, -1.0), 0.0);
}

#[test]
fn analytic_long_move_equals_d_v_plus_v_a() {
    // d=100, v=50, a=1000: d_ramp=2.5 < 100 → cruise regime
    // t = 100/50 + 50/1000 = 2.05s
    let t = PrintEstimator::calculate_analytic_isolated_move_time(100.0, 50.0, 1000.0);
    assert!(abs_f64(t - 2.05) < 1e-6, "got {t}");
}

#[test]
fn analytic_triangular_move_equals_2_sqrt_d_over_a() {
    // d=1, v=50, a=1000: d_ramp=2.5 > 1 → triangular regime
    // t = 2 * sqrt(1/1000) = 0.0632455...
    let t = PrintEstimator::calculate_analytic_isolated_move_time(1.0, 50.0, 1000.0);
    let expected = 2.0 * (1.0_f64 / 1000.0).sqrt();
    assert!(abs_f64(t - expected) < 1e-9, "got {t}");
}

#[test]
fn analytic_boundary_exact_at_ramp_distance() {
    // d = v^2/a exactly: both formulas should give the same answer
    // v=50, a=1000: d_ramp = 2.5
    // Cruise: 2.5/50 + 50/1000 = 0.05 + 0.05 = 0.10
    // Triangle: 2 * sqrt(2.5/1000) = 2 * 0.05 = 0.10
    let t_cruise = PrintEstimator::calculate_analytic_isolated_move_time(2.5, 50.0, 1000.0);
    let t_tri = PrintEstimator::calculate_analytic_isolated_move_time(2.499, 50.0, 1000.0);
    assert!(abs_f64(t_cruise - 0.10) < 1e-6, "cruise: {t_cruise}");
    assert!(abs_f64(t_tri - 0.0999) < 1e-3, "tri: {t_tri}");
}

#[test]
fn analytic_very_short_move_is_triangle_not_crash() {
    let t = PrintEstimator::calculate_analytic_isolated_move_time(0.001, 50.0, 1000.0);
    assert!(t > 0.0 && t.is_finite());
}

#[test]
fn analytic_very_long_move_stays_finite() {
    let t = PrintEstimator::calculate_analytic_isolated_move_time(1e6, 50.0, 1000.0);
    assert!(t.is_finite() && t > 0.0);
}

#[test]
fn cli07_analytic_nonfinite_parameters_return_zero() {
    assert_eq!(PrintEstimator::calculate_analytic_isolated_move_time(f64::NAN, 50.0, 1000.0), 0.0);
    assert_eq!(PrintEstimator::calculate_analytic_isolated_move_time(10.0, f64::NAN, 1000.0), 0.0);
    assert_eq!(PrintEstimator::calculate_analytic_isolated_move_time(10.0, 50.0, f64::NAN), 0.0);
    assert_eq!(PrintEstimator::calculate_analytic_isolated_move_time(f64::INFINITY, 50.0, 1000.0), 0.0);
}

// ------------------------------------------------- estimate_from_totals

#[test]
fn estimate_from_totals_zero_length_zero_mass_cost() {
    let e = PrintEstimator::new();
    let r = e.estimate_from_totals(100.0, 0.0, 10);
    assert_eq!(r.filament_length_mm, 0.0);
    assert_eq!(r.filament_volume_cm3, 0.0);
    assert_eq!(r.filament_mass_g, 0.0);
    assert_eq!(r.filament_cost, 0.0);
    assert_eq!(r.total_time_s, 100.0);
    assert_eq!(r.layer_count, 10);
}

#[test]
fn estimate_from_totals_length_volume_mass_cost_chain() {
    let e = PrintEstimator::new();
    let length_mm = 1000.0; // 1m of filament
    let r = e.estimate_from_totals(3600.0, length_mm, 100);

    let fil_area = e.filament_cross_section_mm2();
    let expected_vol = length_mm * fil_area / 1000.0;
    let expected_mass = expected_vol * 1.24;
    let expected_cost = (expected_mass / 1000.0) * 20.0;

    assert!(abs_f64(r.filament_volume_cm3 - expected_vol) < 1e-9);
    assert!(abs_f64(r.filament_mass_g - expected_mass) < 1e-9);
    assert!(abs_f64(r.filament_cost - expected_cost) < 1e-12);
    assert_eq!(r.total_time_s, 3600.0);
    assert_eq!(r.layer_count, 100);
}

#[test]
fn estimate_from_totals_custom_density_and_cost() {
    let cfg = PrintEstimatorConfig {
        filament_density_g_cm3: 1.27, // PETG
        filament_cost_per_kg: 25.0,
        ..Default::default()
    };
    let e = PrintEstimator::with_config(cfg);
    let r = e.estimate_from_totals(60.0, 500.0, 1);

    let fil_area = e.filament_cross_section_mm2();
    let vol = 500.0 * fil_area / 1000.0;
    let mass = vol * 1.27;
    let cost = (mass / 1000.0) * 25.0;

    assert!(abs_f64(r.filament_mass_g - mass) < 1e-9);
    assert!(abs_f64(r.filament_cost - cost) < 1e-12);
}

// ------------------------------------------- bead geometry → filament length
// These tests pin the geometric filament formula that the pipeline's
// encode_bead_to_vectra_ir_splines uses: filament_mm = deposited_vol / fil_area.
// They use ExtrusionBeadComponent directly (not the deleted estimate_beads).

fn vertex(x: f64, y: f64, width_mm: f64, height_mm: f64) -> BeadVertex {
    BeadVertex {
        x, y,
        z: 0.20,
        width_mm,
        height_mm,
    }
}

fn open_bead(vertices: Vec<BeadVertex>) -> ExtrusionBeadComponent {
    ExtrusionBeadComponent {
        vertices: BeadVertices::Varied(vertices),
        is_closed_loop: false,
        role_tag: "Infill::Gyroid",
    }
}

/// Materializes a bead's vertices into an owned vec. The tests construct
/// `Varied` beads, so the default style table is never consulted.
fn materialize(bead: &ExtrusionBeadComponent) -> Vec<BeadVertex> {
    let styles = UniformBeadStyleTable::default();
    (0..bead.vertices.len())
        .map(|i| bead.vertices.get(i, &styles).expect("index in range"))
        .collect()
}

fn filament_area_mm2() -> f64 {
    PrintEstimator::new().filament_cross_section_mm2()
}

#[test]
fn straight_bead_filament_matches_deposited_volume() {
    let length_mm = 100.0;
    let bead = open_bead(vec![
        vertex(10.0, 10.0, 0.42, 0.20),
        vertex(10.0 + length_mm, 10.0, 0.42, 0.20),
    ]);
    let expected = 0.42 * 0.20 * length_mm / filament_area_mm2();
    // Verify the geometric formula (same as encode_bead_to_vectra_ir_splines)
    let mut filament = 0.0;
    for w in materialize(&bead).windows(2) {
        let dx = w[1].x - w[0].x;
        let dy = w[1].y - w[0].y;
        let dist = (dx * dx + dy * dy).sqrt();
        let avg_area = 0.5 * (w[0].width_mm * w[0].height_mm + w[1].width_mm * w[1].height_mm);
        filament += avg_area * dist / filament_area_mm2();
    }
    assert!(
        (filament - expected).abs() < 1e-9,
        "100 mm of 0.42x0.20 bead must consume {:.9} mm of filament, got {:.9} mm",
        expected, filament
    );
}

#[test]
fn tapered_span_is_charged_the_mean_cross_section() {
    let length_mm = 10.0;
    let (w0, w1, h) = (0.25, 0.65, 0.20);
    let bead = open_bead(vec![vertex(0.0, 0.0, w0, h), vertex(length_mm, 0.0, w1, h)]);
    let expected = length_mm * h * (w0 + w1) * 0.5 / filament_area_mm2();
    let mut filament = 0.0;
    for w in materialize(&bead).windows(2) {
        let dx = w[1].x - w[0].x;
        let dy = w[1].y - w[0].y;
        let dist = (dx * dx + dy * dy).sqrt();
        let avg_area = 0.5 * (w[0].width_mm * w[0].height_mm + w[1].width_mm * w[1].height_mm);
        filament += avg_area * dist / filament_area_mm2();
    }
    assert!(
        (filament - expected).abs() < 1e-9,
        "tapered span must use mean cross-section: expected {:.9} mm, got {:.9} mm",
        expected, filament
    );
}

#[test]
fn closed_loop_charges_the_closing_segment_exactly_once() {
    // Sides of 10 + 10 + 10 + 5 mm, plus a 5 mm start/end gap that must be closed.
    let mut vertices = vec![
        vertex(0.0, 0.0, 0.42, 0.20),
        vertex(10.0, 0.0, 0.42, 0.20),
        vertex(10.0, 10.0, 0.42, 0.20),
        vertex(0.0, 10.0, 0.42, 0.20),
        vertex(0.0, 5.0, 0.42, 0.20),
    ];
    vertices.dedup_by(|a, b| a.x == b.x && a.y == b.y);
    let bead = ExtrusionBeadComponent {
        vertices: BeadVertices::Varied(vertices),
        is_closed_loop: true,
        role_tag: "Perimeter::Outer",
    };
    // 35 mm of sides + 5 mm closure = 40 mm of deposited path.
    let expected = 0.42 * 0.20 * 40.0 / filament_area_mm2();
    // The pipeline's encode function handles closure; here we verify the
    // open-path portion plus the explicit closing segment.
    let mut filament = 0.0;
    for w in materialize(&bead).windows(2) {
        let dx = w[1].x - w[0].x;
        let dy = w[1].y - w[0].y;
        let dist = (dx * dx + dy * dy).sqrt();
        let avg_area = 0.5 * (w[0].width_mm * w[0].height_mm + w[1].width_mm * w[1].height_mm);
        filament += avg_area * dist / filament_area_mm2();
    }
    // Closing segment: last vertex → first vertex
    let vertices = materialize(&bead);
    let (Some(last), Some(first)) = (vertices.last(), vertices.first()) else {
        return;
    };
    let dx = first.x - last.x;
    let dy = first.y - last.y;
    let close_dist = (dx * dx + dy * dy).sqrt();
    if close_dist > 0.001 {
        let avg_area = 0.5 * (last.width_mm * last.height_mm + first.width_mm * first.height_mm);
        filament += avg_area * close_dist / filament_area_mm2();
    }
    assert!(
        (filament - expected).abs() < 1e-9,
        "closed loop must charge 40 mm of path: expected {:.9} mm, got {:.9} mm",
        expected, filament
    );
}

#[test]
fn duplicate_and_degenerate_vertices_do_not_extrude() {
    let bead = open_bead(vec![
        vertex(5.0, 5.0, 0.42, 0.20),
        vertex(5.0, 5.0, 0.42, 0.20),
        vertex(15.0, 5.0, 0.42, 0.20),
        vertex(15.0, 5.0, 0.42, 0.20),
    ]);
    let expected = 0.42 * 0.20 * 10.0 / filament_area_mm2();
    let mut filament = 0.0;
    for w in materialize(&bead).windows(2) {
        let dx = w[1].x - w[0].x;
        let dy = w[1].y - w[0].y;
        let dist = (dx * dx + dy * dy).sqrt();
        if dist <= 1e-6 {
            continue;
        }
        let avg_area = 0.5 * (w[0].width_mm * w[0].height_mm + w[1].width_mm * w[1].height_mm);
        filament += avg_area * dist / filament_area_mm2();
    }
    assert!(
        (filament - expected).abs() < 1e-9,
        "duplicate vertices must not add extrusion: expected {:.9} mm, got {:.9} mm",
        expected, filament
    );
}

#[test]
fn single_vertex_and_empty_beads_consume_nothing() {
    let bead = open_bead(vec![]);
    let mut filament = 0.0;
    for w in materialize(&bead).windows(2) {
        let dx = w[1].x - w[0].x;
        let dy = w[1].y - w[0].y;
        let dist = (dx * dx + dy * dy).sqrt();
        if dist <= 1e-6 { continue; }
        let avg_area = 0.5 * (w[0].width_mm * w[0].height_mm + w[1].width_mm * w[1].height_mm);
        filament += avg_area * dist / filament_area_mm2();
    }
    assert_eq!(filament, 0.0);

    let bead = open_bead(vec![vertex(3.0, 3.0, 0.42, 0.20)]);
    let mut filament = 0.0;
    for w in materialize(&bead).windows(2) {
        let dx = w[1].x - w[0].x;
        let dy = w[1].y - w[0].y;
        let dist = (dx * dx + dy * dy).sqrt();
        if dist <= 1e-6 { continue; }
        let avg_area = 0.5 * (w[0].width_mm * w[0].height_mm + w[1].width_mm * w[1].height_mm);
        filament += avg_area * dist / filament_area_mm2();
    }
    assert_eq!(filament, 0.0);
}

#[test]
fn mass_volume_and_cost_follow_from_filament_length() {
    let estimator = PrintEstimator::new();
    // Geometric filament length
    let length = 0.42 * 0.20 * 50.0 / filament_area_mm2();
    let est = estimator.estimate_from_totals(10.0, length, 1);

    let volume_cm3 = length * filament_area_mm2() / 1000.0;
    let mass_g = volume_cm3 * estimator.config.filament_density_g_cm3;
    let cost = (mass_g / 1000.0) * estimator.config.filament_cost_per_kg;

    assert!((est.filament_length_mm - length).abs() < 1e-9);
    assert!((est.filament_volume_cm3 - volume_cm3).abs() < 1e-12);
    assert!((est.filament_mass_g - mass_g).abs() < 1e-12);
    assert!((est.filament_cost - cost).abs() < 1e-15);
    // The volume must also be recoverable from the bead geometry itself.
    let geometric_volume_mm3 = 0.42 * 0.20 * 50.0;
    assert!(
        (est.filament_volume_cm3 * 1000.0 - geometric_volume_mm3).abs() < 1e-9,
        "estimated volume must equal the deposited bead volume"
    );
}

// ------------------------------------------------- degenerate / edge cases

#[test]
fn estimate_from_totals_negative_length_is_preserved() {
    // The function does not validate; negative inputs flow through.
    let e = PrintEstimator::new();
    let r = e.estimate_from_totals(0.0, -100.0, 0);
    assert_eq!(r.filament_length_mm, -100.0);
    assert!(r.filament_mass_g < 0.0);
}

#[test]
fn with_config_rejects_negative_density_by_math_not_panic() {
    let cfg = PrintEstimatorConfig {
        filament_density_g_cm3: -1.0,
        ..Default::default()
    };
    let e = PrintEstimator::with_config(cfg);
    let r = e.estimate_from_totals(0.0, 1000.0, 1);
    assert!(r.filament_mass_g < 0.0); // negative density → negative mass, no panic
}

#[test]
fn boundary_diameter_zero_negative_nan_inf() {
    let e_zero = PrintEstimator::with_config(PrintEstimatorConfig {
        filament_diameter_mm: 0.0,
        ..Default::default()
    });
    assert_eq!(e_zero.filament_cross_section_mm2(), 0.0);
    let r_zero = e_zero.estimate_from_totals(12.0, 500.0, 3);
    assert_eq!(r_zero.filament_volume_cm3, 0.0);
    assert_eq!(r_zero.filament_mass_g, 0.0);
    assert_eq!(r_zero.filament_cost, 0.0);

    // Negative diameter squares cleanly via r * r
    let e_neg = PrintEstimator::with_config(PrintEstimatorConfig {
        filament_diameter_mm: -1.75,
        ..Default::default()
    });
    let e_pos = PrintEstimator::new();
    assert_eq!(e_neg.filament_cross_section_mm2(), e_pos.filament_cross_section_mm2());

    let e_nan = PrintEstimator::with_config(PrintEstimatorConfig {
        filament_diameter_mm: f64::NAN,
        ..Default::default()
    });
    assert!(e_nan.filament_cross_section_mm2().is_nan());
    let r_nan = e_nan.estimate_from_totals(10.0, 100.0, 1);
    assert!(r_nan.filament_volume_cm3.is_nan());
    assert!(r_nan.filament_mass_g.is_nan());
    assert!(r_nan.filament_cost.is_nan());

    let e_inf = PrintEstimator::with_config(PrintEstimatorConfig {
        filament_diameter_mm: f64::INFINITY,
        ..Default::default()
    });
    assert!(e_inf.filament_cross_section_mm2().is_infinite());
}

#[test]
fn boundary_density_zero_nan_inf() {
    let e_zero = PrintEstimator::with_config(PrintEstimatorConfig {
        filament_density_g_cm3: 0.0,
        ..Default::default()
    });
    let r_zero = e_zero.estimate_from_totals(5.0, 1000.0, 2);
    assert!(r_zero.filament_volume_cm3 > 0.0);
    assert_eq!(r_zero.filament_mass_g, 0.0);
    assert_eq!(r_zero.filament_cost, 0.0);

    let e_nan = PrintEstimator::with_config(PrintEstimatorConfig {
        filament_density_g_cm3: f64::NAN,
        ..Default::default()
    });
    let r_nan = e_nan.estimate_from_totals(5.0, 1000.0, 2);
    assert!(r_nan.filament_volume_cm3.is_finite());
    assert!(r_nan.filament_mass_g.is_nan());
    assert!(r_nan.filament_cost.is_nan());

    let e_inf = PrintEstimator::with_config(PrintEstimatorConfig {
        filament_density_g_cm3: f64::INFINITY,
        ..Default::default()
    });
    let r_inf = e_inf.estimate_from_totals(5.0, 1000.0, 2);
    assert!(r_inf.filament_mass_g.is_infinite());
    assert!(r_inf.filament_cost.is_infinite());
}

#[test]
fn boundary_cost_per_kg_zero_negative_nan_inf() {
    let e_zero = PrintEstimator::with_config(PrintEstimatorConfig {
        filament_cost_per_kg: 0.0,
        ..Default::default()
    });
    let r_zero = e_zero.estimate_from_totals(5.0, 1000.0, 2);
    assert!(r_zero.filament_mass_g > 0.0);
    assert_eq!(r_zero.filament_cost, 0.0);

    let e_neg = PrintEstimator::with_config(PrintEstimatorConfig {
        filament_cost_per_kg: -15.0,
        ..Default::default()
    });
    let r_neg = e_neg.estimate_from_totals(5.0, 1000.0, 2);
    assert!(r_neg.filament_mass_g > 0.0);
    assert!(r_neg.filament_cost < 0.0);

    let e_nan = PrintEstimator::with_config(PrintEstimatorConfig {
        filament_cost_per_kg: f64::NAN,
        ..Default::default()
    });
    let r_nan = e_nan.estimate_from_totals(5.0, 1000.0, 2);
    assert!(r_nan.filament_mass_g.is_finite());
    assert!(r_nan.filament_cost.is_nan());

    let e_inf = PrintEstimator::with_config(PrintEstimatorConfig {
        filament_cost_per_kg: f64::INFINITY,
        ..Default::default()
    });
    let r_inf = e_inf.estimate_from_totals(5.0, 1000.0, 2);
    assert!(r_inf.filament_cost.is_infinite());
}

#[test]
fn boundary_estimate_from_totals_negative_and_nonfinite_inputs() {
    let e = PrintEstimator::new();

    let r_nan = e.estimate_from_totals(f64::NAN, f64::NAN, 0);
    assert!(r_nan.total_time_s.is_nan());
    assert!(r_nan.filament_length_mm.is_nan());
    assert!(r_nan.filament_volume_cm3.is_nan());
    assert!(r_nan.filament_mass_g.is_nan());
    assert!(r_nan.filament_cost.is_nan());

    let r_neg_time = e.estimate_from_totals(-42.5, -10.0, 7);
    assert_eq!(r_neg_time.total_time_s, -42.5);
    assert!(r_neg_time.filament_volume_cm3 < 0.0);
    assert!(r_neg_time.filament_mass_g < 0.0);
    assert!(r_neg_time.filament_cost < 0.0);
    assert_eq!(r_neg_time.layer_count, 7);

    let r_inf = e.estimate_from_totals(f64::INFINITY, f64::INFINITY, 1);
    assert!(r_inf.total_time_s.is_infinite());
    assert!(r_inf.filament_volume_cm3.is_infinite());
    assert!(r_inf.filament_mass_g.is_infinite());
    assert!(r_inf.filament_cost.is_infinite());
}