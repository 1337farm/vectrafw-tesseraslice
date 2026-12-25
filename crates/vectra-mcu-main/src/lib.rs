#![no_std]
//! `vectra-mcu-main`: Bare-Metal Real-Time Motion & Peripheral Firmware for the
//! Nations Tech `N32G455VEL7` Mainboard Microcontroller (ARM Cortex-M4F @ 144 MHz).

pub mod bed_leveling;
pub mod boot;
pub mod flash_iap;
pub mod interrupts;
pub mod protocol_executive;
pub mod registers;
pub mod settings_store;
pub mod stallguard_tuner;
pub mod step_compression;
pub mod step_dma;
pub mod thermal_fans;
pub mod thermistor_table;
pub mod tmc2209;
pub mod watchdog_brownout;

pub use tmc2209::*;

#[cfg(test)]
mod tests {
    use super::bed_leveling::*;
    use super::boot::*;
    use super::flash_iap::*;
    use super::protocol_executive::*;
    use super::settings_store::*;
    use super::stallguard_tuner::*;
    use super::step_dma::*;
    use super::thermal_fans::*;
    use super::tmc2209::*;
    use vectra_core::math::crc8_tmc2209;

    #[test]
    fn test_dual_channel_dma_pbsc_subtick_generation() {
        let mut gpioa = [0u32; 10];
        let mut gpioc = [0u32; 10];
        encode_subtick_pbsc_masks(5, -3, 2, &mut gpioa, &mut gpioc);

        let x_pulses = gpioc.iter().filter(|&&m| (m & (1 << 1)) != 0).count();
        let y_pulses = gpioa.iter().filter(|&&m| (m & (1 << 3)) != 0).count();
        let z_pulses = gpioc.iter().filter(|&&m| (m & (1 << 4)) != 0).count();

        assert_eq!(x_pulses, 5);
        assert_eq!(y_pulses, 3);
        assert_eq!(z_pulses, 2);
        assert!((gpioa[0] & (1 << 18)) != 0);
        assert!((gpioa[0] & (1 << 7)) != 0);
    }

    #[test]
    fn test_tmc2209_single_wire_datagrams_and_current_profiles() {
        let x_seq = Tmc2209InitSequence::for_axis(Tmc2209AxisChannel::XAxisPc2);
        let z_seq = Tmc2209InitSequence::for_axis(Tmc2209AxisChannel::ZAxisPc5);
        let e_seq = Tmc2209InitSequence::for_axis(Tmc2209AxisChannel::ExtruderEboardPb10);

        assert!(x_seq.gconf_dgram.verify());
        assert!(x_seq.ihold_irun_dgram.verify());
        assert!(x_seq.chopconf_dgram.verify());
        assert!(z_seq.ihold_irun_dgram.verify());
        assert!(e_seq.ihold_irun_dgram.verify());

        assert_eq!(x_seq.ihold_irun_dgram.bytes[1], 0x00);
        assert_eq!(z_seq.ihold_irun_dgram.bytes[1], 0x00);
        assert_eq!(e_seq.ihold_irun_dgram.bytes[1], 0x00);

        let ifcnt_req = Tmc2209ReadRequestDatagram::new_read_request(REG_IFCNT);
        assert_eq!(ifcnt_req.bytes[0], 0x05);
        assert_eq!(ifcnt_req.bytes[2], REG_IFCNT);

        let drv_status = Tmc2209DrvStatusDiagnostics::from_raw((1 << 31) | (16 << 16));
        assert!(drv_status.standstill_stst);
        assert!(drv_status.is_healthy());
        assert_eq!(drv_status.cs_actual, 16);
    }

    #[test]
    fn test_under_bed_strain_gauge_h1_tare_and_pb4_latch() {
        let mut ctrl = UnderBedStrainLevelingController::new();
        let mut tx = [0u8; 8];
        let len = ctrl.begin_probe_point(2, 2, &mut tx);
        assert_eq!(&tx[..len], b"H1\r\n");
        assert_eq!(ctrl.tare_count, 1);

        ctrl.on_h1_tare_acknowledged(5_000_000);
        let latched = ctrl.on_pb4_active_low_interrupt(-12_500, 208);
        assert!(latched);
        assert_eq!(ctrl.mesh_z_offsets_nm[2][2], -12_500);

        let h7_len = ctrl.start_h7_active_print_monitoring(&mut tx);
        assert_eq!(&tx[..h7_len], &[b'H', b'7', 1, b'\r', b'\n']);
        assert!(ctrl.on_h7_telemetry_sample(150).is_ok());
        assert!(ctrl.on_h7_telemetry_sample(900).is_err());
        assert!(matches!(ctrl.state, BedProbingState::FaultOverload { .. }));
    }

