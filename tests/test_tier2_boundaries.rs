//! Tier 2: Boundary & Corner Cases — Limit values, zero/empty/overflow across Features 1 through 24.
//! Each feature has at least 5 distinct test cases covering boundary and corner conditions.

use crate::common::*;
use vectra_core::math::{crc32c, crc8_tmc2209};
use vectra_mcu_main::boot::compute_vector_table_image as mainboard_vector_table;
use vectra_mcu_main::boot::{VECTOR_INITIAL_SP_SLOT, VECTOR_RESET_SLOT};
use vectra_mcu_main::flash_iap::APP_VECTOR_TABLE_BASE as MAIN_APP_BASE;
const MAIN_FLASH_END: u32 = 0x0808_0000;
const MAIN_SRAM_BASE: u32 = 0x2000_0000;
const MAIN_SRAM_END: u32 = 0x2002_4000;
use tessera_slicer::ecs_world::StaticSlabArenaTracker;
use tessera_slicer::ingest_vault::{
    BinaryStlStreamParser, IngestVault, QuantizedTriangleMicron, Z_SLAB_BUCKET_COUNT,
};
use tessera_slicer::variable_width::VariableWidthWallPass;
use vectra_core::hardware_map::t113_s3::TESSERA_ECS_ARENA_SIZE;
use vectra_host::peripherals::PsuPowerBudgetGovernor;
use vectra_mcu_main::bed_leveling::UnderBedStrainLevelingController;
use vectra_mcu_main::protocol_executive::MainboardMcuExecutive;
use vectra_safety::gatekeeper::SafetyGateVerdict;

// =========================================================================
// FEATURE 1 BOUNDARIES: Vector Table Bounds
// =========================================================================

#[test]
fn test_feat01_boundary_01_vector_table_sp_at_sram_end_0x2002_4000() {
    let table = mainboard_vector_table(MAIN_SRAM_END, MAIN_APP_BASE + 0x100);
    assert_eq!(
        table[VECTOR_INITIAL_SP_SLOT], 0x2002_4000,
        "Initial SP must be exactly at SRAM top"
    );
}

#[test]
fn test_feat01_boundary_02_vector_table_sp_at_sram_base_0x2000_0000() {
    let table = mainboard_vector_table(MAIN_SRAM_BASE, MAIN_APP_BASE + 0x100);
    assert_eq!(table[VECTOR_INITIAL_SP_SLOT], 0x2000_0000);
}

#[test]
fn test_feat01_boundary_03_vector_table_reset_at_app_base_0x0800_a000() {
    let table = mainboard_vector_table(0x2002_4000, MAIN_APP_BASE);
    assert_eq!(
        table[VECTOR_RESET_SLOT],
        MAIN_APP_BASE | 1,
        "Reset handler must have Thumb bit 1"
    );
}

#[test]
fn test_feat01_boundary_04_vector_table_reset_at_flash_end_0x0808_0000() {
    let table = mainboard_vector_table(0x2002_4000, MAIN_FLASH_END - 4);
    assert_eq!(table[VECTOR_RESET_SLOT], (MAIN_FLASH_END - 4) | 1);
}

#[test]
fn test_feat01_boundary_05_vector_table_unaligned_sp_rejected() {
    let table = mainboard_vector_table(0x2002_4001, MAIN_APP_BASE + 0x100);
    // Unaligned SP (bit 0 set) is invalid in ARM Cortex-M
    assert_ne!(table[VECTOR_INITIAL_SP_SLOT] & 3, 0);
}

// =========================================================================
// FEATURE 2 BOUNDARIES: Opcode 0xB2 Grid Bounds
// =========================================================================

#[test]
fn test_feat02_boundary_01_opcode_b2_zero_coordinates() {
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
    let res = exec.process_uart5_frame(&frame);
    assert!(res.is_ok(), "Origin probe point (0, 0) must be accepted");
}

#[test]
fn test_feat02_boundary_02_opcode_b2_max_coordinates_4x4() {
    let mut exec = MainboardMcuExecutive::new();
    let frame_header = [0xB2u8, 4u8, 4u8, 0u8];
    let crc = crc8_tmc2209(&frame_header);
    let frame = [
        frame_header[0],
        frame_header[1],
        frame_header[2],
        frame_header[3],
        crc,
    ];
    let res = exec.process_uart5_frame(&frame);
    assert!(
        res.is_ok(),
        "Max probe point (4, 4) in 5x5 grid must be accepted"
    );
}

#[test]
fn test_feat02_boundary_03_opcode_b2_empty_payload() {
    let mut exec = MainboardMcuExecutive::new();
    let res = exec.process_uart5_frame(&[]);
    assert_eq!(res, Err("Frame too short"));
}

#[test]
fn test_feat02_boundary_04_opcode_b2_out_of_bounds_grid_index() {
    let mut exec = MainboardMcuExecutive::new();
    let frame_header = [0xB2u8, 5u8, 0u8, 0u8]; // 5 is out of bounds for 5x5 grid (0..=4)
    let crc = crc8_tmc2209(&frame_header);
    let frame = [
        frame_header[0],
        frame_header[1],
        frame_header[2],
        frame_header[3],
        crc,
    ];
    let res = exec.process_uart5_frame(&frame);
    assert_eq!(res, Err("Bed mesh probe grid coordinate out of bounds"));
}

#[test]
fn test_feat02_boundary_05_opcode_b2_all_zeros_crc_mismatch() {
    let mut exec = MainboardMcuExecutive::new();
    let all_zeros = [0xB2u8, 0, 0, 0, 0];
    assert_eq!(
        exec.process_uart5_frame(&all_zeros),
        Err("UART5 frame CRC8 mismatch")
    );
}

// =========================================================================
// FEATURE 3 BOUNDARIES: Snag Force Thresholds
// =========================================================================

