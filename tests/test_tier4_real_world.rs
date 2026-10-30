//! Tier 4: Real-World Application Scenarios — Realistic end-to-end workflows.
//! Covers full print workflows, slicing through export, HIL simulation, and calibration.

use crate::common::*;
use tessera_export::estimator::PrintEstimator;
use tessera_export::vir_container::{VirReader, VirWriter, VIR_MAGIC};
use tessera_slicer::ecs_world::StaticSlabArenaTracker;
use tessera_slicer::ingest_vault::{IngestVault, UsbIngestionStatus};
use tessera_slicer::stl_parser::BinaryStlStreamParser;
use vectra_core::hardware_map::t113_s3::TESSERA_ECS_ARENA_SIZE;
use vectra_core::vectra_ir::*;
use vectra_host::homing_coordinator::{SplitMcuHomingCoordinator, MAINBOARD_EMERGENCY_HALT_HEADER};
use vectra_host::peripherals::PsuPowerBudgetGovernor;
use vectra_mcu_main::bed_leveling::UnderBedStrainLevelingController;
use vectra_mcu_main::interrupts::MainboardIsrDispatcher;

// =========================================================================
// SCENARIO 1: End-to-End Slicing, Ingest Vault, and Native .vir Export Workflow
// =========================================================================
#[test]
fn test_scenario_1_end_to_end_slicing_and_vir_export_workflow() {
    let fixture = calibration_cube_fixture_path();
    let stl_bytes = std::fs::read(&fixture).expect("Failed to read calibration_cube.stl");

    // 1. Out-of-Core Pass 1 Ingestion
    let mut parser = BinaryStlStreamParser::new();
    let mut vault = IngestVault::new();
    let mut triangles = 0;

    for chunk in stl_bytes.chunks(128) {
        let _ = parser.feed_chunk(chunk, |tri| {
            vault.pass1_tally_triangle(&tri);
            triangles += 1;
        });
    }
    assert_eq!(triangles, 12);
    assert_eq!(vault.total_triangles, 12);

    // 2. Memory Arena Tracking (16 MB static ceiling)
    let mut tracker = StaticSlabArenaTracker::default();
    let alloc_res = tracker.record_alloc(1024 * 1024); // 1 MB allocation
    assert!(alloc_res);
    assert!(tracker.used_bytes <= TESSERA_ECS_ARENA_SIZE);

    // 3. Native indexed .vir container
    let mut vir_writer = VirWriter::new();
    let packet = create_test_spline_packet(4, [0.0; 6], [0.0; 6], [0.0; 6]);
    vir_writer.push_layer(200_000, 100_000, &[packet]);
    let vir_bytes = vir_writer.finish();
    assert_eq!(&vir_bytes[0..4], &VIR_MAGIC);
    let vir_reader = VirReader::open(&vir_bytes).expect("Indexed .vir container must open");
    assert_eq!(vir_reader.layer_count(), 1);
    assert!(vir_reader.verify());

    // 4. Kinodynamic Print Estimation
    let est_time = PrintEstimator::calculate_analytic_isolated_move_time(50.0, 100.0, 3000.0);
    assert!(est_time > 0.0);
}

// =========================================================================
// SCENARIO 2: Complete Under-Bed Strain Gauge Leveling Workflow
// =========================================================================
#[test]
fn test_scenario_2_complete_bed_leveling_mesh_generation_workflow() {
    let mut ctrl = UnderBedStrainLevelingController::new();
    let mut tx = [0u8; 8];

    // Probe 5x5 grid (25 probe points)
    for row in 0..5 {
        for col in 0..5 {
            let len = ctrl.begin_probe_point(row, col, &mut tx);
            assert_eq!(&tx[..len], b"H1\r\n");
            let tare_t = 1_000_000 + (row * 5 + col) as i64 * 100_000;
            ctrl.on_h1_tare_acknowledged(tare_t);

            // Contact sensing at 208g (200g - 216g window)
            let simulated_z_nm = ((row as i64 - 2) * 5_000) + ((col as i64 - 2) * 3_000);
            let latched = ctrl.on_pb4_active_low_interrupt(simulated_z_nm, 208);
            assert!(latched);
            assert_eq!(ctrl.mesh_z_offsets_nm[row][col], simulated_z_nm);
        }
    }
}