    #[test]
    fn test_sustained_snag_force_and_i16_min_overflow() {
        let mut ctrl = UnderBedStrainLevelingController::new();
        let mut tx = [0u8; 8];
        let _ = ctrl.start_h7_active_print_monitoring(&mut tx);

        // 25 samples of 350g must not trip yet
        for _ in 0..25 {
            assert!(ctrl.on_h7_telemetry_sample(350).is_ok());
        }
        // 26th sample trips sustained snag fault (>250ms)
        assert!(ctrl.on_h7_telemetry_sample(350).is_err());
        assert!(matches!(
            ctrl.state,
            BedProbingState::FaultOverload {
                measured_grams: 350
            }
        ));

        // i16::MIN underflow test
        let mut ctrl2 = UnderBedStrainLevelingController::new();
        let _ = ctrl2.start_h7_active_print_monitoring(&mut tx);
        assert!(ctrl2.on_h7_telemetry_sample(i16::MIN).is_err());
        assert!(matches!(
            ctrl2.state,
            BedProbingState::FaultOverload {
                measured_grams: 32768
            }
        ));
    }

    #[test]
    fn test_heated_bed_110c_ceiling_and_driver_fan_pb7() {
        let mut therm = MainboardThermalFanController::new();
        assert!(therm.set_bed_target_temp(115.0).is_err());
        assert!(therm.set_bed_target_temp(60.0).is_ok());

        let duty = therm.update_10hz(25.0, true, 0.1);
        assert!(duty > 0);
        assert_eq!(therm.stepper_driver_fan_pwm_pb7, 255);
    }

    #[test]
    fn test_mainboard_uart5_executive_and_ntc3950_adc() {
        let mut exec = MainboardMcuExecutive::new();
        let hdr = [0xB1u8, 4u8, (-2i8) as u8, 1u8];
        let crc = crc8_tmc2209(&hdr);
        assert!(exec
            .process_uart5_frame(&[hdr[0], hdr[1], hdr[2], hdr[3], crc])
            .is_ok());
        assert_eq!(exec.pos_steps_a, 4);
        assert_eq!(exec.pos_steps_b, -2);
        assert_eq!(exec.pos_steps_z, 1);

        // Opcode 0xB2 dispatches probe point
        let b2_hdr = [0xB2u8, 1u8, 2u8, 0u8];
        let b2_crc = crc8_tmc2209(&b2_hdr);
        assert!(exec
            .process_uart5_frame(&[b2_hdr[0], b2_hdr[1], b2_hdr[2], b2_hdr[3], b2_crc])
            .is_ok());
        assert!(matches!(
            exec.bed_leveling.state,
            BedProbingState::AwaitingH1TareAck {
                grid_x: 1,
                grid_y: 2
            }
        ));

        // Emergency halt frame flushes DMA buffers
        assert!(exec.process_uart5_frame(&[0xAA, 0x55, 0x01, 0xFF]).is_ok());
        assert!(exec.emergency_halted);

        let temp_25c = ntc3950_adc12_to_celsius(3310);
        assert!((temp_25c - 25.0).abs() < 0.5);
        let temp_220c = ntc3950_adc12_to_celsius(131);
        assert!((temp_220c - 220.0).abs() < 0.5);
    }

    #[test]
    fn test_n32g455_register_block_memory_layouts() {
        use super::registers::*;
        use core::mem::size_of;

        assert_eq!(size_of::<GpioRegisterBlock>(), 24);
        assert_eq!(size_of::<Tim1RegisterBlock>(), 80);
        assert_eq!(size_of::<IwdgRegisterBlock>(), 16);
        assert_eq!(size_of::<PwrRegisterBlock>(), 8);

        let gpio = GpioRegisterBlock::default();
        gpio.pl_cfg.write(0x3300);
        assert_eq!(gpio.pl_cfg.read(), 0x3300);
        gpio.pbsc.write((1 << 3) | (1 << 19));
        assert_eq!(gpio.pbsc.read(), (1 << 3) | (1 << 19));
    }

    #[test]
    fn test_iwdg_watchdog_and_pvd_brownout_protection() {
        use super::registers::*;
        use super::watchdog_brownout::*;

        let mut iwdg_mgr = IwdgSafetyManager::new();
        let iwdg_regs = IwdgRegisterBlock::default();
        iwdg_mgr.init(&iwdg_regs);
        assert!(iwdg_mgr.initialized);
        assert_eq!(iwdg_regs.predv.read(), IwdgSafetyManager::PRESCALER_DIV64);
        assert_eq!(iwdg_regs.relv.read(), IwdgSafetyManager::RELOAD_20MS);
        assert_eq!(iwdg_regs.key.read(), IwdgSafetyManager::KEY_ENABLE);

        iwdg_mgr.kick(&iwdg_regs);
        assert_eq!(iwdg_regs.key.read(), IwdgSafetyManager::KEY_RELOAD);
        assert_eq!(iwdg_mgr.kick_count, 1);

        let mut pvd = PvdBrownoutDetector::new();
        let mut pwr = PwrRegisterBlock::default();
        pvd.init(&mut pwr);
        assert!(pvd.initialized);
        assert_eq!(
            pwr.ctrl.read()
                & (PvdBrownoutDetector::PWR_CTRL_PVDE | PvdBrownoutDetector::PWR_CTRL_PLS_2_9V),
            PvdBrownoutDetector::PWR_CTRL_PVDE | PvdBrownoutDetector::PWR_CTRL_PLS_2_9V
        );

        let gpioa = GpioRegisterBlock::default();
        let gpiob = GpioRegisterBlock::default();
        pvd.execute_emergency_shutdown(&gpioa, &gpiob);
        assert!(pvd.brownout_triggered);
        assert_eq!(pvd.emergency_shutdown_count, 1);
        assert_eq!(
            gpioa.pbsc.read(),
            PvdBrownoutDetector::GPIOA_DISABLE_STEPPERS_MASK
        );
        assert_eq!(
            gpiob.pbsc.read(),
            PvdBrownoutDetector::GPIOB_DISABLE_Z_CUT_BED_MASK
        );
    }