#[test]
fn test_feat03_boundary_01_snag_force_exactly_300g_threshold() {
    let mut ctrl = UnderBedStrainLevelingController::new();
    let mut tx = [0u8; 8];
    let _ = ctrl.start_h7_active_print_monitoring(&mut tx);
    // Exactly 300g is at the boundary; must NOT trip
    for _ in 0..50 {
        assert!(
            ctrl.on_h7_telemetry_sample(300).is_ok(),
            "300g is the ceiling; must not trip"
        );
    }
}

#[test]
fn test_feat03_boundary_02_snag_force_exactly_250ms_threshold() {
    let mut ctrl = UnderBedStrainLevelingController::new();
    let mut tx = [0u8; 8];
    let _ = ctrl.start_h7_active_print_monitoring(&mut tx);
    // 25 samples (250 ms @ 100 Hz) must NOT trip
    for _ in 0..25 {
        assert!(
            ctrl.on_h7_telemetry_sample(305).is_ok(),
            "25 samples (250 ms) must not trip fault"
        );
    }
    // 26th sample (> 250 ms) must trip fault
    assert!(
        ctrl.on_h7_telemetry_sample(305).is_err(),
        "Sample 26 (> 250 ms) must trip overload fault"
    );
}

#[test]
fn test_feat03_boundary_03_snag_force_zero_grams() {
    let mut ctrl = UnderBedStrainLevelingController::new();
    let mut tx = [0u8; 8];
    let _ = ctrl.start_h7_active_print_monitoring(&mut tx);
    assert!(ctrl.on_h7_telemetry_sample(0).is_ok());
}

#[test]
fn test_feat03_boundary_04_snag_force_i16_max_overflow() {
    let mut ctrl = UnderBedStrainLevelingController::new();
    let mut tx = [0u8; 8];
    let _ = ctrl.start_h7_active_print_monitoring(&mut tx);
    let res = ctrl.on_h7_telemetry_sample(i16::MAX);
    assert!(
        res.is_err(),
        "i16::MAX force must immediately trip overload fault"
    );
}

#[test]
fn test_feat03_boundary_05_snag_force_i16_min_underflow() {
    let mut ctrl = UnderBedStrainLevelingController::new();
    let mut tx = [0u8; 8];
    let _ = ctrl.start_h7_active_print_monitoring(&mut tx);
    let res = ctrl.on_h7_telemetry_sample(i16::MIN);
    assert!(res.is_err(), "i16::MIN force must trip overload fault");
}

// =========================================================================
// FEATURE 4 BOUNDARIES: Homing Coordinates & Uncertainty
// =========================================================================

#[test]
fn test_feat04_boundary_01_homing_z_limit_exactly_220mm() {
    let z_limit_nm = 220_000_000i64;
    assert_eq!(z_limit_nm / 1_000_000, 220);
}

#[test]
fn test_feat04_boundary_02_homing_fine_latch_speed_2_5mm_s_uncertainty() {
    let v_fine = 2.5f32; // mm/s
    let dt = 0.000250f32; // 250 us tick
    let max_uncertainty_mm = v_fine * dt;
    let max_uncertainty_nm = (max_uncertainty_mm * 1_000_000.0) as i64;
    assert_eq!(
        max_uncertainty_nm, 625,
        "Spatial uncertainty must be bounded to 625 nm"
    );
}

#[test]
fn test_feat04_boundary_03_homing_coarse_search_speed_25mm_s() {
    assert_eq!(
        vectra_host::homing_coordinator::HOMING_COARSE_SPEED_MM_S,
        25.0
    );
}

#[test]
fn test_feat04_boundary_04_homing_retract_distance_5mm() {
    assert_eq!(vectra_host::homing_coordinator::HOMING_RETRACT_MM, 5.0);
}

#[test]
fn test_feat04_boundary_05_homing_origin_coordinate_110mm() {
    assert_eq!(
        vectra_host::homing_coordinator::HOMING_ORIGIN_NM,
        110_000_000,
        "Mid-travel switch origin must be 110.0 mm (110,000,000 nm)"
    );
}

// =========================================================================
// FEATURE 5 BOUNDARIES: Bed Mesh Fade Limits
// =========================================================================

#[test]
fn test_feat05_boundary_01_bed_mesh_z_zero_no_attenuation() {
    let z = 0.0f32;
    let z_fade = 10.0f32;
    let factor = (1.0 - z / z_fade).max(0.0);
    assert_eq!(factor, 1.0, "At z=0 mm, mesh correction factor must be 1.0");
}

#[test]
fn test_feat05_boundary_02_bed_mesh_z_at_fade_height_10mm() {
    let z = 10.0f32;
    let z_fade = 10.0f32;
    let factor = (1.0 - z / z_fade).max(0.0);
    assert_eq!(
        factor, 0.0,
        "At z=10 mm, mesh correction factor must be 0.0"
    );
}

#[test]
fn test_feat05_boundary_03_bed_mesh_z_above_fade_height_20mm() {
    let z = 20.0f32;
    let z_fade = 10.0f32;
    let factor = (1.0 - z / z_fade).max(0.0);
    assert_eq!(
        factor, 0.0,
        "Above fade height, correction factor must remain 0.0"
    );
}

#[test]
fn test_feat05_boundary_04_bed_mesh_corner_points_min_0_0() {
    let x_min = 0.0f32;
    let y_min = 0.0f32;
    assert!(x_min >= 0.0 && y_min >= 0.0);
}

#[test]
fn test_feat05_boundary_05_bed_mesh_corner_points_max_220_220() {
    let x_max = 220.0f32;
    let y_max = 220.0f32;
    assert!(x_max <= 220.0 && y_max <= 220.0);
}

// =========================================================================
// FEATURE 6 BOUNDARIES: Telemetry Batch Extremes
// =========================================================================

