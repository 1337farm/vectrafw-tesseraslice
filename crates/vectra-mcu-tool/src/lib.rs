#![no_std]
//! `vectra-mcu-tool`: Bare-Metal Firmware for the Toolhead Breakout Module (E-Board MCU).

pub mod adxl345_lockin;
pub mod boot;
pub mod endstops;
pub mod extruder_hotend;
pub mod interrupts;
pub mod lis2dw12;
pub mod luenberger_observer;
pub mod registers;
pub mod resonance_sweep;
pub mod sensors;
pub mod thermal;
pub mod tool_executive;
pub mod toolhead_purge_ooze;
pub mod watchdog_brownout;

pub use adxl345_lockin::*;
pub use luenberger_observer::*;

#[cfg(test)]
mod tests {
    use super::boot::*;
    use super::endstops::*;
    use super::extruder_hotend::*;
    use super::lis2dw12::*;
    use super::tool_executive::*;
    use vectra_core::vectra_ir::HomingSwitchId;

    #[test]
    fn test_extruder_microstep_and_hotend_pb7_pb4_safety() {
        let mut tool = ToolheadExtruderHotendController::new();
        let (steps, dir_inverted) = tool.compute_extruder_step_delta(4_400_000);
        assert_eq!(steps, 3_200);
        assert!(!dir_inverted);

        assert!(tool.set_hotend_target_temp(285.0).is_err());
        assert!(!tool.hotend_power_gate_pb7_enabled);

        assert!(tool.set_hotend_target_temp(220.0).is_ok());
        assert!(tool.hotend_power_gate_pb7_enabled);

        let pwm = tool.update_thermal_tick(65.0, 0.05);
        assert!(pwm > 0);
        assert!(tool.heatbreak_fan_pb4_on);
    }

    #[test]
    fn test_10khz_endstop_sampler_emits_4byte_interrupt() {
        let mut sampler = ToolheadEndstopSampler::new();
        sampler.set_homing_active(true);

        assert!(sampler.poll_10khz(false, false).is_none());
        let frame = sampler
            .poll_10khz(true, false)
            .expect("X switch contact must emit frame");
        assert_eq!(frame.switch_id, HomingSwitchId::XAxisPa15 as u8);
        assert!(sampler.poll_10khz(true, false).is_none());
    }

    #[test]
    fn test_lis2dw12_spi1_telemetry_frame_crc_and_tool_executive() {
        let mut exec = ToolheadMcuExecutive::new();
        exec.endstops.set_homing_active(true);
        let irq = exec.tick_10khz_endstops(false, true).unwrap();
        assert_eq!(irq.switch_id, HomingSwitchId::YAxisPb11 as u8);

        let raw_spi = [0x40, 0x01, 0x80, 0xFE, 0x00, 0x08];
        let frame = exec.tick_3200hz_accelerometer(raw_spi);
        assert!(frame.verify());
        assert_eq!(frame.seq, 0);

        let (e_steps, _) = exec.tick_4khz_extruder_and_fan(1_375_000, 180);
        assert_eq!(e_steps, 1_000);
        assert_eq!(exec.extruder_hotend.part_cooling_blower_pb5_pwm, 180);

        let spi_init = Lis2dw12Spi1InitSequence::new_3200hz_continuous();
        assert_eq!(Lis2dw12Spi1InitSequence::who_am_i_spi_query(), [0x8F, 0x00]);
        assert_eq!(
            spi_init.tx_frames[4],
            [LIS2DW12_CTRL1_REG, LIS2DW12_CTRL1_ODR_3200HZ]
        );
    }

    #[test]
    fn test_toolhead_registers_layout() {
        use super::registers::*;
        use core::mem::size_of;

        assert_eq!(size_of::<ToolGpioRegisterBlock>(), 24);
        assert_eq!(size_of::<Spi1RegisterBlock>(), 36);
        assert_eq!(size_of::<Usart1RegisterBlock>(), 28);
        assert_eq!(size_of::<ToolIwdgRegisterBlock>(), 16);

        let spi = Spi1RegisterBlock::default();
        spi.ctrl1.write(0x0344);
        assert_eq!(spi.ctrl1.read(), 0x0344);

        let usart = Usart1RegisterBlock::default();
        usart.baud.write(41);
        assert_eq!(usart.baud.read(), 41);
    }

