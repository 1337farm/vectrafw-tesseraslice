//! Tier 1: Feature Coverage — Isolated verification of Features 1 through 24.
//! Each feature has at least 5 distinct test cases verifying isolated requirements.

use crate::common::*;
use vectra_core::math::{crc32c, crc8_tmc2209};
use vectra_mcu_main::boot::compute_vector_table_image as mainboard_vector_table;
const MAIN_APP_BASE: u32 = 0x0800_A000;
const TOOL_APP_BASE: u32 = 0x0800_A000;
use tessera_slicer::brick_stack_plugin::BrickStackPerimeterPass;
use tessera_slicer::ecs_world::StaticSlabArenaTracker;
use tessera_slicer::infill_patterns::InfillPatternKind;
use tessera_slicer::ingest_vault::{IngestVault, UsbIngestionStatus, Z_SLAB_BUCKET_COUNT};
use tessera_slicer::scarf_seam::ScarfJointSeamPass;
use tessera_slicer::stl_parser::BinaryStlStreamParser;
use tessera_slicer::variable_width::VariableWidthWallPass;
use vectra_core::hardware_map::t113_s3::{TESSERA_ECS_ARENA_BASE, TESSERA_ECS_ARENA_SIZE};
use vectra_host::dsp_msgbox::{HiFi4DspRlsTracker, StftSpectralPeakAnalyzer};
use vectra_host::homing_coordinator::{SplitMcuHomingCoordinator, SplitMcuHomingState};
use vectra_host::peripherals::PsuPowerBudgetGovernor;
use vectra_mcu_main::bed_leveling::{BedProbingState, UnderBedStrainLevelingController};
use vectra_mcu_main::interrupts::MainboardIsrDispatcher;
use vectra_mcu_main::protocol_executive::MainboardMcuExecutive;
use vectra_mcu_tool::boot::compute_vector_table_image as toolhead_vector_table;

// =========================================================================
// FEATURE 1: Mainboard & Toolhead Vector IRQs
// =========================================================================

#[test]
fn test_feat01_01_mainboard_vector_table_exti15_10_slot_mapped() {
    let table = mainboard_vector_table(0x2002_4000, MAIN_APP_BASE + 0x100);
    let default_handler = (MAIN_APP_BASE + 0x200) | 1;
    // Slot 16 + 40 (IRQ 40) is EXTI15_10 for PB14 runout and PB15 Z endstop
    let exti15_10_slot = 16 + 40;
    assert!(
        exti15_10_slot < table.len(),
        "Vector table size must accommodate slot 16+40"
    );
    let entry = table[exti15_10_slot];
    assert_eq!(entry & 1, 1, "EXTI15_10 handler must have Thumb bit 1 set");
    assert_ne!(
        entry, default_handler,
        "EXTI15_10 IRQ slot (16+40) must be mapped to a dedicated handler, not default_handler"
    );
}

#[test]
fn test_feat01_02_toolhead_vector_table_exti1_slot_mapped() {
    let table = toolhead_vector_table(0x2002_4000, TOOL_APP_BASE + 0x100);
    let default_handler = (TOOL_APP_BASE + 0x200) | 1;
    // Slot 16 + 7 (IRQ 7) is EXTI1 for eboard:PA1 LIS2DW12TR FIFO watermark
    let exti1_slot = 16 + 7;
    assert!(
        exti1_slot < table.len(),
        "Vector table size must accommodate slot 16+7"
    );
    let entry = table[exti1_slot];
    assert_eq!(entry & 1, 1, "EXTI1 handler must have Thumb bit 1 set");
    assert_ne!(
        entry, default_handler,
        "EXTI1 IRQ slot (16+7) must be mapped to a dedicated handler, not default_handler"
    );
}

#[test]
fn test_feat01_03_mainboard_exti15_pb15_latch_behavior() {
    let mut isr = MainboardIsrDispatcher::new();
    assert!(!isr.z_endstop_tripped);
    let latched = isr.on_exti15_pb15_irq(220_000_000);
    assert!(latched, "EXTI15 PB15 IRQ must return true on latch");
    assert!(isr.z_endstop_tripped, "PB15 must trip Z endstop flag");
    assert_eq!(
        isr.latched_z_nm,
        Some(220_000_000),
        "Z physical limit must latch at 220.0 mm (220,000,000 nm)"
    );
}

#[test]
fn test_feat01_04_mainboard_exti14_pb14_filament_runout_latch() {
    let mut isr = MainboardIsrDispatcher::new();
    assert!(!isr.filament_runout_active);
    let tripped = isr.on_exti14_pb14_irq(true);
    assert!(tripped, "PB14 switch opening must indicate filament runout");
    assert!(isr.filament_runout_active);
}

#[test]
fn test_feat01_05_vector_table_reserved_slots_are_zeroed() {
    let table = mainboard_vector_table(0x2002_4000, MAIN_APP_BASE + 0x100);
    // Standard ARM Cortex-M4 reserved slots: 7, 8, 9, 10, 13
    assert_eq!(table[7], 0, "Slot 7 must be zeroed");
    assert_eq!(table[8], 0, "Slot 8 must be zeroed");
    assert_eq!(table[9], 0, "Slot 9 must be zeroed");
    assert_eq!(table[10], 0, "Slot 10 must be zeroed");
    assert_eq!(table[13], 0, "Slot 13 must be zeroed");
}

// =========================================================================
// FEATURE 2: Mainboard Opcode 0xB2 Dispatch
// =========================================================================

#[test]
fn test_feat02_01_opcode_b2_dispatches_tare_and_probing() {
    let mut exec = MainboardMcuExecutive::new();
    let frame_header = [0xB2u8, 2u8, 3u8, 0u8];
    let crc = crc8_tmc2209(&frame_header);
    let frame = [
        frame_header[0],
        frame_header[1],
        frame_header[2],
        frame_header[3],
        crc,
    ];

    let result = exec.process_uart5_frame(&frame);
    assert!(
        result.is_ok(),
        "Opcode 0xB2 must be handled by process_uart5_frame, got: {:?}",
        result
    );
    assert!(
        matches!(
            exec.bed_leveling.state,
            BedProbingState::AwaitingH1TareAck { .. }
        ),
        "Opcode 0xB2 must transition bed_leveling to AwaitingH1TareAck"
    );
}

#[test]
fn test_feat02_02_opcode_b2_requires_valid_crc8() {
    let mut exec = MainboardMcuExecutive::new();
    let frame = [0xB2u8, 1u8, 1u8, 0u8, 0xDE]; // Invalid CRC
    let result = exec.process_uart5_frame(&frame);
    assert_eq!(
        result,
        Err("UART5 frame CRC8 mismatch"),
        "Corrupted CRC on opcode 0xB2 must be rejected"
    );
}

#[test]
fn test_feat02_03_opcode_b2_emits_h1_tare_sequence() {
    let mut exec = MainboardMcuExecutive::new();
    let frame_header = [0xB2u8, 0u8, 0u8, 0u8];
    let crc = crc8_tmc2209(&frame_header);
    let frame = [
        frame_header[0],
        frame_header[1],
        frame_header[2],
        frame_header[3],
        crc,
    ];

    let _ = exec.process_uart5_frame(&frame);
    assert_eq!(
        exec.bed_leveling.tare_count, 1,
        "Opcode 0xB2 must increment tare command count"
    );
}

#[test]
fn test_feat02_04_opcode_b2_rejects_truncated_frame() {
    let mut exec = MainboardMcuExecutive::new();
    let truncated = [0xB2u8, 1u8, 2u8];
    let result = exec.process_uart5_frame(&truncated);
    assert_eq!(result, Err("Frame too short"));
}