    #[test]
    fn test_mainboard_isr_dispatcher_tim1_exti4_pvd_uart5() {
        use super::interrupts::*;
        use super::registers::*;

        use super::watchdog_brownout::PvdBrownoutDetector;

        let mut dispatcher = MainboardIsrDispatcher::new();
        let gpioa = GpioRegisterBlock::default();
        let gpiob = GpioRegisterBlock::default();

        // 2. EXTI4 PB4 under-bed strain gauge touch latch (after H1 zero-tare acknowledgement)
        let mut tx = [0u8; 8];
        dispatcher
            .executive
            .bed_leveling
            .begin_probe_point(1, 1, &mut tx);
        dispatcher
            .executive
            .bed_leveling
            .on_h1_tare_acknowledged(5_000_000);
        let latched = dispatcher.on_exti4_pb4_irq(-15_000, 208);
        assert!(latched);
        assert_eq!(dispatcher.latched_z_nm, Some(-15_000));
        assert_eq!(dispatcher.latch_grams, 208);
        // 3. EXTI15 PB15 Z physical limit switch latch
        assert!(dispatcher.on_exti15_pb15_irq(220_000_000));
        assert!(dispatcher.z_endstop_tripped);
        assert_eq!(dispatcher.latched_z_nm, Some(220_000_000));

        // 4. EXTI14 PB14 filament runout switch latch
        assert!(dispatcher.on_exti14_pb14_irq(true)); // Switch opened -> runout
        assert!(dispatcher.filament_runout_active);

        // 5. PVD Brownout IRQ
        dispatcher.on_pvd_brownout_irq(&gpioa, &gpiob);
        assert_eq!(dispatcher.brownout_count, 1);
        assert!(!dispatcher.executive.steppers_enabled);
        assert_eq!(
            gpioa.pbsc.read(),
            PvdBrownoutDetector::GPIOA_DISABLE_STEPPERS_MASK
        );
        assert_eq!(
            gpiob.pbsc.read(),
            PvdBrownoutDetector::GPIOB_DISABLE_Z_CUT_BED_MASK
        );

        // 6. UART5 frame
        let hdr = [0xB1u8, 2u8, 3u8, 1u8];
        let crc = crc8_tmc2209(&hdr);
        assert!(dispatcher
            .on_uart5_rx_irq(&[hdr[0], hdr[1], hdr[2], hdr[3], crc])
            .is_ok());
        assert_eq!(dispatcher.executive.pos_steps_a, 2);
    }

    #[test]
    fn test_n32g455_dma1_and_adc1_registers() {
        use super::protocol_executive::ntc3950_adc12_to_celsius;
        use super::registers::*;
        use core::mem::size_of;

        assert_eq!(size_of::<Dma1ChannelBlock>(), 20);
        assert_eq!(size_of::<Dma1RegisterBlock>(), 148);
        assert_eq!(size_of::<Adc1RegisterBlock>(), 80);

        let dma1 = Dma1RegisterBlock::default();
        // Configure DMA1 Channel 2 for GPIOA->PBSC
        dma1.ch2_gpioa().paddr.write(0x4001_0810);
        dma1.ch2_gpioa().txnum.write(10);
        assert_eq!(dma1.channels[1].paddr.read(), 0x4001_0810);
        assert_eq!(dma1.channels[1].txnum.read(), 10);

        // Configure DMA1 Channel 3 for GPIOC->PBSC
        dma1.ch3_gpioc().paddr.write(0x4001_1010);
        dma1.ch3_gpioc().txnum.write(10);
        assert_eq!(dma1.channels[2].paddr.read(), 0x4001_1010);
        assert_eq!(dma1.channels[2].txnum.read(), 10);

        // ADC1 bed thermistor sampling
        let adc1 = Adc1RegisterBlock::default();
        adc1.ctrl2.write(1); // ADON
        adc1.dat.write(3310);
        assert_eq!(adc1.read_dat12(), 3310);
        let temp = ntc3950_adc12_to_celsius(adc1.read_dat12());
        assert!((temp - 25.0).abs() < 0.5);
    }