    #[test]
    fn test_toolhead_watchdog_and_heater_kill() {
        use super::registers::*;
        use super::watchdog_brownout::*;

        let mut wdog = ToolheadWatchdog::new();
        let iwdg_regs = ToolIwdgRegisterBlock::default();
        let gpioa = ToolGpioRegisterBlock::default();
        let gpiob = ToolGpioRegisterBlock::default();

        wdog.init(&iwdg_regs);
        assert!(wdog.initialized);
        assert_eq!(iwdg_regs.predv.read(), ToolheadWatchdog::PRESCALER_DIV64);
        assert_eq!(iwdg_regs.relv.read(), ToolheadWatchdog::RELOAD_20MS);

        wdog.kick(&iwdg_regs);
        assert_eq!(wdog.kick_count, 1);

        // Emergency heater kill directly
        wdog.cut_hotend_power_gate_pb7_and_pa8(&gpioa, &gpiob);
        assert!(wdog.hotend_killed);
        assert_eq!(
            gpioa.pbsc.read(),
            ToolheadWatchdog::GPIOA_HOTEND_PWM_CLEAR_MASK
        );
        assert_eq!(
            gpiob.pbsc.read(),
            ToolheadWatchdog::GPIOB_HOTEND_GATE_CLEAR_MASK
        );

        // Link watchdog tick timeout
        let mut link_wdog = ToolheadWatchdog::new();
        let mut timed_out = false;
        for _ in 0..ToolheadWatchdog::DEFAULT_LINK_TIMEOUT_TICKS {
            timed_out = link_wdog.tick_10khz_link_watchdog(&gpioa, &gpiob);
        }
        assert!(timed_out);
        assert!(link_wdog.hotend_killed);
    }

    #[test]
    fn test_toolhead_isr_dispatcher() {
        use super::interrupts::*;
        use super::registers::*;
        use super::watchdog_brownout::ToolheadWatchdog;

        let mut dispatcher = ToolheadIsrDispatcher::new();
        let gpioa = ToolGpioRegisterBlock::default();
        let gpiob = ToolGpioRegisterBlock::default();

        // 1. TIM2 10kHz endstop interrupt
        dispatcher.executive.endstops.set_homing_active(true);
        let homing_frame = dispatcher.on_tim2_10khz_endstop_irq(true, false).unwrap();
        assert_eq!(homing_frame.switch_id, HomingSwitchId::XAxisPa15 as u8);
        assert_eq!(dispatcher.tim2_irq_count, 1);

        // 2. SPI1 DMA RX interrupt
        let raw_spi = [0x40, 0x01, 0x80, 0xFE, 0x00, 0x08];
        let accel_frame = dispatcher.on_spi1_dma_rx_irq(raw_spi);
        assert!(accel_frame.verify());
        assert_eq!(dispatcher.spi1_rx_count, 1);

        // 3. USART1 Watchdog Timeout IRQ
        dispatcher
            .executive
            .extruder_hotend
            .set_hotend_target_temp(220.0)
            .ok();
        assert!(
            dispatcher
                .executive
                .extruder_hotend
                .hotend_power_gate_pb7_enabled
        );
        dispatcher.on_usart1_watchdog_timeout_irq(&gpioa, &gpiob);
        assert_eq!(dispatcher.usart1_timeout_count, 1);
        assert!(
            !dispatcher
                .executive
                .extruder_hotend
                .hotend_power_gate_pb7_enabled
        );
        assert_eq!(
            gpioa.pbsc.read(),
            ToolheadWatchdog::GPIOA_HOTEND_PWM_CLEAR_MASK
        );
        assert_eq!(
            gpiob.pbsc.read(),
            ToolheadWatchdog::GPIOB_HOTEND_GATE_CLEAR_MASK
        );

        // 4. EXTI1 PA1 FIFO Watermark IRQ
        assert!(dispatcher.on_exti1_pa1_fifo_watermark_irq());
        assert_eq!(dispatcher.exti1_fifo_watermark_count, 1);
    }