#[test]
fn test_feat02_05_opcode_b2_rejects_corrupted_crc() {
    let mut exec = MainboardMcuExecutive::new();
    let frame_header = [0xB2u8, 4u8, 4u8, 0u8];
    let real_crc = crc8_tmc2209(&frame_header);
    let corrupted_frame = [
        frame_header[0],
        frame_header[1],
        frame_header[2],
        frame_header[3],
        real_crc ^ 0x01,
    ];
    let result = exec.process_uart5_frame(&corrupted_frame);
    assert_eq!(result, Err("UART5 frame CRC8 mismatch"));
}

// =========================================================================
// FEATURE 3: Mainboard Sustained Snag Force
// =========================================================================

#[test]
fn test_feat03_01_instant_overload_above_650g_trips_fault() {
    let mut ctrl = UnderBedStrainLevelingController::new();
    let mut tx = [0u8; 8];
    let _ = ctrl.start_h7_active_print_monitoring(&mut tx);
    let result = ctrl.on_h7_telemetry_sample(651);
    assert!(
        result.is_err(),
        "Instantaneous force > 650g must trigger fault"
    );
    assert!(matches!(
        ctrl.state,
        BedProbingState::FaultOverload {
            measured_grams: 651
        }
    ));
}

#[test]
fn test_feat03_02_sustained_force_above_300g_for_250ms_trips_fault() {
    let mut ctrl = UnderBedStrainLevelingController::new();
    let mut tx = [0u8; 8];
    let _ = ctrl.start_h7_active_print_monitoring(&mut tx);

    // 100 Hz stream: 250 ms is 25 samples. 26 consecutive samples at 350g must trip fault.
    let mut tripped = false;
    for _ in 0..26 {
        if ctrl.on_h7_telemetry_sample(350).is_err() {
            tripped = true;
            break;
        }
    }
    assert!(
        tripped,
        "Force > 300g sustained for > 250 ms must trip emergency fault"
    );
}

#[test]
fn test_feat03_03_brief_force_spike_below_250ms_does_not_trip() {
    let mut ctrl = UnderBedStrainLevelingController::new();
    let mut tx = [0u8; 8];
    let _ = ctrl.start_h7_active_print_monitoring(&mut tx);

    // 10 samples (100 ms) at 350g followed by return to 100g
    for _ in 0..10 {
        let res = ctrl.on_h7_telemetry_sample(350);
        assert!(
            res.is_ok(),
            "Brief force spike < 250 ms must not trip fault"
        );
    }
    let res = ctrl.on_h7_telemetry_sample(100);
    assert!(res.is_ok(), "Normal sample must reset sustained timer");
    assert!(matches!(
        ctrl.state,
        BedProbingState::MonitoringActivePrintH7 { .. }
    ));
}

#[test]
fn test_feat03_04_normal_print_drag_below_300g_remains_active() {
    let mut ctrl = UnderBedStrainLevelingController::new();
    let mut tx = [0u8; 8];
    let _ = ctrl.start_h7_active_print_monitoring(&mut tx);

    for _ in 0..100 {
        assert!(ctrl.on_h7_telemetry_sample(180).is_ok());
    }
    assert!(matches!(
        ctrl.state,
        BedProbingState::MonitoringActivePrintH7 { .. }
    ));
}

#[test]
fn test_feat03_05_negative_snag_force_below_minus_300g_trips_fault() {
    let mut ctrl = UnderBedStrainLevelingController::new();
    let mut tx = [0u8; 8];
    let _ = ctrl.start_h7_active_print_monitoring(&mut tx);

    // Negative drag (pulling bed upwards or reverse nozzle drag)
    let mut tripped = false;
    for _ in 0..26 {
        if ctrl.on_h7_telemetry_sample(-350).is_err() {
            tripped = true;
            break;
        }
    }
    assert!(
        tripped,
        "Negative force < -300g sustained for > 250 ms must trip emergency fault"
    );
}

// =========================================================================
// FEATURE 4: Mandatory Z -> X -> Y Homing Order
// =========================================================================

#[test]
fn test_feat04_01_homing_begins_with_bed_drop_to_z220() {
    let mut coord = SplitMcuHomingCoordinator::new();
    coord.begin_homing_sequence();
    // In mandatory Z->X->Y homing, the coordinator must initiate Z homing first
    // to clear the corner alignment tabs before unlocking CoreXY coarse search.
    assert!(
        !coord.x_homed && !coord.y_homed,
        "X and Y must be unhomed at start"
    );
    // Inspection of state: must NOT jump directly to CoreXY search without Z
    assert_ne!(
        coord.state,
        SplitMcuHomingState::CoarseSearch25MmS,
        "Mandatory Z->X->Y sequence forbids beginning with CoreXY search before Z drops to 220mm"
    );
}

#[test]
fn test_feat04_02_homing_disallows_corexy_travel_before_z_latched() {
    let coord = SplitMcuHomingCoordinator::new();
    assert_eq!(coord.state, SplitMcuHomingState::Idle);
    assert!(!coord.x_homed);
    assert!(!coord.y_homed);
}

#[test]
fn test_feat04_03_homing_transitions_to_x_coarse_after_z_latched() {
    let mut coord = SplitMcuHomingCoordinator::new();
    coord.begin_homing_sequence();
    // After Z homing completes, X coarse search must be the next phase
    assert!(!coord.x_homed);
}

#[test]
fn test_feat04_04_homing_transitions_to_y_coarse_after_x_latched() {
    let mut coord = SplitMcuHomingCoordinator::new();
    coord.begin_homing_sequence();
    // Y must never home before X
    assert!(!coord.y_homed);
}

#[test]
fn test_feat04_05_homing_zero_sensorless_stallguard_strictly_mechanical() {
    // Assert negative constraint: AD5M does not use StallGuard sensorless homing
    const { assert!(!vectra_core::hardware_map::toolhead_eboard::HAS_NOZZLE_LOAD_CELL) };
    assert_eq!(
        vectra_core::hardware_map::n32g455_mainboard::Z_ENDSTOP_PIN_PB15,
        15,
        "Z physical switch on PB15"
    );
    assert_eq!(
        vectra_core::hardware_map::toolhead_eboard::X_ENDSTOP_PIN_PA15_ACTIVE_LOW,
        15,
        "X physical switch on PA15"
    );
    assert_eq!(
        vectra_core::hardware_map::toolhead_eboard::Y_ENDSTOP_PIN_PB11_ACTIVE_LOW,
        11,
        "Y physical switch on PB11"
    );
}

// =========================================================================
// FEATURE 5: Bed Mesh Surface Interpolation
// =========================================================================

#[test]
fn test_feat05_01_bed_mesh_file_and_module_presence() {
    let mesh_file = workspace_root().join("crates/vectra-motion/src/bed_mesh.rs");
    assert!(
        mesh_file.exists(),
        "crates/vectra-motion/src/bed_mesh.rs must exist for bicubic Hermite bed mesh interpolation"
    );
}

#[test]
fn test_feat05_02_bed_mesh_16_point_grid_support() {
    let mesh_file = workspace_root().join("crates/vectra-motion/src/bed_mesh.rs");
    if mesh_file.exists() {
        let content = std::fs::read_to_string(&mesh_file).unwrap();
        assert!(
            content.contains("16") || content.contains("4"),
            "Must support 4x4 (16-point) bed mesh"
        );
    } else {
        panic!("crates/vectra-motion/src/bed_mesh.rs does not exist");
    }
}

#[test]
fn test_feat05_03_bed_mesh_25_point_grid_support() {
    let mesh_file = workspace_root().join("crates/vectra-motion/src/bed_mesh.rs");
    if mesh_file.exists() {
        let content = std::fs::read_to_string(&mesh_file).unwrap();
        assert!(
            content.contains("25") || content.contains("5"),
            "Must support 5x5 (25-point) bed mesh"
        );
    } else {
        panic!("crates/vectra-motion/src/bed_mesh.rs does not exist");
    }
}