    #[test]
    fn test_ntc_thermistor_oversampling_and_fault_debounce() {
        use super::thermistor_table::*;

        // 1. Validate IEEE-754 fast_ln_f32 precision
        assert_eq!(fast_ln_f32(1.0), 0.0);
        let ln_e = fast_ln_f32(core::f32::consts::E);
        assert!((ln_e - 1.0).abs() < 1e-6);
        let ln_2 = fast_ln_f32(2.0);
        assert!((ln_2 - core::f32::consts::LN_2).abs() < 1e-6);

        // 2. Validate calibrated 33-point lookup table
        let temp_25c = adc12_to_celsius_lut(3310.0);
        assert!((temp_25c - 25.0).abs() < 0.1);
        let temp_220c = adc12_to_celsius_lut(131.0);
        assert!((temp_220c - 220.0).abs() < 0.1);
        let temp_open = adc12_to_celsius_lut(4085.0);
        assert!(temp_open <= -15.0);
        let temp_short = adc12_to_celsius_lut(10.0);
        assert!(temp_short >= 300.0);

        // 3. Validate Steinhart-Hart conversion
        let temp_sh_25c = adc12_to_celsius_steinhart_hart(3310.0);
        assert!((temp_sh_25c - 28.0).abs() < 4.0);

        // 4. Test NtcThermistorConverter 16-sample boxcar filter
        let mut conv = NtcThermistorConverter::new();
        for _ in 0..16 {
            let res = conv.push_raw_adc_sample(3310);
            assert!(res.is_ok());
        }
        assert_eq!(conv.count, 16);
        assert!((conv.filtered_adc() - 3310.0).abs() < 1e-3);
        assert!((conv.last_valid_temp_c - 25.0).abs() < 0.1);

        // 5. Test 4-sample open-circuit fault debounce
        conv.reset();
        // 1st, 2nd, 3rd open-circuit samples do not trigger fault yet
        for _ in 0..3 {
            assert!(conv.push_raw_adc_sample(4090).is_ok());
            assert!(!conv.is_faulted());
        }
        // 4th consecutive open-circuit sample latches fault
        let fault = conv.push_raw_adc_sample(4090);
        assert_eq!(fault, Err(ThermistorFault::OpenCircuitDisconnected));
        assert!(conv.is_faulted());

        // 6. Test short-circuit debounce & recovery on valid sample
        conv.reset();
        for _ in 0..3 {
            assert!(conv.push_raw_adc_sample(5).is_ok());
        }
        // Valid sample resets debounce counter
        assert!(conv.push_raw_adc_sample(3000).is_ok());
        assert_eq!(conv.short_circuit_debounce, 0);

        // Now feed 4 consecutive short-circuit samples
        for _ in 0..3 {
            assert!(conv.push_raw_adc_sample(5).is_ok());
        }
        let fault_short = conv.push_raw_adc_sample(5);
        assert_eq!(fault_short, Err(ThermistorFault::ShortCircuitToGnd));
        assert!(conv.is_faulted());
    }

    #[test]
    fn test_n32g455_flash_iap_controller_and_vector_validation() {
        use super::flash_iap::*;

        // 1. Vector table header validation
        let valid_header = CortexM4VectorTableHeader {
            initial_sp: 0x2001_8000,    // Within SRAM 0x2000_0000..=0x2002_4000
            reset_handler: 0x0800_A101, // Thumb bit set, address 0x0800_A100 in application flash
            nmi_handler: 0x0800_A201,
            hard_fault_handler: 0x0800_A301,
        };
        assert!(validate_app_vector_table(&valid_header));

        // Invalid SP (outside SRAM)
        let invalid_sp = CortexM4VectorTableHeader {
            initial_sp: 0x2003_0000,
            ..valid_header
        };
        assert!(!validate_app_vector_table(&invalid_sp));

        // Invalid Thumb alignment (even reset handler address)
        let unaligned_reset = CortexM4VectorTableHeader {
            reset_handler: 0x0800_A100, // bit 0 == 0!
            ..valid_header
        };
        assert!(!validate_app_vector_table(&unaligned_reset));

        // Invalid reset handler in bootloader sector (< 0x0800_A000)
        let bootloader_reset = CortexM4VectorTableHeader {
            reset_handler: 0x0800_4001,
            ..valid_header
        };
        assert!(!validate_app_vector_table(&bootloader_reset));

        // 2. Controller unlock and safety sector boundary protection
        let mut ctrl = N32G455FlashIapController::new();
        let mut regs = FlashRegisterBlock::default();
        assert_eq!(ctrl.state, FlashIapState::Locked);

        // Erase fails when locked
        assert_eq!(
            ctrl.erase_page(0x0800_A000, &mut regs),
            Err(FlashIapError::FlashLocked)
        );

        // Unlock controller
        assert!(ctrl.unlock(&mut regs).is_ok());
        assert!(ctrl.is_unlocked);
        assert_eq!(ctrl.state, FlashIapState::Ready);

        // Bootloader sector (0x0800_0000 .. 0x0800_A000) is strictly protected!
        assert_eq!(
            ctrl.erase_page(BOOTLOADER_BASE, &mut regs),
            Err(FlashIapError::ProtectedBootloaderSector(BOOTLOADER_BASE))
        );
        assert_eq!(
            ctrl.erase_page(0x0800_8000, &mut regs),
            Err(FlashIapError::ProtectedBootloaderSector(0x0800_8000))
        );
        assert_eq!(
            ctrl.program_word(0x0800_2000, 0x1234_5678, &mut regs),
            Err(FlashIapError::ProtectedBootloaderSector(0x0800_2000))
        );

        // Erase application page (Page 20 at 0x0800_A000)
        assert!(ctrl.erase_page(APP_VECTOR_TABLE_BASE, &mut regs).is_ok());
        assert!(ctrl.is_page_erased(20));
        assert_eq!(ctrl.pages_erased_count, 1);

        // Program word in application space
        assert!(ctrl
            .program_word(APP_VECTOR_TABLE_BASE, 0x2001_8000, &mut regs)
            .is_ok());
        assert_eq!(ctrl.words_programmed_count, 1);

        // 3. Full image CRC32C integrity verification
        let mut image = [0xFFu8; 64];
        let header_bytes = valid_header.to_bytes();
        image[0..16].copy_from_slice(&header_bytes);
        let expected_crc = crc32c_compute(&image);

        let verified = ctrl.verify_image_integrity(&image, expected_crc);
        assert!(verified.is_ok());
        assert_eq!(verified.unwrap().reset_handler, 0x0800_A101);

        // Corrupted CRC triggers error
        let corrupted = ctrl.verify_image_integrity(&image, expected_crc ^ 0xA5A5);
        assert!(matches!(
            corrupted,
            Err(FlashIapError::Crc32cMismatch { .. })
        ));
    }