    #[test]
    fn test_resonance_sweep_sine_chirp_and_goertzel_modal_analysis() {
        use super::resonance_sweep::*;
        use vectra_core::math::sin_f32;

        let analyzer = ResonanceSweepAnalyzer::new();

        // 1. Chirp excitation endpoints & linear frequency ramp
        let (a0, f0) = analyzer.sample_chirp_excitation_accel_mms2(0.0);
        assert_eq!(f0, 1.0);
        assert_eq!(a0, 0.0);

        let (a10, f10) = analyzer.sample_chirp_excitation_accel_mms2(10.0);
        assert_eq!(f10, 11.0);
        assert!(a10.abs() <= 1500.0);

        let (a_end, f_end) = analyzer.sample_chirp_excitation_accel_mms2(132.0);
        assert_eq!(f_end, 133.0);
        assert!(a_end.abs() <= 1500.0);

        // Clamping beyond 132s
        let (_, f_overflow) = analyzer.sample_chirp_excitation_accel_mms2(200.0);
        assert_eq!(f_overflow, 133.0);

        // 2D planar projection along X and Y axes
        let (ax, ay) = analyzer
            .with_axis(SweepAxis::X)
            .sample_chirp_2d_accel_mms2(5.0);
        assert_ne!(ax, 0.0);
        assert_eq!(ay, 0.0);

        let (ax_y, ay_y) = analyzer
            .with_axis(SweepAxis::Y)
            .sample_chirp_2d_accel_mms2(5.0);
        assert_eq!(ax_y, 0.0);
        assert_ne!(ay_y, 0.0);

        // 2. Goertzel spectral power discrimination
        let sample_rate = 3200.0f32;
        let mut sine_50hz = [0i16; 320]; // 100 ms of 50 Hz tone
        for (i, sample) in sine_50hz.iter_mut().enumerate() {
            let t = i as f32 / sample_rate;
            let val = 1000.0 * sin_f32(2.0 * core::f32::consts::PI * 50.0 * t);
            *sample = val as i16;
        }

        let p_50hz = ResonanceSweepAnalyzer::evaluate_goertzel_power(&sine_50hz, sample_rate, 50.0);
        let p_20hz = ResonanceSweepAnalyzer::evaluate_goertzel_power(&sine_50hz, sample_rate, 20.0);
        let p_90hz = ResonanceSweepAnalyzer::evaluate_goertzel_power(&sine_50hz, sample_rate, 90.0);
        assert!(p_50hz > 1e7);
        assert!(p_50hz > p_20hz * 50.0);
        assert!(p_50hz > p_90hz * 50.0);

        // 3. Modal peak and damping ratio extraction
        // Synthetic resonance response at 45 Hz with half-power width ~ 7.4 Hz (zeta ~ 0.08)
        let mut resonant_samples = [0i16; 640]; // 200 ms
        for (i, sample) in resonant_samples.iter_mut().enumerate() {
            let t = i as f32 / sample_rate;
            // Damped harmonic oscillation response
            let decay = 1.0 / (1.0 + 20.0 * t + 200.0 * t * t);
            let val = 2000.0 * decay * sin_f32(2.0 * core::f32::consts::PI * 45.0 * t);
            *sample = val as i16;
        }

        let (fn_peak, zeta) = ResonanceSweepAnalyzer::identify_modal_peak_and_damping(
            &resonant_samples,
            sample_rate,
            20.0,
            80.0,
        );
        assert!(
            (fn_peak - 45.0).abs() <= 0.5,
            "Identified modal peak must be within 0.5 Hz of 45.0 Hz, got {}",
            fn_peak
        );
        assert!(zeta > 0.02 && zeta < 0.30);
    }