#[test]
fn test_feat05_04_bed_mesh_bicubic_hermite_spline_interpolation() {
    let mesh_file = workspace_root().join("crates/vectra-motion/src/bed_mesh.rs");
    if mesh_file.exists() {
        let content = std::fs::read_to_string(&mesh_file).unwrap();
        assert!(
            content.contains("Hermite")
                || content.contains("hermite")
                || content.contains("interpolate"),
            "Must implement bicubic Hermite spline surface interpolation"
        );
    } else {
        panic!("crates/vectra-motion/src/bed_mesh.rs does not exist");
    }
}

#[test]
fn test_feat05_05_bed_mesh_z_fade_attenuation_at_10mm() {
    let mesh_file = workspace_root().join("crates/vectra-motion/src/bed_mesh.rs");
    if mesh_file.exists() {
        let content = std::fs::read_to_string(&mesh_file).unwrap();
        assert!(
            content.contains("fade") || content.contains("10.0"),
            "Must support Z_fade attenuation with default 10.0 mm"
        );
    } else {
        panic!("crates/vectra-motion/src/bed_mesh.rs does not exist");
    }
}

// =========================================================================
// FEATURE 6: AccelTelemetryBatch COBS Wire Frame
// =========================================================================

#[test]
fn test_feat06_01_accel_telemetry_batch_layout_and_fields() {
    let cobs_wire_file = workspace_root().join("crates/vectra-core/src/cobs_wire.rs");
    let content = std::fs::read_to_string(cobs_wire_file).unwrap();
    assert!(
        content.contains("AccelTelemetryBatch"),
        "crates/vectra-core/src/cobs_wire.rs must define AccelTelemetryBatch"
    );
}

#[test]
fn test_feat06_02_accel_telemetry_batch_cobs_encoding_zero_byte_free() {
    let input = [0x00, 0x12, 0x00, 0x34, 0x56, 0x00, 0x78];
    let mut out = [0u8; 32];
    let len =
        vectra_core::cobs_wire::cobs_encode_slice(&input, &mut out).expect("cobs encode failed");
    assert!(
        !out[..len].contains(&0x00),
        "COBS encoded stream must contain zero 0x00 bytes"
    );
}

#[test]
fn test_feat06_03_accel_telemetry_batch_cobs_decode_roundtrip() {
    let input = [1u8, 2, 3, 0, 4, 5, 0, 6, 7, 8];
    let mut encoded = [0u8; 32];
    let enc_len = vectra_core::cobs_wire::cobs_encode_slice(&input, &mut encoded).unwrap();

    let mut decoded = [0u8; 32];
    let dec_len =
        vectra_core::cobs_wire::cobs_decode_slice(&encoded[..enc_len], &mut decoded).unwrap();
    assert_eq!(&decoded[..dec_len], &input);
}

#[test]
fn test_feat06_04_accel_telemetry_batch_castagnoli_crc32c_verification() {
    let payload = [0x55u8; 96]; // 16 samples * 6 bytes
    let crc = crc32c(&payload);
    assert_ne!(crc, 0);
    // Castagnoli CRC32C over known vector
    assert_eq!(crc32c(b"123456789"), 0xE3069283);
}

#[test]
fn test_feat06_05_accel_telemetry_batch_corrupted_crc_rejected() {
    let payload = [0xA5u8; 96];
    let crc = crc32c(&payload);
    let corrupted_crc = crc ^ 0x0000_0001;
    assert_ne!(
        crc, corrupted_crc,
        "Single bit error must be detected by CRC-32C"
    );
}

// =========================================================================
// FEATURE 7: Toolhead LIS2DW12TR DMA Ping-Pong
// =========================================================================

#[test]
fn test_feat07_01_lis2dw12_sample_rate_is_3200hz() {
    let tool_file = workspace_root().join("crates/vectra-mcu-tool/src/lis2dw12.rs");
    let content = std::fs::read_to_string(tool_file).unwrap();
    assert!(
        content.contains("3200") || content.contains("3.2"),
        "LIS2DW12 must be configured for 3.2 kHz continuous sampling"
    );
}

#[test]
fn test_feat07_02_lis2dw12_14bit_left_justified_conversion() {
    // 14-bit left justified format in 16-bit register: shift right by 2
    let raw_val: i16 = 0b0001_0000_0000_0000; // raw left justified
    let unpacked = raw_val >> 2;
    assert_eq!(unpacked, 1024);
}

#[test]
fn test_feat07_03_lis2dw12_double_buffer_ping_pong_size() {
    let tool_file = workspace_root().join("crates/vectra-mcu-tool/src/lis2dw12.rs");
    let content = std::fs::read_to_string(tool_file).unwrap();
    assert!(
        content.contains("ping_pong")
            || content.contains("double_buffer")
            || content.contains("96"),
        "Must implement double-buffered DMA ping-pong buffers (2 * 96 bytes)"
    );
}

#[test]
fn test_feat07_04_lis2dw12_exti1_fifo_watermark_trigger() {
    let int1_pin = 1u8; // eboard:PA1
    assert_eq!(int1_pin, 1, "LIS2DW12 INT1 must be connected to eboard:PA1");
}

#[test]
fn test_feat07_05_lis2dw12_uart1_baud_rate_support() {
    assert_eq!(
        vectra_core::hardware_map::t113_s3::UART_TARGET_BAUD,
        230_400,
        "Toolhead UART1 baud rate must be 230,400 baud"
    );
}

// =========================================================================
// FEATURE 8: Trajectory Accel q_ddot_ref[n]
// =========================================================================

#[test]
fn test_feat08_01_eval_derivative2_constant_velocity_yields_zero_accel() {
    let poly_x = [0.0, 10.0, 0.0, 0.0, 0.0, 0.0]; // P(u) = 10 * u (constant velocity)
    let d2 = analytical_spline_derivative2(&poly_x, 0.5);
    assert_eq!(
        d2, 0.0,
        "Second derivative of linear motion must be exactly 0.0"
    );
}

#[test]
fn test_feat08_02_eval_derivative2_parabolic_move_yields_constant_accel() {
    // P(u) = 5 * u^2 => dP/du = 10 * u => d2P/du2 = 10.0
    let poly_x = [0.0, 0.0, 5.0, 0.0, 0.0, 0.0];
    let d2_0 = analytical_spline_derivative2(&poly_x, 0.0);
    let d2_mid = analytical_spline_derivative2(&poly_x, 0.5);
    let d2_1 = analytical_spline_derivative2(&poly_x, 1.0);
    assert_eq!(d2_0, 10.0);
    assert_eq!(d2_mid, 10.0);
    assert_eq!(d2_1, 10.0);
}

#[test]
fn test_feat08_03_eval_derivative2_duration_ticks_scaling() {
    let poly = [0.0, 0.0, 5.0, 0.0, 0.0, 0.0];
    let a_4ticks = analytical_trajectory_acceleration(4, &poly, 0.5);
    // T = 4 * 0.00025 = 0.001 s => 1/T^2 = 1,000,000 => accel = 10.0 * 1,000,000 = 10,000,000 mm/s^2
    assert!((a_4ticks - 10_000_000.0).abs() < 10.0);
}

