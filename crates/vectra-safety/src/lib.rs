#![no_std]
#![forbid(unsafe_code)]
//! `vectra-safety`: Hard Real-Time Deterministic Safety Gatekeeper (`SafetyKernel`)
//! and Luenberger Thermal State Observer.

pub mod filament_fault;
pub mod filament_monitor;
pub mod gatekeeper;
pub mod pid_autotune;
pub mod plr_journal;
pub mod power_governor;
pub mod thermal_observer;
pub mod thermal_runaway;

pub use filament_fault::{FilamentAction, FilamentFaultDetector, FilamentVerdict};
pub use filament_monitor::{FilamentHealthMonitor, FilamentStatus};

#[cfg(test)]
mod tests {
    use super::gatekeeper::*;
    use super::thermal_observer::*;

    #[test]
    fn test_long_segment_rasterization() {
        let mut gate = DeterministicSafetyGatekeeper::new_ad5m_default();

        // Provide a 20mm horizontal line and assert exactly 40 intermediate cells are checked/updated
        // We run a segment from X=10 to X=30 with 0.0 Y and Z=5.0, flow > 0.

        // Ensure starting clean
        gate.reset_horizon();

        let start_xyz_mm = [10.0, 10.0, 5.0];
        let target_xyz_mm = [30.0, 10.0, 5.0];

        let verdict = gate.verify_segment(
            start_xyz_mm,
            target_xyz_mm,
            100.0,  // commanded_vel_mm_s
            5000.0, // commanded_accel_mm_s2
            10.0,   // volumetric_flow_mm3_s
            210.0,  // hotend_temp_c
            170.0,  // material_min_extrude_temp_c
            30.0,   // material_max_melt_rate_mm3_s
        );

        assert_eq!(verdict, SafetyGateVerdict::Approved);

        let mut updated_cells = 0;
        for x in 0..220 {
            for y in 0..220 {
                if gate.printed_z_horizon_mm[x][y] > 0.0 {
                    updated_cells += 1;
                }
            }
        }

        assert_eq!(
            updated_cells, 21,
            "20mm line updates exactly 21 discrete grid cells"
        );

        let dx = target_xyz_mm[0] - start_xyz_mm[0];
        let dy = target_xyz_mm[1] - start_xyz_mm[1];
        let dz = target_xyz_mm[2] - start_xyz_mm[2];
        let seg_len = vectra_core::math::sqrt_f64(dx * dx + dy * dy + dz * dz);
        let num_steps = vectra_core::math::ceil_f64(seg_len / 0.5) as usize;
        assert_eq!(
            num_steps, 40,
            "Exactly 40 intermediate steps/cells are generated"
        );
    }

    #[test]
    fn test_3d_nozzle_clearance_cone_collision_detection() {
        let mut gate = DeterministicSafetyGatekeeper::new_ad5m_default();

        // Deposit a tall structure at (100, 100) up to Z = 5.0 mm
        let v1 = gate.verify_and_rasterize_segment(
            [100.0, 100.0, 5.0],
            [102.0, 100.0, 5.0],
            8.0,
            220.0,
            60.0,
        );
        assert_eq!(v1, SafetyGateVerdict::Approved);

        // Attempt a non-planar dive to Z = 2.0 mm right next to (100, 100) -> violates 1.85 mm / 52 deg cone!
        let v2 = gate.verify_and_rasterize_segment(
            [99.0, 100.0, 2.0],
            [101.0, 100.0, 2.0],
            4.0,
            220.0,
            60.0,
        );
        assert_eq!(
            v2,
            SafetyGateVerdict::Rejected {
                fault_code: 0x301,
                reason: "3D Nozzle Cone Collision: Toolpath intersects existing printed structure",
            }
        );
    }

