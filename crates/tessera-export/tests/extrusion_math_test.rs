//! Extrusion-math tests for the volumetric filament estimator.
//!
//! These pin the contract that ties deposited bead geometry to filament
//! consumption: `filament_mm = deposited_volume / filament_cross_section`,
//! with the closed-loop segment charged exactly once and degenerate vertices
//! charged nothing.

use tessera_export::{LayerBeads, PrintEstimator};
use tessera_slicer::ecs_world::{BeadVertex, ExtrusionBeadComponent};

/// Filament cross-section as the estimator itself computes it (`vectra_core`
/// exposes `PI` as an f32 constant, so deriving the area independently from
/// `core::f64::consts::PI` would only test the constant's precision).
fn filament_area_mm2() -> f64 {
    PrintEstimator::new().filament_cross_section_mm2()
}

fn vertex(x: f64, y: f64, width_mm: f64, height_mm: f64) -> BeadVertex {
    BeadVertex {
        x,
        y,
        z: 0.20,
        width_mm,
        height_mm,
    }
}

fn estimate(beads: Vec<ExtrusionBeadComponent>) -> f64 {
    PrintEstimator::new()
        .estimate_beads(&[LayerBeads {
            layer_index: 0,
            z_mm: 0.20,
            beads,
        }])
        .filament_length_mm
}

fn open_bead(vertices: Vec<BeadVertex>) -> ExtrusionBeadComponent {
    ExtrusionBeadComponent {
        vertices,
        is_closed_loop: false,
        role_tag: "Infill::Gyroid",
    }
}

#[test]
fn straight_bead_filament_matches_deposited_volume() {
    let length_mm = 100.0;
    let bead = open_bead(vec![
        vertex(10.0, 10.0, 0.42, 0.20),
        vertex(10.0 + length_mm, 10.0, 0.42, 0.20),
    ]);
    let expected = 0.42 * 0.20 * length_mm / filament_area_mm2();
    let actual = estimate(vec![bead]);
    assert!(
        (actual - expected).abs() < 1e-9,
        "100 mm of 0.42x0.20 bead must consume {:.9} mm of filament, got {:.9} mm",
        expected,
        actual
    );
}

/// A tapered span must be charged the mean cross-section of its two endpoints:
/// for linearly varying width the deposited volume is exactly
/// `length * height * (w0 + w1) / 2`, so using only one endpoint's width biases
/// the estimate by up to the taper ratio.
#[test]
fn tapered_span_is_charged_the_mean_cross_section() {
    let length_mm = 10.0;
    let (w0, w1, h) = (0.25, 0.65, 0.20);
    let bead = open_bead(vec![
        vertex(0.0, 0.0, w0, h),
        vertex(length_mm, 0.0, w1, h),
    ]);
    let expected = length_mm * h * (w0 + w1) * 0.5 / filament_area_mm2();
    let actual = estimate(vec![bead]);
    assert!(
        (actual - expected).abs() < 1e-9,
        "tapered span must use the mean cross-section: expected {:.9} mm, got {:.9} mm",
        expected,
        actual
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
        vertices,
        is_closed_loop: true,
        role_tag: "Perimeter::Outer",
    };
    // 35 mm of sides + 5 mm closure = 40 mm of deposited path.
    let expected = 0.42 * 0.20 * 40.0 / filament_area_mm2();
    let actual = estimate(vec![bead]);
    assert!(
        (actual - expected).abs() < 1e-9,
        "closed loop must charge 40 mm of path (35 sides + 5 closure): expected {:.9} mm, got {:.9} mm",
        expected,
        actual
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
    let actual = estimate(vec![bead]);
    assert!(
        (actual - expected).abs() < 1e-9,
        "duplicate vertices must not add extrusion: expected {:.9} mm, got {:.9} mm",
        expected,
        actual
    );
}

#[test]
fn single_vertex_and_empty_beads_consume_nothing() {
    assert_eq!(estimate(vec![open_bead(vec![])]), 0.0);
    assert_eq!(
        estimate(vec![open_bead(vec![vertex(3.0, 3.0, 0.42, 0.20)])]),
        0.0
    );
}

#[test]
fn mass_volume_and_cost_follow_from_filament_length() {
    let bead = open_bead(vec![
        vertex(0.0, 0.0, 0.42, 0.20),
        vertex(50.0, 0.0, 0.42, 0.20),
    ]);
    let estimator = PrintEstimator::new();
    let est = estimator.estimate_beads(&[LayerBeads {
        layer_index: 0,
        z_mm: 0.20,
        beads: vec![bead],
    }]);
    let length = 0.42 * 0.20 * 50.0 / filament_area_mm2();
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
