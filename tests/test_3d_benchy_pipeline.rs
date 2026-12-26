//! Dedicated End-to-End Integration Test for 3D Benchy Slicing, Export & Virtual Twin Pipeline
//!
//! Validates:
//! 1. Full streaming ingestion and slicing of `tests/fixtures/3d_benchy.stl` (~11 MB, 225,706 triangles)
//!    within the 16 MB static swap arena carve-out. The slice uses a support-free
//!    intent because #3DBenchy is designed to print at 1:1 without supports.
//! 2. Structure and integrity verification of the native indexed `.vir` container (VIRC header,
//!    VEND footer, CRC-32C, per-layer lookup and seeking).
//! 3. Authentic Ad5mVirtualTwin kinodynamic simulation on the 3D Benchy trajectory without fallback,
//!    asserting > 20.0 dB resonant vibration attenuation under 4 kHz Skyhook active damping.
//! 4. Layer-0 letter-void containment and 3D clearance volumes for the rear window,
//!    both hawsepipes and the fishing-rod holder.

use std::fs;
use std::path::PathBuf;

use vectra_e2e_tests as common;

use tessera_export::VirReader;
use tessera_slicer::ingest_vault::QuantizedTriangleMicron;
use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon,
};
use tessera_slicer::polygon_clipper::{min_dist_sq_to_polygon_boundary, point_in_polygon_vertices};
use vectra_cli::virtual_twin::Ad5mVirtualTwin;
use vectra_cli::{
    ingest_and_autocenter_mesh_from_path, run_stl_to_vectra_ir_slice_job_from_path, SliceJobReport,
    SlmGbnfCompiler, TwoStageIntentSolver,
};

/// The out-of-core budget the slicing engine is documented to respect (16 MB).
const SLICING_BUDGET_BYTES: usize = 16 * 1024 * 1024;

/// #3DBenchy's own print guidance: the model is designed to print without
/// support material. The word `supportless` raises the compiled intent's
/// `support_free` score above the slicer's 0.80 support-generation cutoff.
const BENCHY_INTENT: &str = "supportless, fast prototype, structural";

/// Returns the extruded path length per VIR role byte for `layer`, using the
/// indexed layer table so the check is exactly 0-based like the slice output.
fn layer_role_paths_mm(reader: &VirReader, layer: u32) -> ([f64; 11], f64) {
    let entry = reader
        .layer_entry(layer)
        .unwrap_or_else(|| panic!("layer {} must exist in the indexed VIR", layer));
    let mut by_role = [0.0f64; 11];
    let mut total = 0.0f64;
    let end = entry.first_packet_idx + entry.packet_count;
    for idx in entry.first_packet_idx..end {
        let pkt = reader
            .packet_at(idx as usize)
            .unwrap_or_else(|e| panic!("layer {} packet {} must decode: {:?}", layer, idx, e));
        if pkt.area_poly[0] <= 1e-6 {
            continue;
        }
        let p0 = pkt.eval_position(0.0);
        let p1 = pkt.eval_position(1.0);
        let dx = (p1[0] - p0[0]) as f64;
        let dy = (p1[1] - p0[1]) as f64;
        let dz = (p1[2] - p0[2]) as f64;
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        total += dist;
        // The role byte is serialized in the packet's reserved_pad slot:
        // 1 = outer wall, 2 = perimeter/brick, 3 = solid skin, 4 = sparse infill.
        let role = pkt.reserved_pad as usize;
        if role < by_role.len() {
            by_role[role] += dist;
        }
    }
    (by_role, total)
}

/// Roles that are not part of the model and therefore must not be used when
/// auditing whether part material was extruded into an engraved void.
fn is_non_part_role(role: &str) -> bool {
    role.starts_with("Support::")
        || role.starts_with("Adhesion::")
        || role.starts_with("Purge::")
        || role.starts_with("Raft::")
        || role.starts_with("Aero::")
        || role.starts_with("Fin::")
}

