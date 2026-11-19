//! Focused failing-first regressions for the high-severity slicer audit.
//!
//! Known production defects are ignored so the default suite remains green. The
//! numerical counterexample control is deliberately not ignored: it pins the
//! oracle used by NEW-02 and must remain valid before and after the guard fix.

use tessera_slicer::adaptive_layers::{AdaptiveLayerConfig, AdaptiveLayerPlanner};
use tessera_slicer::adhesion::AdhesionKind;
use tessera_slicer::ecs_world::{BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent};
use tessera_slicer::infill_patterns::InfillPatternKind;
use tessera_slicer::ingest_vault::{IngestVault, QuantizedTriangleMicron, UsbIngestionStatus};
use tessera_slicer::intent_solver::IntentVector;
use tessera_slicer::mesh_slicer::PolygonContour2D;
use tessera_slicer::pipeline::{LayerInfillSpec, TesseraStreamingPipeline};
use tessera_slicer::stl_parser::{write_binary_stl_buffer, BinaryStlStreamParser, StlParseError};
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

fn pipeline() -> TesseraStreamingPipeline {
    TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0)
}

fn infill_spec() -> LayerInfillSpec {
    LayerInfillSpec {
        pattern: InfillPatternKind::Grid,
        density: 0.20,
        feedrate_mm_s: 200.0,
    }
}

fn square(min: f64, max: f64) -> PolygonContour2D {
    PolygonContour2D {
        vertices: vec![[min, min], [max, min], [max, max], [min, max]],
        signed_area_mm2: (max - min) * (max - min),
    }
}

fn outer_wall_z_range(packets: &[VectraIrQuinticSplinePacket]) -> Option<(f32, f32)> {
    let mut range = None::<(f32, f32)>;
    for packet in packets.iter().filter(|p| p.reserved_pad == 1) {
        for u in [0.0, 0.5, 1.0] {
            let z = packet.eval_position(u)[2];
            assert!(z.is_finite(), "outer-wall packet emitted non-finite Z");
            range = Some(match range {
                None => (z, z),
                Some((lo, hi)) => (lo.min(z), hi.max(z)),
            });
        }
    }
    range
}

#[test]
#[ignore = "AUDIT NEW-01 known defect; unignore after production fix"]
fn new01_adaptive_full_pipeline_never_moves_outer_wall_z_backwards() {
    let mut pipe = pipeline();
    pipe.profile.enable_adaptive_layers = true;
    pipe.profile.layer_height_mm = 0.20;
    pipe.profile.adhesion_kind = AdhesionKind::None;
    let contour = square(50.0, 100.0);

    // At nominal Z=0 only the vertical triangle is in the planner's +/-0.2 mm
    // window, selecting h=0.28 and packet Z=0.28. At nominal Z=0.20 the
    // horizontal triangle at Z=0.40 also enters, selecting h=0.08 and packet
    // Z=(1+1)*0.08=0.16. Correct adaptive scheduling must accumulate heights,
    // not move the second layer behind the first.
    let vertical = QuantizedTriangleMicron::from_mm(
        [50.0, 50.0, 0.0],
        [100.0, 50.0, 0.0],
        [50.0, 50.0, 2.0],
        0,
    );
    let horizontal = QuantizedTriangleMicron::from_mm(
        [50.0, 50.0, 0.4],
        [100.0, 50.0, 0.4],
        [50.0, 100.0, 0.4],
        0,
    );
    let triangles = [vertical, horizontal];

    let first = pipe.execute_full_layer_with_infill_and_supports(
        core::slice::from_ref(&contour),
        &triangles,
        0,
        10,
        infill_spec(),
    );
    let second = pipe.execute_full_layer_with_infill_and_supports(
        core::slice::from_ref(&contour),
        &triangles,
        1,
        10,
        infill_spec(),
    );

    let (_, first_max) = outer_wall_z_range(&first).expect("layer 0 must emit an outer wall");
    let (second_min, _) = outer_wall_z_range(&second).expect("layer 1 must emit an outer wall");
    assert!(
        second_min + 1e-5 >= first_max,
        "adaptive packet Z moved backwards: layer 0 max={first_max}, layer 1 min={second_min}"
    );
}