    #[test]
    fn test_toolhead_sensor_suite_hotend_ntc_and_fan_diagnostics() {
        use super::sensors::*;

        // 1. Hotend B=4267K conversion accuracy
        let temp_25c = hotend_adc12_to_celsius_b4267(3911.0);
        assert!((temp_25c - 25.0).abs() < 1.0);
        let temp_open = hotend_adc12_to_celsius_b4267(4085.0);
        assert!(temp_open <= -15.0);
        let temp_short = hotend_adc12_to_celsius_b4267(10.0);
        assert!(temp_short >= 300.0);

        // 2. Sensor suite hotend thermistor boxcar and debouncing
        let mut suite = ToolheadSensorSuite::new();
        assert!(suite.is_healthy());

        for _ in 0..16 {
            assert!(suite.push_hotend_adc_sample(3911).is_ok());
        }
        assert!((suite.hotend_temperature_c - 25.0).abs() < 1.0);

        // Open-circuit fault debounce (4 samples)
        for _ in 0..3 {
            assert!(suite.push_hotend_adc_sample(4090).is_ok());
        }
        let fault_open = suite.push_hotend_adc_sample(4090);
        assert_eq!(
            fault_open,
            Err(HotendThermistorFault::OpenCircuitDisconnected)
        );
        assert!(!suite.is_healthy());

        // Recovery on normal sample
        assert!(suite.push_hotend_adc_sample(3911).is_ok());
        assert_eq!(suite.open_circuit_debounce, 0);

        // Short-circuit fault debounce (4 samples)
        for _ in 0..3 {
            assert!(suite.push_hotend_adc_sample(5).is_ok());
        }
        let fault_short = suite.push_hotend_adc_sample(5);
        assert_eq!(fault_short, Err(HotendThermistorFault::ShortCircuitToGnd));

        // 3. Cooling fan RPM & current diagnostics
        let mut suite2 = ToolheadSensorSuite::new();

        // Normal operating state
        assert!(suite2.update_heatsink_fan(true, 5000, 75).is_ok());
        assert!(suite2.update_part_blower(200, 4000, 150).is_ok());
        assert!(suite2.is_healthy());

        // Heatsink fan stall detection (3 consecutive samples)
        assert!(suite2.update_heatsink_fan(true, 0, 75).is_ok());
        assert!(suite2.update_heatsink_fan(true, 0, 75).is_ok());
        let stall = suite2.update_heatsink_fan(true, 0, 75);
        assert_eq!(stall, Err(FanFault::StalledOrDisconnected));
        assert!(!suite2.is_healthy());

        // Part blower overcurrent detection
        let mut suite3 = ToolheadSensorSuite::new();
        assert!(suite3.update_part_blower(255, 4500, 500).is_ok());
        assert!(suite3.update_part_blower(255, 4500, 500).is_ok());
        let oc = suite3.update_part_blower(255, 4500, 500);
        assert_eq!(oc, Err(FanFault::OvercurrentShortCircuit));

        // Part blower open-circuit (undercurrent) detection
        let mut suite4 = ToolheadSensorSuite::new();
        assert!(suite4.update_part_blower(255, 0, 2).is_ok());
        assert!(suite4.update_part_blower(255, 0, 2).is_ok());
        let uc = suite4.update_part_blower(255, 0, 2);
        assert_eq!(uc, Err(FanFault::UndercurrentOpenCircuit));
    }