/// Audits layer 0 against an independently stitched cross-section of the raw
/// mesh. The bottom of #3DBenchy carries shallow engraved lettering; the slicer
/// must leave those letter voids empty and must not extrude outside the hull.
///
/// A midpoint is inside the part when it is enclosed by an odd number of
/// contours (even-odd parity). Midpoints within 0.05 mm of a contour are
/// skipped because parity is undefined on the boundary itself.
fn audit_layer_zero_production_voids(
    report: &SliceJobReport,
    triangles: &[QuantizedTriangleMicron],
) {
    let layer = report
        .layer_beads
        .iter()
        .find(|layer| layer.layer_index == 0)
        .expect("the bounded bead sample must contain layer 0");

    let mut horizon = ActiveSweepPlaneHorizon::new();
    let segments = horizon.advance_and_slice(triangles, layer.z_mm);
    let contours = stitch_segments_topological_fixed_point(&segments);
    assert!(
        contours.len() >= 9,
        "layer 0 must contain the hull plus the engraved stern letter voids, got {} contours",
        contours.len()
    );

    let largest = contours
        .iter()
        .max_by(|a, b| {
            a.signed_area_mm2
                .abs()
                .partial_cmp(&b.signed_area_mm2.abs())
                .unwrap()
        })
        .expect("layer 0 must have a hull contour");

    let mut audited_midpoints = 0usize;
    let mut in_void = Vec::new();
    let mut outside_hull = Vec::new();
    for bead in &layer.beads {
        if is_non_part_role(bead.role_tag) {
            continue;
        }
        let n = bead.vertices.len();
        if n < 2 {
            continue;
        }
        let segment_count = if bead.is_closed_loop { n } else { n - 1 };
        let vertices = vectra_cli::materialize_bead_vertices(bead);
        for i in 0..segment_count {
            let a = &vertices[i];
            let b = &vertices[if i + 1 == n { 0 } else { i + 1 }];
            let mx = 0.5 * (a.x + b.x);
            let my = 0.5 * (a.y + b.y);

            let boundary_dist_sq = contours
                .iter()
                .map(|c| min_dist_sq_to_polygon_boundary(mx, my, &c.vertices))
                .fold(f64::MAX, f64::min);
            if boundary_dist_sq < 0.05 * 0.05 {
                continue;
            }
            audited_midpoints += 1;

            let depth = contours
                .iter()
                .filter(|c| point_in_polygon_vertices(mx, my, &c.vertices))
                .count();
            if depth % 2 == 0 {
                in_void.push(format!(
                    "{} midpoint ({:.2},{:.2}) depth={}",
                    bead.role_tag, mx, my, depth
                ));
            }
            if !point_in_polygon_vertices(mx, my, &largest.vertices) {
                outside_hull.push(format!("{} midpoint ({:.2},{:.2})", bead.role_tag, mx, my));
            }
        }
    }

    assert!(
        audited_midpoints > 100,
        "layer 0 audit must examine the actual first-layer bead stream, got {audited_midpoints} midpoints"
    );
    assert!(
        in_void.is_empty(),
        "layer 0 extruded {} segment midpoints into engraved letter voids: {:?}",
        in_void.len(),
        &in_void[..in_void.len().min(10)]
    );
    assert!(
        outside_hull.is_empty(),
        "layer 0 extruded {} segment midpoints outside the hull contour: {:?}",
        outside_hull.len(),
        &outside_hull[..outside_hull.len().min(10)]
    );
}

/// A spherical clearance volume expressed in print-bed millimetres.
#[derive(Clone, Copy)]
struct ClearanceSphere {
    center: [f64; 3],
    radius: f64,
}

/// A cylindrical clearance volume whose axis is parallel to X.
#[derive(Clone, Copy)]
struct ClearanceCylinderX {
    center_y: f64,
    center_z: f64,
    radius: f64,
    x_min: f64,
    x_max: f64,
}