#[test]
#[ignore = "AUDIT NEW-01 known defect; unignore after production fix"]
fn new01_adaptive_packets_match_pipeline_contour_schedule() {
    let mut pipe = pipeline();
    pipe.profile.enable_adaptive_layers = true;
    pipe.profile.layer_height_mm = 0.20;
    pipe.profile.adhesion_kind = AdhesionKind::None;
    let contour = square(50.0, 100.0);
    let triangles = [
        QuantizedTriangleMicron::from_mm(
            [50.0, 50.0, 0.0],
            [100.0, 50.0, 0.0],
            [50.0, 50.0, 2.0],
            0,
        ),
        QuantizedTriangleMicron::from_mm(
            [50.0, 50.0, 0.4],
            [100.0, 50.0, 0.4],
            [50.0, 100.0, 0.4],
            0,
        ),
    ];
    let planned = pipe.plan_adaptive_layers(&triangles, 0.0, 2.0);
    assert!(
        !planned.is_empty(),
        "test model must have an adaptive schedule"
    );

    let packets = pipe.execute_full_layer_with_infill_and_supports(
        core::slice::from_ref(&contour),
        &triangles,
        0,
        planned.len() as u32,
        infill_spec(),
    );
    let (packet_min, packet_max) =
        outer_wall_z_range(&packets).expect("layer 0 must emit an outer wall");
    let contour_z = planned[0].z_mm as f32;
    assert!(
        (packet_min - contour_z).abs() < 1e-5 && (packet_max - contour_z).abs() < 1e-5,
        "contour schedule z={contour_z}, but packets span z={packet_min}..={packet_max}"
    );
}

fn audit_bead_vertex(x: f64, y: f64) -> BeadVertex {
    BeadVertex {
        x,
        y,
        z: 1.0,
        width_mm: 0.42,
        height_mm: 0.20,
    }
}

#[test]
#[ignore = "AUDIT NEW-02 known defect; unignore after production fix"]
fn new02_full_pipeline_bounds_quintic_between_guard_samples() {
    let mut pipe = pipeline();
    pipe.profile.perimeter_count = 0;
    pipe.profile.adhesion_kind = AdhesionKind::None;
    pipe.profile.enable_travel_opt = false;
    pipe.profile.enable_auto_mouse_ears = false;
    pipe.profile.enable_mouse_ear_brims = false;
    pipe.profile.enable_solid_skin_detection = false;

    // Public world injection reaches the production encoder and the private
    // final packet guard. The unknown audit role avoids perimeter-only passes;
    // all chord vertices lie inside the unit-square contour, so clipping must
    // leave this bead unchanged. For the third span, production Hermite and
    // junction-speed math keep all three guard samples in bounds but overshoot
    // past x=1 at u=0.15.
    let bead = ExtrusionBeadComponent {
        vertices: vec![
            audit_bead_vertex(0.0, 0.0),
            audit_bead_vertex(0.8, 0.95),
            audit_bead_vertex(1.0, 0.65),
            audit_bead_vertex(0.9, 0.05),
            audit_bead_vertex(1.0, 0.0),
        ],
        is_closed_loop: false,
        role_tag: "Audit::QuinticBounds",
    };
    pipe.world.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 0,
            layer_index: 4,
            concentric_ring_index: 0,
            has_upper_neighbor: true,
            has_lower_neighbor: true,
        },
        bead,
    );

    let packets = pipe.execute_full_layer_with_infill_and_supports(
        &[square(0.0, 1.0)],
        &[],
        4,
        10,
        LayerInfillSpec {
            density: 0.0,
            ..infill_spec()
        },
    );
    let packet = packets
        .iter()
        .find(|p| {
            p.reserved_pad == 0
                && (p.poly_x[0] - 1.0).abs() < 1e-6
                && (p.poly_x.iter().sum::<f32>() - 0.9).abs() < 1e-5
        })
        .expect("the deterministic custom bead must reach the final packet guard");

    for u in [0.0, 0.5, 1.0] {
        let x = packet.eval_position(u)[0];
        assert!(
            (0.0..=1.0).contains(&x),
            "guard-sample precondition: x({u})={x}"
        );
    }
    let x = packet.eval_position(0.15)[0];
    assert!(
        (0.0..=1.0001).contains(&x),
        "quintic escaped contour bbox between final-guard samples: x(0.15)={x}"
    );
}