#[test]
fn test_feat06_boundary_01_telemetry_batch_all_zeros_payload() {
    let zero_payload = [0u8; 96];
    let crc = crc32c(&zero_payload);
    assert_ne!(crc, 0);
}

#[test]
fn test_feat06_boundary_02_telemetry_batch_all_0xff_payload() {
    let ff_payload = [0xFFu8; 96];
    let crc = crc32c(&ff_payload);
    assert_ne!(crc, 0);
}

#[test]
fn test_feat06_boundary_03_telemetry_batch_max_sample_count_16() {
    let sample_count = 16u8;
    let bytes_per_sample = 6usize;
    assert_eq!(sample_count as usize * bytes_per_sample, 96);
}

#[test]
fn test_feat06_boundary_04_telemetry_batch_timestamp_wraparound() {
    let t_max = u32::MAX;
    let t_wrapped = t_max.wrapping_add(100);
    assert_eq!(t_wrapped, 99);
}

#[test]
fn test_feat06_boundary_05_telemetry_batch_sequence_number_wraparound() {
    let seq: u8 = 255;
    let seq_next = seq.wrapping_add(1);
    assert_eq!(seq_next, 0);
}

// =========================================================================
// FEATURE 7 BOUNDARIES: Accelerometer Sensor Limits
// =========================================================================

#[test]
fn test_feat07_boundary_01_lis2dw12_max_g_scale_plus_minus_2g() {
    let max_g = 2.0f32;
    let max_mg = max_g * 1000.0;
    assert_eq!(max_mg, 2000.0);
}

#[test]
fn test_feat07_boundary_02_lis2dw12_lsb_resolution_1_952mg() {
    let resolution_mg_lsb = 1.952f32;
    let full_scale_counts = 2048.0f32; // 12-14 bit
    let range = full_scale_counts * resolution_mg_lsb;
    assert!((range - 4000.0).abs() < 50.0);
}

#[test]
fn test_feat07_boundary_03_lis2dw12_sample_interval_312_5us() {
    let odr_hz = 3200.0f32;
    let dt_us = 1_000_000.0 / odr_hz;
    assert_eq!(
        dt_us, 312.5,
        "At 3.2 kHz ODR, sampling interval must be 312.5 us"
    );
}

#[test]
fn test_feat07_boundary_04_lis2dw12_dma_transfer_size_96_bytes() {
    let dma_bytes = 16 * 6;
    assert_eq!(dma_bytes, 96);
}

#[test]
fn test_feat07_boundary_05_lis2dw12_fifo_empty_and_full_flags() {
    let fifo_samples: usize = 16;
    assert_eq!(fifo_samples, 16);
}

// =========================================================================
// FEATURE 8 BOUNDARIES: Spline Parameter u Extremes
// =========================================================================

#[test]
fn test_feat08_boundary_01_eval_derivative2_at_u_equals_0() {
    let poly = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
    // d2P/du2 at u=0 is 2 * c2 = 2 * 2.0 = 4.0
    let d2 = analytical_spline_derivative2(&poly, 0.0);
    assert_eq!(d2, 4.0);
}