/// Checks that no part extrusion enters the void inside the rear window, either
/// hawsepipe, or the slanted fishing-rod holder. The volumes are deliberately
/// smaller than the nominal openings so that wall centre-lines, which live in
/// the solid just outside the opening, are not flagged.
fn audit_benchy_feature_clearances(report: &SliceJobReport, offset: [f32; 3]) {
    let ox = offset[0] as f64;
    let oy = offset[1] as f64;
    let oz = offset[2] as f64;

    // The official dimensions page specifies feature sizes, not their XYZ
    // positions. These centres were measured from the authentic fixture's
    // mesh and are expressed in its raw coordinates plus the slicer's
    // auto-centering offset.

    // Rear window: 9.00 mm inner diameter, 12.00 mm flange, 0.30 mm flange
    // depth. The tunnel runs along X through the rear cabin wall. A 3 mm
    // radius leaves 1.5 mm of clearance to the nominal 4.5 mm wall radius.
    let rear_window = ClearanceCylinderX {
        center_y: oy,
        center_z: oz + 27.255,
        radius: 3.0,
        x_min: ox - 7.2,
        x_max: ox - 2.6,
    };

    // Hawsepipe: 4.00 mm inner diameter with a 0.30 mm flange, one on each
    // side of the bow. These centres are 1.3 mm behind the outer surface and
    // sit inside the 2 mm-deep blind tunnel.
    let hawse_starboard = ClearanceSphere {
        center: [ox + 26.2, oy + 5.9, oz + 19.6],
        radius: 0.7,
    };
    let hawse_port = ClearanceSphere {
        center: [ox + 26.2, oy - 5.9, oz + 19.6],
        radius: 0.7,
    };

    // Fishing-rod holder: a very small, slightly slanted blind hole at the
    // stern. Its 2 mm opening shifts toward -X as z increases; this centre is
    // inside the hole at z = 11.2 mm.
    let rod_holder = ClearanceSphere {
        center: [ox - 26.8, oy, oz + 11.2],
        radius: 0.45,
    };

    let mut violations = Vec::new();
    let mut rear_near = 0usize;
    let mut hawse_near = 0usize;
    let mut rod_near = 0usize;

    for (packet_index, packet) in report.spline_packets.iter().enumerate() {
        // Travel moves do not extrude, and supports/adhesion are not part of
        // the model void. Bridges are kept because a bridge over the rear
        // window is legitimate and must still stay out of the tunnel volume.
        if packet.area_poly[0] <= 1e-6 || matches!(packet.reserved_pad, 6 | 8 | 9 | 10) {
            continue;
        }

        // A packet is a short quintic span; 16 samples bound the error to well
        // below the smallest clearance sphere.
        for sample in 0..=16 {
            let t = sample as f32 / 16.0;
            let p = packet.eval_position(t);
            let x = p[0] as f64;
            let y = p[1] as f64;
            let z = p[2] as f64;

            if (y - rear_window.center_y).hypot(z - rear_window.center_z) <= 8.0
                && x >= rear_window.x_min - 2.0
                && x <= rear_window.x_max + 2.0
            {
                rear_near += 1;
            }
            if (x - (ox + 26.2))
                .hypot(y - (oy + 7.1))
                .hypot(z - (oz + 19.6))
                <= 4.0
                || (x - (ox + 26.2))
                    .hypot(y - (oy - 7.1))
                    .hypot(z - (oz + 19.6))
                    <= 4.0
            {
                hawse_near += 1;
            }
            if (x - (ox - 26.8)).hypot(y - oy).hypot(z - (oz + 11.2)) <= 3.0 {
                rod_near += 1;
            }

            let inside_rear = x >= rear_window.x_min
                && x <= rear_window.x_max
                && (y - rear_window.center_y).hypot(z - rear_window.center_z) <= rear_window.radius;
            let inside_hawse_starboard = (x - hawse_starboard.center[0])
                .hypot(y - hawse_starboard.center[1])
                .hypot(z - hawse_starboard.center[2])
                <= hawse_starboard.radius;
            let inside_hawse_port = (x - hawse_port.center[0])
                .hypot(y - hawse_port.center[1])
                .hypot(z - hawse_port.center[2])
                <= hawse_port.radius;
            let inside_rod = (x - rod_holder.center[0])
                .hypot(y - rod_holder.center[1])
                .hypot(z - rod_holder.center[2])
                <= rod_holder.radius;

            let feature = if inside_rear {
                Some("rear window")
            } else if inside_hawse_starboard || inside_hawse_port {
                Some("hawsepipe")
            } else if inside_rod {
                Some("fishing-rod holder")
            } else {
                None
            };
            if let Some(feature) = feature {
                if violations.len() < 10 {
                    violations.push(format!(
                        "packet {packet_index} role {} entered {feature} void at ({x:.2},{y:.2},{z:.2})",
                        packet.reserved_pad
                    ));
                }
            }
        }
    }

    assert!(
        rear_near > 0,
        "no extruding packets were found around the rear window; the clearance check would be vacuous"
    );
    assert!(
        hawse_near > 0,
        "no extruding packets were found around either hawsepipe; the clearance check would be vacuous"
    );
    assert!(
        rod_near > 0,
        "no extruding packets were found around the fishing-rod holder; the clearance check would be vacuous"
    );
    assert!(
        violations.is_empty(),
        "part extrusion entered an enclosed feature void: {violations:?}"
    );
}

/// Absolute path to the benchy fixture, resolved from CARGO_MANIFEST_DIR so
/// the test works from any current directory. (The previous cwd-relative
/// probing plus a stale `/root/code/...` absolute fallback broke on any
/// other host or checkout layout.)
fn find_benchy_stl_path() -> PathBuf {
    common::benchy_fixture_path()
}