    #[test]
    fn test_toolhead_purge_ooze_controller_and_viscoelastic_estimator() {
        use super::toolhead_purge_ooze::*;

        // 1. Viscoelastic melt-chamber pressure state estimator
        let mut est = MeltChamberStateEstimator::new();
        assert_eq!(est.compressed_volume_mm3, 0.0);

        // Tau relaxation time temperature dependence
        let tau_200 = MeltChamberStateEstimator::compute_tau_viscoelastic(200.0);
        let tau_280 = MeltChamberStateEstimator::compute_tau_viscoelastic(280.0);
        assert!(
            tau_280 < tau_200,
            "Relaxation time must decrease as temperature rises"
        );

        // Extrude at 5 mm/s for 100 ms at 240C -> compressed volume builds up
        let v_after_extrusion = est.update_ode(5.0, 240.0, 0.1);
        assert!(v_after_extrusion > 0.5);
        assert!(est.estimated_pressure_mpa() > 5.0);

        // When stationary (e_dot = 0), relaxation ODE decays pressure over time
        let v_after_decay = est.update_ode(0.0, 240.0, 0.2);
        assert!(v_after_decay < v_after_extrusion);

        // When retracting, pressure rapidly collapses to zero
        let v_after_retract = est.update_ode(-RETRACT_FAST_SPEED_MMS, 240.0, 0.1);
        assert_eq!(v_after_retract, 0.0);

        // 2. Asymmetric S-curve retraction profile planner
        let profile = plan_retraction_profile(1.5);
        assert_eq!(profile.retract_distance_mm, 1.5);
        assert_eq!(profile.retract_speed_mms, 45.0);
        assert_eq!(profile.retract_accel_mms2, 5000.0);
        assert!(profile.retract_duration_sec > 0.03 && profile.retract_duration_sec < 0.06);

        // De-retraction: two stages (75% at 22 mm/s, 25% at 8 mm/s)
        assert_eq!(profile.prime_stage1_dist_mm, 1.5 * 0.75);
        assert_eq!(profile.prime_stage1_speed_mms, 22.0);
        assert_eq!(profile.prime_stage2_dist_mm, 1.5 * 0.25);
        assert_eq!(profile.prime_stage2_speed_mms, 8.0);
        assert!(profile.total_prime_duration_sec > profile.retract_duration_sec);

        // 3. Automated nozzle purge, decompression retract & cold-snap shear cycle
        let mut ctrl = ToolheadPurgeOozeController::new();
        assert_eq!(ctrl.phase, PurgeSnapPhase::Idle);
        assert!(!ctrl.ready_for_shear);
        assert_eq!(ctrl.fan_pb5_pwm, 0);

        // Start 15.0 mm^3 purge sequence
        ctrl.start_purge_and_snap(15.0);
        assert!(matches!(ctrl.phase, PurgeSnapPhase::ExtrudingPurge { .. }));

        // Advance through extrusion phase (15 mm^3 at 10 mm^3/s = 1.5s)
        for _ in 0..15 {
            ctrl.execute_purge_and_snap_cycle(0.1);
        }

        // Must transition to DecompressingRetract (1.5 mm at 45 mm/s = ~0.033s)
        assert!(matches!(
            ctrl.phase,
            PurgeSnapPhase::DecompressingRetract { .. }
        ));
        assert!(ctrl.total_extruded_mm > 6.0);

        // Advance decompression retract
        ctrl.execute_purge_and_snap_cycle(0.04);

        // Must activate PB5 part fan at 100% duty (255) for ColdSnapFreezing (400 ms)
        assert!(matches!(
            ctrl.phase,
            PurgeSnapPhase::ColdSnapFreezing { .. }
        ));
        assert_eq!(ctrl.fan_pb5_pwm, COLD_SNAP_FAN_DUTY);
        assert!(!ctrl.ready_for_shear);

        // Advance 400 ms cold-snap freezing blast
        ctrl.execute_purge_and_snap_cycle(0.2);
        assert_eq!(ctrl.fan_pb5_pwm, COLD_SNAP_FAN_DUTY);
        ctrl.execute_purge_and_snap_cycle(0.2);

        // Cold-snap neck freezing completes -> ReadyForShear asserted!
        assert_eq!(ctrl.phase, PurgeSnapPhase::ReadyForShear);
        assert!(ctrl.ready_for_shear);

        // Acknowledge shear wipe
        ctrl.acknowledge_shear_completed();
        assert_eq!(ctrl.phase, PurgeSnapPhase::Completed);
        assert!(!ctrl.ready_for_shear);
        assert_eq!(ctrl.fan_pb5_pwm, 0);
    }

    #[test]
    fn test_toolhead_boot_vector_table_validation() {
        let sp = default_initial_sp();
        let reset = APP_VECTOR_TABLE_BASE + 0x0101;
        let table = compute_vector_table_image(sp, reset);

        assert_eq!(table.len(), VECTOR_TABLE_SIZE);
        assert_eq!(table[VECTOR_INITIAL_SP_SLOT], 0x2002_4000);
        assert_eq!(
            table[VECTOR_RESET_SLOT],
            (APP_VECTOR_TABLE_BASE + 0x0100) | 1
        );

        // Reserved Cortex-M4 slots must be 0
        assert_eq!(table[7], 0);
        assert_eq!(table[8], 0);
        assert_eq!(table[9], 0);
        assert_eq!(table[10], 0);
        assert_eq!(table[13], 0);

        // Core toolhead peripheral IRQs must have Thumb bit set
        assert_eq!(table[VECTOR_EXTI1_IRQ_SLOT] & 1, 1);
        assert_eq!(table[VECTOR_SPI1_DMA_IRQ_SLOT] & 1, 1);
        assert_eq!(table[VECTOR_TIM2_IRQ_SLOT] & 1, 1);
        assert_eq!(table[VECTOR_USART1_IRQ_SLOT] & 1, 1);

        // Must validate against Flash IAP bounds
        assert!(validate_against_flash_iap(&table));

        // Validation fails if SP is unaligned or outside SRAM
        let mut corrupt_sp = table;
        corrupt_sp[VECTOR_INITIAL_SP_SLOT] = 0x2002_4002; // unaligned
        assert!(!validate_against_flash_iap(&corrupt_sp));

        corrupt_sp[VECTOR_INITIAL_SP_SLOT] = 0x1FFF_F000; // below SRAM base
        assert!(!validate_against_flash_iap(&corrupt_sp));

        // Validation fails if reset handler lacks Thumb bit
        let mut corrupt_reset = table;
        corrupt_reset[VECTOR_RESET_SLOT] = APP_VECTOR_TABLE_BASE + 0x0100; // even (no Thumb)
        assert!(!validate_against_flash_iap(&corrupt_reset));

        // Validation fails if reset handler is outside app flash
        corrupt_reset[VECTOR_RESET_SLOT] = (0x0800_2000) | 1; // bootloader flash
        assert!(!validate_against_flash_iap(&corrupt_reset));
    }