    #[test]
    fn test_mainboard_pll_step_synchronizer_and_nibble_unpacking() {
        use super::step_compression::*;

        // 1. Test 4-bit signed nibble pack & unpack round-trip (-8..=+7)
        let x_in = [-8, -5, -1, 0, 1, 3, 5, 7, -4, 2];
        let y_in = [0, 1, 2, 3, 4, 5, 6, 7, -8, -1];
        let z_in = [-2, -1, 0, 1, 2, -3, 3, -4, 4, 0];

        let packed = pack_nibble_step_batch(&x_in, &y_in, &z_in);
        let (x_out, y_out, z_out) = unpack_nibbles(&packed);
        assert_eq!(x_in, x_out);
        assert_eq!(y_in, y_out);
        assert_eq!(z_in, z_out);

        // 2. Test CompressedStepBatchFrame seal and verify
        let frame = CompressedStepBatchFrame::new(42, 1_000_000, packed);
        assert!(frame.verify());
        assert_eq!(frame.seq, 42);
        assert_eq!(frame.host_timestamp_us, 1_000_000);

        let mut corrupted_frame = frame;
        corrupted_frame.packed_nibbles[0] ^= 0x55;
        assert!(!corrupted_frame.verify());

        // 3. Test unpacking to GPIO_PBSC atomic bit set/reset masks
        let mut gpioa = [0u32; SUBTICKS_PER_FRAME];
        let mut gpiob = [0u32; SUBTICKS_PER_FRAME];
        let mut gpioc = [0u32; SUBTICKS_PER_FRAME];
        unpack_nibble_step_batch(&frame, &mut gpioa, &mut gpiob, &mut gpioc);

        // Subtick 0: x = -8 (PB15 high, PC0 low dir), y = 0 (PA3 low), z = -2 (PC4 high, PA7 low dir)
        assert_ne!(gpiob[0] & (1 << 15), 0); // PB15 set (X step)
        assert_ne!(gpioc[0] & (1 << 16), 0); // PC0 reset (X rev dir)
        assert_ne!(gpioa[0] & (1 << (3 + 16)), 0); // PA3 reset (Y idle)
        assert_ne!(gpioc[0] & (1 << 4), 0); // PC4 set (Z step)
        assert_ne!(gpioa[0] & (1 << (7 + 16)), 0); // PA7 reset (Z rev dir)

        // Subtick 1: x = -5 (PB15 set), y = 1 (PA3 set, PA2 high dir), z = -1 (PC4 set, PA7 low dir)
        assert_ne!(gpiob[1] & (1 << 15), 0); // PB15 set
        assert_ne!(gpioa[1] & (1 << 3), 0); // PA3 set (Y step)
        assert_ne!(gpioa[1] & (1 << 2), 0); // PA2 set (Y fwd dir)

        // Subtick 3: x = 0 (PB15 reset), y = 3 (PA3 set, PA2 high dir), z = 1 (PC4 set, PA7 high dir)
        assert_ne!(gpiob[3] & (1 << (15 + 16)), 0); // PB15 reset (X idle)
        assert_ne!(gpioa[3] & (1 << 3), 0); // PA3 set
        assert_ne!(gpioc[3] & (1 << 4), 0); // PC4 set
        assert_ne!(gpioa[3] & (1 << 7), 0); // PA7 set (Z fwd dir)

        // 4. Test MainboardPllStepSynchronizer PI clock locking
        let mut pll = MainboardPllStepSynchronizer::new();
        assert!(!pll.is_locked());

        // First timestamp initializes base
        let arr0 = pll.update_pll(100_000);
        assert_eq!(arr0, NOMINAL_TIM1_ARR);
        assert_eq!(pll.mcu_time_us, 100_000.0);

        // Simulate host clock running with +80 ppm drift (host dt = 250.02 us)
        let mut host_t = 100_000.0;
        for _ in 0..100 {
            host_t += 250.02;
            pll.update_pll(host_t as u64);
        }

        // Must lock within +/- 1.0 us
        assert!(pll.is_locked());
        assert!(pll.phase_error_us().abs() <= 1.0);

        // Reset and test negative drift (-80 ppm, host dt = 249.98 us)
        pll.reset();
        pll.update_pll(200_000);
        let mut host_t2 = 200_000.0;
        for _ in 0..100 {
            host_t2 += 249.98;
            pll.update_pll(host_t2 as u64);
        }
        assert!(pll.is_locked());
        assert!(pll.phase_error_us().abs() <= 1.0);
    }