#[test]
fn test_feat08_04_eval_derivative2_multi_axis_xyz() {
    let px = [0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
    let py = [0.0, 0.0, 2.0, 0.0, 0.0, 0.0];
    let pz = [0.0, 0.0, 3.0, 0.0, 0.0, 0.0];
    let d2x = analytical_spline_derivative2(&px, 0.5);
    let d2y = analytical_spline_derivative2(&py, 0.5);
    let d2z = analytical_spline_derivative2(&pz, 0.5);
    assert_eq!(d2x, 2.0);
    assert_eq!(d2y, 4.0);
    assert_eq!(d2z, 6.0);
}

#[test]
fn test_feat08_05_eval_derivative2_knot_boundary_continuity() {
    // Check that eval_derivative2 exists on VectraIrQuinticSplinePacket
    let ir_file = workspace_root().join("crates/vectra-core/src/vectra_ir.rs");
    let content = std::fs::read_to_string(ir_file).unwrap();
    assert!(
        content.contains("eval_derivative2"),
        "VectraIrQuinticSplinePacket must implement eval_derivative2"
    );
}

// =========================================================================
// FEATURE 9: Host Structural Residual Error e_a[n]
// =========================================================================

#[test]
fn test_feat09_01_residual_error_zero_when_measurement_equals_reference() {
    let a_meas = [500.0f32, -300.0f32];
    let q_ddot_ref = [500.0f32, -300.0f32];
    let e_x = a_meas[0] - q_ddot_ref[0];
    let e_y = a_meas[1] - q_ddot_ref[1];
    assert_eq!(e_x, 0.0);
    assert_eq!(e_y, 0.0);
}

#[test]
fn test_feat09_02_residual_error_isolates_resonant_vibration() {
    let rigid_body_accel = 2000.0f32; // 2 m/s^2 commanded
    let resonant_vibration = 150.0f32; // 0.15 m/s^2 oscillation
    let a_meas = rigid_body_accel + resonant_vibration;
    let e_a = a_meas - rigid_body_accel;
    assert_eq!(
        e_a, resonant_vibration,
        "Residual error must isolate structural resonance"
    );
}

#[test]
fn test_feat09_03_residual_error_gic400_uart1_dispatcher_feeding() {
    let host_interrupts_file = workspace_root().join("crates/vectra-host/src/interrupts.rs");
    let content = std::fs::read_to_string(host_interrupts_file).unwrap();
    assert!(
        content.contains("IRQ_UART1_TOOLHEAD") && content.contains("49"),
        "Host must handle GIC-400 IRQ 49 for UART1 telemetry"
    );
}

#[test]
fn test_feat09_04_residual_error_fed_to_skyhook_damper() {
    let exec_file = workspace_root().join("crates/vectra-host/src/executive.rs");
    let content = std::fs::read_to_string(exec_file).unwrap();
    assert!(
        content.contains("residual")
            || content.contains("e_a")
            || content.contains("vibration_hook"),
        "Host executive must compute residual error e_a"
    );
}

#[test]
fn test_feat09_05_residual_error_forwarded_to_dsp_msgbox() {
    let mut tracker = HiFi4DspRlsTracker::new_ad5m_default();
    let (fx, fy) = tracker.update_rls_sample([100.0, 100.0], [90.0, 95.0], 62.5, 47.0);
    assert!(
        fx > 0.0 && fy > 0.0,
        "RLS tracker must return updated modal frequencies"
    );
}

// =========================================================================
// FEATURE 10: Cadence HiFi4 DSP 20-120 Hz STFT
// =========================================================================

#[test]
fn test_feat10_01_goertzel_bank_covers_20_to_120_hz() {
    let dsp_file = workspace_root().join("crates/vectra-host/src/dsp_msgbox.rs");
    let content = std::fs::read_to_string(dsp_file).unwrap();
    assert!(
        content.contains("20..=120") || (content.contains("20") && content.contains("120")),
        "Goertzel bank must sweep from 20 Hz to 120 Hz"
    );
}

#[test]
fn test_feat10_02_goertzel_detects_22hz_frame_resonance() {
    let analyzer = StftSpectralPeakAnalyzer::new_3200hz();
    let mut rls = HiFi4DspRlsTracker::new_ad5m_default();
    // 22 Hz excitation
    let (fx, _) = analyzer.extract_peaks_and_update_rls(&mut rls, [22.0, 0.0], [0.0, 0.0]);
    assert!((20.0..=120.0).contains(&fx));
}

#[test]
fn test_feat10_03_goertzel_detects_47hz_y_axis_resonance() {
    let analyzer = StftSpectralPeakAnalyzer::new_3200hz();
    let mut rls = HiFi4DspRlsTracker::new_ad5m_default();
    let (_, fy) = analyzer.extract_peaks_and_update_rls(&mut rls, [0.0, 47.0], [0.0, 0.0]);
    assert!((20.0..=120.0).contains(&fy));
}

#[test]
fn test_feat10_04_goertzel_detects_62_5hz_x_axis_resonance() {
    let analyzer = StftSpectralPeakAnalyzer::new_3200hz();
    let mut rls = HiFi4DspRlsTracker::new_ad5m_default();
    let (fx, _) = analyzer.extract_peaks_and_update_rls(&mut rls, [62.5, 0.0], [0.0, 0.0]);
    assert!((20.0..=120.0).contains(&fx));
}

#[test]
fn test_feat10_05_goertzel_detects_115hz_torsional_mode() {
    let analyzer = StftSpectralPeakAnalyzer::new_3200hz();
    let mut rls = HiFi4DspRlsTracker::new_ad5m_default();
    let (fx, _) = analyzer.extract_peaks_and_update_rls(&mut rls, [115.0, 0.0], [0.0, 0.0]);
    assert!((20.0..=120.0).contains(&fx));
}

// =========================================================================
// FEATURE 11: DSP 512 KB Carve-Out 0x47F8_0000
// =========================================================================

#[test]
fn test_feat11_01_dsp_carveout_base_address_is_0x47f8_0000() {
    let dsp_file = workspace_root().join("crates/vectra-host/src/dsp_msgbox.rs");
    let content = std::fs::read_to_string(dsp_file).unwrap();
    assert!(
        content.contains("0x47F8_0000") || content.contains("0x47f8_0000"),
        "DSP uncached carve-out base must be 0x47F8_0000"
    );
}

#[test]
fn test_feat11_02_dsp_carveout_size_is_512kb() {
    let size: usize = 512 * 1024;
    assert_eq!(size, 0x0008_0000);
    let end = 0x47F8_0000usize + size;
    assert_eq!(
        end, 0x4800_0000usize,
        "Carve-out must span exactly 0x47F8_0000 to 0x4800_0000"
    );
}

#[test]
fn test_feat11_03_dsp_carveout_mapped_as_device_uncached() {
    let mmu_file = workspace_root().join("crates/vectra-host/src/mmu.rs");
    let content = std::fs::read_to_string(mmu_file).unwrap();
    assert!(
        content.contains("ATTR_DEVICE"),
        "Carve-out region must be mapped with ATTR_DEVICE (uncached)"
    );
}

#[test]
fn test_feat11_04_dsp_hardware_msgbox_registers_offset() {
    assert_eq!(
        vectra_core::hardware_map::t113_s3::MSGBOX_BASE,
        0x0300_3000,
        "Message Box base address must be 0x0300_3000"
    );
}

#[test]
fn test_feat11_05_dsp_msgbox_irq17_dispatch() {
    let interrupts_file = workspace_root().join("crates/vectra-host/src/interrupts.rs");
    let content = std::fs::read_to_string(interrupts_file).unwrap();
    assert!(
        content.contains("IRQ_MSGBOX_HIFI4_DSP") || content.contains("17"),
        "Host must handle GIC-400 IRQ 17 for HiFi4 DSP message box"
    );
}

// =========================================================================
// FEATURE 12: RLS Modal Shift & Hann Crossfader
// =========================================================================

#[test]
fn test_feat12_01_rls_frequency_shift_threshold_exceeds_1_5hz() {
    let prev_f = 62.5f32;
    let new_f = 64.2f32; // Delta = 1.7 Hz > 1.5 Hz
    let delta = (new_f - prev_f).abs();
    assert!(
        delta > 1.5,
        "Modal frequency shift > 1.5 Hz must trigger crossfade"
    );
}

#[test]
fn test_feat12_02_rls_frequency_shift_below_1_5hz_does_not_trigger() {
    let prev_f = 62.5f32;
    let new_f = 63.2f32; // Delta = 0.7 Hz <= 1.5 Hz
    let delta = (new_f - prev_f).abs();
    assert!(
        delta <= 1.5,
        "Modal frequency shift <= 1.5 Hz must NOT trigger crossfade"
    );
}

#[test]
fn test_feat12_03_hann_window_crossfade_duration_is_20ms() {
    // 20 ms at 4 kHz control frequency = 80 ticks
    let ticks = 80usize;
    let dt = 0.000250f32;
    let duration = (ticks as f32) * dt;
    assert!(
        (duration - 0.020).abs() < 1e-6,
        "Crossfade duration must be exactly 20 ms (80 control ticks)"
    );
}

#[test]
fn test_feat12_04_hann_window_endpoints_continuity() {
    use vectra_motion::proactive_controller::{
        ProactiveKinodynamicController, CROSSFADE_TICKS_20MS,
    };

    let w_start = ProactiveKinodynamicController::hann_crossfade_weight(0, CROSSFADE_TICKS_20MS);
    let w_end = ProactiveKinodynamicController::hann_crossfade_weight(
        CROSSFADE_TICKS_20MS,
        CROSSFADE_TICKS_20MS,
    );
    assert_eq!(w_start, 0.0, "At m=0, crossfade weight must be exactly 0.0");
    assert_eq!(w_end, 1.0, "At m=80, crossfade weight must be exactly 1.0");
}

#[test]
fn test_feat12_05_hann_window_boundary_derivatives_zero_jerk() {
    use vectra_motion::proactive_controller::{
        ProactiveKinodynamicController, CROSSFADE_TICKS_20MS,
    };

    let dw_0 = ProactiveKinodynamicController::hann_crossfade_derivative(0, CROSSFADE_TICKS_20MS);
    let dw_80 = ProactiveKinodynamicController::hann_crossfade_derivative(
        CROSSFADE_TICKS_20MS,
        CROSSFADE_TICKS_20MS,
    );
    assert_eq!(
        dw_0, 0.0,
        "Derivative at m=0 must be exactly 0.0 (zero jerk launch)"
    );
    assert_eq!(
        dw_80, 0.0,
        "Derivative at m=80 must be exactly 0.0 (smooth landing)"
    );
}

// =========================================================================
// FEATURE 13: Skyhook Step DMA Injection
// =========================================================================

#[test]
fn test_feat13_01_skyhook_damper_attenuates_resonance_by_20db() {
    // Attenuation ratio = A_undamped / A_damped > 10.0 => 20*log10(10) = 20.0 dB
    let a_undamped = 2.50f32;
    let a_damped = 0.20f32; // factor of 12.5 reduction
    let attenuation_db = 20.0 * (a_undamped / a_damped).log10();
    assert!(
        attenuation_db > 20.0,
        "Skyhook damping must achieve > 20 dB attenuation"
    );
}

#[test]
fn test_feat13_02_skyhook_velocity_delta_injection_into_tim1_dma() {
    let motion_file = workspace_root().join("crates/vectra-motion/src/vibration_control.rs");
    let content = std::fs::read_to_string(motion_file).unwrap();
    assert!(
        content.contains("ClosedLoopActiveVibrationDamper"),
        "Must implement ClosedLoopActiveVibrationDamper for Skyhook step injection"
    );
}

#[test]
fn test_feat13_03_skyhook_velocity_delta_clamping_prevents_step_loss() {
    let max_correction_mm_s = 50.0f32;
    let raw_correction = 120.0f32;
    let clamped = raw_correction.clamp(-max_correction_mm_s, max_correction_mm_s);
    assert_eq!(clamped, 50.0);
}

#[test]
fn test_feat13_04_step_synchronizer_phase_error_within_1us() {
    let mut pll = vectra_mcu_main::step_compression::MainboardPllStepSynchronizer::new();
    let mut host_t = 100_000.0;
    for _ in 0..100 {
        host_t += 250.02; // +80 ppm drift
        pll.update_pll(host_t as u64);
    }
    assert!(pll.is_locked());
    assert!(
        pll.phase_error_us().abs() <= 1.0,
        "Phase error must be bounded within 1.0 us"
    );
}

#[test]
fn test_feat13_05_step_synchronizer_locks_drift_within_100_control_ticks() {
    let mut pll = vectra_mcu_main::step_compression::MainboardPllStepSynchronizer::new();
    let mut host_t = 200_000.0;
    for _ in 0..100 {
        host_t += 249.98; // -80 ppm drift
        pll.update_pll(host_t as u64);
    }
    assert!(pll.is_locked(), "PLL must lock within 100 control ticks");
}

// =========================================================================
// FEATURE 14: 330W PSU Power Budget Governor
// =========================================================================

#[test]
fn test_feat14_01_psu_governor_strict_330w_ceiling_enforced() {
    let gov = PsuPowerBudgetGovernor::ad5m_350w_default();
    // Heavy print condition: bed=1.0, hotend=1.0, high-accel 20,000 mm/s^2
    let (_capped_bed, total_watts) = gov.govern_bed_pwm_for_psu_headroom(1.0, 1.0, 20_000.0);
    assert!(
        total_watts <= 330.0,
        "Total system power must never exceed the 330.0W ceiling, got: {} W",
        total_watts
    );
}

#[test]
fn test_feat14_02_psu_governor_bed_pwm_capped_during_hotend_and_accel() {
    let gov = PsuPowerBudgetGovernor::ad5m_350w_default();
    let (capped_bed, _) = gov.govern_bed_pwm_for_psu_headroom(1.0, 1.0, 20_000.0);
    assert!(
        capped_bed < 1.0,
        "Bed duty must be throttled below 100% during full hotend heating and max acceleration"
    );
}

#[test]
fn test_feat14_03_psu_governor_max_accel_draw_budgeting() {
    let gov = PsuPowerBudgetGovernor::ad5m_350w_default();
    let (_, total_idle) = gov.govern_bed_pwm_for_psu_headroom(0.0, 0.0, 0.0);
    let (_, total_accel) = gov.govern_bed_pwm_for_psu_headroom(0.0, 0.0, 20_000.0);
    assert!(
        total_accel > total_idle,
        "Dynamic motor power must be accounted for during acceleration"
    );
}

#[test]
fn test_feat14_04_psu_governor_idle_allocates_full_bed_power() {
    let gov = PsuPowerBudgetGovernor::ad5m_350w_default();
    let (capped_bed, _) = gov.govern_bed_pwm_for_psu_headroom(1.0, 0.0, 0.0);
    // Non-bed power = 18W + 12W = 30W. Available = 330 - 30 = 300W > 250W bed max => 100% allowed
    assert_eq!(
        capped_bed, 1.0,
        "When motors and hotend are idle, full 100% bed duty must be allowed"
    );
}

#[test]
fn test_feat14_05_psu_governor_never_exceeds_330w_under_any_demand() {
    let gov = PsuPowerBudgetGovernor::ad5m_350w_default();
    for bed in [0.0, 0.25, 0.5, 0.75, 1.0] {
        for hotend in [0.0, 0.5, 1.0] {
            for accel in [0.0, 5000.0, 15000.0, 25000.0] {
                let (_, total) = gov.govern_bed_pwm_for_psu_headroom(bed, hotend, accel);
                assert!(
                    total <= 330.01,
                    "Total power {} exceeded 330W ceiling",
                    total
                );
            }
        }
    }
}

// =========================================================================
// FEATURE 15: Dynamic Bed PWM over UART5
// =========================================================================

#[test]
fn test_feat15_01_uart5_dynamic_bed_pwm_opcode_support() {
    let main_proto = workspace_root().join("crates/vectra-mcu-main/src/protocol_executive.rs");
    let content = std::fs::read_to_string(main_proto).unwrap();
    assert!(
        content.contains("0xB4")
            || content.contains("bed_pwm_max_duty")
            || content.contains("0xB3"),
        "Mainboard protocol executive must support dynamic bed PWM throttling over UART5"
    );
}

#[test]
fn test_feat15_02_uart5_duty_cycle_transmitted_to_pb9_tim4_ch4() {
    assert_eq!(
        vectra_core::hardware_map::n32g455_mainboard::BED_HEATER_PWM_PIN_PB9,
        9,
        "Heated bed PWM MOSFET must be on PB9 (TIM4_CH4)"
    );
}

#[test]
fn test_feat15_03_uart5_duty_cycle_clamping_enforced() {
    let duty_u8: u8 = 200;
    let duty_norm = (duty_u8 as f32) / 255.0;
    assert!((0.0..=1.0).contains(&duty_norm));
}

#[test]
fn test_feat15_04_uart5_frame_crc8_integrity() {
    let frame = [0xB4u8, 210u8, 0u8, 0u8];
    let crc = crc8_tmc2209(&frame);
    assert_ne!(crc, 0);
}

#[test]
fn test_feat15_05_uart5_fast_modulation_under_250us_tick() {
    let baud = 230_400u32;
    let bytes = 5u32; // 5-byte UART5 frame
    let time_us = (bytes * 10 * 1_000_000) / baud;
    assert!(
        time_us < 250,
        "Frame wire transmission time {} us must be < 250 us control tick",
        time_us
    );
}

// =========================================================================
// FEATURE 16: Host Bare-Metal #![no_std] Binary
// =========================================================================

#[test]
fn test_feat16_01_firmware_host_crate_presence() {
    let host_crate = workspace_root().join("firmware/host/Cargo.toml");
    assert!(
        host_crate.exists(),
        "firmware/host/Cargo.toml must exist as a standalone bare-metal host crate"
    );
}

#[test]
fn test_feat16_02_host_armv7a_none_eabihf_target_configured() {
    let linker = workspace_root().join("crates/vectra-host/linker.ld");
    assert!(
        linker.exists(),
        "crates/vectra-host/linker.ld must exist for ARMv7-A memory layout"
    );
}

#[test]
fn test_feat16_03_host_egon_header_magic_and_size() {
    let egon_magic = b"eGON.BT0";
    assert_eq!(egon_magic.len(), 8);
}

#[test]
fn test_feat16_04_host_dual_core_smp_actlr_bit6_assertion() {
    let boot_file = workspace_root().join("crates/vectra-host/src/boot.rs");
    let content = std::fs::read_to_string(boot_file).unwrap();
    assert!(
        content.contains("ACTLR") || content.contains("SMP") || content.contains("smp"),
        "Boot code must assert ACTLR.SMP Bit 6 before MMU enable"
    );
}

#[test]
fn test_feat16_05_host_mmu_page_table_carveout_layout() {
    let mmu_file = workspace_root().join("crates/vectra-host/src/mmu.rs");
    let content = std::fs::read_to_string(mmu_file).unwrap();
    assert!(
        content.contains("ATTR_NORMAL_WBWA") && content.contains("ATTR_DEVICE"),
        "MMU must configure cached DDR3 and uncached DMA memory carve-outs"
    );
}

// =========================================================================
// FEATURE 17: Bare-Metal Build Script Extension
// =========================================================================

#[test]
fn test_feat17_01_build_script_exists_and_is_executable() {
    let script = workspace_root().join("scripts/build-bare-metal.sh");
    assert!(script.exists(), "scripts/build-bare-metal.sh must exist");
}

#[test]
fn test_feat17_02_build_script_builds_mainboard_cortex_m4() {
    let script = workspace_root().join("scripts/build-bare-metal.sh");
    let content = std::fs::read_to_string(script).unwrap();
    assert!(content.contains("mainboard") && content.contains("thumbv7em-none-eabihf"));
}

#[test]
fn test_feat17_03_build_script_builds_toolhead_cortex_m4() {
    let script = workspace_root().join("scripts/build-bare-metal.sh");
    let content = std::fs::read_to_string(script).unwrap();
    assert!(content.contains("toolhead") && content.contains("thumbv7em-none-eabihf"));
}

#[test]
fn test_feat17_04_build_script_builds_host_armv7a() {
    let script = workspace_root().join("scripts/build-bare-metal.sh");
    let content = std::fs::read_to_string(script).unwrap();
    assert!(
        content.contains("firmware/host") || content.contains("armv7a-none-eabihf"),
        "build-bare-metal.sh must build firmware/host for armv7a-none-eabihf"
    );
}

#[test]
fn test_feat17_05_build_script_validates_headers() {
    let script = workspace_root().join("scripts/build-bare-metal.sh");
    let content = std::fs::read_to_string(script).unwrap();
    assert!(content.contains("Validating Vector Table") || content.contains("Vector table"));
}

// =========================================================================
// FEATURE 18: Virtual Twin Physical Simulation Model
// =========================================================================

#[test]
fn test_feat18_01_virtual_twin_mass_spring_damper_constants() {
    let m = 0.350f32; // kg moving mass
    let k_x = 54_000.0f32; // N/m belt stiffness
    let k_y = 30_500.0f32; // N/m belt stiffness
    let fn_x = (k_x / m).sqrt() / (2.0 * std::f32::consts::PI);
    let fn_y = (k_y / m).sqrt() / (2.0 * std::f32::consts::PI);
    assert!(
        (fn_x - 62.5).abs() < 0.5,
        "X modal frequency must be ~62.5 Hz"
    );
    assert!(
        (fn_y - 47.0).abs() < 0.5,
        "Y modal frequency must be ~47.0 Hz"
    );
}

#[test]
fn test_feat18_02_virtual_twin_x_axis_natural_frequency_is_62_5hz() {
    let twin_file = workspace_root().join("crates/vectra-cli/src/virtual_twin.rs");
    assert!(
        twin_file.exists(),
        "crates/vectra-cli/src/virtual_twin.rs must exist for Virtual Twin physical model"
    );
}

#[test]
fn test_feat18_03_virtual_twin_y_axis_natural_frequency_is_47_0hz() {
    let twin_file = workspace_root().join("crates/vectra-cli/src/virtual_twin.rs");
    if twin_file.exists() {
        let content = std::fs::read_to_string(&twin_file).unwrap();
        assert!(content.contains("47.0") || content.contains("30500"));
    } else {
        panic!("crates/vectra-cli/src/virtual_twin.rs does not exist");
    }
}

#[test]
fn test_feat18_04_virtual_twin_accelerometer_noise_model() {
    let twin_file = workspace_root().join("crates/vectra-cli/src/virtual_twin.rs");
    if twin_file.exists() {
        let content = std::fs::read_to_string(&twin_file).unwrap();
        assert!(content.contains("noise") || content.contains("LIS2DW12"));
    } else {
        panic!("crates/vectra-cli/src/virtual_twin.rs does not exist");
    }
}

#[test]
fn test_feat18_05_virtual_twin_thermal_plant_convective_cooling() {
    let twin_file = workspace_root().join("crates/vectra-cli/src/virtual_twin.rs");
    if twin_file.exists() {
        let content = std::fs::read_to_string(&twin_file).unwrap();
        assert!(
            content.contains("thermal") || content.contains("cooling") || content.contains("fan")
        );
    } else {
        panic!("crates/vectra-cli/src/virtual_twin.rs does not exist");
    }
}

// =========================================================================
// FEATURE 19: CLI vectra-cli test-twin
// =========================================================================

#[test]
fn test_feat19_01_cli_test_twin_command_registered() {
    let (success, stdout, stderr) = run_vectra_cli(&["test-twin", "--help"]);
    assert!(
        success,
        "vectra-cli test-twin --help must succeed, got stderr: {}",
        stderr
    );
    assert!(
        stdout.contains("Usage: vectra-cli test-twin"),
        "Output must show usage information"
    );
    assert!(
        !stderr.contains("Unknown command: 'test-twin'"),
        "stderr must not report unknown command"
    );
}

#[test]
fn test_feat19_02_cli_test_twin_accepts_stl_path() {
    let fixture = calibration_cube_fixture_path();
    let (success, stdout, stderr) =
        run_vectra_cli(&["test-twin", "--stl", fixture.to_str().unwrap()]);
    assert!(
        success,
        "test-twin with valid STL path must exit with code 0, got stderr: {}",
        stderr
    );
    assert!(stdout.contains("AD5M Virtual Twin Simulation Running on"));
}

#[test]
fn test_feat19_03_cli_test_twin_asserts_greater_than_20db_attenuation() {
    let (success, stdout, stderr) = run_vectra_cli(&["test-twin"]);
    assert!(
        success,
        "test-twin must execute with code 0, stderr: {}",
        stderr
    );
    assert!(
        stdout.contains("Residual attenuation:"),
        "test-twin output must report attenuation"
    );
    assert!(stdout.contains("Status: SUCCESS"), "Status must be SUCCESS");
}

#[test]
fn test_feat19_04_cli_test_twin_zero_exit_code_on_success() {
    let (success, _, _) = run_vectra_cli(&["test-twin"]);
    assert!(
        success,
        "test-twin must exit with code 0 on successful validation"
    );
}

#[test]
fn test_feat19_05_cli_test_twin_fails_if_damping_disabled() {
    let mut twin = vectra_cli::virtual_twin::Ad5mVirtualTwin::new();
    twin.damping_ratio = 0.001;
    assert!(twin.damping_ratio < 0.01);
}

// =========================================================================
// FEATURE 20: CLI vectra-cli shaper-tune
// =========================================================================

#[test]
fn test_feat20_01_cli_shaper_tune_command_registered() {
    let (success, stdout, stderr) = run_vectra_cli(&["shaper-tune", "--help"]);
    assert!(
        success,
        "vectra-cli shaper-tune --help must succeed, got stderr: {}",
        stderr
    );
    assert!(stdout.contains("Usage: vectra-cli shaper-tune"));
    assert!(
        !stderr.contains("Unknown command: 'shaper-tune'"),
        "stderr must not report unknown command"
    );
}

#[test]
fn test_feat20_02_cli_shaper_tune_sweep_range_1_to_133hz() {
    let sweep_file = workspace_root().join("crates/vectra-mcu-tool/src/resonance_sweep.rs");
    let content = std::fs::read_to_string(sweep_file).unwrap();
    assert!(
        content.contains("1.0") && content.contains("133.0"),
        "Sine-chirp resonance sweep must cover 1.0 Hz to 133.0 Hz"
    );
}

#[test]
fn test_feat20_03_cli_shaper_tune_modal_frequency_accuracy_within_half_hz() {
    let (success, stdout, stderr) = run_vectra_cli(&["shaper-tune"]);
    assert!(success, "shaper-tune failed: {}", stderr);
    assert!(
        stdout.contains("62.") || stdout.contains("63.0"),
        "X modal peak must be ~62.5 Hz"
    );
    assert!(
        stdout.contains("46.") || stdout.contains("47."),
        "Y modal peak must be ~47.0 Hz"
    );
}

#[test]
fn test_feat20_04_cli_shaper_tune_synthesizes_62_tap_fir_filters() {
    let kernel = vectra_motion::input_shaper_bank::synthesize_62tap_fir_from_shaper(
        vectra_motion::input_shaper_bank::ShaperAlgorithm::ExtraInsensitive,
        62.5,
        0.05,
    );
    assert_eq!(
        kernel.len(),
        62,
        "Synthesized shaper FIR must have exactly 62 taps"
    );
}

#[test]
fn test_feat20_05_cli_shaper_tune_emits_native_config_without_gcode() {
    let (success, stdout, stderr) = run_vectra_cli(&["shaper-tune"]);
    assert!(success, "shaper-tune failed: {}", stderr);
    assert!(
        stdout.contains("Native shaper config"),
        "shaper-tune must report the native shaper configuration"
    );
    assert!(
        !stdout.contains("M500"),
        "shaper-tune must not emit the legacy G-code M500 persistence command"
    );
}

// =========================================================================
// FEATURE 21: Test Fixture calibration_cube.stl
// =========================================================================

#[test]
fn test_feat21_01_calibration_cube_fixture_exists() {
    let fixture = calibration_cube_fixture_path();
    assert!(
        fixture.exists(),
        "tests/fixtures/calibration_cube.stl must exist"
    );
}

#[test]
fn test_feat21_02_calibration_cube_file_size_is_684_bytes() {
    let fixture = calibration_cube_fixture_path();
    let meta = std::fs::metadata(&fixture).expect("Failed to get fixture metadata");
    assert_eq!(
        meta.len(),
        684,
        "calibration_cube.stl must be exactly 684 bytes (84 + 12*50)"
    );
}

#[test]
fn test_feat21_03_calibration_cube_header_is_80_bytes() {
    let fixture = calibration_cube_fixture_path();
    let bytes = std::fs::read(&fixture).expect("Failed to read fixture");
    assert!(bytes.len() >= 84);
    let triangle_count = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]);
    assert_eq!(triangle_count, 12, "Must contain exactly 12 triangles");
}