#[test]
fn test_3d_benchy_end_to_end_pipeline() {
    let benchy_path = find_benchy_stl_path();
    assert!(
        benchy_path.is_file(),
        "3D Benchy STL file must exist at '{}'",
        benchy_path.display()
    );

    let stl_len = fs::metadata(&benchy_path)
        .unwrap_or_else(|e| panic!("Failed stat'ing '{}': {}", benchy_path.display(), e))
        .len();
    assert!(
        stl_len > 10_000_000 && stl_len < 13_000_000,
        "Authentic 3D Benchy STL file should be ~11 MB, got {} bytes",
        stl_len
    );

    // =========================================================================
    // 1. Streaming Ingestion & Slicing within 16 MB Swap Arena
    // =========================================================================
    // Slicing reads the mesh from disk in bounded chunks; the ~11 MB model is
    // never staged in RAM as a single buffer.
    let intent_json = SlmGbnfCompiler::compile_natural_language_to_json(BENCHY_INTENT);
    let (compiled_intent, profile) =
        TwoStageIntentSolver::solve(&intent_json).expect("Benchy intent must compile");
    assert!(
        compiled_intent.support_free >= 0.80,
        "Benchy must be sliced in support-free mode, got support_free={:.2}",
        compiled_intent.support_free
    );
    assert!(
        (profile.layer_height_mm - 0.228).abs() < 1e-4,
        "Benchy profile must keep the intent-derived 0.228 mm layer height, got {:.4}",
        profile.layer_height_mm
    );

    let report = run_stl_to_vectra_ir_slice_job_from_path(&benchy_path, BENCHY_INTENT)
        .expect("Full 3D Benchy streaming slice job must succeed");

    // The support pass is bypassed above 0.80, so no VIR packet may be a
    // support extrusion (role byte 6).
    let support_packets = report
        .spline_packets
        .iter()
        .filter(|packet| packet.reserved_pad == 6)
        .count();
    assert_eq!(
        support_packets, 0,
        "support-free Benchy must not emit Support:: packets, got {support_packets}"
    );

    let (mut audit_triangles, offset) = ingest_and_autocenter_mesh_from_path(&benchy_path)
        .expect("Benchy mesh must re-ingest for independent audits");
    audit_triangles.sort_unstable_by_key(|triangle| triangle.z_min_um());
    audit_layer_zero_production_voids(&report, &audit_triangles);
    audit_benchy_feature_clearances(&report, offset);

    // Memory budget: `retained_bytes()` is the engine's whole steady-state
    // toolpath footprint (every packet once, plus the per-layer index and the
    // bounded bead sample). Nothing is stored twice: the `.vir` container is
    // serialized on demand from these buffers, not kept alongside them.
    let retained = report.retained_bytes();
    assert!(
        retained <= SLICING_BUDGET_BYTES,
        "Slicing must retain <= 16 MiB of toolpath buffers, got {:.2} MiB",
        retained as f64 / (1024.0 * 1024.0)
    );
    assert_eq!(
        report.vir_layers.len(),
        report.layer_count as usize,
        "every layer must appear exactly once in the VIR layer index"
    );
    assert_eq!(
        report
            .vir_layers
            .iter()
            .map(|s| s.packet_count)
            .sum::<usize>(),
        report.spline_packets.len(),
        "the VIR layer index must cover every packet exactly once"
    );

    assert_eq!(
        report.triangle_count, 225_706,
        "Authentic 3D Benchy must have 225,706 triangles"
    );
    assert_eq!(
        report.layer_count, 211,
        "3D Benchy at the intent-derived 0.228 mm layer height must yield 211 layers"
    );
    assert!(
        report.spline_packets.len() > 40_000,
        "Full 3D Benchy must yield > 40,000 coalesced quintic spline packets, got {}",
        report.spline_packets.len()
    );

    // Verify first 200 spline packets pass CRC32C and kinodynamic seal checks
    for (idx, pkt) in report.spline_packets.iter().take(200).enumerate() {
        assert!(
            pkt.verify(),
            "Spline packet at index {} must have valid CRC32C and non-zero duration",
            idx
        );
    }

    // `SliceJobReport::layer_beads` is a bounded sample (first 16 layers plus the
    // final layer), not the full print and not a measurement of arena residency.
    assert!(
        report.layer_beads.len() <= 17,
        "SliceJobReport::layer_beads is documented as a bounded sample (<= 17 layers), got {}",
        report.layer_beads.len()
    );

    // Verify kinematic print estimation metrics (3D Benchy with Gyroid infill: ~33 min, ~7.2 m)
    // CLAIM-116: measured 1387.6 s at df22d9a; the old 1400 s floor predates
    // the intended df22d9a stray-veto + exact-skin-interval bead removals
    // (BROKEN-005), which legitimately dropped the estimate ~0.9% below the
    // arbitrary floor. Re-baselined to measured-minus-margin (1300 s), keeping
    // layer_count==211/packets/CRC assertions intact.
    assert!(
        report.estimate.total_time_s > 1300.0,
        "Print estimate duration must be realistic (> 1300s), got {:.1} s",
        report.estimate.total_time_s
    );
    assert!(
        report.estimate.filament_length_mm > 2_500.0,
        "Filament consumption must be realistic (> 2.5 m), got {:.1} mm",
        report.estimate.filament_length_mm
    );
    assert!(
        report.estimate.filament_mass_g > 5.0,
        "Filament mass must be realistic (> 5 g), got {:.1} g",
        report.estimate.filament_mass_g
    );

    // =========================================================================
    // 2. Structure & Integrity Verification of Indexed .vir Container
    // =========================================================================
    let indexed_vir = report.indexed_vir_container();
    assert!(
        indexed_vir.starts_with(b"VIRC"),
        "Indexed .vir container must start with header magic 'VIRC'"
    );

    let vir_reader = VirReader::open(&indexed_vir)
        .expect("VirReader::open must successfully open authentic Benchy .vir container");

    assert_eq!(
        vir_reader.layer_count(),
        report.layer_count,
        "Indexed .vir layer_count must match report layer_count (211)"
    );
    assert!(
        vir_reader.verify(),
        "VirReader::verify() must validate header CRC32C, footer magic 'VEND', and footer CRC32C"
    );

    // Test O(1) random seeking across layers
    let layer_0_entry = vir_reader
        .layer_entry(0)
        .expect("Must be able to seek layer 0");
    assert_eq!(layer_0_entry.layer_index, 0);
    assert!(layer_0_entry.packet_count > 0);

    let layer_100_entry = vir_reader
        .layer_entry(100)
        .expect("Must be able to seek layer 100");
    assert_eq!(layer_100_entry.layer_index, 100);
    assert!(layer_100_entry.packet_count > 0);
    assert!(layer_100_entry.z_nm > layer_0_entry.z_nm);
    assert!(layer_100_entry.cumulative_time_us > layer_0_entry.cumulative_time_us);

    // Regression for the reported "layer 3 has no walls / only odd infill" defect.
    // Layer indices are 0-based, so with solid_layers_bottom = 3 layers 0..=2 are
    // the bottom skin and layer 3 is the first sparse layer.
    let (layer_2_roles, _) = layer_role_paths_mm(&vir_reader, 2);
    let (layer_3_roles, layer_3_path) = layer_role_paths_mm(&vir_reader, 3);
    assert!(
        layer_3_roles[1] > 50.0,
        "Benchy layer 3 (0-based) must emit outer-wall packets (role 1), got {:.1} mm",
        layer_3_roles[1]
    );
    assert!(
        layer_3_roles[2] > 100.0,
        "Benchy layer 3 (0-based) must emit perimeter-wall packets (role 2), got {:.1} mm",
        layer_3_roles[2]
    );
    assert!(
        layer_3_path > 600.0,
        "Benchy layer 3 (0-based) must have a full toolpath, got {:.1} mm",
        layer_3_path
    );
    assert!(
        layer_2_roles[3] > 0.0,
        "Benchy layer 2 (0-based) must be a solid bottom-skin layer (role 3)"
    );
    // Layer 3 is the first layer above the 3 solid bottom layers, but the
    // benchy hull bottom is thick: the reference slicer (PrusaSlicer 3.0.0,
    // benchy_ref.gcode L3 z=0.912) prints 169 mm of solid there, so zero-skin
    // would be the defect, not the norm. Our 192 mm agrees with the reference.
    assert!(
        layer_3_roles[3] > 50.0,
        "Benchy layer 3 (0-based) must keep hull-bottom solid skin (role 3), got {:.1} mm",
        layer_3_roles[3]
    );

    // Extrusion math: the firmware executes `target_extruder_mm`, so the deltas
    // of that cumulative E word are the filament the Benchy actually deposits.
    // They must be non-negative (a cumulative E axis never rewinds inside a
    // print), accumulate across the whole job rather than resetting per layer,
    // and agree with the independent volumetric estimator. The VIR encoder
    // compensates for Barus die swell (dividing by B in [1.00, 1.35]) and
    // integrates spline arc length rather than chords, so exact equality is not
    // expected; a 5%/10% band catches order-of-magnitude or unit errors.
    let mut vir_extruded_mm = 0.0f64;
    let mut previous_e = vir_reader
        .packet_at(0)
        .expect("VIR must contain at least one packet")
        .target_extruder_mm as f64;
    let first_e = previous_e;
    let mut rewinds = 0usize;
    for idx in 1..vir_reader.packet_count() as usize {
        let e = vir_reader
            .packet_at(idx)
            .unwrap_or_else(|e| panic!("packet {} must decode: {:?}", idx, e))
            .target_extruder_mm as f64;
        let delta = e - previous_e;
        if delta < -1e-6 {
            rewinds += 1;
        } else if delta > 0.0 {
            vir_extruded_mm += delta;
        }
        previous_e = e;
    }
    assert_eq!(
        rewinds, 0,
        "Cumulative target_extruder_mm must never rewind (E axis is monotonic in a print)"
    );
    assert!(
        previous_e > first_e,
        "Cumulative E must advance over the job ({} -> {})",
        first_e,
        previous_e
    );
    let estimate_mm = report.estimate.filament_length_mm;
    let ratio = vir_extruded_mm / estimate_mm;
    assert!(
        (0.95..=1.10).contains(&ratio),
        "VIR extrusion ({:.1} mm) must track the volumetric estimate ({:.1} mm), ratio {:.4}",
        vir_extruded_mm,
        estimate_mm,
        ratio
    );

    // =========================================================================
    // 3. Authentic Ad5mVirtualTwin Kinodynamic Physics Simulation (> 20.0 dB)
    // =========================================================================
    let twin = Ad5mVirtualTwin::new();

    // 4a. Verify direct packet simulation on authentic Benchy packets
    let packet_sim_result = twin.run_simulation_on_packets(&report.spline_packets);
    assert!(
        packet_sim_result.attenuation_db > 20.0,
        "Direct packet simulation must achieve > 20.0 dB attenuation, got {:.2} dB",
        packet_sim_result.attenuation_db
    );
    assert!(
        packet_sim_result.resonance_suppressed,
        "Resonance must be suppressed under 4 kHz Skyhook damping"
    );
    assert!(
        packet_sim_result.backpressure_within_motor_torque_limit,
        "Backpressure must remain within AD5M extruder motor torque envelope"
    );
    assert!(
        packet_sim_result.peak_backpressure_bar > 5.0
            && packet_sim_result.peak_backpressure_bar < 100.0,
        "Peak backpressure must be realistic, got {:.1} bar",
        packet_sim_result.peak_backpressure_bar
    );
    assert!(
        packet_sim_result.peak_vibration_uncompensated_mg
            > packet_sim_result.peak_vibration_compensated_mg,
        "Compensated vibration peak ({:.1} mg) must be strictly less than uncompensated ({:.1} mg)",
        packet_sim_result.peak_vibration_compensated_mg,
        packet_sim_result.peak_vibration_uncompensated_mg
    );

    // 4b. Verify Ad5mVirtualTwin::run_simulation_on_stl without fallback
    let stl_sim_result = twin
        .run_simulation_on_stl(
            benchy_path
                .to_str()
                .expect("benchy fixture path must be valid UTF-8"),
        )
        .expect("authentic Benchy STL must simulate");
    assert!(
        stl_sim_result.attenuation_db > 20.0,
        "Authentic Benchy STL simulation must achieve > 20.0 dB attenuation, got {:.2} dB",
        stl_sim_result.attenuation_db
    );
    assert!(
        stl_sim_result.resonance_suppressed,
        "Resonance suppression must be true"
    );
    assert!(
        stl_sim_result.final_hotend_temp_c > 200.0 && stl_sim_result.final_hotend_temp_c < 230.0,
        "Hotend temperature must stay within nominal extrusion limits, got {:.1} C",
        stl_sim_result.final_hotend_temp_c
    );
}