    #[test]
    fn test_mainboard_boot_vector_table_validation() {
        let sp = default_initial_sp();
        let reset = default_reset_handler();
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

        // Core peripheral IRQs must have Thumb bit set
        assert_eq!(table[VECTOR_PVD_IRQ_SLOT] & 1, 1);
        assert_eq!(table[VECTOR_EXTI4_IRQ_SLOT] & 1, 1);
        assert_eq!(table[VECTOR_EXTI15_10_IRQ_SLOT] & 1, 1);
        assert_eq!(table[VECTOR_UART5_IRQ_SLOT] & 1, 1);

        // Must validate against Flash IAP requirements
        assert!(validate_against_flash_iap(&table));

        // Validation fails if SP is unaligned or out of SRAM range
        let mut corrupt_sp = table;
        corrupt_sp[VECTOR_INITIAL_SP_SLOT] = 0x2002_4001; // unaligned
        assert!(!validate_against_flash_iap(&corrupt_sp));

        corrupt_sp[VECTOR_INITIAL_SP_SLOT] = 0x2003_0000; // past SRAM limit
        assert!(!validate_against_flash_iap(&corrupt_sp));

        // Validation fails if reset handler lacks Thumb bit
        let mut corrupt_reset = table;
        corrupt_reset[VECTOR_RESET_SLOT] = APP_VECTOR_TABLE_BASE + 0x0100; // even (no Thumb)
        assert!(!validate_against_flash_iap(&corrupt_reset));

        // Validation fails if reset handler is outside app flash
        corrupt_reset[VECTOR_RESET_SLOT] = (0x0800_1000) | 1; // bootloader flash
        assert!(!validate_against_flash_iap(&corrupt_reset));
    }

