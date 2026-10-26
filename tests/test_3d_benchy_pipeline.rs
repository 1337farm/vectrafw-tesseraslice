//! Dedicated End-to-End Integration Test for 3D Benchy Slicing, Export & Virtual Twin Pipeline
//!
//! Validates:
//! 1. Full streaming ingestion and slicing of `tests/fixtures/3d_benchy.stl` (~11 MB, 225,706 triangles)
//!    within the 16 MB static swap arena carve-out.
//! 2. Binary structure verification of Flashforge `.gx` container (magic 0x58473031, 80x60 RGB565 thumbnail,
//!    valid offsets, layer comments).
//! 3. Structure and integrity verification of indexed `.vir` container (VIRC header, VEND footer, CRC-32C,
//!    per-layer lookup and seeking).
//! 4. Authentic Ad5mVirtualTwin kinodynamic simulation on the 3D Benchy trajectory without fallback,
//!    asserting > 20.0 dB resonant vibration attenuation under 4 kHz Skyhook active damping.

use std::fs;
use std::path::Path;

use tessera_export::{GxHeader, VirReader};
use vectra_cli::virtual_twin::Ad5mVirtualTwin;
use vectra_cli::run_stl_to_vectra_ir_slice_job;
use vectra_core::vectra_ir::VECTRA_IR_MAGIC;

fn find_benchy_stl_path() -> &'static str {
    if Path::new("tests/fixtures/3d_benchy.stl").exists() {
        "tests/fixtures/3d_benchy.stl"
    } else if Path::new("fixtures/3d_benchy.stl").exists() {
        "fixtures/3d_benchy.stl"
    } else if Path::new("/root/code/tests/fixtures/3d_benchy.stl").exists() {
        "/root/code/tests/fixtures/3d_benchy.stl"
    } else if Path::new("../tests/fixtures/3d_benchy.stl").exists() {
        "../tests/fixtures/3d_benchy.stl"
    } else if Path::new("../../tests/fixtures/3d_benchy.stl").exists() {
        "../../tests/fixtures/3d_benchy.stl"
    } else {
        "tests/fixtures/3d_benchy.stl"
    }
}