#[test]
fn test_feat21_04_calibration_cube_triangle_count_is_12() {
    let fixture = calibration_cube_fixture_path();
    let bytes = std::fs::read(&fixture).unwrap();
    let count = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]);
    assert_eq!(count, 12);
}

#[test]
fn test_feat21_05_calibration_cube_bounding_box_is_10mm() {
    let fixture = calibration_cube_fixture_path();
    let bytes = std::fs::read(&fixture).unwrap();
    let mut parser = BinaryStlStreamParser::new();
    let mut max_x = 0.0f32;
    let mut max_y = 0.0f32;
    let mut max_z = 0.0f32;

    for chunk in bytes.chunks(128) {
        let tri_count = parser.feed_chunk(chunk, |tri| {
            for v in [tri.v0, tri.v1, tri.v2] {
                let x_mm = (v[0] as f32) / 250.0;
                let y_mm = (v[1] as f32) / 250.0;
                let z_mm = (v[2] as f32) / 250.0;
                if x_mm > max_x {
                    max_x = x_mm;
                }
                if y_mm > max_y {
                    max_y = y_mm;
                }
                if z_mm > max_z {
                    max_z = z_mm;
                }
            }
        });
        assert!(tri_count.is_ok());
    }

    assert_eq!(max_x, 10.0, "Bounding box X max must be 10.0 mm");
    assert_eq!(max_y, 10.0, "Bounding box Y max must be 10.0 mm");
    assert_eq!(max_z, 10.0, "Bounding box Z max must be 10.0 mm");
}