    #[test]
    fn test_settings_store_journal_wear_leveling_and_recovery() {
        let backend =
            MockFlashBackend::<4096>::new(DEFAULT_JOURNAL_PAGE_0, FLASH_PAGE_SIZE as usize);
        let mut journal =
            SettingsJournal::new(backend, DEFAULT_JOURNAL_PAGE_0, DEFAULT_JOURNAL_PAGE_1);

        // 1. Initial recovery on blank flash must yield default settings and gen 0
        let recovered = journal.recover_or_default().expect("recover failed");
        assert_eq!(recovered, PrinterSettings::default());
        assert_eq!(journal.current_generation, 0);
        assert_eq!(journal.active_page_idx, 0);
        assert_eq!(journal.next_write_offset, 0);

        // 2. Modify settings and save
        let mut custom_settings = PrinterSettings {
            hotend_kp: 18.5,
            hotend_ki: 1.15,
            hotend_kd: 26.0,
            pressure_advance_k: 0.038,
            z_offset_mm: -0.125,
            bed_mesh_5x5_z_nm: {
                let mut mesh = [[0i32; 5]; 5];
                mesh[2][2] = 45_000;
                mesh
            },
            ..Default::default()
        };

        let gen1 = journal
            .save_settings(&custom_settings)
            .expect("save 1 failed");
        assert_eq!(gen1, 1);
        assert_eq!(journal.current_generation, 1);
        assert_eq!(journal.active_page_idx, 0);
        assert_eq!(journal.next_write_offset, JOURNAL_RECORD_SIZE);

        // 3. Perform 11 more saves to fill active page (page size 2048 / 160 = 12 records max)
        for i in 2..=12 {
            custom_settings.pressure_advance_k = 0.038 + (i as f32 * 0.001);
            let gen = journal
                .save_settings(&custom_settings)
                .expect("fill save failed");
            assert_eq!(gen, i);
            assert_eq!(journal.active_page_idx, 0);
            assert_eq!(
                journal.next_write_offset,
                (i as usize) * JOURNAL_RECORD_SIZE
            );
        }
        assert_eq!(journal.backend.page_erase_counts[0], 0);
        assert_eq!(journal.backend.page_erase_counts[1], 0);

        // 4. 13th save exceeds page 0 (12 * 160 = 1920; 1920 + 160 = 2080 > 2048) -> page wrap to page 1!
        custom_settings.pressure_advance_k = 0.055;
        let gen13 = journal
            .save_settings(&custom_settings)
            .expect("wrap save failed");
        assert_eq!(gen13, 13);
        assert_eq!(journal.active_page_idx, 1);
        assert_eq!(journal.next_write_offset, JOURNAL_RECORD_SIZE);
        // Destination page 1 was erased prior to write
        assert_eq!(journal.backend.page_erase_counts[1], 1);

        // 5. Simulate reboot: new journal instance recovers newest generation across pages
        let mut reboot_journal = SettingsJournal::new(
            journal.backend,
            DEFAULT_JOURNAL_PAGE_0,
            DEFAULT_JOURNAL_PAGE_1,
        );
        let recovered_after_reboot = reboot_journal
            .recover_or_default()
            .expect("reboot recover failed");
        assert_eq!(recovered_after_reboot, custom_settings);
        assert_eq!(reboot_journal.current_generation, 13);
        assert_eq!(reboot_journal.active_page_idx, 1);
        assert_eq!(reboot_journal.next_write_offset, JOURNAL_RECORD_SIZE);

        // 6. Test factory reset
        let reset_settings = reboot_journal.reset_to_defaults().expect("reset failed");
        assert_eq!(reset_settings, PrinterSettings::default());
        assert_eq!(reboot_journal.current_generation, 14);

        // 7. Test CRC corruption resilience: corrupt bytes of latest record on page 1
        let mut corrupt_backend = reboot_journal.backend;
        // The record was written at offset 160 in page 1 (which starts at 2048 in mock memory)
        corrupt_backend.memory[2048 + JOURNAL_RECORD_SIZE + 20] ^= 0xAA;
        let mut recovery_after_corruption = SettingsJournal::new(
            corrupt_backend,
            DEFAULT_JOURNAL_PAGE_0,
            DEFAULT_JOURNAL_PAGE_1,
        );
        let recovered_valid = recovery_after_corruption
            .recover_or_default()
            .expect("corrupt recovery failed");
        // Corrupted gen 14 record is discarded; falls back to gen 13 on page 1
        assert_eq!(recovered_valid, custom_settings);
        assert_eq!(recovery_after_corruption.current_generation, 13);
    }

    #[test]
    fn test_stallguard_sensorless_homing_tuner() {
        // Empty samples return None
        assert!(StallGuardTuner::compute_stats(&[]).is_none());

        // Baseline free-motion sweep samples (~120 StallGuard counts)
        let free_samples = [120u16, 122, 118, 124, 119, 121, 120, 123, 119, 122];
        let stats = StallGuardTuner::compute_stats(&free_samples).expect("stats failed");
        assert_eq!(stats.sample_count, 10);
        assert_eq!(stats.min_sg, 118);
        assert_eq!(stats.max_sg, 124);
        assert!(stats.std_dev < 3.0);

        // Tune X-axis: 50 mm/s, 80 steps/mm, 30% margin
        let tune = StallGuardTuner::tune_axis(
            Tmc2209AxisChannel::XAxisPc2,
            &free_samples,
            50.0,
            80.0,
            0.30,
        )
        .expect("tune failed");

        assert_eq!(tune.axis, Tmc2209AxisChannel::XAxisPc2);
        // raw_sgthrs = (118 * 0.5) * (1.0 - 0.30) = 59 * 0.7 = 41.3 -> 41
        assert_eq!(tune.recommended_sgthrs, 41);
        // Effective stall trigger level is 2 * 41 = 82
        // Margin counts = 118 - 82 = 36
        assert_eq!(tune.false_trigger_margin_counts, 36);
        assert!(tune.false_trigger_margin_ratio >= 0.30);

        // Check TCOOLTHRS value (> 0, within 20 bits)
        assert!(tune.recommended_tcoolthrs > 0);
        assert!(tune.recommended_tcoolthrs <= 0x000F_FFFF);

        // Datagram verification
        assert_eq!(tune.sgthrs_datagram.bytes[2] & 0x7F, REG_SGTHRS);
        assert_eq!(
            u32::from_be_bytes([
                tune.sgthrs_datagram.bytes[3],
                tune.sgthrs_datagram.bytes[4],
                tune.sgthrs_datagram.bytes[5],
                tune.sgthrs_datagram.bytes[6]
            ]),
            41
        );
        assert!(tune.sgthrs_datagram.verify());

        assert_eq!(tune.tcoolthrs_datagram.bytes[2] & 0x7F, REG_TCOOLTHRS);
        assert_eq!(
            u32::from_be_bytes([
                tune.tcoolthrs_datagram.bytes[3],
                tune.tcoolthrs_datagram.bytes[4],
                tune.tcoolthrs_datagram.bytes[5],
                tune.tcoolthrs_datagram.bytes[6]
            ]),
            tune.recommended_tcoolthrs
        );
        assert!(tune.tcoolthrs_datagram.verify());

        // Test trace evaluation: clean impact at sample 10
        let mut clean_trace = [120u16; 15];
        clean_trace[10] = 75; // below 82 -> stall
        clean_trace[11] = 40;
        clean_trace[12] = 10;
        clean_trace[13] = 0;
        clean_trace[14] = 0;

        let eval_clean = StallGuardTuner::evaluate_trace(&clean_trace, tune.recommended_sgthrs, 10);
        assert!(eval_clean.stall_detected);
        assert_eq!(eval_clean.stall_trigger_idx, Some(10));
        assert!(!eval_clean.false_trigger);
        assert_eq!(eval_clean.min_clearance_counts, 120 - 82);

        // Test trace evaluation: false trigger during free motion (sample 4 dips below trigger)
        let mut glitch_trace = clean_trace;
        glitch_trace[4] = 80; // below 82 -> false trigger before sample 10!
        let eval_glitch =
            StallGuardTuner::evaluate_trace(&glitch_trace, tune.recommended_sgthrs, 10);
        assert!(eval_glitch.stall_detected);
        assert_eq!(eval_glitch.stall_trigger_idx, Some(4));
        assert!(eval_glitch.false_trigger);
    }

