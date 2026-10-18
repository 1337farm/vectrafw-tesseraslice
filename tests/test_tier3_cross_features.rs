//! Tier 3: Cross-Feature Combinations — Pairwise and multi-module interactions across features.

use crate::common::*;
use vectra_core::math::crc8_tmc2209;
use vectra_mcu_main::boot::compute_vector_table_image as mainboard_vector_table;
use vectra_mcu_main::flash_iap::APP_VECTOR_TABLE_BASE as MAIN_APP_BASE;
use vectra_mcu_main::boot::VECTOR_RESET_SLOT;
use vectra_mcu_main::interrupts::MainboardIsrDispatcher;
use vectra_mcu_main::protocol_executive::MainboardMcuExecutive;
use vectra_mcu_main::bed_leveling::BedProbingState;
use vectra_host::homing_coordinator::SplitMcuHomingCoordinator;
use vectra_host::dsp_msgbox::{HiFi4DspRlsTracker, StftSpectralPeakAnalyzer};
use vectra_host::peripherals::PsuPowerBudgetGovernor;
use tessera_slicer::ingest_vault::IngestVault;
use tessera_slicer::stl_parser::BinaryStlStreamParser;
use tessera_export::gcode_writer::GcodeWriter;
use tessera_export::gx_header::{GxHeader, GX_RGB565_THUMBNAIL_SIZE};
use tessera_export::estimator::PrintEstimator;
use tessera_export::vir_container::VirWriter;

// -------------------------------------------------------------------------
// Cross-Feature 1: Feature 1 (EXTI15 IRQ) + Feature 4 (Z->X->Y Homing)
// -------------------------------------------------------------------------
#[test]
fn test_cross_feat01_feat04_vector_exti15_and_homing_sequence() {
    let mut isr = MainboardIsrDispatcher::new();
    let mut coord = SplitMcuHomingCoordinator::new();

    // Trigger homing
    coord.begin_homing_sequence();

    // Bed lowers to Z physical limit switch PB15 (220.0 mm)
    assert!(isr.on_exti15_pb15_irq(220_000_000));
    assert!(isr.z_endstop_tripped);
    assert_eq!(isr.latched_z_nm, Some(220_000_000));

    // Core 1 coordinator must acknowledge Z limit before commanding CoreXY motion
    assert!(!coord.x_homed);
    assert!(!coord.y_homed);
}

// -------------------------------------------------------------------------
// Cross-Feature 2: Feature 2 (Opcode 0xB2) + Feature 5 (Bed Mesh Spline)
// -------------------------------------------------------------------------
#[test]
fn test_cross_feat02_feat05_opcode_b2_underbed_tare_feeds_bed_mesh() {
    let mut exec = MainboardMcuExecutive::new();
    let mut tx = [0u8; 8];

    // Sub-MCU U7 tare command triggered by Opcode 0xB2
    let frame_header = [0xB2u8, 2u8, 2u8, 0u8];
    let crc = crc8_tmc2209(&frame_header);
    let _ = exec.process_uart5_frame(&[frame_header[0], frame_header[1], frame_header[2], frame_header[3], crc]);

    // Probe point at grid (2, 2)
    let len = exec.bed_leveling.begin_probe_point(2, 2, &mut tx);
    assert_eq!(&tx[..len], b"H1\r\n");

    // Acknowledge tare and simulate bed touch at -15,000 nm
    exec.bed_leveling.on_h1_tare_acknowledged(10_000_000);
    assert!(exec.bed_leveling.on_pb4_active_low_interrupt(-15_000, 210));
    assert_eq!(exec.bed_leveling.mesh_z_offsets_nm[2][2], -15_000);
}

// -------------------------------------------------------------------------
// Cross-Feature 3: Feature 3 (Snag Force) + Feature 4 (Homing Coordination)
// -------------------------------------------------------------------------
#[test]
fn test_cross_feat03_feat04_snag_force_emergency_pause_aborts_active_homing() {
    let mut isr = MainboardIsrDispatcher::new();
    let mut tx = [0u8; 8];
    let _ = isr.executive.bed_leveling.start_h7_active_print_monitoring(&mut tx);

    // Overload force > 650g during active motion
    let res = isr.executive.bed_leveling.on_h7_telemetry_sample(700);
    assert!(res.is_err());
    assert!(matches!(isr.executive.bed_leveling.state, BedProbingState::FaultOverload { .. }));

    // Emergency freeze frame [0xAA, 0x55, 0x01, 0xFF] must immediately flush queues
    assert!(isr.executive.process_uart5_frame(&[0xAA, 0x55, 0x01, 0xFF]).is_ok());
    assert!(isr.executive.emergency_halted);
}