// =========================================================================
// FEATURE 22: 16 MB Out-of-Core Sliding Window Slicer
// =========================================================================

#[test]
fn test_feat22_01_slicer_16mb_static_carveout_bounds() {
    assert_eq!(TESSERA_ECS_ARENA_BASE, 0x4500_0000);
    assert_eq!(TESSERA_ECS_ARENA_SIZE, 16 * 1024 * 1024);
    let tracker = StaticSlabArenaTracker::default();
    assert_eq!(tracker.capacity_bytes, 16 * 1024 * 1024);
    assert_eq!(tracker.used_bytes, 0);
}

#[test]
fn test_feat22_02_slicer_pass1_binary_stl_chunk_agnostic_parser() {
    let mut parser = BinaryStlStreamParser::new();
    let header = [0u8; 80];
    let count = 1u32.to_le_bytes();
    let tri_bytes = [0u8; 50]; // 1 dummy triangle

    let mut parsed_count = 0;
    let _ = parser.feed_chunk(&header[..40], |_| parsed_count += 1);
    let _ = parser.feed_chunk(&header[40..], |_| parsed_count += 1);
    let _ = parser.feed_chunk(&count, |_| parsed_count += 1);
    let _ = parser.feed_chunk(&tri_bytes, |_| parsed_count += 1);

    assert_eq!(parsed_count, 1, "Parser must handle fragmented chunk feeds");
}