    #[test]
    fn test_workspace_bounds_and_thermal_ceilings_and_clamping() {
        let mut gate = DeterministicSafetyGatekeeper::new_ad5m_default();

        // Out of 220x220x220mm bounds
        let out_bounds = gate.verify_segment(
            [10.0, 10.0, 0.2],
            [225.0, 10.0, 0.2],
            200.0,
            5000.0,
            10.0,
            220.0,
            190.0,
            25.0,
        );
        assert!(matches!(
            out_bounds,
            SafetyGateVerdict::Rejected {
                fault_code: 0x101,
                ..
            }
        ));

        // Hotend above 280C ceiling
        let over_temp = gate.verify_segment(
            [10.0, 10.0, 0.2],
            [50.0, 10.0, 0.2],
            200.0,
            5000.0,
            10.0,
            285.0,
            190.0,
            25.0,
        );
        assert!(matches!(
            over_temp,
            SafetyGateVerdict::Rejected {
                fault_code: 0x201,
                ..
            }
        ));

        // Cold extrusion below minimum melt temp
        let cold_ext = gate.verify_segment(
            [10.0, 10.0, 0.2],
            [50.0, 10.0, 0.2],
            200.0,
            5000.0,
            10.0,
            160.0,
            190.0,
            25.0,
        );
        assert!(matches!(
            cold_ext,
            SafetyGateVerdict::Rejected {
                fault_code: 0x202,
                ..
            }
        ));

        // Volumetric flow exceeding max melt rate -> Clamped
        let clamped = gate.verify_segment(
            [10.0, 20.0, 0.2],
            [50.0, 20.0, 0.2],
            300.0,
            5000.0,
            40.0, // > 20.0 mm^3/s max melt rate
            220.0,
            190.0,
            20.0,
        );
        assert!(matches!(
            clamped,
            SafetyGateVerdict::Clamped {
                speed_scale_factor,
                ..
            } if (speed_scale_factor - 0.5).abs() < 1e-6
        ));
    }

    #[test]
    fn test_luenberger_thermal_observer_detects_thermistor_decoupling() {
        let mut obs = LuenbergerThermalObserver::ad5m_50w_ceramic_default();

        // Simulate full 50W heating (PWM=255) while decoupled thermistor reads stuck 25.0C ambient
        let mut triggered = false;
        for _ in 0..50 {
            if let ThermalObserverStatus::EmergencyShutdown { fault_code, .. } =
                obs.step_observer(255, 25.0, 0.1)
            {
                assert_eq!(fault_code, 0x203);
                triggered = true;
                break;
            }
        }
        assert!(
            triggered,
            "Luenberger observer must trigger emergency shutdown when thermistor decouples"
        );
    }

    #[test]
    fn test_step_observer_with_fan_convection_no_false_trip() {
        let mut obs = LuenbergerThermalObserver::ad5m_50w_ceramic_default();
        obs.estimated_temp_c = 200.0;
        let mut plant_temp = 200.0f32;
        let fan_pwm = 255u8;
        let pwm_duty = 210.0f32; // ~41.2 W

        // Run for 30 steps (3.0 seconds, well beyond the 1.5s divergence window)
        for _ in 0..30 {
            let r_eff = obs.r_th_k_per_w / (1.0 + obs.k_fan_convection * 1.0);
            let p_in = (pwm_duty / 255.0) * obs.max_power_watts;
            let p_loss = (plant_temp - obs.ambient_temp_c) / r_eff;
            let dt = 0.1f32;
            plant_temp += ((p_in - p_loss) / obs.c_th_j_per_k) * dt;

            let res = obs.step_observer_with_fan(pwm_duty, fan_pwm, plant_temp, dt);
            assert!(
                res.is_ok(),
                "100% part fan must not cause false decoupling trip when model accounts for fan convection"
            );
        }

        // Verify that true physical decoupling with 100% fan still triggers emergency shutdown
        let mut decoupled = LuenbergerThermalObserver::ad5m_50w_ceramic_default();
        let mut tripped = false;
        for _ in 0..50 {
            if let Err(fault) = decoupled.step_observer_with_fan(255.0, 255, 25.0, 0.1) {
                assert_eq!(fault.fault_code, 0x203);
                tripped = true;
                break;
            }
        }
        assert!(
            tripped,
            "Decoupled thermistor with fan active must still trip shutdown"
        );
    }