    #[test]
    fn test_strict_bed_probe_latch_window_200_to_216g() {
        let mut ctrl = UnderBedStrainLevelingController::new();
        let mut tx = [0u8; 8];
        ctrl.begin_probe_point(2, 2, &mut tx);
        ctrl.on_h1_tare_acknowledged(10_000_000);

        // 199g: Below minimum threshold (200g) -> must NOT latch
        assert!(!ctrl.on_pb4_active_low_interrupt(10_000_000, 199));
        assert!(matches!(
            ctrl.state,
            BedProbingState::DescendingForContact { .. }
        ));

        // 217g: Above maximum threshold (216g) -> must NOT latch
        assert!(!ctrl.on_pb4_active_low_interrupt(10_000_000, 217));
        assert!(matches!(
            ctrl.state,
            BedProbingState::DescendingForContact { .. }
        ));

        // 250g: Previously passed with '+ 50' bug (<= 266g) -> now strictly REJECTED
        assert!(!ctrl.on_pb4_active_low_interrupt(10_000_000, 250));
        assert!(matches!(
            ctrl.state,
            BedProbingState::DescendingForContact { .. }
        ));

        // 200g: Lower boundary -> MUST latch
        assert!(ctrl.on_pb4_active_low_interrupt(10_000_000, 200));
        assert!(matches!(ctrl.state, BedProbingState::ContactLatched { .. }));

        // Reset and test upper boundary 216g -> MUST latch
        let mut ctrl2 = UnderBedStrainLevelingController::new();
        ctrl2.begin_probe_point(1, 1, &mut tx);
        ctrl2.on_h1_tare_acknowledged(5_000_000);
        assert!(ctrl2.on_pb4_active_low_interrupt(5_000_000, 216));
        assert!(matches!(
            ctrl2.state,
            BedProbingState::ContactLatched { .. }
        ));
    }

    #[test]
    fn test_uart5_opcode_0xb4_bed_pwm_throttle_and_0xb5_telemetry() {
        let mut exec = MainboardMcuExecutive::new();

        // 1. Send Opcode 0xB4 dynamic bed PWM limit frame: [0xB4, 128, 0, 0, crc8]
        let b4_header = [0xB4u8, 128u8, 0u8, 0u8];
        let b4_crc = crc8_tmc2209(&b4_header);
        assert!(exec
            .process_uart5_frame(&[
                b4_header[0],
                b4_header[1],
                b4_header[2],
                b4_header[3],
                b4_crc
            ])
            .is_ok());
        assert_eq!(exec.thermal_fans.max_bed_pwm_duty, 128);

        // Demand maximum bed heating at 25C with 100C target -> PID output must be clamped to 128
        assert!(exec.thermal_fans.set_bed_target_temp(100.0).is_ok());
        let duty = exec.thermal_fans.update_10hz(25.0, true, 0.1);
        assert_eq!(duty, 128);
        assert_eq!(exec.thermal_fans.bed_pwm_duty_pb9, 128);

        // 2. Telemetry serialization: Opcode 0xB5
        let mut tx_buf = [0u8; 8];
        let _ = exec
            .bed_leveling
            .start_h7_active_print_monitoring(&mut tx_buf);
        assert!(exec.bed_leveling.on_h7_telemetry_sample(185).is_ok());

        let mut telemetry_frame = [0u8; 5];
        exec.emit_bed_telemetry_frame(&mut telemetry_frame);
        assert_eq!(telemetry_frame[0], 0xB5);
        let weight = i16::from_be_bytes([telemetry_frame[1], telemetry_frame[2]]);
        assert_eq!(weight, 185);
        assert_eq!(telemetry_frame[4], crc8_tmc2209(&telemetry_frame[..4]));
    }
}