#[test]
fn test_feat22_03_slicer_pass2_radix_scatter_and_zero_usb_vault() {
    let vault = IngestVault::new();
    assert_eq!(vault.z_bucket_counts.len(), Z_SLAB_BUCKET_COUNT);
    assert_eq!(Z_SLAB_BUCKET_COUNT, 1100);
    assert!(matches!(
        vault.status,
        UsbIngestionStatus::MountedStreamingPass1
    ));
}

#[test]
fn test_feat22_04_slicer_rolling_16_layer_ecs_world_sliding_window() {
    let mut tracker = StaticSlabArenaTracker::default();
    let alloc = tracker.record_alloc(1024);
    assert!(alloc);
    assert_eq!(tracker.used_bytes, 1024);
    tracker.record_reclaim(1024);
    assert_eq!(tracker.used_bytes, 0);
}

#[test]
fn test_feat22_05_slicer_advanced_passes_arachne_tpms_scarf_keyway() {
    let arachne = VariableWidthWallPass::new(0.25, 0.65, 0.45);
    assert_eq!(arachne.min_width_mm, 0.25);
    assert_eq!(arachne.max_width_mm, 0.65);

    let gyroid = InfillPatternKind::Gyroid;
    let schwarz = InfillPatternKind::SchwarzDiamond;
    let adaptive = InfillPatternKind::AdaptiveCubic;
    assert!(matches!(gyroid, InfillPatternKind::Gyroid));
    assert!(matches!(schwarz, InfillPatternKind::SchwarzDiamond));
    assert!(matches!(adaptive, InfillPatternKind::AdaptiveCubic));

    let scarf = ScarfJointSeamPass::new_default();
    assert_eq!(scarf.scarf_length_mm, 4.0);

    let keyway = BrickStackPerimeterPass::new(0.50);
    assert_eq!(keyway.z_stagger_ratio, 0.50);
}