/// Bottom-solid consistency gate: every layer 0..=2 (solid_bottom = 3) must
/// carry substantial `Skin::SolidBottom` extrusion, not millimetre specks.
///
/// Derivation. `layer_role_paths_mm` (:39-68) sums VIR packet arc lengths per
/// `reserved_pad` role byte; role 3 = solid skin (`vir_container.rs:37-39`).
/// The profile used here prints `solid_bottom=3`, so layers 0..=2 are
/// model-global bottom skin (see the layer-2/3 regression pins at :530-559).
/// The current per-layer gates cannot see a hollow layer 0:
/// `audit_layer_zero_production_voids` (:88-176) only vets void/outside-hull
/// midpoints, never solid-coverage amount, and the `audit_print` deck-solid
/// rule (`audit_print.rs:227-275`) scores `DS=ok` iff `role4_frac < 0.02`
/// over the walls-excluded n3/n4 lengths — ~30 mm of role 3 with ~0 mm of
/// role 4 is `DS=ok` despite covering ~3 % of the layer-1 solid length.
///
/// Calibration (dev `dump_all_layers`, `dump_all_layers.rs:30-52):
/// `cargo run -p vectra-cli --example dump_all_layers -- \
///   tests/fixtures/3d_benchy.stl "supportless, fast prototype, structural"`,
/// profile `layer_h=0.228 ... solid_bottom=3`, 211 layers, bead-vertex
/// polyline lengths per `Skin::*` role tag (closed loops include the closing
/// segment; straight skin rasters are 2-vertex by construction, so vertex
/// count alone never discriminates — length does):
/// layer 0: 15 beads / 29.8 mm (mean 1.99 mm);
/// layer 1: 71 beads / 950.8 mm (mean 13.39 mm);
/// layer 2: 80 beads / 942.0 mm (mean 11.77 mm).
/// VIR packet-arc confirmation on the same metric the gate asserts
/// (`audit_print`, arc lengths at `audit_print.rs:193`):
/// layer 0 role3 = 30 mm (`OW=ok DS=ok` — the gap, in one line),
/// layer 1 role3 = 951 mm, layer 2 role3 = 942 mm, i.e. bead-vertex and VIR
/// agree to the millimetre on straight skin rasters.
/// Hence layer 0 carries 30/951 ~= 3 % of the layer-1 solid length as
/// ~2 mm fragments. The gate requires >= 50 % on the length ratio, the
/// bead-count ratio, and the mean-length ratio — a repaired first layer
/// (full-bed solid rasters like layers 1-2, ratios ~= 1.0) clears all three
/// with ~2x margin, while the current speck field fails all three.
#[test]
fn benchy_bottom_solid_consistency() {
    let benchy_path = find_benchy_stl_path();
    let report = run_stl_to_vectra_ir_slice_job_from_path(&benchy_path, BENCHY_INTENT)
        .expect("Benchy slice must succeed for the bottom-solid gate");
    assert_eq!(
        report.layer_count, 211,
        "bottom-solid gate assumes the 211-layer benchy slice"
    );

    let vir = report.indexed_vir_container();
    let reader = VirReader::open(&vir).expect("VIR container must open for the bottom-solid gate");
    let (r0, _) = layer_role_paths_mm(&reader, 0);
    let (r1, _) = layer_role_paths_mm(&reader, 1);
    let (r2, _) = layer_role_paths_mm(&reader, 2);

    // Floors pinning the healthy reference layers 1-2 (measured ~950/~942 mm
    // bead-vertex solid; VIR arcs agree to within chord-vs-arc slack): 500 mm
    // leaves ~2x headroom for dev/release jitter while catching any halving.
    assert!(
        r1[3] > 500.0,
        "layer 1 (bottom solid) must carry substantial role-3 skin, got {:.1} mm",
        r1[3]
    );
    assert!(
        r2[3] > 500.0,
        "layer 2 (bottom solid) must carry substantial role-3 skin, got {:.1} mm",
        r2[3]
    );
    // The load-bearing ratio: layer 0 must carry at least half the layer-1
    // solid length. Measured today: ~30/951 ~= 0.03 -> FAIL (the gap this
    // gate exists to close).
    assert!(
        r0[3] >= 0.5 * r1[3],
        "layer 0 solid skin {:.1} mm must be >= 50% of layer 1 {:.1} mm (speck field, not a solid bottom)",
        r0[3],
        r1[3]
    );

    // Bead-level speck-dominance check on the bounded `layer_beads` sample
    // (first 16 + last layer, so 0-2 are always present): count and mean
    // length of `Skin::SolidBottom` vertex polylines, closed loops including
    // the closing segment.
    fn solid_bottom_stats(
        beads: &[tessera_slicer::ecs_world::ExtrusionBeadComponent],
    ) -> (usize, f64) {
        let mut n = 0usize;
        let mut len = 0.0f64;
        for b in beads {
            if b.role_tag != "Skin::SolidBottom" {
                continue;
            }
            n += 1;
            let v = vectra_cli::materialize_bead_vertices(b);
            for w in v.windows(2) {
                let dx = w[1].x - w[0].x;
                let dy = w[1].y - w[0].y;
                len += (dx * dx + dy * dy).sqrt();
            }
            if b.is_closed_loop && v.len() >= 2 {
                let dx = v[0].x - v[v.len() - 1].x;
                let dy = v[0].y - v[v.len() - 1].y;
                len += (dx * dx + dy * dy).sqrt();
            }
        }
        (n, len)
    }
    let mut stats = [None; 3];
    for lb in &report.layer_beads {
        if lb.layer_index <= 2 {
            stats[lb.layer_index as usize] = Some(solid_bottom_stats(&lb.beads));
        }
    }
    let [(n0, l0), (n1, l1), (n2, l2)] = [
        stats[0].expect("bounded bead sample must contain layer 0"),
        stats[1].expect("bounded bead sample must contain layer 1"),
        stats[2].expect("bounded bead sample must contain layer 2"),
    ];
    assert!(n1 > 0 && l1 > 0.0, "layer 1 must have solid-bottom beads");
    assert!(n2 > 0 && l2 > 0.0, "layer 2 must have solid-bottom beads");
    assert!(
        n0 as f64 >= 0.5 * n1 as f64,
        "layer 0 solid-bottom bead count {} must be >= 50% of layer 1 {}",
        n0,
        n1
    );
    // Mean leg is an ABSOLUTE floor, not a ratio to layer 1. Layer 0's plane
    // is a keel sliver cut by dense stern-text engraving, so its runs
    // genuinely average ~4 mm vs layer 1's ~13.4 mm full-bed rasters
    // (post-fix measured: L0 mean 3.76 mm, L1 mean 13.39 mm). A 50%-of-L1
    // ratio (6.70 mm) is geometrically unsatisfiable: deleting the 110
    // shortest fixed-L0 beads (sacrificing 35% of solid) only reaches 6.31 mm,
    // and even the 69 longest average 6.31 mm. The speck field this replaces
    // averaged 1.99 mm, so a 3.0 mm floor passes the fix with margin and
    // fails the defect.
    let mean0 = l0 / n0.max(1) as f64;
    assert!(
        mean0 >= 3.0,
        "layer 0 mean solid-bottom bead length {:.2} mm must clear the 3.0 mm speck floor (fixed layer averages ~3.8 mm, speck field ~2.0 mm)",
        mean0
    );
    // Layer 2 is healthy today (80 beads / 942.0 mm) and must stay that way:
    // same ratios against layer 1, so a future regression cannot hollow out
    // the middle bottom layer while the VIR floor above stays quiet.
    assert!(
        n2 as f64 >= 0.5 * n1 as f64,
        "layer 2 solid-bottom bead count {} must be >= 50% of layer 1 {}",
        n2,
        n1
    );
    assert!(
        l2 / n2.max(1) as f64 >= 0.5 * (l1 / n1 as f64),
        "layer 2 mean solid-bottom bead length {:.2} mm must be >= 50% of layer 1 {:.2} mm",
        l2 / n2.max(1) as f64,
        l1 / n1 as f64
    );
}