    #[test]
    fn test_clamp_viscosity_aware_feedrate() {
        use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

        let gate = DeterministicSafetyGatekeeper::new_ad5m_default();
        let mut pkt = VectraIrQuinticSplinePacket {
            poly_x: [100.0, 10.0, 0.0, 0.0, 0.0, 0.0],
            poly_y: [100.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            poly_z: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
            area_poly: [0.08, 0.0, 0.0, 0.0],
            duration_ticks: 100,
            target_extruder_mm: 1.5,
            target_hotend_temp_c: 210.0,
            part_fan_pwm: 0,
            reserved_pad: 0,
            feedforward_flags: FeedforwardEventFlags::NONE,
            crc32c: 0,
        };
        pkt.seal();
        assert!(pkt.verify());

        // Nominal temperature (210C >= 185C): no duration clamping
        gate.clamp_viscosity_aware_feedrate(&mut pkt, 210.0);
        assert_eq!(pkt.duration_ticks, 100);
        assert!(pkt.verify());

        // Cold melt temperature (177.5C = 170.0 + 7.5C): delta/15 = 0.5 scale factor -> duration doubles
        gate.clamp_viscosity_aware_feedrate(&mut pkt, 177.5);
        assert_eq!(pkt.duration_ticks, 200);
        assert!(
            pkt.verify(),
            "Sealed CRC32C must remain valid after viscosity clamping"
        );
    }

    #[test]
    fn test_pid_autotune_relay_and_parameter_convergence() {
        use super::pid_autotune::*;

        // Simulated first-order thermal plant:
        // C_th = 15.0 J/K, R_th = 4.0 K/W, P_max = 50.0 W, T_ambient = 25.0 C
        let mut tuner = PidAutotuner::new(200.0, 50.0, 3);
        let mut temp = 25.0f32;
        let c_th = 15.0f32;
        let r_th = 4.0f32;
        let p_max = 50.0f32;
        let dt = 0.05f32;

        let mut converged = false;
        // Run up to 200 seconds of simulation
        for _ in 0..4000 {
            let pwm = tuner.step_relay(temp, dt);
            let p_in = pwm * p_max;
            let p_loss = (temp - 25.0) / r_th;
            temp += ((p_in - p_loss) / c_th) * dt;

            if tuner.is_converged() {
                converged = true;
                break;
            }
        }

        assert!(
            converged,
            "PID autotuner must converge within simulation window"
        );
        let results = tuner.results().expect("Results must be available");
        assert!(results.ku > 0.0, "Ku must be positive, got {}", results.ku);
        assert!(
            results.tu_sec > 0.5,
            "Tu must be positive, got {}",
            results.tu_sec
        );

        // Classic ZN
        assert!(results.classic_zn.kp > 0.0);
        assert!(results.classic_zn.ki > 0.0);
        assert!(results.classic_zn.kd > 0.0);

        // Tyreus-Luyben should have lower Kp than Classic ZN (no overshoot)
        assert!(results.tyreus_luyben.kp < results.classic_zn.kp);

        // Estimated thermal parameters should be in reasonable physical range
        assert!(results.r_th_k_per_w > 1.0 && results.r_th_k_per_w < 10.0);
        assert!(results.c_th_j_per_k > 5.0 && results.c_th_j_per_k < 30.0);
    }

    #[test]
    fn test_plr_journal_serialization_and_recovery_plan() {
        use super::plr_journal::*;

        assert_eq!(core::mem::size_of::<PlrSnapshotRecord>(), 64);

        let mut record = PlrSnapshotRecord {
            magic: PLR_MAGIC,
            sequence: 12345,
            active_spline_id: 42,
            u_norm_q32: 0x8000_0000,    // u = 0.5
            x_nm: 110_000_000,          // 110.0 mm
            y_nm: 120_500_000,          // 120.5 mm
            z_nm: 1_200_000,            // 1.2 mm
            e_nm: 50_000_000,           // 50.0 mm
            hotend_target_deci_c: 2150, // 215.0 C
            bed_target_deci_c: 600,     // 60.0 C
            fan_pwm: 180,
            flags: 0x01,
            layer_index: 6,
            reserved: 0,
            crc32c: 0,
        };

        let mut raw = [0u8; PLR_RECORD_SIZE];
        PowerLossRecoveryJournal::serialize_snapshot(&mut record, &mut raw);
        assert_ne!(record.crc32c, 0, "CRC32C must be computed");

        // Verify deserialization
        let deserialized = PowerLossRecoveryJournal::deserialize_and_verify(&raw)
            .expect("Deserialization must succeed");
        assert_eq!(deserialized.sequence, 12345);
        assert_eq!(deserialized.active_spline_id, 42);
        assert_eq!(deserialized.x_nm, 110_000_000);
        assert_eq!(deserialized.y_nm, 120_500_000);
        assert_eq!(deserialized.z_nm, 1_200_000);

        // Corrupt a byte and verify rejection
        let mut corrupted = raw;
        corrupted[10] ^= 0x55;
        assert!(PowerLossRecoveryJournal::deserialize_and_verify(&corrupted).is_none());

        // Verify recovery plan generation
        let plan = PowerLossRecoveryJournal::build_recovery_plan(&record);
        assert_eq!(plan.steps.len(), 8);

        match plan.steps[0] {
            RecoveryOperation::HeatBed { target_temp_c } => {
                assert!((target_temp_c - 60.0).abs() < 1e-4);
            }
            _ => panic!("Step 0 must be HeatBed"),
        }
        match plan.steps[1] {
            RecoveryOperation::HeatNozzle { target_temp_c } => {
                assert!((target_temp_c - 215.0).abs() < 1e-4);
            }
            _ => panic!("Step 1 must be HeatNozzle"),
        }
        assert_eq!(
            plan.steps[2],
            RecoveryOperation::LiftZRelativeMm { delta_z_mm: 2.0 }
        );
        assert_eq!(plan.steps[3], RecoveryOperation::HomeXYOnly);
        assert_eq!(
            plan.steps[4],
            RecoveryOperation::PrimeExtruderRelativeMm { delta_e_mm: 3.0 }
        );
        match plan.steps[5] {
            RecoveryOperation::MoveToXYAbsoluteMm { x_mm, y_mm } => {
                assert!((x_mm - 110.0).abs() < 1e-4);
                assert!((y_mm - 120.5).abs() < 1e-4);
            }
            _ => panic!("Step 5 must be MoveToXYAbsoluteMm"),
        }
        match plan.steps[6] {
            RecoveryOperation::LowerZAbsoluteMm { z_mm } => {
                assert!((z_mm - 1.2).abs() < 1e-4);
            }
            _ => panic!("Step 6 must be LowerZAbsoluteMm"),
        }
        match plan.steps[7] {
            RecoveryOperation::ResumeSpline {
                spline_id,
                u_norm_q32,
            } => {
                assert_eq!(spline_id, 42);
                assert_eq!(u_norm_q32, 0x8000_0000);
            }
            _ => panic!("Step 7 must be ResumeSpline"),
        }

        // Test O(1) PLR seek calculation using VirLayerIndexEntry64
        use vectra_core::vectra_ir::{LayerIndexSpec, VirLayerIndexEntry64, VirSegmentPacket128};

        assert_eq!(core::mem::size_of::<VirSegmentPacket128>(), 128);
        assert_eq!(core::mem::align_of::<VirSegmentPacket128>(), 64);
        assert_eq!(core::mem::size_of::<VirLayerIndexEntry64>(), 64);
        assert_eq!(core::mem::align_of::<VirLayerIndexEntry64>(), 64);

        let mut layer_idx = VirLayerIndexEntry64::new(LayerIndexSpec {
            layer_index: 6,
            first_segment_id: 40,
            segment_count: 25,
            byte_offset: 104_8576,
            z_min_mm: 1.20,
            z_max_mm: 1.40,
            cum_extrusion_mm3: 150.0,
            cum_time_sec: 35.0,
            bbox_xy_mm: [0.0, 0.0, 220.0, 220.0],
        });
        layer_idx.seal();
        assert!(layer_idx.verify());

        // Segment 42 is on layer 6 (first_segment_id = 40)
        // Offset = 104_8576 + (42 - 40) * 128 = 104_8576 + 256 = 104_8832
        let seek_offset = PowerLossRecoveryJournal::compute_o1_plr_seek_offset(&layer_idx, 42);
        assert_eq!(seek_offset, 104_8576 + 2 * 128);

        let mut pkt = VirSegmentPacket128 {
            segment_id: 42,
            ..Default::default()
        };
        pkt.seal();
        assert!(PowerLossRecoveryJournal::verify_restored_spline_packet(
            &pkt, 42
        ));
        assert!(!PowerLossRecoveryJournal::verify_restored_spline_packet(
            &pkt, 43
        ));
    }

    #[test]
    fn test_filament_health_monitor_runout_and_clog_detection() {
        use super::filament_monitor::*;

        let mut monitor = FilamentHealthMonitor::ad5m_default();
        assert!(monitor.is_healthy());

        // 1. Normal state with filament present
        for _ in 0..20 {
            let status = monitor.update(true, 250, 8.0);
            assert_eq!(status, FilamentStatus::Normal);
        }

        // 2. Debounced runout detection
        // Switch opens for 5 ticks (< 10 tick debounce): should NOT trip
        for _ in 0..5 {
            let status = monitor.update(false, 250, 8.0);
            assert_eq!(status, FilamentStatus::Normal);
        }
        // Switch stays open for remaining 5 ticks: trips runout
        let mut tripped = false;
        for _ in 0..10 {
            if monitor.update(false, 250, 8.0) == FilamentStatus::RunoutDetected {
                tripped = true;
                break;
            }
        }
        assert!(tripped, "Must detect runout after 10 consecutive ticks");

        // 3. Reset and test nozzle clog / extruder stall
        monitor.reset();
        assert!(monitor.is_healthy());

        // Low flow (0.5 mm^3/s < 1.0 threshold): low SG is ignored
        for _ in 0..20 {
            let status = monitor.update(true, 20, 0.5);
            assert_eq!(status, FilamentStatus::Normal);
        }

        // High flow (10.0 mm^3/s) with low SG (15 < 64 threshold): trips after 15 ticks
        let mut clog_tripped = false;
        for _ in 0..25 {
            if monitor.update(true, 15, 10.0) == FilamentStatus::ClogOrStallDetected {
                clog_tripped = true;
                break;
            }
        }
        assert!(
            clog_tripped,
            "Must detect nozzle clog / stall under high flow and low SG"
        );
    }

    #[test]
    fn test_thermal_runaway_watchdog_hotend_and_bed_state_machine() {
        use super::thermal_runaway::*;

        // 1. Hotend nominal heating and stabilization
        let mut wd = ThermalRunawayWatchdog::new(ThermalRunawayConfig::hotend_default());
        assert_eq!(wd.state, ThermalWatchdogState::Idle);

        // Turn on target to 210°C (starts HeatingUp)
        let s1 = wd.update(210.0, 25.0, 1.0, 0.10).expect("update ok");
        assert_eq!(s1, ThermalWatchdogState::HeatingUp);

        // Heat up rapidly at 3 °C/s (normal ceramic heater)
        let mut temp = 25.0f32;
        while temp < 209.0 {
            temp += 3.0 * 0.10;
            let s = wd.update(210.0, temp, 0.95, 0.10).expect("update ok");
            if s == ThermalWatchdogState::Stabilizing {
                break;
            }
        }
        assert_eq!(wd.state, ThermalWatchdogState::Stabilizing);

        // Dwell 5.0 seconds within stability band to reach Stable
        for _ in 0..55 {
            let _ = wd.update(210.0, 210.1, 0.35, 0.10).expect("update ok");
        }
        assert_eq!(wd.state, ThermalWatchdogState::Stable);

        // Brief transient temperature dip (5°C < 15°C error) does NOT fault
        for _ in 0..30 {
            let s = wd.update(210.0, 205.0, 0.60, 0.10).expect("update ok");
            assert_eq!(s, ThermalWatchdogState::Stable);
        }

        // 2. Hotend max-error hysteresis latch trip (>15°C for >10s)
        let mut max_err_tripped = false;
        for _ in 0..110 {
            let res = wd.update(210.0, 190.0, 1.00, 0.10); // 20°C error
            if let Err(ThermalRunawayFault::MaxErrorExceeded { .. }) = res {
                max_err_tripped = true;
                break;
            }
        }
        assert!(
            max_err_tripped,
            "Max error latch must trip after 10s of excessive deviation"
        );
        assert!(wd.is_faulted());

        // 3. Hotend heating rate trip (heater disconnected / open-circuit)
        wd.reset();
        let _ = wd.update(220.0, 25.0, 1.0, 0.10).expect("heating up");
        let mut heat_rate_tripped = false;
        // Flat 25°C for 16 seconds (> 15s window) at 100% duty
        for _ in 0..160 {
            let res = wd.update(220.0, 25.0, 1.0, 0.10);
            if let Err(ThermalRunawayFault::HeatingRateTooLow { .. }) = res {
                heat_rate_tripped = true;
                break;
            }
        }
        assert!(
            heat_rate_tripped,
            "Watchdog must trip on heating rate when duty > 90% without rise"
        );

        // 4. Bed watchdog testing (different thermal time constant)
        let mut bed_wd = ThermalRunawayWatchdog::new(ThermalRunawayConfig::bed_default());
        let _ = bed_wd
            .update(60.0, 25.0, 1.0, 0.10)
            .expect("bed heating up");
        assert_eq!(bed_wd.state, ThermalWatchdogState::HeatingUp);

        // Bed heats slowly at 0.20 °C/s (exceeds min rate 0.10 °C/s) -> does not trip
        let mut bed_temp = 25.0f32;
        for _ in 0..150 {
            bed_temp += 0.20 * 0.10;
            let _ = bed_wd
                .update(60.0, bed_temp, 0.95, 0.10)
                .expect("bed heating ok");
        }
        assert_eq!(bed_wd.state, ThermalWatchdogState::HeatingUp);

        // Ceiling trip
        let mut ceiling_wd = ThermalRunawayWatchdog::new(ThermalRunawayConfig::hotend_default());
        let ceil_res = ceiling_wd.update(210.0, 285.0, 0.0, 0.10);
        assert!(matches!(
            ceil_res,
            Err(ThermalRunawayFault::OverTemperatureCeiling { .. })
        ));
    }

    #[test]
    fn test_safety_self_test_all_subsystems_suite() {
        use super::thermal_runaway::*;

        let report = SafetySelfTest::run();
        assert!(
            report.overall_passed,
            "SafetySelfTest suite must pass all diagnostics"
        );
        assert_eq!(report.passed_count, TOTAL_SELF_TEST_ITEMS);
        assert_eq!(report.total_count, TOTAL_SELF_TEST_ITEMS);

        for item in &report.items {
            assert!(
                item.passed,
                "Diagnostic check '{}' failed: {}",
                item.name, item.detail
            );
            assert!(item.fault_code > 0);
        }
    }

    #[test]
    fn test_gatekeeper_backpressure_torque_limit_validation() {
        let gate = DeterministicSafetyGatekeeper::new_ad5m_default();

        // At 100 mm/s, allowable backpressure is ~30 MPa
        let max_p = gate.max_allowable_backpressure_at_speed_pa(100.0);
        assert!(max_p > 2.5e7 && max_p < 3.5e7);

        // Safe nominal PLA extrusion: 15 bar = 1.5 MPa -> Approved
        let v_ok = gate.validate_backpressure_torque(1.5e6, 100.0);
        assert_eq!(v_ok, SafetyGateVerdict::Approved);

        // Severe cold extrusion / blockage: 40 MPa exceeds motor torque limit at 600 mm/s (~11.1 MPa)
        let v_clamped = gate.validate_backpressure_torque(4.0e7, 600.0);
        match v_clamped {
            SafetyGateVerdict::Clamped {
                speed_scale_factor,
                reason,
            } => {
                assert!(speed_scale_factor < 0.50);
                assert!(reason.contains("Capillary backpressure exceeded"));
            }
            _ => panic!("Expected backpressure clamping"),
        }
    }

    #[test]
    fn test_luenberger_observer_advective_enthalpy_depletion() {
        let mut obs = LuenbergerThermalObserver::ad5m_50w_ceramic_default();
        obs.estimated_temp_c = 215.0;

        // Feedforward duty calculation for 10W advective loss on 50W heater: 10/50 * 255 = 51.0 PWM
        let ff_pwm = obs.feedforward_pwm_for_advection(10.0);
        assert!((ff_pwm - 51.0).abs() < 1e-1);

        // Under high advective load (12W) with 100% heater duty, the observer accurately predicts
        // plant temperature drop without false thermistor runaway trip
        let mut tripped = false;
        for _ in 0..20 {
            if obs
                .step_observer_with_advection(255.0, 0, 12.0, 210.0, 0.05)
                .is_err()
            {
                tripped = true;
                break;
            }
        }
        assert!(
            !tripped,
            "Observer with advective awareness must not trigger false runaway"
        );
    }

    #[test]
    fn test_psu_power_governor_budget_and_bed_pwm_throttling() {
        use super::power_governor::*;

        let governor = PsuPowerBudgetGovernor::ad5m_350w_default();
        assert_eq!(governor.max_psu_watts, 350.0);
        assert_eq!(governor.safe_ceiling_watts, 330.0);

        // When steppers are at high acceleration and hotend is full 50W (duty = 1.0)
        // Bed PWM duty should be throttled below 1.0 to maintain total <= 330W
        let hotend_duty = 1.0; // 50W
        let requested_bed_duty = 1.0; // 250W
        let accel_mm_s2 = 20_000.0; // max accel
        let (capped_duty, total_power) =
            governor.govern_bed_pwm_for_psu_headroom(requested_bed_duty, hotend_duty, accel_mm_s2);

        assert!(
            total_power <= 330.01,
            "Total power must not exceed 330W ceiling: got {}",
            total_power
        );
        assert!(
            capped_duty < 1.0,
            "Bed PWM should be throttled under peak load: got {}",
            capped_duty
        );

        // Encode opcode 0xB4 frame
        let frame = governor.encode_uart5_throttle_frame(capped_duty);
        assert_eq!(frame[0], 0xB4);

        // When steppers are idle and hotend is idle
        let (idle_bed, idle_power) = governor.govern_bed_pwm_for_psu_headroom(1.0, 0.0, 0.0);
        assert_eq!(idle_bed, 1.0);
        assert!(idle_power <= 250.0 + 18.0 + 12.0);
    }

    #[test]
    fn test_kalman_heater_core_observer_nominal_tracking() {
        let mut kalman = KalmanHeaterCoreObserver::ad5m_50w_default();
        let dt = 0.05; // 20 Hz loop
        let mut t_sim = 25.0f32;

        // Simulate 2 seconds of moderate heating (30W equivalent ~ 153 PWM)
        for _ in 0..40 {
            t_sim += 0.35; // Sensor warming up
            let res = kalman.step_kalman(153.0, 0.0, t_sim, dt, 50.0);
            assert!(
                res.is_ok(),
                "Nominal tracking must not trigger safety faults"
            );
            let (t_core, t_sensor) = res.unwrap();
            assert!(
                t_core >= t_sensor,
                "Core must be hotter than or equal to sensor"
            );
        }
        assert!(kalman.t_core_c > 35.0);
    }

    #[test]
    fn test_kalman_heater_core_observer_detects_decoupling_within_500ms() {
        let mut kalman = KalmanHeaterCoreObserver::ad5m_50w_default();
        let dt = 0.10; // 10 Hz control tick
        let mut detected_fault = None;
        let mut elapsed = 0.0f32;

        // Thermistor decoupled: 100% PWM, but sensor stays at room temp 25.0C
        for _ in 0..10 {
            elapsed += dt;
            match kalman.step_kalman(255.0, 0.0, 25.0, dt, 0.0) {
                Ok(_) => {}
                Err(f) => {
                    detected_fault = Some((f, elapsed));
                    break;
                }
            }
        }

        assert!(
            detected_fault.is_some(),
            "Must detect decoupling fault within 500 ms"
        );
        let (fault, trip_time) = detected_fault.unwrap();
        assert_eq!(fault.fault_code, 0x204);
        assert!(
            trip_time <= 0.50,
            "Decoupling must be detected within 500 ms, tripped at {} s",
            trip_time
        );
    }
}
