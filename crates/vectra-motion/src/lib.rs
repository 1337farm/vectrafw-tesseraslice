#![no_std]
//! `vectra-motion`: Proactive Non-Causal Zero-Phase FIR Filter, Spatial LPV Modal Map,
//! and Differential Flatness CoreXY Kinodynamic Engine.

extern crate alloc;

pub mod bed_mesh;
pub mod flow_calibration;
pub mod input_shaper_bank;
pub mod lookahead_planner;
pub mod melt_pool_physics;
pub mod pa_calibration;
pub mod proactive_controller;
pub mod shaper_autotune;
pub mod spline_evaluator;
pub mod vfa_compensator;
pub mod vibration_control;

pub use bed_mesh::{BedMeshGrid, BedMeshGrid4x4, BedMeshGrid5x5};
pub use lookahead_planner::{
    compute_junction_speed, solve_pentadiagonal_c4_bspline_segments,
    solve_pentadiagonal_c4_bspline_segments_with_bc, subdivide_helical_arc_g2_g3,
    LookaheadMotionPlanner, PlannerBlock, QuinticSplineSegment, DEFAULT_CHORDAL_TOLERANCE_MM,
    DEFAULT_JUNCTION_DEVIATION_MM, LOOKAHEAD_CAPACITY, M5_BSPLINE_BASIS_DIV120,
    M5_BSPLINE_BASIS_INT,
};
pub use melt_pool_physics::{
    compute_proactive_extruder_flatness, eval_pressure_and_swell, shift_factor_at,
    ExtruderFlatnessOutput, ExtrusionMeltState, FixedPointRheologyLut, NonNewtonianMeltSolver,
    NozzleGeometry, PolymerRheologyProfile, PolymerType, RheologyProfile,
};
pub use spline_evaluator::{
    cbrt_f64, eval_gl3_arc_length, eval_kinodynamic_velocity_ceiling,
    eval_quintic_curvature_and_speed, eval_quintic_curvature_and_speed_raw,
    eval_spline_tick_with_cubic_flow, eval_taylor_arc_length_step, horner_quintic_jet_3d,
    step_quintic_arc_length_tick, step_quintic_arc_length_tick_gl3_newton, CartesianTickOutput,
    CrossPacketSplineEvaluator, KinodynamicCeilingResult, KinodynamicLimits, KinodynamicTickInput,
    NonCausalSplineWindowBuffer, QuinticSplineState, EPS_REG_CURVATURE, GL3_NODES, GL3_WEIGHTS,
};
pub use vfa_compensator::*;

#[cfg(test)]
mod tests {
    use super::proactive_controller::*;
    use super::spline_evaluator::*;

    #[test]
    fn test_proactive_controller_kernel_dc_gain_is_unity() {
        let modal_map = super::proactive_controller::SpatialModalMap::ad5m_default();
        let controller =
            super::proactive_controller::ProactiveKinodynamicController::new(modal_map, 47.0, 0.05);

        let kernel = controller.active_kernel();
        let max_k = super::proactive_controller::HALF_WINDOW - 2;
        let mut dc_gain = kernel[0];
        for &tap in &kernel[1..=max_k] {
            dc_gain += 2.0 * tap;
        }

        assert!(
            (dc_gain - 1.0).abs() < 1e-5,
            "DC gain must be exactly 1.0000, got {}",
            dc_gain
        );
    }

    #[test]
    fn test_blackman_harris_zero_phase_unity_dc_gain() {
        let modal = SpatialModalMap::ad5m_default();
        let ctrl = ProactiveKinodynamicController::new(modal, 120.0, 0.035);
        let dc_gain = ctrl.kernel_dc_gain();
        assert!(
            (dc_gain - 1.0).abs() < 1e-6,
            "Normalized 62-tap kernel must have exact 1.0000 DC gain, got {}",
            dc_gain
        );
    }

    #[test]
    fn test_spatial_modal_map_center_vs_corner_stiffness_drop() {
        let modal = SpatialModalMap::ad5m_default();
        let (omega_center, _) = modal.sample(Vec2f32::new(110.0, 110.0));
        let (omega_corner, _) = modal.sample(Vec2f32::new(0.0, 0.0));

        let ratio_x = omega_corner.x / omega_center.x;
        let ratio_y = omega_corner.y / omega_center.y;
        assert!((ratio_x - (1.0 - 0.14)).abs() < 1e-4);
        assert!((ratio_y - (1.0 - 0.11)).abs() < 1e-4);
    }

    #[test]
    fn test_stationary_nanostep_exact_preservation() {
        let modal = SpatialModalMap::ad5m_default();
        let ctrl = ProactiveKinodynamicController::new(modal, 120.0, 0.035);
        // Test at 110 mm X, 110 mm Y, and 25 meters of accumulated extrusion (beyond f32 precision limit!)
        let stationary_tick = TrajectoryTick {
            pos_nm: Vec2i64::new(110_000_000, 110_000_000),
            extruder_pos_nm: 25_000_000_000,
        };
        let buf = NonCausalSplineWindowBuffer::new(stationary_tick);
        let cmd = ctrl.solve_tick(&buf.window);

        // CoreXY: A = X + Y = 220_000_000 nm, B = X - Y = 0 nm
        assert_eq!(cmd.motor_a_nm, 220_000_000);
        assert_eq!(cmd.motor_b_nm, 0);
        assert_eq!(cmd.extruder_cmd_nm, 25_000_000_000);
    }

    #[test]
    fn test_proactive_differential_flatness_feedforward_on_acceleration() {
        let modal = SpatialModalMap::ad5m_default();
        let ctrl = ProactiveKinodynamicController::new(modal, 180.0, 0.040);

        // Construct a parabolic X-acceleration trajectory x(t) = 110 mm + 0.5 * a * t^2
        // with a = 10,000 mm/s^2 (10 m/s^2), y(t) = 110 mm
        let mut window = [TrajectoryTick::default(); FULL_WINDOW];
        let accel_mm_s2 = 10_000.0f32;
        for (i, slot) in window.iter_mut().enumerate() {
            let dt = (i as i32 - HALF_WINDOW as i32) as f32 * DT_SEC;
            let x_mm = 110.0 + 0.5 * accel_mm_s2 * dt * dt;
            let e_mm = 10.0 + 50.0 * dt; // 50 mm/s constant extrusion velocity
            *slot = TrajectoryTick {
                pos_nm: Vec2i64::new((x_mm * 1e6) as i64, 110_000_000),
                extruder_pos_nm: (e_mm * 1e6) as i64,
            };
        }

        let cmd = ctrl.solve_tick(&window);
        // Under +X acceleration, differential flatness inversion pre-deflects X motor positively
        // by acc_x / wx^2 > 0, so both Motor A (X+Y) and Motor B (X-Y) exceed nominal center
        assert!(cmd.motor_a_nm > 220_000_000);
        assert!(cmd.motor_b_nm > 0);
        // Pressure advance advances extruder command by pa_tau_sec * 50 mm/s = 0.040 * 50 = +2.0 mm
        assert!(cmd.extruder_cmd_nm > 10_000_000);
    }

    #[test]
    fn test_eval_derivatives_dimensionless() {
        let accel_mm_s2 = 20_000.0f32;
        let dt = DT_SEC;
        // Parabola q(t) = 0.5 * a * t^2
        let q_m2 = Vec2f32::new(0.5 * accel_mm_s2 * (-2.0 * dt) * (-2.0 * dt), 0.0);
        let q_m1 = Vec2f32::new(0.5 * accel_mm_s2 * (-dt) * (-dt), 0.0);
        let q_0 = Vec2f32::new(0.0, 0.0);
        let q_p1 = Vec2f32::new(0.5 * accel_mm_s2 * dt * dt, 0.0);
        let q_p2 = Vec2f32::new(0.5 * accel_mm_s2 * (2.0 * dt) * (2.0 * dt), 0.0);

        let stencil = [q_m2, q_m1, q_0, q_p1, q_p2];
        let omega = Vec2f32::new(314.159, 295.31);
        let (d2, d3, d4) = eval_derivatives_dimensionless(&stencil, omega);

        let expected_d2_x = accel_mm_s2 / (omega.x * omega.x);
        assert!(
            (d2.x - expected_d2_x).abs() < 1e-4,
            "d2.x should be {}, got {}",
            expected_d2_x,
            d2.x
        );
        assert!(d3.x.abs() < 1e-4, "jerk for quadratic curve must be zero");
        assert!(d4.x.abs() < 1e-4, "snap for quadratic curve must be zero");
    }

    #[test]
    fn test_bresenham_nanostep_accumulator_zero_drift_10k_steps() {
        let mut acc = BresenhamNanostepAccumulator::new();
        let nm_per_xy = 12_500i64; // 80 steps/mm (12.5 um/step)
        let nm_per_z = 2_500i64; // 400 steps/mm (2.5 um/step)

        let mut total_steps_a = 0i64;
        let mut total_steps_b = 0i64;
        let mut total_steps_z = 0i64;

        let inc_a = 1_337i64;
        let inc_b = 773i64;
        let inc_z = 239i64;

        let num_ticks = 10_000;
        for i in 1..=num_ticks {
            let target_a = i * inc_a;
            let target_b = i * inc_b;
            let target_z = i * inc_z;

            let (sa, sb, sz) =
                acc.step_delta_microsteps(target_a, target_b, target_z, nm_per_xy, nm_per_z);

            total_steps_a += sa as i64;
            total_steps_b += sb as i64;
            total_steps_z += sz as i64;
        }

        let final_target_a = num_ticks * inc_a;
        let final_target_b = num_ticks * inc_b;
        let final_target_z = num_ticks * inc_z;

        let stepped_a = total_steps_a * nm_per_xy + acc.rem_a_nm;
        let stepped_b = total_steps_b * nm_per_xy + acc.rem_b_nm;
        let stepped_z = total_steps_z * nm_per_z + acc.rem_z_nm;

        assert_eq!(
            stepped_a, final_target_a,
            "Motor A must have exactly 0 nm drift over 10,000 steps"
        );
        assert_eq!(
            stepped_b, final_target_b,
            "Motor B must have exactly 0 nm drift over 10,000 steps"
        );
        assert_eq!(
            stepped_z, final_target_z,
            "Motor Z must have exactly 0 nm drift over 10,000 steps"
        );
    }