// =========================================================================
// SCENARIO 3: Complete Homing Sequence Z -> X -> Y
// =========================================================================
#[test]
fn test_scenario_3_complete_homing_sequence_z_then_x_then_y() {
    let mut coord = SplitMcuHomingCoordinator::new();
    let mut isr = MainboardIsrDispatcher::new();

    // 1. Begin homing
    coord.begin_homing_sequence();

    // 2. Phase 1: Bed lowers to Z physical endstop PB15 (220.0 mm)
    assert!(isr.on_exti15_pb15_irq(220_000_000));
    assert!(isr.z_endstop_tripped);
    assert_eq!(isr.latched_z_nm, Some(220_000_000));

    // 3. Phase 2: X coarse & fine search on !eboard:PA15
    let x_irq_pkt = SplitMcuHomingInterruptFrame::new(HomingSwitchId::XAxisPa15).to_bytes();
    let freeze_cmd = coord.on_uart1_rx_interrupt_frame(x_irq_pkt);
    assert!(freeze_cmd.is_some());
    assert_eq!(&freeze_cmd.unwrap()[0..2], &MAINBOARD_EMERGENCY_HALT_HEADER);

    // 4. Phase 3: Y coarse & fine search on !eboard:PB11
    let y_irq_pkt = SplitMcuHomingInterruptFrame::new(HomingSwitchId::YAxisPb11).to_bytes();
    let freeze_cmd_y = coord.on_uart1_rx_interrupt_frame(y_irq_pkt);
    assert!(freeze_cmd_y.is_some());
}

// =========================================================================
// SCENARIO 4: Virtual Twin HIL Simulation with Skyhook Active Damping
// =========================================================================
#[test]
fn test_scenario_4_virtual_twin_hil_simulation_with_skyhook_damping() {
    let (success, stdout, stderr) = run_vectra_cli(&["test-twin"]);
    assert!(
        success,
        "vectra-cli test-twin must exit with code 0 on valid STL, got stderr: {}",
        stderr
    );
    assert!(
        stdout.contains("AD5M Virtual Twin Simulation Running"),
        "stdout must report Virtual Twin execution"
    );
    assert!(
        stdout.contains("X natural frequency: 62.5 Hz"),
        "stdout must verify X modal frequency"
    );
    assert!(
        stdout.contains("Y natural frequency: 47.0 Hz"),
        "stdout must verify Y modal frequency"
    );
    assert!(
        stdout.contains("Residual attenuation:"),
        "stdout must report measured attenuation"
    );
    assert!(
        stdout.contains("Status: SUCCESS (exit code 0)"),
        "stdout must report SUCCESS status"
    );
}

// =========================================================================
// SCENARIO 5: Automated Resonance Sweep and 62-Tap FIR Synthesis
// =========================================================================
#[test]
fn test_scenario_5_automated_resonance_sweep_and_fir_synthesis() {
    let (success, stdout, stderr) = run_vectra_cli(&["shaper-tune"]);
    assert!(
        success,
        "vectra-cli shaper-tune must exit with code 0, got stderr: {}",
        stderr
    );
    assert!(
        stdout.contains("Running automated sine-chirp resonance sweep (1.0 Hz to 133.0 Hz)..."),
        "stdout must report sweep range"
    );
    assert!(
        stdout.contains("Axis X identified modal peak:"),
        "stdout must report Axis X modal peak"
    );
    assert!(
        stdout.contains("Axis Y identified modal peak:"),
        "stdout must report Axis Y modal peak"
    );
    assert!(
        stdout.contains("Synthesized 62-tap Blackman-Harris FIR shaper:"),
        "stdout must report FIR shaper synthesis"
    );
    assert!(
        stdout.contains("Native shaper config"),
        "stdout must report the native shaper configuration"
    );
    assert!(
        !stdout.contains("M500"),
        "shaper-tune must not emit the legacy G-code M500 persistence command"
    );
}