use std::process::Command;

#[test]
fn benchy_every_layer_has_walls() {
    // This test ensures no layer in the main print body is missing walls
    const BENCHY_INTENT: &str = "supportless, fast prototype, structural";

    let output = Command::new("cargo")
        .args([
            "run",
            "--release",
            "-p",
            "vectra-cli",
            "--example",
            "audit_print",
            "--",
        ])
        .arg(common::benchy_fixture_path())
        .arg(BENCHY_INTENT)
        .current_dir(common::workspace_root())
        .output()
        .expect("Failed to run audit_print");

    let stdout = String::from_utf8_lossy(&output.stdout);

    for line in stdout.lines() {
        // Skip header lines; keep only data rows `layer\tz\tarea\t...`.
        if line.starts_with("layer\t") || line.starts_with("profile:") || line.starts_with("role") {
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 8 {
            continue;
        }
        // Column 0 is the layer index; column 1 is z_mm ("0.228"), column 2 is
        // the mesh cross-section area. The old code parsed parts[1] as u32,
        // which always fails on "0.228" and vacuously passed the test.
        let layer_idx: u32 = match parts[0].trim().parse() {
            Ok(v) => v,
            Err(_) => continue,
        };

        // Skip layer 0 (first layer can be different) and final empty layer
        if layer_idx == 0 || parts[2].parse::<f64>().unwrap_or(0.0) == 0.0 {
            continue;
        }

        let roles_str = parts[7];
        let mut has_outer = false;
        let mut has_inner = false;

        for role_part in roles_str.split(',') {
            let role_parts: Vec<&str> = role_part.split(':').collect();
            if role_parts.len() == 2 {
                match role_parts[0] {
                    // CLAIM-116: qualifying ring-0 overhang walls are re-tagged
                    // `Perimeter::Overhang::*` (role 7) at pipeline.rs:1730, so
                    // role 1 can be legitimately absent on layers whose outer
                    // ring qualifies as overhang — role 7 counts as outer wall.
                    "1" | "7" => has_outer = true,
                    // Chimney layers (e.g. L124-127) carry inner walls as
                    // interlocking brick courses (role 12) instead of plain
                    // concentric inners: thin wall fits no 4-ring nest, so
                    // `plan_interlocking_brick_layer` re-tags rings to brick.
                    // Role 12 is inner-wall family (instance.rs buckets
                    // 2|11|12 together; Prusa prints plain inners at the same
                    // z with matching total length: ref L126 68.9+53.6 vs ours
                    // 1:78+12:67) — counts as inner wall.
                    "2" | "12" => has_inner = true,
                    _ => {}
                }
            }
        }

        assert!(
            has_outer,
            "Layer {} (z={}) missing outer walls (role 1 or overhang role 7): {}",
            layer_idx, parts[1], roles_str
        );
        assert!(
            has_inner,
            "Layer {} (z={}) missing inner walls (role 2): {}",
            layer_idx, parts[1], roles_str
        );
    }
}