    #[test]
    fn test_spi1_96byte_dma_batch_packing_and_cobs_framing() {
        use vectra_core::cobs_wire::{cobs_decode_slice, AccelTelemetryBatch};

        // Construct 96-byte simulated SPI1 DMA buffer (16 samples * 6 bytes)
        let mut dma_raw = [0u8; 96];
        for i in 0..16 {
            let offset = i * 6;
            let sample_x = (100 + i as i16 * 10).to_le_bytes();
            let sample_y = (-50 - i as i16 * 5).to_le_bytes();
            let sample_z = (980 + i as i16).to_le_bytes();
            dma_raw[offset..offset + 2].copy_from_slice(&sample_x);
            dma_raw[offset + 2..offset + 4].copy_from_slice(&sample_y);
            dma_raw[offset + 4..offset + 6].copy_from_slice(&sample_z);
        }

        // Pack into batch with CRC-32C
        let batch = pack_spi1_dma_batch(42, 100_000, &dma_raw);
        assert_eq!(batch.seq_num, 42);
        assert_eq!(batch.sample_count, 16);
        assert_eq!(batch.start_timestamp_us, 100_000);
        assert_eq!(batch.samples[0], [100, -50, 980]);
        assert_eq!(batch.samples[15], [250, -125, 995]);
        assert!(batch.verify(), "Batch CRC-32C must verify");

        // COBS serialize for UART1 transmission
        let mut cobs_out = [0u8; 120];
        let written =
            emit_cobs_telemetry_batch(&batch, &mut cobs_out).expect("COBS encoding must succeed");
        assert!(written > AccelTelemetryBatch::FRAME_SIZE);
        assert_eq!(
            cobs_out[written - 1],
            0x00,
            "Trailing byte must be 0x00 delimiter"
        );

        // Verify that COBS encoded stream contains no embedded zeroes before delimiter
        assert!(
            !cobs_out[..written - 1].contains(&0x00),
            "COBS payload must contain zero null bytes"
        );

        // Decode COBS and verify exact match
        let mut decoded_buf = [0u8; AccelTelemetryBatch::FRAME_SIZE];
        let dec_len = cobs_decode_slice(&cobs_out[..written - 1], &mut decoded_buf)
            .expect("Decode must succeed");
        assert_eq!(dec_len, AccelTelemetryBatch::FRAME_SIZE);
        let raw_batch_bytes = pack_batch_bytes(&batch);
        assert_eq!(&decoded_buf[..], &raw_batch_bytes[..]);
    }

    #[test]
    fn test_toolhead_skyhook_kalman_filter_and_tustin_observer() {
        let mut kf = ToolheadSkyhookKalmanFilter::new();
        let raw_spi = [0x40, 0x01, 0x80, 0xFE, 0x00, 0x08];
        let frame = AccelTelemetryFrame::from_raw_spi_bytes(1, raw_spi);
        let v_vib = kf.ingest_frame_and_estimate_vibration_vel(&frame, [0.0, 0.0]);
        assert!(v_vib[0] > 0.0);
        assert!(v_vib[1] < 0.0);
        assert!(kf.err_cov[0] < 1.0 && kf.err_cov[1] < 1.0);
    }
}