// =========================================================================
// SCENARIO 6: Dynamic PSU Load Governing under Concurrent Heating and Accel
// =========================================================================
#[test]
fn test_scenario_6_dynamic_psu_load_governing_under_concurrent_heating_and_accel() {
    let gov = PsuPowerBudgetGovernor::ad5m_350w_default();

    // Trace dynamic print profile:
    // t=0s: idle heating bed + hotend
    let (duty_0, power_0) = gov.govern_bed_pwm_for_psu_headroom(1.0, 1.0, 0.0);
    assert!(power_0 <= 330.01);

    // t=1s: rapid acceleration 20,000 mm/s^2 while both heaters on
    let (duty_1, power_1) = gov.govern_bed_pwm_for_psu_headroom(1.0, 1.0, 20_000.0);
    assert!(
        power_1 <= 330.01,
        "Power during 20,000 mm/s^2 accel exceeded 330W: {} W",
        power_1
    );
    assert!(duty_1 < duty_0, "Bed duty must drop during acceleration");

    // t=2s: steady travel 300 mm/s (accel = 0)
    let (duty_2, power_2) = gov.govern_bed_pwm_for_psu_headroom(1.0, 1.0, 0.0);
    assert!(power_2 <= 330.01);
    assert_eq!(
        duty_2, duty_0,
        "Bed duty must recover once acceleration ends"
    );
}

// =========================================================================
// SCENARIO 7: Out-of-Core Zero USB Dependency Vaulting
// =========================================================================
#[test]
fn test_scenario_7_out_of_core_zero_usb_dependency_vaulting() {
    let mut vault = IngestVault::new();
    let fixture = calibration_cube_fixture_path();
    let stl = std::fs::read(&fixture).unwrap();

    let mut parser = BinaryStlStreamParser::new();
    let mut triangles = Vec::new();
    for chunk in stl.chunks(256) {
        let _ = parser.feed_chunk(chunk, |tri| {
            vault.pass1_tally_triangle(&tri);
            triangles.push(tri);
        });
    }

    // Pass 1 finished, simulated eMMC vault write with CRC32C
    let mut vault_out =
        vec![tessera_slicer::ingest_vault::QuantizedTriangleMicron::default(); triangles.len()];
    let crc = vault.pass2_radix_scatter_and_vault(&triangles, &mut vault_out);
    assert_ne!(crc, 0);

    // Once vaulted to eMMC, USB status transitions to SafeToRemoveUnmounted
    assert!(matches!(
        vault.status,
        UsbIngestionStatus::SafeToRemoveUnmounted { .. }
    ));
}

// =========================================================================
// SCENARIO 8: Multi-MCU Emergency Freeze and Recovery Plan
// =========================================================================
#[test]
fn test_scenario_8_multi_mcu_emergency_freeze_and_recovery_plan() {
    let mut isr = MainboardIsrDispatcher::new();
    let mut tx = [0u8; 8];

    // Start 100 Hz force monitoring
    let _ = isr
        .executive
        .bed_leveling
        .start_h7_active_print_monitoring(&mut tx);

    // Instant snag spike > 650g
    let fault = isr.executive.bed_leveling.on_h7_telemetry_sample(800);
    assert!(fault.is_err());

    // Emergency halt frame sent over UART5
    let freeze_frame = [0xAA, 0x55, 0x01, 0xFF];
    assert!(isr.executive.process_uart5_frame(&freeze_frame).is_ok());
    assert!(isr.executive.emergency_halted);
}