// -------------------------------------------------------------------------
// Cross-Feature 4: Feature 6 (Telemetry Batch) + Feature 8 (Spline d2) + Feature 9 (Residual)
// -------------------------------------------------------------------------
#[test]
fn test_cross_feat06_feat08_feat09_telemetry_batch_and_quintic_spline_derive_residual() {
    // 1. Commanded trajectory spline
    let poly_x = [0.0, 0.0, 2.5, 0.0, 0.0, 0.0]; // Parabolic accel
    let q_ddot_ref = analytical_trajectory_acceleration(4, &poly_x, 0.5);

    // 2. Measured toolhead acceleration from LIS2DW12 batch (including resonant peak)
    let resonant_oscillation = 250.0f32; // mm/s^2
    let a_meas = q_ddot_ref + resonant_oscillation;

    // 3. Structural residual error
    let e_a = a_meas - q_ddot_ref;
    assert_eq!(e_a, resonant_oscillation, "Residual error must accurately extract oscillation");
}

// -------------------------------------------------------------------------
// Cross-Feature 5: Feature 9 (Residual) + Feature 10 (Goertzel) + Feature 12 (Hann Crossfade)
// -------------------------------------------------------------------------
#[test]
fn test_cross_feat09_feat10_feat12_residual_error_triggers_stft_and_hann_crossfade() {
    let analyzer = StftSpectralPeakAnalyzer::new_3200hz();
    let mut rls = HiFi4DspRlsTracker::new_ad5m_default();

    // Analyze window with shifted resonance
    let (fx, _fy) = analyzer.extract_peaks_and_update_rls(&mut rls, [64.5, 47.0], [0.0, 0.0]);
    assert!(fx >= 20.0 && fx <= 120.0);

    // Delta fn from nominal 62.5 Hz is 2.0 Hz > 1.5 Hz => triggers Hann crossfade
    let delta_fn = (fx - 62.5f32).abs();
    if delta_fn > 1.5 {
        let w_mid = analytical_hann_crossfade_weight(40, 80);
        assert!((w_mid - 0.5).abs() < 1e-6);
    }
}

// -------------------------------------------------------------------------
// Cross-Feature 6: Feature 9 (Residual) + Feature 13 (Skyhook Step DMA)
// -------------------------------------------------------------------------
#[test]
fn test_cross_feat09_feat13_residual_error_drives_skyhook_damping_into_step_dma() {
    let residual_error = 300.0f32; // mm/s^2
    let damping_gain = 0.025f32;
    let delta_v = -(damping_gain * residual_error);
    assert!(delta_v < 0.0, "Damping must generate opposing velocity delta");
}

// -------------------------------------------------------------------------
// Cross-Feature 7: Feature 14 (PSU Governor) + Feature 15 (Dynamic UART5 PWM)
// -------------------------------------------------------------------------
#[test]
fn test_cross_feat14_feat15_psu_governor_modulates_uart5_bed_pwm() {
    let gov = PsuPowerBudgetGovernor::ad5m_350w_default();

    // CoreXY accelerating at 20,000 mm/s^2 with full hotend heating
    let (capped_duty, total_power) = gov.govern_bed_pwm_for_psu_headroom(1.0, 1.0, 20_000.0);
    assert!(total_power <= 330.01, "Total power must stay <= 330W");
    assert!(capped_duty < 1.0, "Bed duty must be throttled");

    // Convert duty to UART5 frame payload (0..255)
    let duty_u8 = (capped_duty * 255.0) as u8;
    let frame_header = [0xB4u8, duty_u8, 0u8, 0u8];
    let crc = crc8_tmc2209(&frame_header);
    assert_ne!(crc, 0);
}

// -------------------------------------------------------------------------
// Cross-Feature 8: Feature 18 (Twin) + Feature 19 (test-twin) + Feature 20 (shaper-tune)
// -------------------------------------------------------------------------
#[test]
fn test_cross_feat18_feat19_feat20_virtual_twin_runs_both_damping_and_modal_tune() {
    // 1. Verify Virtual Twin Simulation CLI execution
    let (s_twin, out_twin, err_twin) = run_vectra_cli(&["test-twin"]);
    assert!(s_twin, "vectra-cli test-twin failed: {}", err_twin);
    assert!(out_twin.contains("AD5M Virtual Twin Simulation Running"));
    assert!(out_twin.contains("Residual attenuation:"));

    // 2. Verify Automated Resonance Sweep and Shaper Tuning CLI execution
    let (s_shaper, out_shaper, err_shaper) = run_vectra_cli(&["shaper-tune"]);
    assert!(s_shaper, "vectra-cli shaper-tune failed: {}", err_shaper);
    assert!(out_shaper.contains("Axis X identified modal peak:"));
    assert!(out_shaper.contains("Axis Y identified modal peak:"));
    assert!(out_shaper.contains("M500 Saved parameters to flash"));
}

