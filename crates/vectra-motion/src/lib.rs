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
pub mod vibration_control;

pub use bed_mesh::{BedMeshGrid, BedMeshGrid4x4, BedMeshGrid5x5};
pub use melt_pool_physics::{
    ExtrusionMeltState, NozzleGeometry, NonNewtonianMeltSolver, PolymerRheologyProfile, PolymerType,
};

#[cfg(test)]
mod tests {
    use super::proactive_controller::*;
    use super::spline_evaluator::*;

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
        for i in 0..FULL_WINDOW {
            let dt = (i as i32 - HALF_WINDOW as i32) as f32 * DT_SEC;
            let x_mm = 110.0 + 0.5 * accel_mm_s2 * dt * dt;
            let e_mm = 10.0 + 50.0 * dt; // 50 mm/s constant extrusion velocity
            window[i] = TrajectoryTick {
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
        let nm_per_z = 2_500i64;   // 400 steps/mm (2.5 um/step)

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

            let (sa, sb, sz) = acc.step_delta_microsteps(
                target_a,
                target_b,
                target_z,
                nm_per_xy,
                nm_per_z,
            );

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
        assert!(v_junc_90 > 10.0 && v_junc_90 < 100.0, "Junction speed should be clamped: got {}", v_junc_90);

        // 4. Multi-block lookahead queue & trapezoid recalculation
        let mut planner = LookaheadMotionPlanner::new(0.02);
        planner.push_block(b1).unwrap();
        planner.push_block(b_corner).unwrap();
        assert_eq!(planner.len(), 2);

        let block0 = planner.blocks[0].as_ref().unwrap();
        let block1 = planner.blocks[1].as_ref().unwrap();
        assert_eq!(block0.entry_speed_mms, 0.0); // Starts from rest
        assert_eq!(block1.exit_speed_mms, 0.0);  // Ends at rest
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
        let arc_blocks = subdivide_helical_arc_g2_g3(
            [10.0, 0.0, 0.0],
            [0.0, 10.0, 1.0],
            [-10.0, 0.0], // Center at (0, 0), radius 10mm
            false,        // G3 (CCW)
            150.0,
            8000.0,
            2.0,
            0.01,
        );
        assert!(arc_blocks.len() >= 4, "Must produce multiple chordal segments");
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
        let freq_comp = CoreXyBeltTensionCompensator::from_resonant_frequencies(110.0, 100.0, 0.008);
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
        assert!(dv1[0] < 0.0, "Positive acceleration error must produce negative damping velocity");
        assert!(dv1[1] > 0.0, "Negative acceleration error must produce positive damping velocity");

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
        assert!(v_at_fn < 1e-4, "ZV residual vibration at exact design frequency must be ~0, got {}", v_at_fn);

        // Detuned frequency: residual vibration must rise
        let v_detuned = compute_residual_vibration(&zv_impulses, 65.0, 0.05);
        assert!(v_detuned > 0.10, "ZV residual vibration at 65 Hz must rise significantly, got {}", v_detuned);

        // 3. Glitch-free FIR tap hot-swap crossfade test on active controller
        let modal = SpatialModalMap::ad5m_default();
        let mut ctrl = ProactiveKinodynamicController::new(modal, 120.0, 0.035);

        // Create a moving trajectory with constant velocity 100 mm/s along X
        let mut window = [TrajectoryTick::default(); FULL_WINDOW];
        let base_x = 100.0f32;
        let v_x = 100.0f32; // 100 mm/s
        let nominal_step_nm = (v_x * DT_SEC * 1e6) as i64; // 25,000 nm per tick

        for i in 0..FULL_WINDOW {
            let dt = (i as i32 - HALF_WINDOW as i32) as f32 * DT_SEC;
            let x_pos = base_x + v_x * dt;
            window[i] = TrajectoryTick {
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
            for i in 0..FULL_WINDOW {
                let dt = (i as i32 - HALF_WINDOW as i32 + tick as i32) as f32 * DT_SEC;
                let x_pos = base_x + v_x * dt;
                window[i] = TrajectoryTick {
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
        assert_eq!(report_outlier.outlier_count, 1, "Must reject the 0.820 mm caliper slip reading");
        assert_eq!(report_outlier.inlier_count, 5);
        assert!(abs_f32(report_outlier.effective_thickness_mm - 0.400) < 0.005);
        assert!(abs_f32(report_outlier.recommended_multiplier - 1.00) < 0.005);

        // 4. Clamping bounds [0.85, 1.10]
        let extreme_over = [0.65, 0.64, 0.66];
        let report_clamped_low = estimate_extrusion_multiplier(1.00, 0.40, &extreme_over);
        assert_eq!(report_clamped_low.recommended_multiplier, MIN_EXTRUSION_MULTIPLIER);

        let extreme_under = [0.25, 0.26, 0.25];
        let report_clamped_high = estimate_extrusion_multiplier(1.00, 0.40, &extreme_under);
        assert_eq!(report_clamped_high.recommended_multiplier, MAX_EXTRUSION_MULTIPLIER);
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

        for i in 0..4 {
            for j in 0..4 {
                let x = min_x + i as f32 * dx;
                let y = min_y + j as f32 * dy;
                let evaluated = grid.interpolate_mesh(x, y);
                let expected = raw_z[i][j];
                assert!(
                    (evaluated - expected).abs() < 1e-6,
                    "Exact 4x4 evaluation failed at grid node ({}, {}): expected {}, got {}",
                    i, j, expected, evaluated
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

        for i in 0..5 {
            for j in 0..5 {
                let x = i as f32 * dx;
                let y = j as f32 * dy;
                let evaluated = grid.interpolate_mesh(x, y);
                let expected = raw_z[i][j];
                assert!(
                    (evaluated - expected).abs() < 1e-6,
                    "Exact 5x5 evaluation failed at grid node ({}, {}): expected {}, got {}",
                    i, j, expected, evaluated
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
        assert_eq!(w_0, 0.0, "At m=0, Hann crossfade weight must be exactly 0.0");

        // 2. Exact midpoint m=40 must be 0.5
        let w_mid = ProactiveKinodynamicController::hann_crossfade_weight(40, total);
        assert!(
            (w_mid - 0.5).abs() < 1e-6,
            "At m=40 (halfway), Hann crossfade weight must be 0.5, got {}",
            w_mid
        );

        // 3. Exact endpoint m=80 must be 1.0
        let w_80 = ProactiveKinodynamicController::hann_crossfade_weight(80, total);
        assert_eq!(w_80, 1.0, "At m=80, Hann crossfade weight must be exactly 1.0");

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
                m, curr, m - 1, prev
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
        use super::proactive_controller::{ProactiveKinodynamicController, SpatialModalMap, CROSSFADE_TICKS_20MS, HALF_WINDOW};

        let modal = SpatialModalMap::ad5m_default();
        let mut ctrl = ProactiveKinodynamicController::new(modal, 62.5, 0.035);

        // Baseline kernel DC gain must be ~1.0
        let g0 = ctrl.kernel_dc_gain();
        assert!((g0 - 1.0).abs() < 1e-5, "Initial kernel DC gain must be 1.0, got {}", g0);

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
        use super::proactive_controller::{ProactiveKinodynamicController, SpatialModalMap, HALF_WINDOW};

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
}