    #[test]
    fn test_eval_spline_tick_with_cubic_flow() {
        use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

        let mut pkt = VectraIrQuinticSplinePacket {
            poly_x: [100.0, 10.0, 0.0, 0.0, 0.0, 0.0],
            poly_y: [100.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            poly_z: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
            area_poly: [0.1, 0.2, 0.0, 0.0],
            duration_ticks: 1000,
            target_extruder_mm: 12.0,
            target_hotend_temp_c: 215.0,
            part_fan_pwm: 0,
            reserved_pad: 0,
            feedforward_flags: FeedforwardEventFlags::NONE,
            crc32c: 0,
        };
        pkt.seal();

        // At tick 0
        let tick0 = eval_spline_tick_with_cubic_flow(&pkt, 0, 10.0);
        assert_eq!(tick0.extruder_pos_nm, 10_000_000);

        // At tick 1000 (u = 1.0)
        let tick1000 = eval_spline_tick_with_cubic_flow(&pkt, 1000, 10.0);
        assert_eq!(tick1000.extruder_pos_nm, 12_000_000);

        // At tick 500 (u = 0.5)
        let tick500 = eval_spline_tick_with_cubic_flow(&pkt, 500, 10.0);
        // int_u = 0.1 * 0.5 + 0.5 * 0.2 * 0.25 = 0.05 + 0.025 = 0.075
        // int_1 = 0.1 + 0.5 * 0.2 = 0.20
        // eta = 0.075 / 0.20 = 0.375
        // ext_mm = 10.0 + 0.375 * 2.0 = 10.75 mm => 10_750_000 nm
        assert_eq!(tick500.extruder_pos_nm, 10_750_000);
    }

    #[test]
    fn test_cross_packet_fractional_tick_continuity() {
        use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

        // Linear segment 1: 0.0 mm to 0.060 mm over 2.4 ticks (nominal speed = 0.025 mm/tick = 25,000 nm/tick)
        let pkt1 = VectraIrQuinticSplinePacket {
            poly_x: [0.0, 0.060, 0.0, 0.0, 0.0, 0.0],
            poly_y: [0.0; 6],
            poly_z: [0.0; 6],
            area_poly: [0.1, 0.0, 0.0, 0.0],
            duration_ticks: 2,
            target_extruder_mm: 1.0,
            target_hotend_temp_c: 215.0,
            part_fan_pwm: 0,
            reserved_pad: 0,
            feedforward_flags: FeedforwardEventFlags::NONE,
            crc32c: 0,
        };

        // Linear segment 2: 0.060 mm to 0.150 mm over 3.6 ticks (nominal speed = 0.025 mm/tick = 25,000 nm/tick)
        let pkt2 = VectraIrQuinticSplinePacket {
            poly_x: [0.060, 0.090, 0.0, 0.0, 0.0, 0.0],
            poly_y: [0.0; 6],
            poly_z: [0.0; 6],
            area_poly: [0.1, 0.0, 0.0, 0.0],
            duration_ticks: 4,
            target_extruder_mm: 2.5,
            target_hotend_temp_c: 215.0,
            part_fan_pwm: 0,
            reserved_pad: 0,
            feedforward_flags: FeedforwardEventFlags::NONE,
            crc32c: 0,
        };

        let mut evaluator = CrossPacketSplineEvaluator::new();
        let packets = [(pkt1, 0.0f32, Some(2.4f32)), (pkt2, 1.0f32, Some(3.6f32))];

        let mut ticks = [TrajectoryTick::default(); 7];
        let count = evaluator.evaluate_sequence(&packets, &mut ticks);
        assert_eq!(count, 7);

        // Verify that exact constant velocity (25,000 nm/tick) is maintained across the packet boundary
        for i in 1..count {
            let dx_nm = ticks[i].pos_nm.x - ticks[i - 1].pos_nm.x;
            assert!(
                (dx_nm - 25_000).abs() <= 5,
                "Tick {} delta X is {} nm, expected exactly 25,000 nm (micro-stutter detected!)",
                i,
                dx_nm
            );
        }
    }

    #[test]
    fn test_lookahead_planner_and_helical_subdivision() {
        use super::lookahead_planner::*;

        // 1. Collinear straight-line junction test: junction speed == nominal
        let b1 = PlannerBlock::new([0.0, 0.0, 0.0], [50.0, 0.0, 0.0], 1.0, 200.0, 10_000.0);
        let b2 = PlannerBlock::new([50.0, 0.0, 0.0], [100.0, 0.0, 0.0], 1.0, 200.0, 10_000.0);
        let v_junc_collinear = compute_junction_speed(&b1, &b2, 0.02);
        assert!((v_junc_collinear - 200.0).abs() < 1e-3);

        // 2. Reversal 180-deg junction test: junction speed == 0.0
        let b_rev = PlannerBlock::new([50.0, 0.0, 0.0], [0.0, 0.0, 0.0], 1.0, 200.0, 10_000.0);
        let v_junc_rev = compute_junction_speed(&b1, &b_rev, 0.02);
        assert_eq!(v_junc_rev, 0.0);

        // 3. 90-degree corner: speed limited by virtual fillet
        let b_corner = PlannerBlock::new([50.0, 0.0, 0.0], [50.0, 50.0, 0.0], 1.0, 200.0, 10_000.0);
        let v_junc_90 = compute_junction_speed(&b1, &b_corner, 0.02);
        assert!(
            v_junc_90 > 10.0 && v_junc_90 < 100.0,
            "Junction speed should be clamped: got {}",
            v_junc_90
        );

        // 4. Multi-block lookahead queue & trapezoid recalculation
        let mut planner = LookaheadMotionPlanner::new(0.02);
        planner.push_block(b1).unwrap();
        planner.push_block(b_corner).unwrap();
        assert_eq!(planner.len(), 2);

        let block0 = planner.blocks[0].as_ref().unwrap();
        let block1 = planner.blocks[1].as_ref().unwrap();
        assert_eq!(block0.entry_speed_mms, 0.0); // Starts from rest
        assert_eq!(block1.exit_speed_mms, 0.0); // Ends at rest
        assert!(block0.exit_speed_mms <= v_junc_90 + 1e-4);
        assert_eq!(block0.exit_speed_mms, block1.entry_speed_mms);

        // 5. Quintic packet compilation with CRC32C seal
        let mut next_id = 1u32;
        let packets = planner.compile_block_to_quintic_packets(block0, 0.0, &mut next_id);
        assert_eq!(packets.len(), 3);
        for p in &packets {
            assert!(p.verify(), "Compiled quintic packet must have valid CRC32C");
            assert!(p.duration_ticks >= 1);
        }
        // Verify start and end continuity
        let p_start = packets[0].eval_position(0.0);
        assert!((p_start[0] - 0.0).abs() < 1e-4);
        let p_end = packets[2].eval_position(1.0);
        assert!((p_end[0] - 50.0).abs() < 1e-4);

        // 6. Helical arc decomposition within 0.01mm tolerance
        let arc_blocks = subdivide_helical_arc_g2_g3(ArcSpec {
            start_pos: [10.0, 0.0, 0.0],
            end_pos: [0.0, 10.0, 1.0],
            offset_ij: [-10.0, 0.0],
            clockwise: false,
            nominal_feedrate_mms: 150.0,
            max_accel_mms2: 8000.0,
            delta_e: 2.0,
            chordal_tolerance_mm: 0.01,
        });
        assert!(
            arc_blocks.len() >= 4,
            "Must produce multiple chordal segments"
        );
        let first_seg = &arc_blocks[0];
        let last_seg = &arc_blocks[arc_blocks.len() - 1];
        assert!((first_seg.start_pos[0] - 10.0).abs() < 1e-4);
        assert!((last_seg.end_pos[0] - 0.0).abs() < 1e-4);
        assert!((last_seg.end_pos[1] - 10.0).abs() < 1e-4);
        assert!((last_seg.end_pos[2] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn test_input_shaper_bank_and_fir_synthesis() {
        use super::input_shaper_bank::*;

        let algos = [
            (ShaperAlgorithm::ZeroVibration, 2),
            (ShaperAlgorithm::ZeroVibrationDerivative, 3),
            (ShaperAlgorithm::ModifiedZV, 3),
            (ShaperAlgorithm::ExtraInsensitive, 3),
            (ShaperAlgorithm::TwoHumpEI, 4),
            (ShaperAlgorithm::ThreeHumpEI, 5),
        ];

        for (algo, expected_count) in algos {
            let set = compute_shaper_impulses(algo, 45.0, 0.05);
            assert_eq!(set.count, expected_count);

            let mut amp_sum = 0.0f32;
            for i in 0..set.count {
                amp_sum += set.impulses[i].amplitude;
            }
            assert!(
                (amp_sum - 1.0).abs() < 1e-5,
                "Impulses for {:?} must sum to 1.0, got {}",
                algo,
                amp_sum
            );

            // Test 62-tap FIR synthesis
            let fir = synthesize_62tap_fir_from_shaper(algo, 45.0, 0.05);
            let mut fir_sum = 0.0f32;
            for &tap in &fir {
                fir_sum += tap;
            }
            assert!(
                (fir_sum - 1.0).abs() < 1e-6,
                "FIR DC gain for {:?} must be strictly 1.0000000, got {}",
                algo,
                fir_sum
            );

            // Group-delay centroid (center of mass) must be centered at tap 31
            let mut centroid = 0.0f32;
            for (idx, &tap) in fir.iter().enumerate() {
                centroid += (idx as f32) * tap;
            }
            assert!(
                (centroid - CENTER_TAP as f32).abs() <= 1.0,
                "FIR centroid {} for {:?} should be centered at {}",
                centroid,
                algo,
                CENTER_TAP
            );
        }
    }

    #[test]
    fn test_closed_loop_active_vibration_damper_saturation_burst() {
        use super::vibration_control::*;
        let mut damper = ClosedLoopActiveVibrationDamper::ad5m_default();
        let max_v = damper.max_correction_mm_s;
        let dt = 0.00025; // 4 kHz

        let a_cmd = [0.0, 0.0];
        let a_meas_burst = [500_000.0, -500_000.0]; // Huge saturating burst

        for _ in 0..100 {
            let correction = damper.update_damping(a_meas_burst, a_cmd, dt);
            assert!(
                correction[0].abs() <= max_v,
                "X damping correction {} exceeded max {} mm/s",
                correction[0],
                max_v
            );
            assert!(
                correction[1].abs() <= max_v,
                "Y damping correction {} exceeded max {} mm/s",
                correction[1],
                max_v
            );
        }

        // At this point, the leaky integrator is saturated and correction must be strictly clamped
        let final_correction = damper.update_damping(a_meas_burst, a_cmd, dt);
        assert!(
            (final_correction[0].abs() - max_v).abs() < 1e-6,
            "Damper failed to strictly clamp X to max_v. Expected {}, got {}",
            max_v,
            final_correction[0].abs()
        );
        assert!(
            (final_correction[1].abs() - max_v).abs() < 1e-6,
            "Damper failed to strictly clamp Y to max_v. Expected {}, got {}",
            max_v,
            final_correction[1].abs()
        );
    }

    #[test]
    fn test_vibration_control_notch_skew_vfa_and_skyhook() {
        use super::vibration_control::*;
        use vectra_core::math::{abs_f32, sin_f32, TAU};

        // 1. Direct-Form II Transposed Biquad Notch Filter
        let mut notch = BiquadNotchFilter::ad5m_secondary_resonance_default(); // f0 = 165.0 Hz, Q = 4.0, fs = 4000.0 Hz

        // Exact DC unity gain check: H(1) = (b0 + b1 + b2) / (1 + a1 + a2) == 1.000000
        let num_sum = notch.b0 + notch.b1 + notch.b2;
        let den_sum = 1.0 + notch.a1 + notch.a2;
        let dc_gain = num_sum / den_sum;
        assert!(
            abs_f32(dc_gain - 1.0) < 1e-6,
            "Notch DC gain must be strictly 1.000000, got {}",
            dc_gain
        );

        // Filter steady DC step input of 10.0: output must converge to 10.0
        let mut y_dc = 0.0f32;
        for _ in 0..500 {
            y_dc = notch.filter_sample(10.0);
        }
        assert!(
            abs_f32(y_dc - 10.0) < 1e-4,
            "Notch output for DC input 10.0 must settle to 10.0, got {}",
            y_dc
        );

        // Filter sinusoidal input at resonant notch frequency f0 = 165.0 Hz:
        // Must attenuate by > 30 dB (output steady-state amplitude < 0.03 for input amplitude 1.0)
        notch.reset();
        let fs = 4000.0f32;
        let f0 = 165.0f32;
        let mut max_ss_amp = 0.0f32;
        for i in 0..4000 {
            let t = i as f32 / fs;
            let x = sin_f32(TAU * f0 * t);
            let y = notch.filter_sample(x);
            // Ignore transient first 1000 samples (0.25 s)
            if i > 1000 {
                let amp = abs_f32(y);
                if amp > max_ss_amp {
                    max_ss_amp = amp;
                }
            }
        }
        assert!(
            max_ss_amp < 0.03,
            "Notch at 165 Hz must achieve > 30 dB attenuation, max amplitude was {}",
            max_ss_amp
        );

        // 2. CoreXY Belt-Tension Asymmetry Compensator
        let sym_comp = CoreXyBeltTensionCompensator::new(55.0, 55.0, 0.008);
        assert_eq!(sym_comp.asymmetry_ratio(), 0.0);
        assert_eq!(sym_comp.skew_factor, 0.0);
        assert_eq!(sym_comp.skew_matrix(), [[1.0, 0.0], [0.0, 1.0]]);
        let (cx, cy) = sym_comp.compensate_xy(110.0, 110.0);
        assert_eq!(cx, 110.0);
        assert_eq!(cy, 110.0);

        // Asymmetric tension: tau_A = 60N, tau_B = 40N, compliance = 0.010
        let asym_comp = CoreXyBeltTensionCompensator::new(60.0, 40.0, 0.010);
        let expected_ratio = (60.0 - 40.0) / (60.0 + 40.0); // 0.20
        assert!(abs_f32(asym_comp.asymmetry_ratio() - expected_ratio) < 1e-6);
        let expected_skew = 0.010 * expected_ratio; // 0.002
        assert!(abs_f32(asym_comp.skew_factor - expected_skew) < 1e-6);
        let (cx2, cy2) = asym_comp.compensate_xy(100.0, 100.0);
        // x_comp = 100 - 0.002 * 100 = 99.8
        // y_comp = 100 - 0.002 * 100 = 99.8
        assert!(abs_f32(cx2 - 99.8) < 1e-4);
        assert!(abs_f32(cy2 - 99.8) < 1e-4);

        // Frequency-based constructor: omega_A = 110 Hz, omega_B = 100 Hz
        let freq_comp =
            CoreXyBeltTensionCompensator::from_resonant_frequencies(110.0, 100.0, 0.008);
        assert!(freq_comp.asymmetry_ratio() > 0.0);
        assert!(freq_comp.skew_factor > 0.0);

        // 3. VFA Stepper Harmonic Torque-Ripple Canceller
        let vfa = VfaStepperHarmonicCanceller::ad5m_gt2_default();
        assert_eq!(vfa.step_pitch_mm, 0.20);
        // Test periodicity: compensation at q, q + 0.20, q + 0.40 must be identical
        let c0 = vfa.compute_compensation_mm(0.05);
        let c1 = vfa.compute_compensation_mm(0.25);
        let c2 = vfa.compute_compensation_mm(0.45);
        assert!(abs_f32(c0 - c1) < 1e-5);
        assert!(abs_f32(c0 - c2) < 1e-5);

        // Test nanometer injection
        let pos_nm = 50_000_000i64; // 50 mm = 250 full steps
        let d_nm = vfa.compute_compensation_nm(pos_nm);
        let (adj_x, adj_y) = vfa.apply_compensation_xy_nm(pos_nm, pos_nm);
        assert_eq!(adj_x, pos_nm + d_nm);
        assert_eq!(adj_y, pos_nm + d_nm);

        // 4. ClosedLoopActiveVibrationDamper (Skyhook)
        let mut damper = ClosedLoopActiveVibrationDamper::ad5m_default();
        damper.reset();

        // When measured acceleration exceeds commanded acceleration, opposing velocity is produced
        let dv1 = damper.update_damping([500.0, -500.0], [0.0, 0.0], 0.00025);
        assert!(
            dv1[0] < 0.0,
            "Positive acceleration error must produce negative damping velocity"
        );
        assert!(
            dv1[1] > 0.0,
            "Negative acceleration error must produce positive damping velocity"
        );

        // Extreme acceleration error: output must clamp at max_correction_mm_s (12.0 mm/s)
        let mut dv_clamped = [0.0f32; 2];
        for _ in 0..100 {
            dv_clamped = damper.update_damping([100_000.0, -100_000.0], [0.0, 0.0], 0.00025);
        }
        assert_eq!(dv_clamped[0], -12.0);
        assert_eq!(dv_clamped[1], 12.0);

        // High-pass washout filter decays vibration velocity toward zero when error stops
        let mut dv_wash = [0.0f32; 2];
        for _ in 0..2000 {
            dv_wash = damper.update_damping([0.0, 0.0], [0.0, 0.0], 0.00025);
        }
        assert!(abs_f32(dv_wash[0]) < 0.05);
        assert!(abs_f32(dv_wash[1]) < 0.05);
    }

    #[test]
    fn test_shaper_autotune_and_glitch_free_fir_crossfade() {
        use super::input_shaper_bank::*;
        use super::shaper_autotune::*;

        // 1. Modal autotuning selection
        let sel = ShaperAutotuner::select(55.0, 0.06, 9000.0);
        assert!(sel.recommended_max_accel <= 9000.0);
        assert!(sel.recommended_max_accel > 500.0);
        assert!(sel.shaper_duration_sec > 0.0);
        assert!(sel.residual_vibration >= 0.0 && sel.residual_vibration < 0.15);

        // Check that all 6 candidate algorithms were evaluated
        assert_eq!(sel.candidates.len(), 6);
        for c in &sel.candidates {
            assert!(c.duration_sec > 0.0);
            assert!(c.recommended_max_accel > 0.0);
            assert!(c.score < f32::MAX);
        }

        // 2. Analytical residual vibration formula validation
        let zv_impulses = compute_shaper_impulses(ShaperAlgorithm::ZeroVibration, 50.0, 0.05);
        let v_at_fn = compute_residual_vibration(&zv_impulses, 50.0, 0.05);
        assert!(
            v_at_fn < 1e-4,
            "ZV residual vibration at exact design frequency must be ~0, got {}",
            v_at_fn
        );

        // Detuned frequency: residual vibration must rise
        let v_detuned = compute_residual_vibration(&zv_impulses, 65.0, 0.05);
        assert!(
            v_detuned > 0.10,
            "ZV residual vibration at 65 Hz must rise significantly, got {}",
            v_detuned
        );

        // 3. Glitch-free FIR tap hot-swap crossfade test on active controller
        let modal = SpatialModalMap::ad5m_default();
        let mut ctrl = ProactiveKinodynamicController::new(modal, 120.0, 0.035);

        // Create a moving trajectory with constant velocity 100 mm/s along X
        let mut window = [TrajectoryTick::default(); FULL_WINDOW];
        let base_x = 100.0f32;
        let v_x = 100.0f32; // 100 mm/s
        let nominal_step_nm = (v_x * DT_SEC * 1e6) as i64; // 25,000 nm per tick

        for (i, slot) in window.iter_mut().enumerate() {
            let dt = (i as i32 - HALF_WINDOW as i32) as f32 * DT_SEC;
            let x_pos = base_x + v_x * dt;
            *slot = TrajectoryTick {
                pos_nm: Vec2i64::new((x_pos * 1e6) as i64, 100_000_000),
                extruder_pos_nm: 0,
            };
        }

        // Prime pipeline
        let mut prev_cmd = ctrl.solve_tick_mut(&window);

        // Initiate crossfade to a distinctly different shaper (3HUMP_EI @ 35 Hz) over 80 ticks (20 ms)
        let new_shaper = ShaperAutotuner::select(35.0, 0.08, 5000.0);
        new_shaper.apply_to_controller(&mut ctrl, 80);
        assert!(ctrl.is_crossfading());

        let mut max_delta_step_nm = 0i64;

        // Step through crossfade over 80 ticks
        for tick in 1..=80 {
            // Advance trajectory window
            for (i, slot) in window.iter_mut().enumerate() {
                let dt = (i as i32 - HALF_WINDOW as i32 + tick) as f32 * DT_SEC;
                let x_pos = base_x + v_x * dt;
                *slot = TrajectoryTick {
                    pos_nm: Vec2i64::new((x_pos * 1e6) as i64, 100_000_000),
                    extruder_pos_nm: 0,
                };
            }

            let cmd = ctrl.solve_tick_mut(&window);
            let d_motor_a = (cmd.motor_a_nm - prev_cmd.motor_a_nm).abs();
            let step_deviation = (d_motor_a - nominal_step_nm).abs();
            if step_deviation > max_delta_step_nm {
                max_delta_step_nm = step_deviation;
            }
            prev_cmd = cmd;
        }

        // Crossfade completed
        assert!(!ctrl.is_crossfading());

        // Max per-tick step deviation must stay tightly bounded (< 1,000 nm, zero discontinuity spike)
        assert!(
            max_delta_step_nm < 1000,
            "Glitch-free hot-swap must keep per-tick step bounded, max deviation was {} nm",
            max_delta_step_nm
        );
    }

    #[test]
    fn test_pa_calibration_schedule_and_parabolic_fit() {
        use super::pa_calibration::*;
        use vectra_core::math::abs_f32;

        // 1. Line test schedule generation
        let line_sched = generate_pa_line_schedule(0.010, 0.080, 8, [15.0, 20.0], 60.0, 5.0);
        assert_eq!(line_sched.len(), 8);
        assert!((line_sched[0].k_value - 0.010).abs() < 1e-5);
        assert!((line_sched[7].k_value - 0.080).abs() < 1e-5);
        assert_eq!(line_sched[0].start_x, 15.0);
        assert_eq!(line_sched[0].end_x, 75.0);
        assert_eq!(line_sched[1].start_y, 25.0);

        // 2. Tower test schedule generation
        let tower_sched = generate_pa_tower_schedule(0.015, 0.075, 7, 35.0, 0.20);
        assert_eq!(tower_sched.len(), 7);
        assert!((tower_sched[0].k_value - 0.015).abs() < 1e-5);
        assert!((tower_sched[6].k_value - 0.075).abs() < 1e-5);
        assert_eq!(tower_sched[0].z_start_mm, 0.0);

        // 3. Least-squares parabolic fit on synthetic data with true minimum at K = 0.042
        // B(K) = 200.0 * (K - 0.042)^2 + 0.025
        let true_k = 0.042f32;
        let test_k_vals = [0.010, 0.020, 0.030, 0.040, 0.050, 0.060, 0.070, 0.080];
        let mut measurements = alloc::vec::Vec::new();
        for &k in &test_k_vals {
            let dk = k - true_k;
            let bulge = 200.0 * dk * dk + 0.025;
            measurements.push((k, bulge));
        }

        let fitted_k = fit_pressure_advance(&measurements);
        assert!(
            abs_f32(fitted_k - true_k) < 0.001,
            "Fitted PA K must match 0.042 within 0.001, got {}",
            fitted_k
        );

        // Degenerate / edge case testing
        let single_pt = [(0.035, 0.02)];
        assert_eq!(fit_pressure_advance(&single_pt), 0.035);

        let two_pts = [(0.030, 0.05), (0.050, 0.02)];
        assert_eq!(fit_pressure_advance(&two_pts), 0.050);
    }

    #[test]
    fn test_flow_calibration_outlier_rejection_and_clamping() {
        use super::flow_calibration::*;
        use vectra_core::math::abs_f32;

        // 1. Ideal nominal print
        let ideal_samples = [0.400, 0.402, 0.398, 0.401, 0.399];
        let report = estimate_extrusion_multiplier(1.00, 0.40, &ideal_samples);
        assert_eq!(report.outlier_count, 0);
        assert_eq!(report.inlier_count, 5);
        assert!(abs_f32(report.recommended_multiplier - 1.00) < 0.005);

        // 2. Over-extrusion (wall too thick -> multiplier should decrease)
        let thick_samples = [0.445, 0.448, 0.452, 0.446, 0.450];
        let report_thick = estimate_extrusion_multiplier(1.00, 0.40, &thick_samples);
        let expected_mult = 0.40 / 0.4482; // ~0.892
        assert!(abs_f32(report_thick.recommended_multiplier - expected_mult) < 0.01);
        assert!(report_thick.recommended_multiplier < 1.00);

        // 3. Outlier rejection (caliper slip reading 0.82 mm among 0.40 mm samples)
        let samples_with_slip = [0.401, 0.399, 0.402, 0.398, 0.400, 0.820];
        let report_outlier = estimate_extrusion_multiplier(1.00, 0.40, &samples_with_slip);
        assert_eq!(
            report_outlier.outlier_count, 1,
            "Must reject the 0.820 mm caliper slip reading"
        );
        assert_eq!(report_outlier.inlier_count, 5);
        assert!(abs_f32(report_outlier.effective_thickness_mm - 0.400) < 0.005);
        assert!(abs_f32(report_outlier.recommended_multiplier - 1.00) < 0.005);

        // 4. Clamping bounds [0.85, 1.10]
        let extreme_over = [0.65, 0.64, 0.66];
        let report_clamped_low = estimate_extrusion_multiplier(1.00, 0.40, &extreme_over);
        assert_eq!(
            report_clamped_low.recommended_multiplier,
            MIN_EXTRUSION_MULTIPLIER
        );

        let extreme_under = [0.25, 0.26, 0.25];
        let report_clamped_high = estimate_extrusion_multiplier(1.00, 0.40, &extreme_under);
        assert_eq!(
            report_clamped_high.recommended_multiplier,
            MAX_EXTRUSION_MULTIPLIER
        );
    }

    #[test]
    fn test_exact_grid_point_evaluation_4x4() {
        use crate::bed_mesh::*;
        let raw_z: [[f32; 4]; 4] = [
            [-0.150, -0.050, 0.020, 0.120],
            [-0.080, 0.010, 0.090, 0.180],
            [0.000, 0.060, 0.140, 0.220],
            [0.050, 0.110, 0.190, 0.280],
        ];

        let min_x = 10.0f32;
        let max_x = 210.0f32;
        let min_y = 10.0f32;
        let max_y = 210.0f32;

        let grid = BedMeshGrid::<4>::new(min_x, min_y, max_x, max_y, raw_z);
        let dx = (max_x - min_x) / 3.0;
        let dy = (max_y - min_y) / 3.0;

        for (i, row) in raw_z.iter().enumerate() {
            for (j, &expected) in row.iter().enumerate() {
                let x = min_x + i as f32 * dx;
                let y = min_y + j as f32 * dy;
                let evaluated = grid.interpolate_mesh(x, y);
                assert!(
                    (evaluated - expected).abs() < 1e-6,
                    "Exact 4x4 evaluation failed at grid node ({}, {}): expected {}, got {}",
                    i,
                    j,
                    expected,
                    evaluated
                );
            }
        }
    }

    #[test]
    fn test_exact_grid_point_evaluation_5x5() {
        use crate::bed_mesh::*;
        let raw_z: [[f32; 5]; 5] = [
            [-0.210, -0.120, -0.040, 0.030, 0.110],
            [-0.140, -0.060, 0.010, 0.080, 0.150],
            [-0.070, 0.000, 0.050, 0.120, 0.190],
            [-0.010, 0.050, 0.100, 0.160, 0.230],
            [0.060, 0.110, 0.150, 0.210, 0.280],
        ];

        let grid = BedMeshGrid::<5>::new(0.0, 0.0, 220.0, 220.0, raw_z);
        let dx = 220.0 / 4.0;
        let dy = 220.0 / 4.0;

        for (i, row) in raw_z.iter().enumerate() {
            for (j, &expected) in row.iter().enumerate() {
                let x = i as f32 * dx;
                let y = j as f32 * dy;
                let evaluated = grid.interpolate_mesh(x, y);
                assert!(
                    (evaluated - expected).abs() < 1e-6,
                    "Exact 5x5 evaluation failed at grid node ({}, {}): expected {}, got {}",
                    i,
                    j,
                    expected,
                    evaluated
                );
            }
        }
    }

    #[test]
    fn test_bed_mesh_boundary_clamping() {
        use crate::bed_mesh::*;
        let raw_z: [[f32; 4]; 4] = [
            [-0.100, -0.050, 0.000, 0.050],
            [-0.050, 0.000, 0.050, 0.100],
            [0.000, 0.050, 0.100, 0.150],
            [0.050, 0.100, 0.150, 0.200],
        ];
        let grid = BedMeshGrid::<4>::new(10.0, 10.0, 210.0, 210.0, raw_z);

        let val_neg = grid.interpolate_mesh(-50.0, -50.0);
        let val_origin = grid.interpolate_mesh(10.0, 10.0);
        assert_eq!(val_neg, val_origin);
        assert_eq!(val_neg, -0.100);

        let val_far = grid.interpolate_mesh(500.0, 500.0);
        let val_corner = grid.interpolate_mesh(210.0, 210.0);
        assert_eq!(val_far, val_corner);
        assert_eq!(val_far, 0.200);
    }

    #[test]
    fn test_bed_mesh_z_fade_attenuation() {
        use crate::bed_mesh::*;
        let raw_z: [[f32; 5]; 5] = [[0.200; 5]; 5];
        let grid = BedMeshGrid::<5>::new(0.0, 0.0, 220.0, 220.0, raw_z);

        assert_eq!(grid.z_fade_mm, 10.0);
        let corr_z0 = grid.correct_z(110.0, 110.0, 0.0);
        assert!((corr_z0 - 0.200).abs() < 1e-6);

        let corr_neg = grid.correct_z(110.0, 110.0, -0.5);
        assert!((corr_neg - 0.200).abs() < 1e-6);

        let corr_z5 = grid.correct_z(110.0, 110.0, 5.0);
        assert!((corr_z5 - 0.100).abs() < 1e-5);

        let corr_z10 = grid.correct_z(110.0, 110.0, 10.0);
        assert_eq!(corr_z10, 0.0);

        let corr_z15 = grid.correct_z(110.0, 110.0, 15.0);
        assert_eq!(corr_z15, 0.0);
    }

    #[test]
    fn test_bed_mesh_zero_drift_with_bresenham_accumulator() {
        use crate::bed_mesh::*;
        let raw_z: [[f32; 5]; 5] = [
            [-0.100, -0.050, 0.000, 0.050, 0.100],
            [-0.050, 0.000, 0.050, 0.100, 0.150],
            [0.000, 0.050, 0.100, 0.150, 0.200],
            [0.050, 0.100, 0.150, 0.200, 0.250],
            [0.100, 0.150, 0.200, 0.250, 0.300],
        ];
        let grid = BedMeshGrid::<5>::new(0.0, 0.0, 220.0, 220.0, raw_z);

        let start_x_nm = (10.0f64 * 1e6) as i64;
        let start_y_nm = (10.0f64 * 1e6) as i64;
        let start_z_nm = grid.apply_to_z_nm(10.0, 10.0, 0.2);
        let start_a_nm = start_x_nm + start_y_nm;
        let start_b_nm = start_x_nm - start_y_nm;

        let mut acc = BresenhamNanostepAccumulator {
            prev_a_nm: start_a_nm,
            prev_b_nm: start_b_nm,
            prev_z_nm: start_z_nm,
            rem_a_nm: 0,
            rem_b_nm: 0,
            rem_z_nm: 0,
        };

        let nm_per_xy = 12_500i64;
        let nm_per_z = 2_500i64;

        let mut total_steps_a = 0i64;
        let mut total_steps_b = 0i64;
        let mut total_steps_z = 0i64;

        let num_ticks = 10_000;
        let mut final_target_a = 0i64;
        let mut final_target_b = 0i64;
        let mut final_target_z = 0i64;

        for tick in 1..=num_ticks {
            let progress = tick as f32 / num_ticks as f32;
            let x_mm = 10.0 + 190.0 * progress;
            let y_mm = 10.0 + 190.0 * progress;
            let nominal_z_mm = 0.2 + 1.0 * progress;

            let target_x_nm = (x_mm as f64 * 1e6) as i64;
            let target_y_nm = (y_mm as f64 * 1e6) as i64;
            let target_a_nm = target_x_nm + target_y_nm;
            let target_b_nm = target_x_nm - target_y_nm;
            let target_z_nm = grid.apply_to_z_nm(x_mm, y_mm, nominal_z_mm);

            let (sa, sb, sz) = acc.step_delta_microsteps(
                target_a_nm,
                target_b_nm,
                target_z_nm,
                nm_per_xy,
                nm_per_z,
            );

            total_steps_a += sa as i64;
            total_steps_b += sb as i64;
            total_steps_z += sz as i64;

            if tick == num_ticks {
                final_target_a = target_a_nm;
                final_target_b = target_b_nm;
                final_target_z = target_z_nm;
            }
        }

        let stepped_a = start_a_nm + total_steps_a * nm_per_xy + acc.rem_a_nm;
        let stepped_b = start_b_nm + total_steps_b * nm_per_xy + acc.rem_b_nm;
        let stepped_z = start_z_nm + total_steps_z * nm_per_z + acc.rem_z_nm;

        assert_eq!(stepped_a, final_target_a);
        assert_eq!(stepped_b, final_target_b);
        assert_eq!(stepped_z, final_target_z);
    }

    #[test]
    fn test_bed_mesh_from_nanometers() {
        use crate::bed_mesh::*;
        let mut z_nm = [[0i64; 5]; 5];
        z_nm[0][0] = -8_500;
        z_nm[2][2] = 45_000;
        z_nm[4][4] = 120_000;

        let grid = BedMeshGrid::<5>::from_nanometers(0.0, 0.0, 220.0, 220.0, z_nm);
        assert!((grid.interpolate_mesh(0.0, 0.0) - (-0.0085)).abs() < 1e-6);
        assert!((grid.interpolate_mesh(110.0, 110.0) - 0.0450).abs() < 1e-6);
        assert!((grid.interpolate_mesh(220.0, 220.0) - 0.1200).abs() < 1e-6);
    }

    #[test]
    fn test_hann_crossfade_exact_endpoints_and_midpoint() {
        use super::proactive_controller::{ProactiveKinodynamicController, CROSSFADE_TICKS_20MS};

        let total = CROSSFADE_TICKS_20MS; // 80 ticks = 20 ms
        assert_eq!(total, 80);

        // 1. Exact endpoint m=0 must be 0.0
        let w_0 = ProactiveKinodynamicController::hann_crossfade_weight(0, total);
        assert_eq!(
            w_0, 0.0,
            "At m=0, Hann crossfade weight must be exactly 0.0"
        );

        // 2. Exact midpoint m=40 must be 0.5
        let w_mid = ProactiveKinodynamicController::hann_crossfade_weight(40, total);
        assert!(
            (w_mid - 0.5).abs() < 1e-6,
            "At m=40 (halfway), Hann crossfade weight must be 0.5, got {}",
            w_mid
        );

        // 3. Exact endpoint m=80 must be 1.0
        let w_80 = ProactiveKinodynamicController::hann_crossfade_weight(80, total);
        assert_eq!(
            w_80, 1.0,
            "At m=80, Hann crossfade weight must be exactly 1.0"
        );

        // 4. Beyond boundary clamping
        let w_beyond = ProactiveKinodynamicController::hann_crossfade_weight(85, total);
        assert_eq!(w_beyond, 1.0, "Indices >= total must clamp to 1.0");

        // 5. Monotonic progression across all 80 ticks
        let mut prev = 0.0f32;
        for m in 1..=total {
            let curr = ProactiveKinodynamicController::hann_crossfade_weight(m, total);
            assert!(
                curr >= prev,
                "Hann crossfade must be monotonically non-decreasing: w[{}] = {} < w[{}] = {}",
                m,
                curr,
                m - 1,
                prev
            );
            assert!(curr <= 1.0, "Weight must never exceed 1.0");
            prev = curr;
        }
    }

    #[test]
    fn test_hann_crossfade_c1_derivative_zero_at_boundaries() {
        use super::proactive_controller::{ProactiveKinodynamicController, CROSSFADE_TICKS_20MS};

        let total = CROSSFADE_TICKS_20MS; // 80

        // 1. Analytical derivative at boundaries must be 0.0 (zero jerk)
        let dw_0 = ProactiveKinodynamicController::hann_crossfade_derivative(0, total);
        let dw_80 = ProactiveKinodynamicController::hann_crossfade_derivative(80, total);
        assert_eq!(dw_0, 0.0, "dw/dm at m=0 must be exactly 0.0");
        assert_eq!(dw_80, 0.0, "dw/dm at m=80 must be exactly 0.0");

        // 2. Midpoint derivative matches analytical peak: pi / (2 * 80) = pi / 160
        let dw_mid = ProactiveKinodynamicController::hann_crossfade_derivative(40, total);
        let expected_dw_mid = 0.5 * core::f32::consts::PI / (total as f32);
        assert!(
            (dw_mid - expected_dw_mid).abs() < 1e-5,
            "Midpoint derivative must match theoretical peak"
        );

        // 3. Discrete step slope at boundaries confirms smooth C1 curvature
        let delta_start = ProactiveKinodynamicController::hann_crossfade_weight(1, total)
            - ProactiveKinodynamicController::hann_crossfade_weight(0, total);
        let delta_end = ProactiveKinodynamicController::hann_crossfade_weight(80, total)
            - ProactiveKinodynamicController::hann_crossfade_weight(79, total);

        assert!(
            delta_start < 0.0004,
            "Initial step slope must be tiny (< 0.04% transition): got {}",
            delta_start
        );
        assert!(
            delta_end < 0.0004,
            "Final step slope must be tiny (< 0.04% transition): got {}",
            delta_end
        );
        assert!(
            (delta_start - delta_end).abs() < 1e-6,
            "Hann window discrete steps must be symmetric"
        );
    }

    #[test]
    fn test_hann_crossfade_preserves_unity_dc_gain_every_tick() {
        use super::proactive_controller::{
            ProactiveKinodynamicController, SpatialModalMap, CROSSFADE_TICKS_20MS, HALF_WINDOW,
        };

        let modal = SpatialModalMap::ad5m_default();
        let mut ctrl = ProactiveKinodynamicController::new(modal, 62.5, 0.035);

        // Baseline kernel DC gain must be ~1.0
        let g0 = ctrl.kernel_dc_gain();
        assert!(
            (g0 - 1.0).abs() < 1e-5,
            "Initial kernel DC gain must be 1.0, got {}",
            g0
        );

        // Target kernel at 47.0 Hz (AD5M Y-axis modal peak)
        let target_ctrl = ProactiveKinodynamicController::new(modal, 47.0, 0.035);
        let target_kernel = *target_ctrl.active_kernel();

        // Start 20 ms Hann crossfade
        ctrl.start_crossfade_20ms(target_kernel);
        assert!(ctrl.is_crossfading());

        // Step through all 80 ticks and verify unity DC gain at every tick
        for tick in 1..=CROSSFADE_TICKS_20MS {
            ctrl.step_crossfade();
            let gain = ctrl.kernel_dc_gain();
            assert!(
                (gain - 1.0).abs() < 1e-5,
                "DC gain violated at tick {}: got {}",
                tick,
                gain
            );
        }

        // Crossfade complete
        assert!(!ctrl.is_crossfading());

        // Kernel must equal target kernel bit-accurately
        let active = ctrl.active_kernel();
        for k in 0..=HALF_WINDOW {
            assert!(
                (active[k] - target_kernel[k]).abs() < 1e-6,
                "Tap {} did not reach target kernel value",
                k
            );
        }
    }

    #[test]
    fn test_hann_crossfade_rapid_repeated_triggers_stability() {
        use super::proactive_controller::{
            ProactiveKinodynamicController, SpatialModalMap, HALF_WINDOW,
        };

        let modal = SpatialModalMap::ad5m_default();
        let mut ctrl = ProactiveKinodynamicController::new(modal, 60.0, 0.035);

        let frequencies = [45.0, 70.0, 35.0, 80.0, 50.0, 65.0, 40.0, 75.0];
        let mut trigger_idx = 0;

        // Rapid interruptions every 7 ticks across 350 cycles
        for tick in 0..350 {
            if tick % 7 == 0 {
                let f = frequencies[trigger_idx % frequencies.len()];
                let new_target = ProactiveKinodynamicController::new(modal, f, 0.035);
                ctrl.start_crossfade_20ms(*new_target.active_kernel());
                trigger_idx += 1;
            }

            let prev_k = *ctrl.active_kernel();
            ctrl.step_crossfade();
            let curr_k = *ctrl.active_kernel();

            // 1. DC gain invariant
            let gain = ctrl.kernel_dc_gain();
            assert!(
                (gain - 1.0).abs() < 1e-5,
                "DC gain drifted during rapid interrupt at tick {}: {}",
                tick,
                gain
            );

            // 2. No discontinuity spike between adjacent ticks
            for k in 0..=HALF_WINDOW {
                let d = (curr_k[k] - prev_k[k]).abs();
                assert!(
                    d < 0.02,
                    "Discontinuity spike at tap {} tick {}: jump = {}",
                    k,
                    tick,
                    d
                );
            }
        }

        // Allow final crossfade to complete cleanly
        while ctrl.is_crossfading() {
            ctrl.step_crossfade();
            assert!((ctrl.kernel_dc_gain() - 1.0).abs() < 1e-5);
        }
        assert!(!ctrl.is_crossfading());
    }

    #[test]
    fn test_pillar3_continuous_2d_spatial_modal_map_and_centered_zvd_morphing() {
        use super::input_shaper_bank::{
            synthesize_161tap_centered_zvd_fir, SPATIAL_FIR_HALF_DELAY, SPATIAL_FIR_TAPS,
        };
        use super::proactive_controller::eval_corexy_spatial_modal_tensor;
        use super::vibration_control::{
            compute_skyhook_tmc2209_irun_command, step_spatial_modal_shaper_and_skyhook,
            SpatialModalShaperState,
        };

        // 1. Verify continuous 2D spatial stiffness tensor K(x,y) and frequencies across 220x220 mm bed
        let center = eval_corexy_spatial_modal_tensor(110.0, 110.0);
        assert!(
            (center.f_mode1_hz - 53.29).abs() < 0.05,
            "Bed center (110, 110) Mode 1 frequency must match 53.29 Hz, got {}",
            center.f_mode1_hz
        );
        assert!(
            (center.f_mode2_hz - 34.68).abs() < 0.05,
            "Bed center (110, 110) Mode 2 frequency must match 34.68 Hz, got {}",
            center.f_mode2_hz
        );
        assert!(
            center.k_xy_n_m.abs() < 1e-2,
            "Off-diagonal coupling K_xy must vanish at bed center (110, 110)"
        );

        let front_left = eval_corexy_spatial_modal_tensor(0.0, 0.0);
        assert!(
            (front_left.f_mode1_hz - 60.05).abs() < 0.05,
            "Front-left (0, 0) Mode 1 frequency must match 60.05 Hz, got {}",
            front_left.f_mode1_hz
        );
        assert!(
            (front_left.f_mode2_hz - 36.62).abs() < 0.05,
            "Front-left (0, 0) Mode 2 frequency must match 36.62 Hz, got {}",
            front_left.f_mode2_hz
        );
        assert!(
            (front_left.k_xy_n_m * 1e-3 - 11.44).abs() < 0.05,
            "Front-left (0, 0) K_xy must match +11.44 N/mm, got {}",
            front_left.k_xy_n_m * 1e-3
        );

        let rear_right = eval_corexy_spatial_modal_tensor(220.0, 220.0);
        assert!(
            (rear_right.f_mode1_hz - 51.85).abs() < 0.05,
            "Rear-right (220, 220) Mode 1 frequency must match 51.85 Hz, got {}",
            rear_right.f_mode1_hz
        );
        assert!(
            (rear_right.f_mode2_hz - 32.88).abs() < 0.05,
            "Rear-right (220, 220) Mode 2 frequency must match 32.88 Hz, got {}",
            rear_right.f_mode2_hz
        );

        // 2. Verify 161-tap centered ZVD Cubic Lagrange FIR algebraic invariants:
        // Partition of unity (sum == 1.0) and invariant 20.0 ms group delay (80.0 ticks)
        for &f_test in &[32.88f32, 34.68, 45.0, 53.29, 60.05] {
            let h = synthesize_161tap_centered_zvd_fir(f_test, 0.045);
            let mut sum = 0.0f32;
            let mut first_moment = 0.0f32;
            for (k, &tap) in h.iter().enumerate() {
                sum += tap;
                first_moment += (k as f32) * tap;
            }
            assert!(
                (sum - 1.0).abs() < 1e-5,
                "Partition of unity violated at {} Hz: sum = {}",
                f_test,
                sum
            );
            assert!(
                (first_moment - SPATIAL_FIR_HALF_DELAY as f32).abs() < 1e-3,
                "Invariant group delay (80 ticks / 20.0 ms) violated at {} Hz: centroid = {}",
                f_test,
                first_moment
            );
        }

        // 3. Verify glitch-free spatial morphing across diagonal trajectory from (0,0) to (220,220)
        let mut st = SpatialModalShaperState::new();
        for _ in 0..SPATIAL_FIR_TAPS {
            let _ = step_spatial_modal_shaper_and_skyhook(
                &mut st,
                0.0,
                0.0,
                [150.0, 150.0, 0.5, 12.0],
                [0.0, 0.0],
                0.25,
            );
        }
        // Now move across the workspace while keeping constant reference velocity [150, 150, 0.5, 12.0]:
        // Because of partition of unity and invariant 20 ms group delay, shaped velocity must stay exactly [150, 150, 0.5, 12.0]
        // with zero velocity spikes!
        for step in 0..220 {
            let pos = step as f32;
            let out = step_spatial_modal_shaper_and_skyhook(
                &mut st,
                pos,
                pos,
                [150.0, 150.0, 0.5, 12.0],
                [0.0, 0.0],
                0.25,
            );
            assert!(
                (out[0] - 150.0).abs() < 1e-3 && (out[1] - 150.0).abs() < 1e-3,
                "Glitch-free spatial morphing produced velocity spike at ({}, {}): {:?}",
                pos,
                pos,
                out
            );
            assert!((out[2] - 0.5).abs() < 1e-5);
            assert!((out[3] - 12.0).abs() < 1e-5);
        }

        // 4. Verify Kalman filter fusion & TMC2209 current boost command generation
        let kalman_res = st.fuse_kalman_accel_residual([1200.0, -800.0]);
        assert!(kalman_res[0] > 0.0 && kalman_res[1] < 0.0);
        let (reg_a, reg_b) = compute_skyhook_tmc2209_irun_command(22, 16, 8, [6.0, 2.0]);
        assert!(reg_a > ((8 << 16) | (22 << 8) | 16));
        assert!(reg_b > ((8 << 16) | (22 << 8) | 16));
    }

    #[test]
    fn test_pillar2_carreau_yasuda_barus_swell_and_differential_flatness() {
        use super::melt_pool_physics::{
            compute_proactive_extruder_flatness, FixedPointRheologyLut, RheologyProfile,
        };
        use super::proactive_controller::{
            ProactiveKinodynamicController, SpatialModalMap, TrajectoryTick, Vec2i64, DT_SEC,
            FULL_WINDOW, HALF_WINDOW,
        };
        use vectra_core::fixed_point::FixedQ16_16;

        let prof = RheologyProfile::ad5m_pla_default();
        let temp_k = 483.15; // 210 C reference

        // 1. Verify Table in RESEARCH_SPEC.md Section 2.2:
        // At Q = 8.0 mm^3/s (AD5M calibration point):
        // Secant advance time tau_secant ~ 35.00 ms, Tangent flatness gain tau_diff ~ 13.89 ms (2.52x ratio!)
        let out_8 = compute_proactive_extruder_flatness(&prof, 8.0, 0.0, 0.0, temp_k, 0.0);
        let tau_sec_ms_8 = out_8.tau_secant_sec * 1e3;
        let tau_diff_ms_8 = out_8.tau_diff_sec * 1e3;
        assert!(
            (tau_sec_ms_8 - 35.00).abs() < 0.25,
            "At 8.0 mm^3/s, secant advance time must be ~35.00 ms, got {} ms",
            tau_sec_ms_8
        );
        assert!(
            (tau_diff_ms_8 - 13.89).abs() < 0.25,
            "At 8.0 mm^3/s, tangent flatness advance time must be ~13.89 ms, got {} ms",
            tau_diff_ms_8
        );

        // At Q = 2.0 mm^3/s: Barus die swell B ~ 1.3204, tau_diff ~ 31.55 ms
        let out_2 = compute_proactive_extruder_flatness(&prof, 2.0, 0.0, 0.0, temp_k, 0.0);
        assert!((out_2.die_swell_ratio - 1.3204).abs() < 0.01);
        assert!((out_2.tau_diff_sec * 1e3 - 31.55).abs() < 0.5);

        // At Q = 30.0 mm^3/s: Barus die swell B ~ 1.7007, Delta P ~ 2.71 MPa
        let out_30 = compute_proactive_extruder_flatness(&prof, 30.0, 0.0, 0.0, temp_k, 0.0);
        assert!((out_30.die_swell_ratio - 1.7007).abs() < 0.01);
        assert!((out_30.delta_p_pa * 1e-6 - 2.71).abs() < 0.05);

        // 2. Verify FixedPointRheologyLut O(1) fast lookup matches analytical values
        let lut = FixedPointRheologyLut::from_profile(&prof, temp_k);
        let (tau_us_8, swell_q16_8) = lut.sample_fast(FixedQ16_16::from_f32(8.0));
        assert!((tau_us_8 as f64 - out_8.tau_diff_sec * 1e6).abs() < 50.0);
        assert!((swell_q16_8.to_f32() as f64 - out_8.die_swell_ratio).abs() < 1e-3);

        // 3. Verify proactive controller differential flatness extrusion lead
        let modal = SpatialModalMap::ad5m_default();
        let ctrl = ProactiveKinodynamicController::new(modal, 120.0, 0.035);
        let mut window = [TrajectoryTick::default(); FULL_WINDOW];
        for (i, slot) in window.iter_mut().enumerate() {
            let dt = (i as i32 - HALF_WINDOW as i32) as f32 * DT_SEC;
            let e_mm = 5.0 + 3.5 * dt + 50.0 * dt * dt; // Accelerating extrusion
            *slot = TrajectoryTick {
                pos_nm: Vec2i64::new(110_000_000, 110_000_000),
                extruder_pos_nm: (e_mm * 1e6) as i64,
            };
        }
        let (cmd, flat_out) =
            ctrl.solve_tick_with_non_newtonian_flatness(&window, &prof, temp_k, 0.0);
        assert!(cmd.extruder_cmd_nm > 5_000_000);
        assert!(flat_out.delta_p_pa > 1.0e6);
        assert!(flat_out.e_vel_mms > 3.5);
    }

    #[test]
    fn test_pillar1_taylor_horner_convergence_and_gl3_refinement() {
        use super::spline_evaluator::{
            eval_gl3_arc_length, eval_taylor_arc_length_step,
            step_quintic_arc_length_tick_gl3_newton, KinodynamicTickInput, QuinticSplineState,
        };

        // Simulated high-curvature 3D quintic spline segment (RESEARCH_SPEC.md Section 1.3)
        let x_c = [0.0f32, 100.0, 20.0, -15.0, 5.0, 2.0];
        let y_c = [0.0f32, 0.0, 50.0, -30.0, 10.0, -4.0];
        let z_c = [0.0f32, 10.0, 0.0, 5.0, -2.0, 1.0];
        let area_c = [0.08f32, 0.0, 0.0, 0.0, 0.0, 0.0];

        let mut state = QuinticSplineState {
            x_c,
            y_c,
            z_c,
            area_c,
            u_curr: 0.25,
            s_rem_mm: 50.0,
        };

        let kin = KinodynamicTickInput::new(300.0, 15_000.0, 500_000.0, 0.0, 0.0, 0.00025);

        let target_ds = kin.target_delta_s();
        // target_ds = 300*0.00025 + 0.5*15000*(0.00025)^2 + (1/6)*500000*(0.00025)^3 = 0.075470052083 mm
        assert!((target_ds - 0.075470052083).abs() < 1e-11);

        // Evaluate candidate u across expansion orders 1..=5
        let u_cand_1 = eval_taylor_arc_length_step(&state, &kin, 1);
        let u_cand_2 = eval_taylor_arc_length_step(&state, &kin, 2);
        let u_cand_3 = eval_taylor_arc_length_step(&state, &kin, 3);
        let u_cand_4 = eval_taylor_arc_length_step(&state, &kin, 4);
        let u_cand_5 = eval_taylor_arc_length_step(&state, &kin, 5);

        // Compute actual physical arc length traversed via 3-point Gauss-Legendre quadrature
        let ds_1 = eval_gl3_arc_length(&x_c, &y_c, &z_c, state.u_curr, u_cand_1);
        let ds_2 = eval_gl3_arc_length(&x_c, &y_c, &z_c, state.u_curr, u_cand_2);
        let ds_3 = eval_gl3_arc_length(&x_c, &y_c, &z_c, state.u_curr, u_cand_3);
        let ds_4 = eval_gl3_arc_length(&x_c, &y_c, &z_c, state.u_curr, u_cand_4);
        let ds_5 = eval_gl3_arc_length(&x_c, &y_c, &z_c, state.u_curr, u_cand_5);

        let err_1 = (ds_1 - target_ds).abs() / target_ds;
        let err_2 = (ds_2 - target_ds).abs() / target_ds;
        let err_3 = (ds_3 - target_ds).abs() / target_ds;
        let err_4 = (ds_4 - target_ds).abs() / target_ds;
        let err_5 = (ds_5 - target_ds).abs() / target_ds;

        // 1. Verify strict monotonic convergence across Taylor expansion orders
        assert!(err_1 > err_2, "Order 2 error must be lower than Order 1");
        assert!(err_2 > err_3, "Order 3 error must be lower than Order 2");
        assert!(err_3 > err_4, "Order 4 error must be lower than Order 3");
        assert!(err_4 > err_5, "Order 5 error must be lower than Order 4");

        // 2. Verify error magnitude bounds (RESEARCH_SPEC.md lines 582-620)
        assert!(
            err_1 < 1e-2,
            "1st-order relative error must be < 1e-2, got {}",
            err_1
        );
        assert!(
            err_2 < 1e-4,
            "2nd-order relative error must be < 1e-4, got {}",
            err_2
        );
        assert!(
            err_3 < 1e-7,
            "3rd-order relative error must be < 1e-7, got {}",
            err_3
        );
        assert!(
            err_4 < 1e-9,
            "4th-order relative error must be < 1e-9, got {}",
            err_4
        );
        assert!(
            err_5 < 1e-12,
            "5th-order relative error must be < 1e-12, got {}",
            err_5
        );

        // 3. Verify 1-step 3-point Gauss-Legendre Newton-Raphson refinement reaches machine precision
        let out_gl3 = step_quintic_arc_length_tick_gl3_newton(&mut state, &kin);
        let ds_gl3 = eval_gl3_arc_length(&x_c, &y_c, &z_c, 0.25, out_gl3.u_next);
        let err_gl3 = (ds_gl3 - target_ds).abs() / target_ds;
        assert!(
            err_gl3 < 1e-13,
            "1-Step GL3 Newton-Raphson must reach machine epsilon, got {}",
            err_gl3
        );
    }

    #[test]
    fn test_pillar1_closed_form_curvature_and_kinodynamic_velocity_ceiling() {
        use super::spline_evaluator::{
            eval_kinodynamic_velocity_ceiling, eval_quintic_curvature_and_speed, KinodynamicLimits,
            QuinticSplineState,
        };

        // 1. Analytical Curvature on known circle of radius R = 25.0 mm in XY plane
        // Jet at u=0: x(0) = 25, x'(0) = 0, x''(0) = -4*pi^2*R
        //            y(0) = 0, y'(0) = 2*pi*R, y''(0) = 0
        let pi = core::f32::consts::PI;
        let r = 25.0f32;
        let x_c = [r, 0.0, -2.0 * pi * pi * r, 0.0, 0.0, 0.0];
        let y_c = [0.0, 2.0 * pi * r, 0.0, 0.0, 0.0, 0.0];
        let z_c = [0.0; 6];
        let area_c = [0.10f32, 0.0, 0.0, 0.0, 0.0, 0.0];

        let state_circle = QuinticSplineState {
            x_c,
            y_c,
            z_c,
            area_c,
            u_curr: 0.0,
            s_rem_mm: 100.0,
        };

        let (kappa_circ, speed_circ) = eval_quintic_curvature_and_speed(&state_circle, 0.0);
        let expected_kappa = 1.0 / (r as f64); // 0.040 rad/mm
        assert!(
            (kappa_circ - expected_kappa).abs() < 1e-6,
            "Circle curvature must be approximately 1/R = {}, got {}",
            expected_kappa,
            kappa_circ
        );
        let expected_speed = (2.0 * pi * r) as f64;
        assert!((speed_circ - expected_speed).abs() < 1e-6);

        // 2. Analytical Curvature on known 3D Helix of radius R = 25.0 mm and pitch parameter p = 5.0 mm
        // kappa_helix = R / (R^2 + p^2)
        let p = 5.0f32;
        let z_c_helix = [0.0, 2.0 * pi * p, 0.0, 0.0, 0.0, 0.0];
        let state_helix = QuinticSplineState {
            x_c,
            y_c,
            z_c: z_c_helix,
            area_c,
            u_curr: 0.0,
            s_rem_mm: 100.0,
        };
        let (kappa_helix, _) = eval_quintic_curvature_and_speed(&state_helix, 0.0);
        let expected_helix_kappa = (r as f64) / ((r * r + p * p) as f64); // 25 / 650 = 0.0384615...
        assert!(
            (kappa_helix - expected_helix_kappa).abs() < 1e-6,
            "Helix curvature must be R/(R^2+p^2) = {}, got {}",
            expected_helix_kappa,
            kappa_helix
        );

        // 3. Kinodynamic Velocity Ceiling Pointwise Intersections
        let limits_default = KinodynamicLimits::ad5m_default();
        let res_default = eval_kinodynamic_velocity_ceiling(&state_circle, 0.0, &limits_default);

        // Centripetal acceleration limit: sqrt(20,000 / 0.04) = sqrt(500,000) = 707.10 mm/s
        assert!((res_default.v_centripetal_accel_limit - 707.10678).abs() < 1e-2);
        // Centripetal jerk limit: cbrt(1,000,000 / 0.04^2) = cbrt(625,000,000) = 854.98 mm/s
        assert!((res_default.v_centripetal_jerk_limit - 854.98797).abs() < 1e-2);
        // Volumetric flow limit: 35.0 / 0.10 = 350.0 mm/s
        assert!((res_default.v_volumetric_limit - 350.0).abs() < 1e-4);
        // At u=0, motion is purely in Y direction (tx = 0, ty = 1), so |tx + ty| = 1 and |tx - ty| = 1
        // Motor A and B limits = 600.0 / 1.0 = 600.0 mm/s
        assert!((res_default.v_motor_a_limit - 600.0).abs() < 1e-4);
        assert!((res_default.v_motor_b_limit - 600.0).abs() < 1e-4);

        // Active ceiling should be volumetric: ~350.0 mm/s
        assert!((res_default.v_max_mms - 350.0).abs() < 1e-4);

        // Now constrain by centripetal acceleration: a_n_max = 1,000 mm/s^2 -> sqrt(1000/0.04) = 158.11 mm/s
        let mut limits_acc = limits_default;
        limits_acc.a_n_max_mms2 = 1_000.0;
        let res_acc = eval_kinodynamic_velocity_ceiling(&state_circle, 0.0, &limits_acc);
        assert!((res_acc.v_max_mms - 158.11388).abs() < 1e-2);

        // Now constrain by centripetal jerk: j_n_max = 5,000 mm/s^3 -> cbrt(5000/0.04^2) = 146.20 mm/s
        let mut limits_jerk = limits_default;
        limits_jerk.j_n_max_mms3 = 5_000.0;
        let res_jerk = eval_kinodynamic_velocity_ceiling(&state_circle, 0.0, &limits_jerk);
        assert!((res_jerk.v_max_mms - 146.20088).abs() < 1e-2);

        // Now constrain by CoreXY motor speed: v_motor_max = 200 mm/s -> 200 mm/s
        let mut limits_motor = limits_default;
        limits_motor.v_motor_max_mms = 200.0;
        let res_motor = eval_kinodynamic_velocity_ceiling(&state_circle, 0.0, &limits_motor);
        assert!((res_motor.v_max_mms - 200.0).abs() < 1e-4);
    }

    #[test]
    fn test_pillar1_pentadiagonal_c4_bspline_knot_continuity() {
        use super::lookahead_planner::solve_pentadiagonal_c4_bspline_segments;

        // 6 spatial waypoints producing 5 contiguous C^4 quintic spline segments
        let waypoints = [
            [0.0f32, 0.0, 0.0],
            [15.0, 25.0, 2.0],
            [40.0, 45.0, 8.0],
            [75.0, 30.0, 12.0],
            [110.0, 15.0, 10.0],
            [150.0, 0.0, 0.0],
        ];

        let segs = solve_pentadiagonal_c4_bspline_segments(&waypoints);
        assert_eq!(segs.len(), 5);

        // 1. Verify exact waypoint knot interpolation at P_k(0) and P_{N-1}(1)
        for k in 0..5 {
            let p0 = segs[k].eval_pos(0.0);
            for ax in 0..3 {
                assert!(
                    (p0[ax] - waypoints[k][ax]).abs() < 1e-4,
                    "Knot {} axis {} expected {}, got {}",
                    k,
                    ax,
                    waypoints[k][ax],
                    p0[ax]
                );
            }
        }
        let p_end = segs[4].eval_pos(1.0);
        for ax in 0..3 {
            assert!(
                (p_end[ax] - waypoints[5][ax]).abs() < 1e-4,
                "Final knot axis {} expected {}, got {}",
                ax,
                waypoints[5][ax],
                p_end[ax]
            );
        }

        // 2. Verify C^0, C^1, C^2, C^3, C^4 derivative continuity across all segment boundaries
        for k in 0..4 {
            let seg_curr = &segs[k];
            let seg_next = &segs[k + 1];

            let p_curr = seg_curr.eval_pos(1.0);
            let p_next = seg_next.eval_pos(0.0);
            let v_curr = seg_curr.eval_vel(1.0);
            let v_next = seg_next.eval_vel(0.0);
            let a_curr = seg_curr.eval_acc(1.0);
            let a_next = seg_next.eval_acc(0.0);
            let j_curr = seg_curr.eval_jerk(1.0);
            let j_next = seg_next.eval_jerk(0.0);
            let s_curr = seg_curr.eval_snap(1.0);
            let s_next = seg_next.eval_snap(0.0);

            for ax in 0..3 {
                // C^0 continuity (position)
                assert!(
                    (p_curr[ax] - p_next[ax]).abs() < 1e-4,
                    "C^0 discontinuity at junction {}: curr={}, next={}",
                    k,
                    p_curr[ax],
                    p_next[ax]
                );
                // C^1 continuity (velocity)
                assert!(
                    (v_curr[ax] - v_next[ax]).abs() < 1e-4,
                    "C^1 discontinuity at junction {}: curr={}, next={}",
                    k,
                    v_curr[ax],
                    v_next[ax]
                );
                // C^2 continuity (acceleration)
                assert!(
                    (a_curr[ax] - a_next[ax]).abs() < 1e-4,
                    "C^2 discontinuity at junction {}: curr={}, next={}",
                    k,
                    a_curr[ax],
                    a_next[ax]
                );
                // C^3 continuity (jerk)
                assert!(
                    (j_curr[ax] - j_next[ax]).abs() < 1e-4,
                    "C^3 discontinuity at junction {}: curr={}, next={}",
                    k,
                    j_curr[ax],
                    j_next[ax]
                );
                // C^4 continuity (snap)
                assert!(
                    (s_curr[ax] - s_next[ax]).abs() < 1e-3,
                    "C^4 discontinuity at junction {}: curr={}, next={}",
                    k,
                    s_curr[ax],
                    s_next[ax]
                );
            }
        }
    }

    #[test]
    fn test_pillar3_modal_map_symmetry_and_table_verification() {
        use super::proactive_controller::eval_corexy_spatial_modal_tensor;
        use vectra_core::math::atan2_f32;

        // Exact audited points from RESEARCH_SPEC.md Section 3.1 (line 1704)
        // (x_mm, y_mm, fx_hz, fy_hz, theta_deg, Kxx_n_mm, Kxy_n_mm)
        let audit_table = [
            (110.0f32, 110.0f32, 53.29, 34.68, 0.00, 47.77, 0.00),
            (0.0, 110.0, 57.37, 36.53, 0.00, 55.36, 0.00),
            (110.0, 0.0, 54.59, 34.95, 4.75, 49.65, 5.71),
            (55.0, 165.0, 55.47, 35.67, -3.01, 51.57, -3.79),
            (220.0, 0.0, 51.85, 32.88, 2.28, 45.13, 2.65),
            (220.0, 220.0, 51.85, 32.88, -2.28, 45.13, -2.65),
            (0.0, 0.0, 60.05, 36.62, 7.21, 59.22, 11.44),
            (0.0, 220.0, 60.05, 36.62, -7.21, 59.22, -11.44),
        ];

        let rad_to_deg = 180.0 / core::f32::consts::PI;

        for &(x, y, exp_fx, exp_fy, exp_th, exp_kxx, exp_kxy) in &audit_table {
            let tensor = eval_corexy_spatial_modal_tensor(x, y);
            let theta_deg = atan2_f32(tensor.sin_theta, tensor.cos_theta) * rad_to_deg;
            let kxx_n_mm = tensor.k_xx_n_m * 1e-3;
            let kxy_n_mm = tensor.k_xy_n_m * 1e-3;

            assert!(
                (tensor.f_mode1_hz - exp_fx).abs() < 0.05,
                "Point ({}, {}): Mode 1 fx expected {}, got {}",
                x,
                y,
                exp_fx,
                tensor.f_mode1_hz
            );
            assert!(
                (tensor.f_mode2_hz - exp_fy).abs() < 0.05,
                "Point ({}, {}): Mode 2 fy expected {}, got {}",
                x,
                y,
                exp_fy,
                tensor.f_mode2_hz
            );
            assert!(
                (theta_deg - exp_th).abs() < 0.05,
                "Point ({}, {}): Modal tilt theta expected {} deg, got {} deg",
                x,
                y,
                exp_th,
                theta_deg
            );
            assert!(
                (kxx_n_mm - exp_kxx).abs() < 0.05,
                "Point ({}, {}): Kxx expected {} N/mm, got {} N/mm",
                x,
                y,
                exp_kxx,
                kxx_n_mm
            );
            assert!(
                (kxy_n_mm - exp_kxy).abs() < 0.05,
                "Point ({}, {}): Kxy expected {} N/mm, got {} N/mm",
                x,
                y,
                exp_kxy,
                kxy_n_mm
            );
        }

        // 2. Verify Mirror Symmetry Across Y = 110 mm
        let fl = eval_corexy_spatial_modal_tensor(0.0, 0.0);
        let rl = eval_corexy_spatial_modal_tensor(0.0, 220.0);
        assert!((fl.f_mode1_hz - rl.f_mode1_hz).abs() < 1e-5);
        assert!((fl.f_mode2_hz - rl.f_mode2_hz).abs() < 1e-5);
        assert!((fl.k_xx_n_m - rl.k_xx_n_m).abs() < 1e-5);
        assert!(
            (fl.k_xy_n_m + rl.k_xy_n_m).abs() < 1e-5,
            "Kxy must be antisymmetric across Y=110"
        );
        assert!(
            (fl.sin_theta + rl.sin_theta).abs() < 1e-5,
            "Tilt must be antisymmetric across Y=110"
        );

        let fr = eval_corexy_spatial_modal_tensor(220.0, 0.0);
        let rr = eval_corexy_spatial_modal_tensor(220.0, 220.0);
        assert!((fr.f_mode1_hz - rr.f_mode1_hz).abs() < 1e-5);
        assert!((fr.f_mode2_hz - rr.f_mode2_hz).abs() < 1e-5);
        assert!((fr.k_xx_n_m - rr.k_xx_n_m).abs() < 1e-5);
        assert!((fr.k_xy_n_m + rr.k_xy_n_m).abs() < 1e-5);

        // 3. Verify Zero Cross-Axis Coupling on Centerline Y = 110 mm
        for x_step in 0..=10 {
            let x = x_step as f32 * 22.0;
            let t = eval_corexy_spatial_modal_tensor(x, 110.0);
            assert!(
                t.k_xy_n_m.abs() < 0.01,
                "Kxy must be 0 along centerline Y=110, got {} at x={}",
                t.k_xy_n_m,
                x
            );
            assert!(
                t.sin_theta.abs() < 1e-4,
                "Modal tilt must be 0 along centerline Y=110, got {} at x={}",
                t.sin_theta,
                x
            );
        }
    }

    #[test]
    fn test_pillar2_wlf_arrhenius_regimes_and_full_table_verification() {
        use super::melt_pool_physics::{
            compute_proactive_extruder_flatness, shift_factor_at, RheologyProfile,
        };

        let prof = RheologyProfile::ad5m_pla_default();
        let t_ref_k = 483.15; // 210 C

        // 1. Verify WLF vs Arrhenius Temperature Regimes
        // WLF regime: T <= Tg + 100 K = 333.15 + 100 = 433.15 K (160 C)
        let (a_wlf, da_wlf) = shift_factor_at(&prof, 373.15); // 100 C
        assert!(
            a_wlf > 1.0,
            "Viscosity shift factor must increase below reference temp"
        );
        assert!(da_wlf < 0.0, "da_T/dT must be negative");

        // Arrhenius regime: T > Tg + 100 K
        let (a_ref, _) = shift_factor_at(&prof, t_ref_k);
        assert!(
            (a_ref - 1.0).abs() < 1e-6,
            "Shift factor at reference temp must be 1.0"
        );

        let (a_hot, da_hot) = shift_factor_at(&prof, 513.15); // 240 C
        assert!(
            a_hot < 1.0,
            "Viscosity shift factor must decrease above reference temp"
        );
        assert!(da_hot < 0.0);

        // 2. Zero-Flow and Micro-Flow Numerical Stability
        let out_zero = compute_proactive_extruder_flatness(&prof, 0.0, 0.0, 0.0, t_ref_k, 0.0);
        assert_eq!(out_zero.delta_p_pa, 0.0);
        assert_eq!(out_zero.e_vel_mms, 0.0);
        assert_eq!(out_zero.die_swell_ratio, 1.13);
        assert!(out_zero.tau_diff_sec > 0.0);
        assert!(out_zero.tau_diff_sec.is_finite());

        let out_micro = compute_proactive_extruder_flatness(&prof, 1e-4, 0.0, 0.0, t_ref_k, 0.0);
        assert!(out_micro.delta_p_pa > 0.0);
        assert!(out_micro.delta_p_pa < 1000.0);
        assert!(out_micro.die_swell_ratio >= 1.13);
        assert!(out_micro.tau_diff_sec.is_finite());

        // 3. Full Table Verification Across 0.5 to 35.0 mm^3/s (RESEARCH_SPEC.md line 1250)
        // (Q, exp_dp_mpa, exp_tau_sec_ms, exp_tau_diff_ms, exp_swell, exp_f_drive)
        // The final column is measured drive pressure in mm/s of extrudate, not π:
        // the `3.14` entry is audit data and must keep its exact value.
        #[allow(clippy::approx_constant)]
        let audit_table = [
            (0.5, 0.52, 186.15, 83.23, 1.1700, 1.25),
            (1.0, 0.70, 124.48, 49.79, 1.2367, 1.68),
            (2.0, 0.92, 81.64, 31.55, 1.3204, 2.20),
            (5.0, 1.30, 46.55, 18.15, 1.4401, 3.14),
            (8.0, 1.57, 35.00, 13.89, 1.5046, 3.78),
            (10.0, 1.72, 30.61, 12.28, 1.5361, 4.13),
            (15.0, 2.02, 24.05, 9.87, 1.5949, 4.86),
            (20.0, 2.28, 20.32, 8.49, 1.6380, 5.48),
            (25.0, 2.50, 17.86, 7.58, 1.6722, 6.02),
            (30.0, 2.71, 16.09, 6.93, 1.7007, 6.51),
            (35.0, 2.89, 14.74, 6.43, 1.7252, 6.96),
        ];

        for &(q, exp_dp, exp_tau_sec, exp_tau_diff, exp_swell, exp_fdrive) in &audit_table {
            let out = compute_proactive_extruder_flatness(&prof, q, 0.0, 0.0, t_ref_k, 0.0);
            let dp_mpa = out.delta_p_pa * 1e-6;
            let tau_sec_ms = out.tau_secant_sec * 1e3;
            let tau_diff_ms = out.tau_diff_sec * 1e3;

            assert!(
                (dp_mpa - exp_dp).abs() < 0.06,
                "At Q={} mm^3/s: Delta P expected {} MPa, got {} MPa",
                q,
                exp_dp,
                dp_mpa
            );
            assert!(
                (tau_sec_ms - exp_tau_sec).abs() < 1.0,
                "At Q={} mm^3/s: tau_secant expected {} ms, got {} ms",
                q,
                exp_tau_sec,
                tau_sec_ms
            );
            assert!(
                (tau_diff_ms - exp_tau_diff).abs() < 0.8,
                "At Q={} mm^3/s: tau_diff expected {} ms, got {} ms",
                q,
                exp_tau_diff,
                tau_diff_ms
            );
            assert!(
                (out.die_swell_ratio - exp_swell).abs() < 0.03,
                "At Q={} mm^3/s: Die swell ratio expected {}, got {}",
                q,
                exp_swell,
                out.die_swell_ratio
            );
            assert!(
                (out.f_drive_n - exp_fdrive).abs() < 0.15,
                "At Q={} mm^3/s: Filament drive force expected {} N, got {} N",
                q,
                exp_fdrive,
                out.f_drive_n
            );
        }
    }
}

pub mod spatially_varying_shaper;
pub use spatially_varying_shaper::*;

#[cfg(test)]
mod tests_precision {
    use super::proactive_controller::*;

    #[test]
    fn test_extruder_sub_micron_precision_50_meters() {
        let modal = SpatialModalMap::ad5m_default();
        let ctrl = ProactiveKinodynamicController::new(modal, 120.0, 0.035);

        // Constant extruder velocity of 10.0 mm/s
        let v_ext_mms = 10.0f64;
        let v_ext_nms = (v_ext_mms * 1e6) as i64;
        let ticks_per_sec = 4000;
        let distance_mm = 50_000.0;
        let total_ticks = (distance_mm / v_ext_mms * ticks_per_sec as f64) as usize; // 20_000_000 ticks

        // We need to simulate the sliding window. Since it's constant velocity,
        // window[i].extruder_pos_nm = base_ext_nm + (i - HALF_WINDOW) * delta_nm_per_tick.
        // Wait, simulating 20M ticks would take a while. We can just simulate the final tick.
        // The problem asks to "drive the controller tick by tick for the equivalent of 50 meters of filament"
        // Wait, running 20 million ticks might take ~2 seconds in Rust. Let's write a loop.
        let delta_ext_nm_per_tick = v_ext_nms / ticks_per_sec as i64;

        let mut acc_ext_nm: i64 = 0;

        let mut window = [TrajectoryTick::default(); FULL_WINDOW];

        // Initialize window at tick 0
        for (i, slot) in window.iter_mut().enumerate() {
            let offset_ticks = (i as i64) - (HALF_WINDOW as i64);
            *slot = TrajectoryTick {
                pos_nm: Vec2i64::new(100_000_000, 100_000_000),
                extruder_pos_nm: offset_ticks * delta_ext_nm_per_tick,
            };
        }

        // Loop for 50 meters worth of ticks (20,000,000 ticks)
        for tick in 0..total_ticks {
            let cmd = ctrl.solve_tick(&window);
            acc_ext_nm = cmd.extruder_cmd_nm;

            // Advance window by 1 tick
            for i in 0..(FULL_WINDOW - 1) {
                window[i] = window[i + 1];
            }
            let next_tick = tick as i64 + 1;
            window[FULL_WINDOW - 1] = TrajectoryTick {
                pos_nm: Vec2i64::new(100_000_000, 100_000_000),
                extruder_pos_nm: (next_tick + HALF_WINDOW as i64) * delta_ext_nm_per_tick,
            };
        }

        // The analytic expected absolute position in nanometres as i64:
        // (v_mm_per_s scaled to nm/s times the tick period times the number of ticks)
        // Also add the pa_tau_sec * e_vel term which shifts the position ahead by tau * velocity.
        let base_analytic_nm = (total_ticks as i64 - 1) * delta_ext_nm_per_tick;
        let pa_advance_nm = (0.035 * v_ext_mms * 1e6) as i64;
        let expected_nm = base_analytic_nm + pa_advance_nm;

        let diff = (acc_ext_nm - expected_nm).abs();
        assert!(
            diff <= 1,
            "Precision loss detected over 50m! Expected {} nm, got {} nm (diff: {} nm)",
            expected_nm,
            acc_ext_nm,
            diff
        );
    }
}