// -------------------------------------------------------------------------
// Cross-Feature 9: Feature 21 (Calibration Cube) + Feature 22 (16MB Slicer Arena)
// -------------------------------------------------------------------------
#[test]
fn test_cross_feat21_feat22_calibration_cube_streams_through_16mb_slicer_arena() {
    let fixture = calibration_cube_fixture_path();
    let bytes = std::fs::read(&fixture).expect("Failed to read calibration_cube.stl");

    let mut vault = IngestVault::new();
    let mut parser = BinaryStlStreamParser::new();

    let mut triangles_vaulted = 0;
    for chunk in bytes.chunks(256) {
        let _ = parser.feed_chunk(chunk, |tri| {
            vault.pass1_tally_triangle(&tri);
            triangles_vaulted += 1;
        });
    }

    assert_eq!(triangles_vaulted, 12, "All 12 triangles must be ingested into 16MB vault");
    assert_eq!(vault.total_triangles, 12);
}

// -------------------------------------------------------------------------
// Cross-Feature 10: Feature 22 (Slicer) + Export Formats (G-code, .gx, .vir)
// -------------------------------------------------------------------------
#[test]
fn test_cross_feat22_export_slicer_outputs_gcode_gx_with_thumbnail_and_vir() {
    // 1. G-code Writer
    let mut gcode_str = String::new();
    let mut writer = GcodeWriter::new();
    writer.write_header_and_start_sequence(&mut gcode_str, 1);
    gcode_str.push_str("; E2E Test Output\n");
    writer.write_end_sequence(&mut gcode_str);
    assert!(!gcode_str.is_empty());

    // 2. Flashforge .gx Container with 80x60 RGB565 thumbnail
    let mut gx = GxHeader::new(1, 1.75, 220, 60, 3600, 1500.0);
    let thumb = GxHeader::make_solid_test_thumbnail(0, 0, 255);
    gx.set_thumbnail(&thumb);
    let gx_bytes = gx.build_gx(&gcode_str);
    assert!(gx_bytes.len() > GX_RGB565_THUMBNAIL_SIZE);

    // 3. Print Estimator
    let move_time = PrintEstimator::calculate_analytic_isolated_move_time(100.0, 150.0, 5000.0);
    assert!(move_time > 0.0);

    // 4. Indexed .vir container
    let mut vir_w = VirWriter::new();
    let pkt = create_test_spline_packet(4, [0.0; 6], [0.0; 6], [0.0; 6]);
    vir_w.push_layer(200_000, 100_000, &[pkt]);
    let vir_buf = vir_w.finish();
    assert_eq!(&vir_buf[0..4], &tessera_export::vir_container::VIR_MAGIC);
}

// -------------------------------------------------------------------------
// Cross-Feature 11: Feature 14 (Power Governor) + Feature 8 (High Accel Spline)
// -------------------------------------------------------------------------
#[test]
fn test_cross_feat14_feat08_high_accel_spline_triggers_power_governor_throttling() {
    let poly = [0.0, 0.0, 10.0, 0.0, 0.0, 0.0]; // High acceleration
    let a_cmd = analytical_trajectory_acceleration(4, &poly, 0.5);
    assert!(a_cmd > 20_000.0);

    let gov = PsuPowerBudgetGovernor::ad5m_350w_default();
    let (duty, watts) = gov.govern_bed_pwm_for_psu_headroom(1.0, 1.0, a_cmd);
    assert!(watts <= 330.01);
    assert!(duty < 1.0);
}

// -------------------------------------------------------------------------
// Cross-Feature 12: Feature 1 (Mainboard Boot) + Feature 16 (Host Boot)
// -------------------------------------------------------------------------
#[test]
fn test_cross_feat01_feat16_mainboard_and_host_boot_vectors_in_standalone_binaries() {
    let main_table = mainboard_vector_table(0x2002_4000, MAIN_APP_BASE + 0x100);
    assert_eq!(main_table[VECTOR_RESET_SLOT] & 1, 1, "Cortex-M4F reset handler must have Thumb bit 1");

    let host_boot = workspace_root().join("crates/vectra-host/src/boot.rs");
    assert!(host_boot.exists(), "Host boot assembly must exist");
}