#[test]
fn new02_control_quintic_guard_samples_miss_quarter_three_overshoot() {
    let packet = VectraIrQuinticSplinePacket {
        poly_x: [0.0, 1.0, 0.0, 8.0, -14.0, 6.0],
        poly_y: [0.0; 6],
        poly_z: [0.0; 6],
        area_poly: [0.084, 0.0, 0.0, 0.0],
        duration_ticks: 1,
        target_extruder_mm: 0.0,
        target_hotend_temp_c: 215.0,
        part_fan_pwm: 0,
        reserved_pad: 1,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };

    for (u, expected) in [(0.0, 0.0), (0.5, 0.8125), (1.0, 1.0)] {
        let x = packet.eval_position(u)[0];
        assert_eq!(x, expected);
        assert!((0.0..=1.0).contains(&x));
    }
    assert_eq!(packet.eval_position(0.75)[0], 1.119140625);
}

#[test]
#[ignore = "AUDIT NEW-03 known defect; unignore after production fix"]
fn new03_zero_offset_parser_rejects_coordinates_instead_of_quantization_clamping() {
    let triangle = ([[-1.0, 0.0, 0.0], [10.0, 0.0, 0.0], [5.0, 10.0, 2.0]], 0);
    let mut bytes = Vec::new();
    write_binary_stl_buffer(&[triangle], &mut bytes);
    let mut parser = BinaryStlStreamParser::new();
    assert_eq!(parser.translation_offset, [0.0; 3]);

    // QuantizedTriangleMicron cannot preserve a negative coordinate in u16;
    // rejection is therefore the only non-destructive public-parser outcome.
    let result = parser.feed_chunk(&bytes, |_| {});
    assert_eq!(result, Err(StlParseError::CoordinateOutOfBounds));
}

fn vault_digest(raw: &[QuantizedTriangleMicron]) -> u32 {
    let mut vault = IngestVault::new();
    for triangle in raw {
        vault.pass1_tally_triangle(triangle);
    }
    let mut output = vec![QuantizedTriangleMicron::default(); raw.len()];
    vault.pass2_radix_scatter_and_vault(raw, &mut output)
}

fn vault_triangles() -> [QuantizedTriangleMicron; 2] {
    [
        QuantizedTriangleMicron::from_mm([1.0, 1.0, 0.04], [2.0, 1.0, 0.04], [1.0, 2.0, 0.04], 1),
        QuantizedTriangleMicron::from_mm([3.0, 3.0, 0.08], [4.0, 3.0, 0.08], [3.0, 4.0, 0.08], 2),
    ]
}

#[test]
#[ignore = "AUDIT NEW-04 known defect; unignore after production fix"]
fn new04_short_vault_output_is_not_safe_to_remove() {
    let triangles = vault_triangles();
    let mut vault = IngestVault::new();
    for triangle in &triangles {
        vault.pass1_tally_triangle(triangle);
    }
    let mut short_output = [QuantizedTriangleMicron::default(); 1];
    vault.pass2_radix_scatter_and_vault(&triangles, &mut short_output);

    assert!(
        !matches!(
            vault.status,
            UsbIngestionStatus::SafeToRemoveUnmounted { .. }
        ),
        "a truncated 1-of-2 vault must not report safe removal: {:?}",
        vault.status
    );
}

#[test]
#[ignore = "AUDIT NEW-04 known defect; unignore after production fix"]
fn new04_vault_digest_changes_when_same_bucket_order_changes() {
    let triangles = vault_triangles();
    let reversed = [triangles[1], triangles[0]];
    let forward_digest = vault_digest(&triangles);
    let reversed_digest = vault_digest(&reversed);

    assert_ne!(
        forward_digest, reversed_digest,
        "vault digest must authenticate triangle order, not XOR it away"
    );
}

#[test]
#[ignore = "AUDIT NEW-07 known defect; unignore after production fix"]
fn new07_nan_adaptive_config_cannot_emit_invalid_schedule() {
    let mut config = AdaptiveLayerConfig::new_default();
    config.nominal_layer_height_mm = f64::NAN;
    let planner = AdaptiveLayerPlanner::new(config);

    // NaN makes the current implementation fail immediately rather than loop
    // forever. Returning an empty schedule is a valid rejection; every emitted
    // allocation otherwise has to be finite, positive, and strictly increasing.
    let schedule = planner.compute_adaptive_z_schedule(&[], 0.0, 1.0);
    let mut previous_z = 0.0;
    for &(z, height) in &schedule {
        assert!(z.is_finite() && z > previous_z, "invalid adaptive Z: {z}");
        assert!(
            height.is_finite() && height > 0.0,
            "invalid adaptive layer height: {height}"
        );
        previous_z = z;
    }
}