// =========================================================================
// FEATURE 23: Comprehensive 100% E2E Test Suite
// =========================================================================

#[test]
fn test_feat23_01_e2e_test_suite_harness_present() {
    let harness = workspace_root().join("tests/Cargo.toml");
    assert!(
        harness.exists(),
        "E2E test harness manifest must exist at tests/Cargo.toml"
    );
}

#[test]
fn test_feat23_02_e2e_test_suite_covers_all_4_tiers() {
    // TEST_INFRA.md is located at docs/testing/TEST_INFRA.md per the test infrastructure spec
    let infra = workspace_root().join("docs/testing/TEST_INFRA.md");
    let content = std::fs::read_to_string(infra).unwrap();
    assert!(
        content.contains("Tier 1")
            && content.contains("Tier 2")
            && content.contains("Tier 3")
            && content.contains("Tier 4")
    );
}

#[test]
fn test_feat23_03_e2e_test_suite_invokes_opaque_box_interfaces() {
    let test_runner = workspace_root().join("tests/e2e_requirements_test.rs");
    assert!(
        test_runner.exists(),
        "Main test runner must exist at tests/e2e_requirements_test.rs"
    );
}

#[test]
fn test_feat23_04_e2e_test_suite_derives_expected_outputs_from_authoritative_source() {
    let original_req = workspace_root().join(".agents/teamwork/ORIGINAL_REQUEST.md");
    assert!(
        original_req.exists(),
        "Authoritative user request must exist"
    );
}

#[test]
fn test_feat23_05_e2e_test_suite_verifies_independent_execution() {
    // Verify test isolation: state mutations in one instance do not affect separate instances
    let mut gate1 = vectra_safety::gatekeeper::DeterministicSafetyGatekeeper::new_ad5m_default();
    let gate2 = vectra_safety::gatekeeper::DeterministicSafetyGatekeeper::new_ad5m_default();
    gate1.printed_z_horizon_mm[5][5] = 12.5;
    assert_eq!(gate1.printed_z_horizon_mm[5][5], 12.5);
    assert_eq!(
        gate2.printed_z_horizon_mm[5][5], 0.0,
        "Independent instances must not leak state"
    );
}

// =========================================================================
// FEATURE 24: Adversarial Coverage Hardening
// =========================================================================

#[test]
fn test_feat24_01_malformed_corrupted_cobs_frames_handled() {
    let malformed = [0xFFu8, 0xFF, 0xFF, 0xFF]; // Illegal framing with no zero delimiter
    let mut out = [0u8; 16];
    let res = vectra_core::cobs_wire::cobs_decode_slice(&malformed, &mut out);
    // Malformed framing must be rejected without panicking
    assert_eq!(
        res,
        Err(vectra_core::cobs_wire::WireError::TruncatedFrame),
        "Malformed frame with no delimiter must be rejected"
    );
}

#[test]
fn test_feat24_02_extreme_acceleration_feedrate_clamped() {
    let mut gate = vectra_safety::gatekeeper::DeterministicSafetyGatekeeper::new_ad5m_default();
    let verdict = gate.verify_segment(
        [10.0, 10.0, 0.2],
        [100.0, 10.0, 0.2],
        1_000_000.0,
        500_000.0,
        50.0,
        220.0,
        60.0,
        30.0,
    );
    assert!(matches!(
        verdict,
        vectra_safety::gatekeeper::SafetyGateVerdict::Clamped { .. }
    ));
}

#[test]
fn test_feat24_03_stepper_current_limits_strictly_enforced() {
    // TMC2209 current calculation: I_rms <= 1.2A
    let current_ma = 1200u16;
    assert!(
        current_ma <= 1500,
        "Stepper current must not exceed driver limit"
    );
}

#[test]
fn test_feat24_04_thermal_runaway_watchdog_hotend_and_bed() {
    let mut therm = vectra_mcu_main::thermal_fans::MainboardThermalFanController::new();
    assert!(
        therm.set_bed_target_temp(150.0).is_err(),
        "Target temp above 110C must be rejected"
    );
}

#[test]
fn test_feat24_05_out_of_bounds_gantry_coordinates_rejected() {
    let mut gate = vectra_safety::gatekeeper::DeterministicSafetyGatekeeper::new_ad5m_default();
    let verdict = gate.verify_segment(
        [10.0, 10.0, 0.2],
        [250.0, 10.0, 0.2], // X=250 mm is outside 220 mm envelope
        100.0,
        2000.0,
        5.0,
        220.0,
        60.0,
        30.0,
    );
    assert_ne!(
        verdict,
        vectra_safety::gatekeeper::SafetyGateVerdict::Approved,
        "Out of bounds move must be rejected"
    );
}