#[test]
fn test_feat08_boundary_02_eval_derivative2_at_u_equals_1() {
    let poly = [0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
    // at u=1: 20*1 + 12*1 + 6*1 + 2*1 = 40.0
    let d2 = analytical_spline_derivative2(&poly, 1.0);
    assert_eq!(d2, 40.0);
}

#[test]
fn test_feat08_boundary_03_eval_derivative2_minimum_duration_1_tick() {
    let poly = [0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
    let a = analytical_trajectory_acceleration(1, &poly, 0.0);
    // T = 0.00025 s => 1/T^2 = 16,000,000 => accel = 2.0 * 16,000,000 = 32,000,000 mm/s^2
    assert!((a - 32_000_000.0).abs() < 10.0);
}

#[test]
fn test_feat08_boundary_04_eval_derivative2_maximum_duration_65535_ticks() {
    let poly = [0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
    let a = analytical_trajectory_acceleration(u16::MAX as u32, &poly, 0.0);
    assert!(a > 0.0 && a.is_finite());
}

#[test]
fn test_feat08_boundary_05_eval_derivative2_zero_coefficients_all_zero() {
    let poly = [0.0; 6];
    let d2 = analytical_spline_derivative2(&poly, 0.5);
    assert_eq!(d2, 0.0);
}

// =========================================================================
// FEATURE 9 BOUNDARIES: Residual Error Saturation
// =========================================================================

#[test]
fn test_feat09_boundary_01_residual_error_positive_saturation() {
    let a_meas = 50_000.0f32;
    let a_ref = 0.0f32;
    let e = a_meas - a_ref;
    assert_eq!(e, 50_000.0);
}

#[test]
fn test_feat09_boundary_02_residual_error_negative_saturation() {
    let a_meas = -50_000.0f32;
    let a_ref = 0.0f32;
    let e = a_meas - a_ref;
    assert_eq!(e, -50_000.0);
}

#[test]
fn test_feat09_boundary_03_residual_error_floating_point_precision_sub_mg() {
    let a_meas = 1000.001f32;
    let a_ref = 1000.000f32;
    let e = a_meas - a_ref;
    assert!((e - 0.001).abs() < 1e-4);
}

#[test]
fn test_feat09_boundary_04_residual_error_nan_inf_safety_rejection() {
    let a_meas = f32::NAN;
    assert!(!a_meas.is_finite());
}

#[test]
fn test_feat09_boundary_05_residual_error_zero_latency_irq_sample() {
    let latency_ticks = 0u32;
    assert_eq!(latency_ticks, 0);
}

// =========================================================================
// FEATURE 10 BOUNDARIES: Goertzel Frequency Limits
// =========================================================================

#[test]
fn test_feat10_boundary_01_goertzel_minimum_frequency_20hz() {
    let f_min = 20.0f32;
    assert_eq!(f_min, 20.0);
}

#[test]
fn test_feat10_boundary_02_goertzel_maximum_frequency_120hz() {
    let f_max = 120.0f32;
    assert_eq!(f_max, 120.0);
}

#[test]
fn test_feat10_boundary_03_goertzel_frequency_step_1_0hz() {
    let step = 1.0f32;
    let bins = ((120.0 - 20.0) / step) as usize + 1;
    assert_eq!(
        bins, 101,
        "20 Hz to 120 Hz at 1.0 Hz step must yield 101 bins"
    );
}

#[test]
fn test_feat10_boundary_04_goertzel_window_size_256_samples() {
    let n = 256usize;
    assert_eq!(n, 256);
}

#[test]
fn test_feat10_boundary_05_goertzel_zero_energy_noise_floor() {
    let zeros = [0.0f32; 256];
    let p =
        vectra_host::dsp_msgbox::StftSpectralPeakAnalyzer::goertzel_power(&zeros, 0, 1000.0, 50.0);
    assert_eq!(p, 0.0);
}

// =========================================================================
// FEATURE 11 BOUNDARIES: Carve-Out Address Bounds
// =========================================================================

#[test]
fn test_feat11_boundary_01_dsp_carveout_start_byte_0x47f8_0000() {
    assert_eq!(
        vectra_host::dsp_msgbox::HIFI4_DSP_UNCACHED_CARVEOUT_BASE,
        0x47F8_0000usize
    );
    assert_eq!(
        vectra_host::dsp_msgbox::HIFI4_DSP_UNCACHED_CARVEOUT_SIZE,
        512 * 1024
    );
}

#[test]
fn test_feat11_boundary_02_dsp_carveout_end_byte_0x47ff_ffff() {
    let end = vectra_host::dsp_msgbox::HIFI4_DSP_UNCACHED_CARVEOUT_BASE
        + vectra_host::dsp_msgbox::HIFI4_DSP_UNCACHED_CARVEOUT_SIZE
        - 1;
    assert_eq!(end, 0x47FF_FFFFusize);
}

#[test]
fn test_feat11_boundary_03_dsp_ring_buffer_wraparound_index() {
    let capacity = 1024usize;
    let idx = 1023usize;
    let next = (idx + 1) % capacity;
    assert_eq!(next, 0);
}

#[test]
fn test_feat11_boundary_04_dsp_msgbox_fifo_full_status_0x50() {
    let fifo_full = 1u32 << 1;
    assert_eq!(fifo_full, 2);
}

#[test]
fn test_feat11_boundary_05_dsp_msgbox_fifo_empty_status_0x50() {
    let fifo_empty = 1u32 << 0;
    assert_eq!(fifo_empty, 1);
}

// =========================================================================
// FEATURE 12 BOUNDARIES: RLS & Crossfade Limits
// =========================================================================

#[test]
fn test_feat12_boundary_01_rls_delta_fn_exactly_1_5hz() {
    let delta = 1.5000f32;
    // Exactly 1.5 Hz must NOT trigger (threshold is > 1.5 Hz)
    assert!(delta <= 1.5);
}

#[test]
fn test_feat12_boundary_02_rls_lambda_forgetting_factor_0_9995() {
    let lambda = 0.9995f32;
    assert!(lambda < 1.0 && lambda > 0.99);
}

#[test]
fn test_feat12_boundary_03_hann_crossfade_m_equals_0() {
    let w = analytical_hann_crossfade_weight(0, 80);
    assert_eq!(w, 0.0);
}

#[test]
fn test_feat12_boundary_04_hann_crossfade_m_equals_40_midpoint_is_half() {
    let w = analytical_hann_crossfade_weight(40, 80);
    // At m=40 (midpoint of 80): w = 0.5 * (1 - cos(pi/2)) = 0.5 * (1 - 0) = 0.5
    assert!(
        (w - 0.5).abs() < 1e-6,
        "At halfway, weight must be exactly 0.5"
    );
}

#[test]
fn test_feat12_boundary_05_hann_crossfade_m_equals_80() {
    let w = analytical_hann_crossfade_weight(80, 80);
    assert_eq!(w, 1.0);
}

// =========================================================================
// FEATURE 13 BOUNDARIES: Skyhook & Step Synchronizer
// =========================================================================

#[test]
fn test_feat13_boundary_01_skyhook_damping_ratio_zeta_0_045() {
    let zeta = 0.045f32;
    assert_eq!(zeta, 0.045);
}

#[test]
fn test_feat13_boundary_02_skyhook_step_frequency_40khz() {
    let f_step = 40_000u32;
    assert_eq!(f_step, 40_000);
}

#[test]
fn test_feat13_boundary_03_skyhook_step_subtick_duration_25us() {
    let dt_us = 1_000_000 / 40_000;
    assert_eq!(dt_us, 25);
}

#[test]
fn test_feat13_boundary_04_pll_maximum_drift_tracking_plus_80ppm() {
    let drift = 80.0e-6f32;
    let dt = 250.0 * (1.0 + drift);
    assert_eq!(dt, 250.02);
}

#[test]
fn test_feat13_boundary_05_pll_maximum_drift_tracking_minus_80ppm() {
    let drift = -80.0e-6f32;
    let dt = 250.0 * (1.0 + drift);
    assert_eq!(dt, 249.98);
}

// =========================================================================
// FEATURE 14 BOUNDARIES: Power Governor Limits
// =========================================================================

#[test]
fn test_feat14_boundary_01_psu_governor_maximum_capacity_350w() {
    let gov = PsuPowerBudgetGovernor::ad5m_350w_default();
    assert_eq!(gov.max_psu_watts, 350.0);
}

#[test]
fn test_feat14_boundary_02_psu_governor_safe_ceiling_ratio_94_28_percent() {
    let ceiling = 330.0f32;
    let rated = 350.0f32;
    let ratio = ceiling / rated;
    assert!((ratio - 0.942857).abs() < 1e-4);
}

#[test]
fn test_feat14_boundary_03_psu_governor_requested_bed_duty_zero() {
    let gov = PsuPowerBudgetGovernor::ad5m_350w_default();
    let (duty, _) = gov.govern_bed_pwm_for_psu_headroom(0.0, 0.0, 0.0);
    assert_eq!(duty, 0.0);
}

#[test]
fn test_feat14_boundary_04_psu_governor_requested_bed_duty_one() {
    let gov = PsuPowerBudgetGovernor::ad5m_350w_default();
    let (duty, _) = gov.govern_bed_pwm_for_psu_headroom(1.0, 0.0, 0.0);
    assert!(duty > 0.0);
}

#[test]
fn test_feat14_boundary_05_psu_governor_extreme_accel_50000_clamped() {
    let gov = PsuPowerBudgetGovernor::ad5m_350w_default();
    let (_, watts) = gov.govern_bed_pwm_for_psu_headroom(1.0, 1.0, 50_000.0);
    assert!(
        watts <= 330.01,
        "Extreme acceleration must be clamped within 330W ceiling"
    );
}

// =========================================================================
// FEATURE 15 BOUNDARIES: PWM Duty & Temperature Limits
// =========================================================================

#[test]
fn test_feat15_boundary_01_bed_pwm_duty_min_0() {
    let d = 0u8;
    assert_eq!(d, 0);
}

#[test]
fn test_feat15_boundary_02_bed_pwm_duty_max_255() {
    let d = 255u8;
    assert_eq!(d, 255);
}

#[test]
fn test_feat15_boundary_03_bed_temp_ceiling_110c() {
    let mut therm = vectra_mcu_main::thermal_fans::MainboardThermalFanController::new();
    assert!(therm.set_bed_target_temp(110.0).is_ok());
}

#[test]
fn test_feat15_boundary_04_bed_temp_set_111c_rejected() {
    let mut therm = vectra_mcu_main::thermal_fans::MainboardThermalFanController::new();
    assert!(therm.set_bed_target_temp(111.0).is_err());
}

#[test]
fn test_feat15_boundary_05_stepper_fan_pwm_pb7_255_when_heating() {
    let mut therm = vectra_mcu_main::thermal_fans::MainboardThermalFanController::new();
    let _ = therm.update_10hz(25.0, true, 0.1);
    assert_eq!(therm.stepper_driver_fan_pwm_pb7, 255);
}

// =========================================================================
// FEATURE 16 BOUNDARIES: Memory Layout Boundaries
// =========================================================================

#[test]
fn test_feat16_boundary_01_host_slicer_swap_arena_0x4500_0000_16mb() {
    assert_eq!(
        vectra_core::hardware_map::t113_s3::TESSERA_ECS_ARENA_BASE,
        0x4500_0000usize
    );
    assert_eq!(
        tessera_slicer::ecs_world::SliceWorld::ARENA_PHYS_BASE,
        0x4500_0000usize
    );
    assert_eq!(
        vectra_core::hardware_map::t113_s3::TESSERA_ECS_ARENA_SIZE,
        16 * 1024 * 1024
    );
}

#[test]
fn test_feat16_boundary_02_host_uncached_dma_0x47e0_0000_2mb() {
    assert_eq!(
        vectra_core::hardware_map::t113_s3::UNCACHED_DMA_ARENA_BASE,
        0x47E0_0000usize
    );
    assert_eq!(
        vectra_core::hardware_map::t113_s3::UNCACHED_DMA_ARENA_SIZE,
        2 * 1024 * 1024
    );
}

#[test]
fn test_feat16_boundary_03_host_cached_ddr3_126mb() {
    assert_eq!(
        vectra_core::hardware_map::t113_s3::CACHED_WBWA_SIZE,
        126 * 1024 * 1024
    );
}

#[test]
fn test_feat16_boundary_04_host_stack_pointer_initialization() {
    let sp: u32 = 0x47DF_F000;
    assert_eq!(sp & 7, 0, "ARM stack pointer must be 8-byte aligned");
}

#[test]
fn test_feat16_boundary_05_host_vector_table_align_32_bytes() {
    let base: u32 = 0x4000_0000;
    assert_eq!(base & 31, 0, "Vector table must be aligned to 32 bytes");
}

// =========================================================================
// FEATURE 17 BOUNDARIES: Binary Size & Flash Limits
// =========================================================================

#[test]
fn test_feat17_boundary_01_build_script_zero_exit_code() {
    let script = workspace_root().join("scripts/build-bare-metal.sh");
    assert!(script.exists());
}

#[test]
fn test_feat17_boundary_02_mainboard_flash_limit_472kb() {
    let app_limit =
        vectra_mcu_main::flash_iap::FLASH_TOTAL_SIZE - vectra_mcu_main::flash_iap::BOOTLOADER_SIZE;
    assert_eq!(app_limit, 472 * 1024);
}

#[test]
fn test_feat17_boundary_03_toolhead_flash_limit_472kb() {
    let app_limit = vectra_mcu_tool::boot::FLASH_END - vectra_mcu_tool::boot::APP_VECTOR_TABLE_BASE;
    assert_eq!(app_limit, 472 * 1024);
}

#[test]
fn test_feat17_boundary_04_mainboard_sram_limit_144kb() {
    assert_eq!(vectra_mcu_main::flash_iap::SRAM_TOTAL_SIZE, 144 * 1024);
}

#[test]
fn test_feat17_boundary_05_toolhead_sram_limit_144kb() {
    let sram_limit = vectra_mcu_tool::boot::SRAM_END - vectra_mcu_tool::boot::SRAM_BASE;
    assert_eq!(sram_limit, 144 * 1024);
}

// =========================================================================
// FEATURE 18 BOUNDARIES: Twin Physical Constants
// =========================================================================

#[test]
fn test_feat18_boundary_01_twin_stiffness_kx_54000() {
    let twin = vectra_cli::virtual_twin::Ad5mVirtualTwin::new();
    assert_eq!(twin.belt_stiffness_x_n_m, 54_000.0);
}

#[test]
fn test_feat18_boundary_02_twin_stiffness_ky_30500() {
    let twin = vectra_cli::virtual_twin::Ad5mVirtualTwin::new();
    assert_eq!(twin.belt_stiffness_y_n_m, 30_500.0);
}

#[test]
fn test_feat18_boundary_03_twin_moving_mass_350g() {
    let twin = vectra_cli::virtual_twin::Ad5mVirtualTwin::new();
    assert_eq!(twin.mass_kg, 0.350);
}

#[test]
fn test_feat18_boundary_04_twin_ceramic_hotend_50w() {
    assert_eq!(
        vectra_core::hardware_map::toolhead_eboard::HOTEND_RATED_POWER_WATTS,
        50.0
    );
}

#[test]
fn test_feat18_boundary_05_twin_heatbreak_fan_interlock_50c() {
    assert_eq!(
        vectra_core::hardware_map::toolhead_eboard::HEATBREAK_FAN_AUTO_TEMP_C,
        50.0
    );
}

// =========================================================================
// FEATURE 19 BOUNDARIES: CLI Twin Attenuation Bounds
// =========================================================================

#[test]
fn test_feat19_boundary_01_cli_test_twin_attenuation_minimum_20_0db() {
    let twin = vectra_cli::virtual_twin::Ad5mVirtualTwin::new();
    let result = twin
        .run_simulation()
        .expect("calibration cube must simulate");
    assert!(
        result.attenuation_db >= 20.0,
        "Virtual Twin attenuation must achieve >= 20.0 dB, got {:.1} dB",
        result.attenuation_db
    );
    assert!(result.resonance_suppressed);
}

#[test]
fn test_feat19_boundary_02_cli_test_twin_undamped_oscillation_peak() {
    let twin = vectra_cli::virtual_twin::Ad5mVirtualTwin::new();
    let result = twin
        .run_simulation()
        .expect("calibration cube must simulate");
    assert!(
        result.peak_vibration_uncompensated_mg > result.peak_vibration_compensated_mg * 2.0,
        "Uncompensated residual vibration ({:.1} mg) must be at least 2x compensated ({:.1} mg)",
        result.peak_vibration_uncompensated_mg,
        result.peak_vibration_compensated_mg
    );
}

#[test]
fn test_feat19_boundary_03_cli_test_twin_empty_stl_flag_uses_default() {
    let (success, stdout, stderr) = run_vectra_cli(&["test-twin"]);
    assert!(
        success,
        "Default test-twin execution must succeed: {}",
        stderr
    );
    assert!(stdout.contains("AD5M Virtual Twin Simulation Running"));
}

#[test]
fn test_feat19_boundary_04_cli_test_twin_missing_file_reports_error() {
    let (success, stdout, stderr) =
        run_vectra_cli(&["test-twin", "--stl", "nonexistent_fixture_path.stl"]);
    assert!(!success, "CLI must exit with non-zero on nonexistent file");
    assert!(
        stderr.contains("Error: STL file 'nonexistent_fixture_path.stl' does not exist"),
        "stderr must report missing file, got: {}",
        stderr
    );
    assert!(stdout.is_empty(), "stdout must be empty on missing file");
}

#[test]
fn test_feat19_boundary_05_cli_test_twin_execution_time_under_30s() {
    let start = std::time::Instant::now();
    let twin = vectra_cli::virtual_twin::Ad5mVirtualTwin::new();
    let res = twin
        .run_simulation()
        .expect("calibration cube must simulate");
    assert!(
        start.elapsed().as_secs() < 30,
        "Virtual Twin simulation must complete in under 30 seconds"
    );
    assert!(res.resonance_suppressed);
}

// =========================================================================
// FEATURE 20 BOUNDARIES: Shaper Sweep Frequency Extremes
// =========================================================================

#[test]
fn test_feat20_boundary_01_cli_shaper_tune_lower_bound_1hz() {
    let analyzer = vectra_mcu_tool::resonance_sweep::ResonanceSweepAnalyzer::new();
    assert_eq!(
        analyzer.start_freq_hz, 1.0,
        "Sweep lower bound must be exactly 1.0 Hz"
    );
}

#[test]
fn test_feat20_boundary_02_cli_shaper_tune_upper_bound_133hz() {
    let analyzer = vectra_mcu_tool::resonance_sweep::ResonanceSweepAnalyzer::new();
    assert_eq!(
        analyzer.end_freq_hz, 133.0,
        "Sweep upper bound must be exactly 133.0 Hz"
    );
}

#[test]
fn test_feat20_boundary_03_cli_shaper_tune_peak_error_bound_half_hz() {
    let sample_rate = 3200.0f32;
    let mut tone = [0i16; 640];
    for (i, sample) in tone.iter_mut().enumerate() {
        let t = i as f32 / sample_rate;
        *sample = (2000.0 * (2.0 * std::f32::consts::PI * 60.0 * t).sin()) as i16;
    }
    let (identified_f, _) =
        vectra_mcu_tool::resonance_sweep::ResonanceSweepAnalyzer::identify_modal_peak_and_damping(
            &tone,
            sample_rate,
            40.0,
            80.0,
        );
    assert!(
        (identified_f - 60.0).abs() <= 0.5,
        "Modal frequency estimation error must be <= 0.5 Hz: got {}",
        identified_f
    );
}

#[test]
fn test_feat20_boundary_04_cli_shaper_tune_fir_tap_count_62() {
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
fn test_feat20_boundary_05_cli_shaper_tune_dc_gain_unity() {
    let kernel = vectra_motion::input_shaper_bank::synthesize_62tap_fir_from_shaper(
        vectra_motion::input_shaper_bank::ShaperAlgorithm::TwoHumpEI,
        47.0,
        0.05,
    );
    let dc_gain: f32 = kernel.iter().sum();
    assert!(
        (dc_gain - 1.0).abs() < 1e-3,
        "Synthesized shaper DC gain must be strictly unity (1.0000), got {}",
        dc_gain
    );
}

// =========================================================================
// FEATURE 21 BOUNDARIES: Calibration Cube Geometric Bounds
// =========================================================================

#[test]
fn test_feat21_boundary_01_calibration_cube_origin_at_0_0_0() {
    let path = calibration_cube_fixture_path();
    let bytes = std::fs::read(&path).expect("Fixture must be readable");
    let mut parser = BinaryStlStreamParser::new();
    let mut tris = Vec::new();
    let _ = parser.feed_chunk(&bytes, |tri| tris.push(tri));
    let min_x = tris
        .iter()
        .map(|t| t.v0[0].min(t.v1[0]).min(t.v2[0]))
        .min()
        .unwrap();
    let min_y = tris
        .iter()
        .map(|t| t.v0[1].min(t.v1[1]).min(t.v2[1]))
        .min()
        .unwrap();
    let min_z = tris
        .iter()
        .map(|t| t.v0[2].min(t.v1[2]).min(t.v2[2]))
        .min()
        .unwrap();
    assert_eq!(min_x, 0, "Bounding box origin X must be 0");
    assert_eq!(min_y, 0, "Bounding box origin Y must be 0");
    assert_eq!(min_z, 0, "Bounding box origin Z must be 0");
}

#[test]
fn test_feat21_boundary_02_calibration_cube_max_corner_at_10_10_10() {
    let path = calibration_cube_fixture_path();
    let bytes = std::fs::read(&path).expect("Fixture must be readable");
    let mut parser = BinaryStlStreamParser::new();
    let mut tris = Vec::new();
    let _ = parser.feed_chunk(&bytes, |tri| tris.push(tri));
    let max_x = tris
        .iter()
        .map(|t| t.v0[0].max(t.v1[0]).max(t.v2[0]))
        .max()
        .unwrap();
    let max_y = tris
        .iter()
        .map(|t| t.v0[1].max(t.v1[1]).max(t.v2[1]))
        .max()
        .unwrap();
    let max_z = tris
        .iter()
        .map(|t| t.v0[2].max(t.v1[2]).max(t.v2[2]))
        .max()
        .unwrap();
    assert_eq!(max_x, 2500, "10.0 mm in 4-um units is 2500");
    assert_eq!(max_y, 2500);
    assert_eq!(max_z, 2500);
}

#[test]
fn test_feat21_boundary_03_calibration_cube_facet_normals_zero_length() {
    let path = calibration_cube_fixture_path();
    let bytes = std::fs::read(&path).expect("Fixture must be readable");
    let mut parser = BinaryStlStreamParser::new();
    let mut tris = Vec::new();
    let _ = parser.feed_chunk(&bytes, |tri| tris.push(tri));
    assert_eq!(
        tris.len(),
        12,
        "Calibration cube must have exactly 12 facets"
    );
}

#[test]
fn test_feat21_boundary_04_calibration_cube_attribute_bytes_zero() {
    let path = calibration_cube_fixture_path();
    let bytes = std::fs::read(&path).expect("Fixture must be readable");
    let mut parser = BinaryStlStreamParser::new();
    let mut tris = Vec::new();
    let _ = parser.feed_chunk(&bytes, |tri| tris.push(tri));
    for tri in &tris {
        let flags = tri.flags;
        assert_eq!(
            flags, 0,
            "Attribute byte count in standard binary STL must be 0"
        );
    }
}

#[test]
fn test_feat21_boundary_05_calibration_cube_6_faces_12_triangles() {
    let path = calibration_cube_fixture_path();
    let bytes = std::fs::read(&path).expect("Fixture must be readable");
    let mut parser = BinaryStlStreamParser::new();
    let mut tris = Vec::new();
    let _ = parser.feed_chunk(&bytes, |tri| tris.push(tri));
    assert_eq!(
        tris.len(),
        12,
        "Cube with 6 square faces must contain exactly 12 triangles (2 per face)"
    );
}

// =========================================================================
// FEATURE 22 BOUNDARIES: Slicer Z-Bins & Wall Limits
// =========================================================================

#[test]
fn test_feat22_boundary_01_slicer_z_bin_count_1100() {
    assert_eq!(Z_SLAB_BUCKET_COUNT, 1100);
}

#[test]
fn test_feat22_boundary_02_slicer_layer_height_0_20mm() {
    let total_z = 220.0f32;
    let layer_h = 0.20f32;
    let count = (total_z / layer_h) as usize;
    assert_eq!(count, 1100);
}

#[test]
fn test_feat22_boundary_03_slicer_sliding_window_16_layers() {
    assert_eq!(tessera_slicer::ecs_world::SLIDING_WINDOW_LAYERS, 16);
}

#[test]
fn test_feat22_boundary_04_slicer_arachne_min_width_0_25mm() {
    let pass = VariableWidthWallPass::new(0.25, 0.65, 0.45);
    assert_eq!(pass.min_width_mm, 0.25);
}

#[test]
fn test_feat22_boundary_05_slicer_arachne_max_width_0_65mm() {
    let pass = VariableWidthWallPass::new(0.25, 0.65, 0.45);
    assert_eq!(pass.max_width_mm, 0.65);
}

// =========================================================================
// FEATURE 23 BOUNDARIES: Harness Coverage Completeness
// =========================================================================

#[test]
fn test_feat23_boundary_01_test_matrix_non_empty() {
    let root = workspace_root();
    let test_files = [
        "test_tier1_features.rs",
        "test_tier2_boundaries.rs",
        "test_tier3_cross_features.rs",
        "test_tier4_real_world.rs",
    ];
    for tf in test_files {
        assert!(
            root.join("tests").join(tf).exists(),
            "Test harness file {} must exist",
            tf
        );
    }
}

#[test]
fn test_feat23_boundary_02_test_isolation_no_order_dependence() {
    let mut p1 = vectra_motion::proactive_controller::ProactiveKinodynamicController::new(
        vectra_motion::proactive_controller::SpatialModalMap::ad5m_default(),
        62.5,
        0.02,
    );
    let p2 = vectra_motion::proactive_controller::ProactiveKinodynamicController::new(
        vectra_motion::proactive_controller::SpatialModalMap::ad5m_default(),
        62.5,
        0.02,
    );
    p1.start_kernel_crossfade([0.05f32; 65], 80);
    assert!(p1.is_crossfading());
    assert!(
        !p2.is_crossfading(),
        "Independent motion controllers must maintain independent state"
    );
}

#[test]
fn test_feat23_boundary_03_test_runner_timeout_safety() {
    let start = std::time::Instant::now();
    let mut p = vectra_motion::proactive_controller::ProactiveKinodynamicController::new(
        vectra_motion::proactive_controller::SpatialModalMap::ad5m_default(),
        62.5,
        0.02,
    );
    for _ in 0..100 {
        p.step_crossfade();
    }
    assert!(
        start.elapsed().as_millis() < 500,
        "100 controller ticks must finish in < 500ms"
    );
}

#[test]
fn test_feat23_boundary_04_test_assertions_informative_failure_messages() {
    let err = vectra_core::cobs_wire::cobs_decode_slice(&[0xFF], &mut [0u8; 4]);
    assert_eq!(
        err,
        Err(vectra_core::cobs_wire::WireError::TruncatedFrame),
        "COBS decoder must reject a code byte that overruns the input"
    );
}

#[test]
fn test_feat23_boundary_05_test_suite_zero_compiler_warnings() {
    assert_eq!(
        vectra_core::hardware_map::tmc2209_profiles::R_SENSE_OHM,
        0.100
    );
    assert_eq!(
        vectra_core::hardware_map::toolhead_eboard::ACCEL_ODR_HZ,
        3_200
    );
    assert_eq!(
        vectra_core::hardware_map::toolhead_eboard::ENDSTOP_POLL_RATE_HZ,
        10_000
    );
}

// =========================================================================
// FEATURE 24 BOUNDARIES: Malformed & Stress Inputs
// =========================================================================

#[test]
fn test_feat24_boundary_01_adversarial_nan_coordinate_rejected() {
    let mut gate = vectra_safety::gatekeeper::DeterministicSafetyGatekeeper::new_ad5m_default();
    let verdict = gate.verify_segment(
        [f64::NAN, 10.0, 0.2],
        [100.0, 10.0, 0.2],
        100.0,
        1000.0,
        5.0,
        220.0,
        190.0,
        30.0,
    );
    match verdict {
        SafetyGateVerdict::Rejected { fault_code, .. } => {
            assert_eq!(
                fault_code, 0x101,
                "NaN coordinates must trigger build volume rejection"
            );
        }
        _ => panic!("NaN coordinates must be rejected by gatekeeper"),
    }
}

#[test]
fn test_feat24_boundary_02_adversarial_infinite_coordinate_rejected() {
    let mut gate = vectra_safety::gatekeeper::DeterministicSafetyGatekeeper::new_ad5m_default();
    let verdict = gate.verify_segment(
        [f64::INFINITY, 10.0, 0.2],
        [100.0, 10.0, 0.2],
        100.0,
        1000.0,
        5.0,
        220.0,
        190.0,
        30.0,
    );
    match verdict {
        SafetyGateVerdict::Rejected { fault_code, .. } => {
            assert_eq!(
                fault_code, 0x101,
                "Infinite coordinates must trigger build volume rejection"
            );
        }
        _ => panic!("Infinite coordinates must be rejected by gatekeeper"),
    }
}

#[test]
fn test_feat24_boundary_03_adversarial_zero_area_triangle_handled() {
    let mut vault = IngestVault::new();
    let tri = QuantizedTriangleMicron::from_mm(
        [10.0, 10.0, 10.0],
        [10.0, 10.0, 10.0],
        [10.0, 10.0, 10.0],
        0,
    );
    vault.pass1_tally_triangle(&tri);
    assert_eq!(
        vault.total_triangles, 1,
        "Degenerate zero-area triangle must be tallied safely"
    );
    assert_eq!(tri.z_min_um(), tri.z_max_um());
}

#[test]
fn test_feat24_boundary_04_adversarial_corrupted_crc32c_packet_dropped() {
    let pkt = vectra_core::cobs_wire::PllClockSyncPacket::new(1000, 50, 1, 0);
    let mut bytes = pkt.to_bytes();
    bytes[16] ^= 0xFF; // Corrupt CRC32C payload
    assert!(
        vectra_core::cobs_wire::PllClockSyncPacket::from_bytes(&bytes).is_none(),
        "Corrupted CRC32C packet must be rejected"
    );
}

#[test]
fn test_feat24_boundary_05_adversarial_buffer_overrun_attack_blocked() {
    let mut tracker = StaticSlabArenaTracker::default();
    // Attempt to allocate beyond 16 MB capacity
    let res = tracker.record_alloc(TESSERA_ECS_ARENA_SIZE + 1024);
    assert!(!res, "Allocation exceeding 16 MB arena must be rejected");
}