#[test]
fn test_3d_benchy_end_to_end_pipeline() {
    let benchy_path = find_benchy_stl_path();
    assert!(
        Path::new(benchy_path).exists(),
        "3D Benchy STL file must exist at '{}'",
        benchy_path
    );

    let stl_bytes = fs::read(benchy_path)
        .unwrap_or_else(|e| panic!("Failed reading '{}': {}", benchy_path, e));
    assert!(
        stl_bytes.len() > 10_000_000 && stl_bytes.len() < 13_000_000,
        "Authentic 3D Benchy STL file should be ~11 MB, got {} bytes",
        stl_bytes.len()
    );

    // =========================================================================
    // 1. Streaming Ingestion & Slicing within 16 MB Swap Arena
    // =========================================================================
    let intent = "fast prototype, structural";
    let report = run_stl_to_vectra_ir_slice_job(&stl_bytes, intent)
        .expect("Full 3D Benchy streaming slice job must succeed");

    assert_eq!(
        report.triangle_count, 225_706,
        "Authentic 3D Benchy must have 225,706 triangles"
    );
    assert_eq!(
        report.layer_count, 211,
        "3D Benchy at 0.20 mm nominal layer height must yield 211 layers"
    );
    assert!(
        report.spline_packets.len() > 80_000,
        "Full 3D Benchy must yield > 80,000 coalesced quintic spline packets, got {}",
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

    // Verify memory carve-out adherence: sliding window retains <= 17 layers of beads in memory (16 rolling window + final summary layer)
    assert!(
        report.layer_beads.len() <= 17,
        "Sliding ECS window must retain <= 17 layers of beads to enforce the 16 MB swap arena ceiling, got {}",
        report.layer_beads.len()
    );

    // Verify kinematic print estimation metrics (3D Benchy with Gyroid infill: ~33 min, ~7.2 m)
    assert!(
        report.estimate.total_time_s > 1500.0,
        "Print estimate duration must be realistic (> 1500 s), got {:.1} s",
        report.estimate.total_time_s
    );
    assert!(
        report.estimate.filament_length_mm > 6_000.0,
        "Filament consumption must be realistic (> 6 m), got {:.1} mm",
        report.estimate.filament_length_mm
    );
    assert!(
        report.estimate.filament_mass_g > 15.0,
        "Filament mass must be realistic (> 15 g), got {:.1} g",
        report.estimate.filament_mass_g
    );

    // =========================================================================
    // 2. Binary Structure Verification of Flashforge .gx Container
    // =========================================================================
    assert!(
        report.gx_bundle.starts_with(b"xgcode 1.0"),
        "Flashforge .gx container must start with ASCII signature 'xgcode 1.0'"
    );

    // Locate binary table marker 0x58473031 ('10GX' in little-endian)
    let marker_bytes = 0x58473031u32.to_le_bytes();
    let marker_found = report
        .gx_bundle
        .windows(4)
        .any(|window| window == marker_bytes);
    assert!(
        marker_found,
        "Flashforge .gx container must contain binary table marker 0x58473031"
    );

    // Parse .gx container via GxHeader parser
    let (parsed_header, parsed_gcode) = GxHeader::parse(&report.gx_bundle)
        .expect("GxHeader::parse must successfully parse authentic Benchy .gx container");

    assert_eq!(
        parsed_header.total_layers, report.layer_count,
        "Parsed .gx total_layers must match slice report"
    );
    assert_eq!(
        parsed_header.thumbnail_rgb565.len(),
        80 * 60 * 2,
        "Parsed .gx thumbnail must be 80x60 RGB565 (9600 bytes)"
    );
    assert!(
        parsed_header.bmp_offset > 0,
        "bmp_offset must be non-zero"
    );
    assert!(
        parsed_header.gcode_offset >= parsed_header.bmp_offset + 9600,
        "gcode_offset ({}) must be >= bmp_offset + 9600 ({})",
        parsed_header.gcode_offset,
        parsed_header.bmp_offset + 9600
    );
    assert!(
        !parsed_gcode.is_empty(),
        "Parsed G-code payload must not be empty"
    );
    assert!(
        parsed_gcode.contains(";LAYER:0"),
        "G-code must contain initial layer comment ;LAYER:0"
    );
    assert!(
        parsed_gcode.contains(";LAYER:210"),
        "G-code must contain final layer comment ;LAYER:210"
    );
    assert!(
        parsed_gcode.contains("M104 S") || parsed_gcode.contains("M109 S"),
        "G-code must contain hotend temperature commands"
    );

    // =========================================================================
    // 3. Structure & Integrity Verification of Indexed .vir Container
    // =========================================================================
    assert!(
        report.indexed_vir_container.starts_with(b"VIRC"),
        "Indexed .vir container must start with header magic 'VIRC'"
    );

    let vir_reader = VirReader::open(&report.indexed_vir_container)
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

    // Check raw binary VIR stream magic
    assert!(
        report.binary_vir_stream.starts_with(&VECTRA_IR_MAGIC),
        "Binary VIR stream must start with VECTRA_IR_MAGIC"
    );

    // =========================================================================
    // 4. Authentic Ad5mVirtualTwin Kinodynamic Physics Simulation (> 20.0 dB)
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
        packet_sim_result.peak_backpressure_bar > 5.0 && packet_sim_result.peak_backpressure_bar < 100.0,
        "Peak backpressure must be realistic, got {:.1} bar",
        packet_sim_result.peak_backpressure_bar
    );
    assert!(
        packet_sim_result.peak_vibration_uncompensated_mg > packet_sim_result.peak_vibration_compensated_mg,
        "Compensated vibration peak ({:.1} mg) must be strictly less than uncompensated ({:.1} mg)",
        packet_sim_result.peak_vibration_compensated_mg,
        packet_sim_result.peak_vibration_uncompensated_mg
    );

    // 4b. Verify Ad5mVirtualTwin::run_simulation_on_stl without fallback
    let stl_sim_result = twin.run_simulation_on_stl(benchy_path);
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
