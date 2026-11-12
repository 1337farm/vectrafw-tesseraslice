#![no_std]
//! `vectra-host`: Bare-Metal Multi-Core AMP Executive for the Allwinner T113-S3 Host SoC
//! (Dual ARM Cortex-A7 @ 1.2 GHz + Cadence HiFi4 DSP @ 600 MHz, 128 MB SIP DDR3).

extern crate alloc;

pub mod api_server;
pub mod bounded_alloc;
pub mod boot;
pub mod ccu_uart;
pub mod dsp_msgbox;
pub mod event_log;
pub mod exclude_object;
pub mod executive;
pub mod filesystem;
pub mod homing_coordinator;
pub mod interrupts;
pub mod ipc;
pub mod job_manager;
pub mod mmu;
pub mod network_stack;
pub mod ota_update;
pub mod peripherals;
pub mod registers;
pub mod ui_engine;
pub mod ui_screens;
pub mod watchdog;

#[cfg(test)]
mod tests {
    use super::api_server::*;
    use super::ccu_uart::*;
    use super::dsp_msgbox::*;
    use super::event_log::*;
    use super::exclude_object::*;
    use super::executive::*;
    use super::filesystem::*;
    use super::homing_coordinator::*;
    use super::ipc::*;
    use super::job_manager::*;
    use super::mmu::*;
    use super::network_stack::*;
    use super::ota_update::*;
    use super::peripherals::*;
    use super::ui_engine::*;
    use super::ui_screens::{
        export_rgb565_to_ppm, FramebufferRgb565, UiDashboardState, UiScreenId, UiScreenRouter,
    };
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;
    use core::mem::{align_of, size_of};
    use tessera_slicer::ingest_vault::QuantizedTriangleMicron;
    use tessera_slicer::mesh_slicer::PolygonContour2D;
    use vectra_core::hardware_map::t113_s3::*;
    use vectra_core::math::crc32c;
    use vectra_core::vectra_ir::{
        FeedforwardEventFlags, HomingSwitchId, SplitMcuHomingInterruptFrame,
    };
    use vectra_safety::filament_monitor::FilamentStatus;

    #[test]
    fn test_mmu_l1_page_table_126mb_cached_and_2mb_uncached_carveout() {
        let mut l1_table = [0u32; 4096];
        populate_l1_page_table(&mut l1_table);

        assert_eq!(l1_table[0x002] & 0xFFFFF, ATTR_DEVICE);
        for (mb, &entry) in l1_table.iter().enumerate().take(0x47E).skip(0x400) {
            assert_eq!(entry & 0xFFFFF, ATTR_NORMAL_WBWA);
            assert_eq!(entry >> 20, mb as u32);
        }
        for (mb, &entry) in l1_table.iter().enumerate().take(0x480).skip(0x47E) {
            assert_eq!(entry & 0xFFFFF, ATTR_DEVICE);
            assert_eq!(entry >> 20, mb as u32);
        }
    }

    #[test]
    fn test_spsc_lockless_queue_cache_alignment_and_fifo_order() {
        assert_eq!(align_of::<TrajectorySegment>(), 64);
        assert_eq!(align_of::<SharedTrajectoryQueue>(), 64);

        let mut q = SharedTrajectoryQueue::new();
        assert!(q.is_empty());

        let seg = TrajectorySegment {
            poly_x: [1.0, 2.0, 3.0, 0.0, 0.0, 0.0],
            poly_y: [4.0, 5.0, 6.0, 0.0, 0.0, 0.0],
            poly_z: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
            duration_ticks: 250,
            target_extruder_pos: 12.5,
        };
        assert!(q.push(seg).is_ok());
        assert_eq!(q.len(), 1);

        let popped = q.pop().expect("Segment must be popped");
        assert_eq!(popped, seg);
        assert!(q.is_empty());
    }

    #[test]
    fn test_apb2_150mhz_uart_230400_baud_error_elimination() {
        let (uncorrected_baud, uncorrected_err) =
            compute_uart_baud_accuracy(24_000_000, 6, UART_TARGET_BAUD);
        assert_eq!(uncorrected_baud as u32, 250_000);
        assert!(uncorrected_err > 8.5);

        let (corrected_baud, corrected_err) = compute_uart_baud_accuracy(
            APB2_CORRECTED_FREQ_HZ,
            UART_DLL_CORRECTED_230400,
            UART_TARGET_BAUD,
        );
        assert_eq!(corrected_baud as u32, 228_658);
        assert!((corrected_err - (-0.756)).abs() < 0.01);
    }

    #[test]
    fn test_hifi4_dsp_msgbox_rls_resonance_tracker() {
        let mut rls = HiFi4DspRlsTracker::new_ad5m_default();
        for _ in 0..20 {
            rls.update_rls_sample([1050.0, 800.0], [1000.0, 800.0], 59.0, 45.5);
        }
        assert!((rls.est_fx_center_hz - 59.0).abs() < 0.25);
        assert!((rls.est_fy_center_hz - 45.5).abs() < 0.25);

        let word = HiFi4DspRlsTracker::pack_msgbox_word(rls.est_fx_center_hz, rls.est_fy_center_hz);
        let (ux, uy) = HiFi4DspRlsTracker::unpack_msgbox_word(word);
        assert!((ux - rls.est_fx_center_hz).abs() < 0.02);
        assert!((uy - rls.est_fy_center_hz).abs() < 0.02);
    }

    #[test]
    fn test_split_mcu_homing_coordinator_two_stage_latch() {
        let mut coord = SplitMcuHomingCoordinator::new();
        coord.begin_homing_sequence();
        assert_eq!(coord.state, SplitMcuHomingState::ZCoarseSearch25MmS);
        coord.on_z_endstop_latch();
        assert_eq!(coord.state, SplitMcuHomingState::CoarseSearch25MmS);

        let f_coarse = SplitMcuHomingInterruptFrame::new(HomingSwitchId::BothXY).to_bytes();
        let halt_cmd = coord.on_uart1_rx_interrupt_frame(f_coarse).unwrap();
        assert_eq!(&halt_cmd[0..2], &[0xAA, 0x55]);
        assert_eq!(coord.state, SplitMcuHomingState::Retracting5Mm);

        coord.on_uart1_rx_interrupt_frame(f_coarse).unwrap();
        assert_eq!(coord.state, SplitMcuHomingState::FineLatch2_5MmS);

        coord.on_uart1_rx_interrupt_frame(f_coarse).unwrap();
        assert_eq!(
            coord.state,
            SplitMcuHomingState::HomedAtOrigin110Mm {
                latched_x_nm: 110_000_000,
                latched_y_nm: 110_000_000,
            }
        );
    }

    #[test]
    fn test_host_storage_display_and_gt911_touch_drivers() {
        let lcd = TconLcdTimingConfig::ad5m_480x272_default();
        assert!(EmacDmaDesc::is_in_uncached_dma_arena(lcd.fb0_phys_addr));
        assert!(EmacDmaDesc::is_in_uncached_dma_arena(lcd.fb1_phys_addr));

        let cbw = UsbBotCommandBlockWrapper::scsi_read_10(1, 2048, 8);
        assert_eq!(size_of::<UsbBotCommandBlockWrapper>(), 31);
        let xfer_len = cbw.d_cbw_data_transfer_length;
        assert_eq!(xfer_len, 4096);

        let pt = Gt911TouchPoint::decode_from_registers(
            0x81,
            [0x00, 0xF0, 0x00, 0x88, 0x00, 0x10, 0x00, 0x00],
        )
        .unwrap();
        assert_eq!(pt.x, 240);
        assert_eq!(pt.y, 136);
    }

    #[test]
    fn test_embedded_touch_ui_480x272_rendering_and_gt911_hit_testing() {
        let mut core0 = Core0HostExecutive::new();
        let mut core1 = Core1RealTimeExecutive::new();
        let mut fb = vec![0u32; LCD_WIDTH * LCD_HEIGHT];

        let snap = core0.snapshot_telemetry();
        core0.ui.render_frame(&mut fb, &snap);
        assert_eq!(core0.ui.frame_counter, 1);
        assert_eq!(core0.ui.active_backbuffer_idx, 1);

        // Tap "IntentSlicer" tab at (140, 18)
        let cmd1 = core0
            .on_touch_event(
                Gt911TouchPoint {
                    track_id: 0,
                    x: 140,
                    y: 18,
                    touch_size: 12,
                },
                &mut core1.homing,
            )
            .unwrap();
        assert_eq!(cmd1, UiCommand::SwitchTab(UiTab::IntentSlicer));

        // Tap Strength slider (axis 2 at Y = 52 + 2*30 = 112..134) near 90% width
        let slider_x = EmbeddedTouchUi::SLIDER_X_START + 288;
        let cmd2 = core0
            .on_touch_event(
                Gt911TouchPoint {
                    track_id: 0,
                    x: slider_x,
                    y: 120,
                    touch_size: 12,
                },
                &mut core1.homing,
            )
            .unwrap();
        assert!(matches!(
            cmd2,
            UiCommand::UpdateIntentAxis { axis_index: 2, .. }
        ));
        assert!(core0.pipeline.profile.enable_brick_stacking);
    }

    #[test]
    fn test_network_rest_and_flashforge_mcode_api_server() {
        let mut core0 = Core0HostExecutive::new();
        let mut core1 = Core1RealTimeExecutive::new();
        let mut resp = FixedResponseBuffer::<512>::new();

        // 1. Legacy Flashforge ~M105 temperature poll
        core0.on_network_request("~M105\r\n", &mut resp, &mut core1.homing);
        assert!(resp.as_str().contains("T0:25.0/220.0"));

        // 2. REST v1 status endpoint
        core0.on_network_request(
            "GET /api/v1/status HTTP/1.1\r\n\r\n",
            &mut resp,
            &mut core1.homing,
        );
        assert!(resp.as_str().contains("\"firmware\":\"VectraFW\""));
        assert!(resp.as_str().contains("\"slicer\":\"TesseraSlice\""));

        // 3. REST v1 Split-MCU Homing trigger
        let cmd = core0
            .on_network_request(
                "POST /api/v1/homing HTTP/1.1\r\n\r\n",
                &mut resp,
                &mut core1.homing,
            )
            .unwrap();
        assert_eq!(cmd, UiCommand::TriggerSplitMcuHomingXY);
        assert_eq!(core1.homing.state, SplitMcuHomingState::ZCoarseSearch25MmS);
    }

    #[test]
    fn test_dual_core_amp_executive_slice_to_4khz_uart5_dispatch() {
        let mut core0 = Core0HostExecutive::new();
        let mut core1 = Core1RealTimeExecutive::new();
        let mut spsc = SharedTrajectoryQueue::new();

        let raw_tris = [QuantizedTriangleMicron::from_mm(
            [95.0, 95.0, 0.0],
            [125.0, 95.0, 0.0],
            [110.0, 125.0, 0.4],
            0,
        )];
        let mut sorted_vslab = [QuantizedTriangleMicron::default(); 1];
        let contours = [PolygonContour2D {
            vertices: vec![[95.0, 95.0], [125.0, 95.0], [125.0, 125.0], [95.0, 125.0]],
            signed_area_mm2: 900.0,
        }];

        let enqueued = core0
            .slice_verify_and_enqueue_layer(
                &raw_tris,
                &mut sorted_vslab,
                &contours,
                LayerJobSpec {
                    layer_index: 0,
                    total_layers: 10,
                    feedrate_mm_s: 180.0,
                },
                &mut spsc,
            )
            .expect("Layer slice & safety gate verification must succeed");
        assert!(enqueued > 0);
        assert!(!spsc.is_empty());

        let (motor_cmd, uart5_frame) = core1.step_4khz_tick(&mut spsc);
        assert_eq!(uart5_frame[0], 0xB1);
        assert!(motor_cmd.motor_a_nm > 0);
    }

    #[test]
    fn test_stft_rls_wpa2_psu_governor_and_ui_oscilloscope() {
        let mut stft = StftSpectralPeakAnalyzer::new_3200hz();
        let mut rls = HiFi4DspRlsTracker::new_ad5m_default();
        for i in 0..256 {
            let t = (i as f32) / 3200.0;
            let ex = vectra_core::math::sin_f32(2.0 * core::f32::consts::PI * 60.0 * t) * 500.0;
            let ey = vectra_core::math::sin_f32(2.0 * core::f32::consts::PI * 45.0 * t) * 500.0;
            stft.push_residual_sample(ex, ey);
        }
        let (fx, fy) = stft.extract_peaks_and_update_rls(&mut rls, [500.0, 500.0], [0.0, 0.0]);
        assert!((fx - 60.0).abs() <= 2.5);
        assert!((fy - 45.0).abs() <= 2.5);

        // SDIO Wi-Fi WPA2-PSK 4-Way Handshake
        let mut wifi = SdioWifiController::new();
        for _ in 0..6 {
            wifi.advance_wpa2_handshake();
        }
        assert_eq!(
            wifi.state,
            Wpa2FourWayHandshakeState::ConnectedAesCcmpActive
        );
        assert!(wifi.ptk_installed);

        // SMHC2 eMMC IDMAC chain
        let mut descs = [SmhcDmaDesc::default(); 4];
        let n_descs =
            Smhc2EmmcController::build_idmac_chain(&mut descs, 0x47F0_0000, 0x4300_0000, 12_288);
        assert_eq!(n_descs, 3);

        // 350W PSU Power Budget Governor
        let psu = PsuPowerBudgetGovernor::ad5m_350w_default();
        let (capped_bed, total_w) = psu.govern_bed_pwm_for_psu_headroom(1.0, 1.0, 20_000.0);
        assert!(capped_bed < 1.0);
        assert!(total_w <= 340.0 + 1e-3);

        // Oscilloscope waveform & 8x8 bitmap font rendering
        let mut fb = vec![0u32; LCD_WIDTH * LCD_HEIGHT];
        EmbeddedTouchUi::draw_oscilloscope_trace(
            &mut fb,
            UiRect::new(16, 40, 200, 60),
            &[-0.8, -0.2, 0.4, 0.9, 0.1, -0.5],
            COLOR_ACCENT_CYAN,
        );
        assert!(fb.contains(&COLOR_ACCENT_CYAN));
    }

    #[test]
    fn test_gic400_registers_and_interrupt_dispatch() {
        use super::interrupts::*;
        use super::registers::*;

        assert_eq!(core::mem::size_of::<GicCpuInterfaceBlock>(), 28);
        assert_eq!(core::mem::size_of::<T113UartRegisterBlock>(), 32);
        assert_eq!(core::mem::size_of::<T113WatchdogBlock>(), 20);

        let mut dispatcher = Gic400InterruptDispatcher::new();
        let gicc = GicCpuInterfaceBlock::default();

        // 1. Dispatch IRQ_UART1_TOOLHEAD (49)
        gicc.iar.write(IRQ_UART1_TOOLHEAD);
        let d1 = dispatcher.dispatch_irq(&gicc, 100_000, 15);
        assert_eq!(d1, DispatchedIrq::ToolheadUart1);
        assert_eq!(gicc.eoir.read(), IRQ_UART1_TOOLHEAD);
        assert_eq!(dispatcher.uart1_stats.count, 1);
        assert_eq!(dispatcher.uart1_stats.last_latency_ticks, 15);

        // 2. Dispatch IRQ_UART5_MAINBOARD (53)
        gicc.iar.write(IRQ_UART5_MAINBOARD);
        let d2 = dispatcher.dispatch_irq(&gicc, 100_025, 20);
        assert_eq!(d2, DispatchedIrq::MainboardUart5);
        assert_eq!(gicc.eoir.read(), IRQ_UART5_MAINBOARD);
        assert_eq!(dispatcher.uart5_stats.count, 1);

        // 3. Dispatch IRQ_MSGBOX_HIFI4_DSP (17)
        gicc.iar.write(IRQ_MSGBOX_HIFI4_DSP);
        let d3 = dispatcher.dispatch_irq(&gicc, 100_300, 8);
        assert_eq!(d3, DispatchedIrq::HiFi4DspMsgbox);
        assert_eq!(gicc.eoir.read(), IRQ_MSGBOX_HIFI4_DSP);
        assert_eq!(dispatcher.msgbox_stats.count, 1);

        // 4. Dispatch IRQ_TCON_LCD_VBLANK (86)
        gicc.iar.write(IRQ_TCON_LCD_VBLANK);
        let d4 = dispatcher.dispatch_irq(&gicc, 116_666, 45);
        assert_eq!(d4, DispatchedIrq::TconLcdVblank);
        assert_eq!(gicc.eoir.read(), IRQ_TCON_LCD_VBLANK);
        assert_eq!(dispatcher.vblank_stats.count, 1);

        // 5. Spurious interrupt (1023)
        gicc.iar.write(IRQ_SPURIOUS);
        let d5 = dispatcher.dispatch_irq(&gicc, 120_000, 0);
        assert_eq!(d5, DispatchedIrq::Spurious);
        assert_eq!(dispatcher.spurious_irq_count, 1);

        // Priority validation
        assert!(
            get_deterministic_priority(IRQ_UART1_TOOLHEAD)
                < get_deterministic_priority(IRQ_UART5_MAINBOARD)
        );
        assert!(
            get_deterministic_priority(IRQ_UART5_MAINBOARD)
                < get_deterministic_priority(IRQ_MSGBOX_HIFI4_DSP)
        );
        assert!(
            get_deterministic_priority(IRQ_MSGBOX_HIFI4_DSP)
                < get_deterministic_priority(IRQ_TCON_LCD_VBLANK)
        );
    }

    #[test]
    fn test_t113_dual_core_watchdog_heartbeat_monitoring() {
        use super::registers::*;
        use super::watchdog::*;

        let mut wdog = T113HardwareWatchdog::new();
        let wdog_regs = T113WatchdogBlock::default();

        assert_eq!(
            wdog.check_and_kick(&wdog_regs, 100),
            Err(WatchdogFault::NotArmed)
        );

        // Arm watchdog at t = 1000 ms
        wdog.init(&wdog_regs, 1000);
        assert!(wdog.armed);
        assert_eq!(wdog_regs.irq_en.read(), T113HardwareWatchdog::IRQ_ENABLE);
        assert_eq!(
            wdog_regs.mode.read(),
            T113HardwareWatchdog::MODE_500MS_ENABLE
        );
        assert_eq!(wdog_regs.ctrl.read(), T113HardwareWatchdog::KEY_RESTART);

        // Clear ctrl reg on test mock to test refresh
        wdog_regs.ctrl.write(0);

        // Both cores heartbeat at t = 1200 ms (200 ms elapsed, well within 450 ms)
        wdog.heartbeat_core0(1200);
        wdog.heartbeat_core1(1200);
        let res = wdog.check_and_kick(&wdog_regs, 1250);
        assert!(res.is_ok());
        assert_eq!(wdog_regs.ctrl.read(), T113HardwareWatchdog::KEY_RESTART);

        // Core 1 hangs (last heartbeat at 1200 ms, current time 1700 ms -> 500 ms elapsed > 450 ms)
        wdog_regs.ctrl.write(0);
        wdog.heartbeat_core0(1680);
        let res_c1_hung = wdog.check_and_kick(&wdog_regs, 1700);
        assert_eq!(
            res_c1_hung,
            Err(WatchdogFault::Core1Hung { elapsed_ms: 500 })
        );
        assert_eq!(
            wdog_regs.ctrl.read(),
            0,
            "Hardware watchdog must not be kicked when Core 1 hangs"
        );

        // Core 0 hangs (last heartbeat at 1680 ms, current time 2200 ms -> 520 ms elapsed)
        wdog.heartbeat_core1(2150);
        let res_c0_hung = wdog.check_and_kick(&wdog_regs, 2200);
        assert_eq!(
            res_c0_hung,
            Err(WatchdogFault::Core0Hung { elapsed_ms: 520 })
        );
        assert_eq!(
            wdog_regs.ctrl.read(),
            0,
            "Hardware watchdog must not be kicked when Core 0 hangs"
        );

        // Both cores recovered
        wdog.heartbeat_core0(2210);
        wdog.heartbeat_core1(2210);
        let res_recovered = wdog.check_and_kick(&wdog_regs, 2220);
        assert!(res_recovered.is_ok());
        assert_eq!(wdog_regs.ctrl.read(), T113HardwareWatchdog::KEY_RESTART);
    }

    #[test]
    fn test_allwinner_display_gpio_and_usb_peripherals() {
        use super::peripherals::*;
        use core::mem::size_of;

        // 1. Port D GPIO Register Block
        assert_eq!(size_of::<PortDRegisterBlock>(), 36);
        let portd = PortDRegisterBlock::default();
        portd.configure_pd0_pd25_lcd_af2();
        assert_eq!(portd.pd_cfg0.read(), 0x2222_2222);
        assert_eq!(portd.pd_cfg1.read(), 0x2222_2222);
        assert_eq!(portd.pd_cfg2.read(), 0x2222_2222);
        assert_eq!(portd.pd_cfg3.read() & 0x0000_00FF, 0x0000_0022);

        // 2. TCON LCD & DE2 Register Blocks
        assert_eq!(size_of::<TconLcdRegisterBlock>(), 20);
        assert_eq!(size_of::<De2RegisterBlock>(), 16);
        let de2 = De2RegisterBlock::default();
        assert_eq!(de2.scanout_addr.read(), FB0_PHYS_ADDR as u32);
        de2.swap_vblank_framebuffer(true);
        assert_eq!(de2.scanout_addr.read(), FB1_PHYS_ADDR as u32);
        de2.swap_vblank_framebuffer(false);
        assert_eq!(de2.scanout_addr.read(), FB0_PHYS_ADDR as u32);

        // 3. USB BOT 13-Byte Command Status Wrapper (CSW)
        assert_eq!(size_of::<UsbBotCommandStatusWrapper>(), 13);
        let csw_pass = UsbBotCommandStatusWrapper::new(
            0x1234_5678,
            0,
            UsbBotCommandStatusWrapper::STATUS_COMMAND_PASSED,
        );
        assert!(csw_pass.is_success(0x1234_5678));
        assert!(!csw_pass.is_success(0x9999_9999));

        let csw_fail = UsbBotCommandStatusWrapper::new(
            0x1234_5678,
            512,
            UsbBotCommandStatusWrapper::STATUS_COMMAND_FAILED,
        );
        assert!(!csw_fail.is_success(0x1234_5678));

        // 4. EHCI Operational Registers
        assert_eq!(size_of::<EhciOperationalRegisters>(), 36);
        let ehci = EhciOperationalRegisters::default();
        ehci.usbcmd.write(0x0001); // Run/Stop
        assert_eq!(ehci.usbcmd.read(), 0x0001);
        ehci.portsc.write(0x1000);
        assert_eq!(ehci.portsc.read(), 0x1000);
    }

    #[test]
    fn test_fat32_boot_record_dir_entry_and_vslab_ring() {
        // 1. MBR Partition parsing at 0x1BE
        let mut mbr_sector = [0u8; 512];
        mbr_sector[510] = 0x55;
        mbr_sector[511] = 0xAA;
        let p0 = 0x1BE;
        mbr_sector[p0] = 0x80; // bootable
        mbr_sector[p0 + 4] = 0x0C; // FAT32 LBA
        mbr_sector[p0 + 8..p0 + 12].copy_from_slice(&2048u32.to_le_bytes()); // lba_start = 2048
        mbr_sector[p0 + 12..p0 + 16].copy_from_slice(&65536u32.to_le_bytes()); // sector_count = 65536

        let parts = Fat32BootRecord::parse_mbr(&mbr_sector).unwrap();
        assert!(parts[0].bootable);
        assert_eq!(parts[0].partition_type, 0x0C);
        assert!(parts[0].is_fat32());
        assert_eq!(parts[0].lba_start, 2048);
        assert_eq!(parts[0].sector_count, 65536);

        // 2. FAT32 BIOS Parameter Block (BPB) parsing
        let mut bpb_sector = [0u8; 512];
        bpb_sector[510] = 0x55;
        bpb_sector[511] = 0xAA;
        bpb_sector[11..13].copy_from_slice(&512u16.to_le_bytes()); // bytes_per_sector = 512
        bpb_sector[13] = 8; // sectors_per_cluster = 8
        bpb_sector[14..16].copy_from_slice(&32u16.to_le_bytes()); // reserved_sector_count = 32
        bpb_sector[16] = 2; // num_fats = 2
        bpb_sector[36..40].copy_from_slice(&1024u32.to_le_bytes()); // sectors_per_fat_32 = 1024
        bpb_sector[44..48].copy_from_slice(&2u32.to_le_bytes()); // root_cluster = 2

        let bpb = Fat32BootRecord::parse_bpb(&bpb_sector, 2048).unwrap();
        assert_eq!(bpb.bytes_per_sector, 512);
        assert_eq!(bpb.sectors_per_cluster, 8);
        assert_eq!(bpb.reserved_sector_count, 32);
        assert_eq!(bpb.num_fats, 2);
        assert_eq!(bpb.sectors_per_fat_32, 1024);
        assert_eq!(bpb.root_cluster, 2);

        // First data sector: 2048 + 32 + (2 * 1024) = 4128
        assert_eq!(bpb.first_data_sector(), 4128);
        assert_eq!(bpb.cluster_to_lba(2), 4128);
        assert_eq!(bpb.cluster_to_lba(3), 4136);

        // 3. 32-Byte Directory Entry Parsing
        let mut dir_raw = [0u8; 32];
        dir_raw[0..8].copy_from_slice(b"MODEL   ");
        dir_raw[8..11].copy_from_slice(b"STL");
        dir_raw[11] = Fat32DirEntry::ATTR_ARCHIVE; // 0x20
        dir_raw[20..22].copy_from_slice(&1u16.to_le_bytes()); // high 16 = 1
        dir_raw[26..28].copy_from_slice(&4u16.to_le_bytes()); // low 16 = 4 -> cluster = 65540
        dir_raw[28..32].copy_from_slice(&1_048_576u32.to_le_bytes()); // 1 MB file

        let entry = Fat32DirEntry::parse(&dir_raw).unwrap();
        assert_eq!(entry.filename, "MODEL.STL");
        assert_eq!(entry.start_cluster, 65540);
        assert_eq!(entry.file_size, 1_048_576);
        assert!(!entry.is_directory);
        assert_eq!(entry.lba_sector(&bpb), bpb.cluster_to_lba(65540));

        // Deleted entry filtering
        let mut del_raw = dir_raw;
        del_raw[0] = 0xE5;
        assert_eq!(
            Fat32DirEntry::parse(&del_raw),
            Err(StorageError::DeletedEntry)
        );

        // Volume label filtering
        let mut vol_raw = dir_raw;
        vol_raw[11] = Fat32DirEntry::ATTR_VOLUME_ID;
        assert_eq!(
            Fat32DirEntry::parse(&vol_raw),
            Err(StorageError::VolumeLabelOrLfn)
        );

        // 4. VslabDiskRing Circular Wear-Leveling Swap Arena
        let mut ring = VslabDiskRing::new(0x0010_0000, 32);
        let lba0 = ring.allocate_blocks(16).unwrap();
        assert_eq!(lba0, 0x0010_0000);
        assert_eq!(ring.used_blocks, 16);

        let lba1 = ring.allocate_blocks(16).unwrap();
        assert_eq!(lba1, 0x0010_0010);
        assert_eq!(ring.used_blocks, 32);

        // Ring is now full
        assert_eq!(ring.allocate_blocks(1), Err(StorageError::ArenaOutOfSpace));

        // Free 16 blocks and reallocate -> wraps around with generation counter increment
        ring.free_blocks(16).unwrap();
        assert_eq!(ring.used_blocks, 16);

        let lba_wrap = ring.allocate_blocks(8).unwrap();
        assert_eq!(lba_wrap, 0x0010_0000);
        assert_eq!(ring.get_block_generation(0).unwrap(), 2);
        assert_eq!(ring.get_block_generation(8).unwrap(), 1);

        let (min_g, max_g, total_alloc) = ring.wear_statistics();
        assert_eq!(min_g, 1);
        assert_eq!(max_g, 2);
        assert_eq!(total_alloc, 40);

        let hdr = ring.create_vslab_header(1, 100, 0x1234_5678, 0);
        assert_eq!(&hdr[0..4], &VslabDiskRing::VSLAB_MAGIC.to_le_bytes());
        assert_eq!(&hdr[16..20], &2u32.to_le_bytes());
    }

    #[test]
    fn test_ethernet_ipv4_packet_processor_arp_and_icmp() {
        let printer_mac = [0x02, 0xAD, 0x05, 0x11, 0x22, 0x33];
        let printer_ip = [192, 168, 1, 100];
        let host_mac = [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF];
        let host_ip = [192, 168, 1, 50];

        let engine = EthernetIpv4Engine::new(printer_mac, printer_ip);
        let mut reply = Vec::new();

        // 1. ARP Request for printer IP
        let mut arp_frame = Vec::new();
        arp_frame.extend_from_slice(&[0xFF; 6]); // Broadcast
        arp_frame.extend_from_slice(&host_mac);
        arp_frame.extend_from_slice(&ETHERTYPE_ARP.to_be_bytes());
        arp_frame.extend_from_slice(&1u16.to_be_bytes()); // Ethernet
        arp_frame.extend_from_slice(&ETHERTYPE_IPV4.to_be_bytes()); // IPv4
        arp_frame.push(6);
        arp_frame.push(4);
        arp_frame.extend_from_slice(&1u16.to_be_bytes()); // Request
        arp_frame.extend_from_slice(&host_mac);
        arp_frame.extend_from_slice(&host_ip);
        arp_frame.extend_from_slice(&[0x00; 6]);
        arp_frame.extend_from_slice(&printer_ip);

        let res_arp = engine.process_frame(&arp_frame, &mut reply);
        assert_eq!(res_arp, FrameProcessingResult::ArpReplyGenerated);
        assert_eq!(reply.len(), 42);
        assert_eq!(&reply[0..6], &host_mac); // Dest MAC
        assert_eq!(&reply[6..12], &printer_mac); // Src MAC
        assert_eq!(&reply[12..14], &ETHERTYPE_ARP.to_be_bytes());
        assert_eq!(&reply[20..22], &2u16.to_be_bytes()); // Reply opcode
        assert_eq!(&reply[22..28], &printer_mac); // Sender MAC
        assert_eq!(&reply[28..32], &printer_ip); // Sender IP
        assert_eq!(&reply[32..38], &host_mac); // Target MAC
        assert_eq!(&reply[38..42], &host_ip); // Target IP

        // 2. ICMP Echo Request (ping)
        let mut ping_frame = Vec::new();
        ping_frame.extend_from_slice(&printer_mac);
        ping_frame.extend_from_slice(&host_mac);
        ping_frame.extend_from_slice(&ETHERTYPE_IPV4.to_be_bytes());

        let mut ip_hdr = [0u8; 20];
        ip_hdr[0] = 0x45;
        ip_hdr[2..4].copy_from_slice(&32u16.to_be_bytes()); // Total length: 20 + 12 = 32
        ip_hdr[8] = 64; // TTL
        ip_hdr[9] = IP_PROTO_ICMP; // ICMP
        ip_hdr[12..16].copy_from_slice(&host_ip);
        ip_hdr[16..20].copy_from_slice(&printer_ip);
        let ip_chk = compute_ipv4_checksum(&ip_hdr);
        ip_hdr[10..12].copy_from_slice(&ip_chk.to_be_bytes());
        ping_frame.extend_from_slice(&ip_hdr);

        let mut icmp_body = [0u8; 12];
        icmp_body[0] = 8; // Echo Request
        icmp_body[1] = 0; // Code
        icmp_body[4..6].copy_from_slice(&0xABCDu16.to_be_bytes()); // Identifier
        icmp_body[6..8].copy_from_slice(&1u16.to_be_bytes()); // Seq number
        icmp_body[8..12].copy_from_slice(&[0x11, 0x22, 0x33, 0x44]); // Payload
        let icmp_chk = compute_ipv4_checksum(&icmp_body);
        icmp_body[2..4].copy_from_slice(&icmp_chk.to_be_bytes());
        ping_frame.extend_from_slice(&icmp_body);

        let res_ping = engine.process_frame(&ping_frame, &mut reply);
        assert_eq!(res_ping, FrameProcessingResult::IcmpEchoReplyGenerated);
        assert_eq!(reply.len(), 14 + 20 + 12);
        assert_eq!(&reply[0..6], &host_mac); // Dest MAC
        assert_eq!(&reply[6..12], &printer_mac); // Src MAC
        assert_eq!(reply[14 + 9], IP_PROTO_ICMP); // Protocol
        assert_eq!(&reply[14 + 12..14 + 16], &printer_ip); // Source IP
        assert_eq!(&reply[14 + 16..14 + 20], &host_ip); // Dest IP
        assert_eq!(reply[34], 0); // Type 0 (Echo Reply)
        assert_eq!(reply[35], 0); // Code 0
        assert_eq!(&reply[38..40], &0xABCDu16.to_be_bytes()); // Matching ID
        assert_eq!(&reply[40..42], &1u16.to_be_bytes()); // Matching Seq
        assert_eq!(&reply[42..46], &[0x11, 0x22, 0x33, 0x44]); // Matching payload

        let reply_icmp = &reply[34..];
        let chk_verify = compute_ipv4_checksum(reply_icmp);
        assert_eq!(chk_verify, 0);
    }

    #[test]
    fn test_flashforge_port_8899_ascii_control_server() {
        let mut server = FlashforgePort8899Server::new();

        // 1. M601 S1 Handshake
        let (act1, resp1) = server.handle_command("~M601 S1\r\n");
        assert_eq!(act1, FlashforgeAction::ControlAcquired);
        assert_eq!(
            resp1,
            "CMD M601 Received.\r\nControl Success V2.1.\r\nok\r\n"
        );
        assert!(server.control_locked);

        // 2. M115 Machine Info
        let (act2, resp2) = server.handle_command("~M115\r\n");
        assert_eq!(act2, FlashforgeAction::None);
        assert!(resp2.contains("Machine Type: Flashforge Adventurer 5M"));
        assert!(resp2.contains("Machine Name: VectraFW-AD5M"));
        assert!(resp2.contains("Firmware: v1.0.0-VectraFW"));
        assert!(resp2.contains("SN: AD5M-VECTRA-0001"));
        assert!(resp2.contains("X: 220 Y: 220 Z: 220"));
        assert!(resp2.contains("Tool Count: 1"));

        // 3. M105 Live Temperatures
        server.update_telemetry(TelemetryUpdate {
            hotend_act: 215.0,
            hotend_tgt: 215.0,
            bed_act: 60.0,
            bed_tgt: 60.0,
            pos: [110.0, 110.0, 0.20],
        });
        let (act3, resp3) = server.handle_command("~M105\r\n");
        assert_eq!(act3, FlashforgeAction::None);
        assert!(resp3.contains("T0:215.0/215.0 B:60.0/60.0"));

        // 4. M114 Coordinates
        let (act4, resp4) = server.handle_command("~M114\r\n");
        assert_eq!(act4, FlashforgeAction::None);
        assert!(resp4.contains("X:110.00 Y:110.00 Z:0.20 A:0.00 B:0.00"));

        // 5. M27 SD/eMMC Progress
        server.update_progress(50, 100, 12, 240);
        let (act5, resp5) = server.handle_command("~M27\r\n");
        assert_eq!(act5, FlashforgeAction::None);
        assert!(resp5.contains("SD printing byte 50/100"));
        assert!(resp5.contains("Layer: 12/240"));

        // 6. Streaming Upload: M28 -> Chunks -> M29
        let (act6, resp6) = server.handle_command("~M28 2048 0:/user/benchy.gcode\r\n");
        assert!(matches!(act6, FlashforgeAction::UploadStarted { .. }));
        assert!(resp6.contains("Writing to file: 0:/user/benchy.gcode"));
        assert!(server.in_upload_session);

        let feed1 = server.feed_upload_chunk(&[0xAA; 1024]);
        assert_eq!(
            feed1,
            FlashforgeAction::UploadDataReceived {
                bytes_written: 1024,
                total_received: 1024
            }
        );

        let feed2 = server.feed_upload_chunk(&[0xBB; 1024]);
        assert_eq!(
            feed2,
            FlashforgeAction::UploadDataReceived {
                bytes_written: 1024,
                total_received: 2048
            }
        );

        let (act7, resp7) = server.handle_command("~M29\r\n");
        assert_eq!(
            act7,
            FlashforgeAction::UploadFinished {
                filename: String::from("0:/user/benchy.gcode"),
                size: 2048
            }
        );
        assert_eq!(resp7, "CMD M29 Received.\r\nDone saving file.\r\nok\r\n");
        assert!(!server.in_upload_session);

        // 7. M23 Start Print
        let (act8, resp8) = server.handle_command("~M23 0:/user/benchy.gcode\r\n");
        assert_eq!(
            act8,
            FlashforgeAction::StartPrint {
                filename: String::from("0:/user/benchy.gcode")
            }
        );
        assert!(resp8.contains("File opened: 0:/user/benchy.gcode"));
        assert!(server.is_printing);

        // 8. M26 Cancel Print
        let (act9, resp9) = server.handle_command("~M26\r\n");
        assert_eq!(act9, FlashforgeAction::CancelPrint);
        assert_eq!(resp9, "CMD M26 Received.\r\nPrint cancelled.\r\nok\r\n");
        assert!(!server.is_printing);

        // 9. M602 Release Control (lock from step 1 must clear)
        let (act10, resp10) = server.handle_command("~M602\r\n");
        assert_eq!(act10, FlashforgeAction::ControlReleased);
        assert_eq!(resp10, "CMD M602 Received.\r\nControl Release.\r\nok\r\n");
        assert!(!server.control_locked);

        // 10. Re-login after release; second concurrent login refused
        let (act11, resp11) = server.handle_command("~M601 S1\r\n");
        assert_eq!(act11, FlashforgeAction::ControlAcquired);
        assert!(resp11.contains("Control Success"));
        let (act12, resp12) = server.handle_command("~M601 S1\r\n");
        assert_eq!(act12, FlashforgeAction::None);
        assert_eq!(
            resp12,
            "CMD M601 Received.\r\nControl Failed.\r\n"
        );
        assert!(server.control_locked);
    }

    #[test]
    fn test_ui_screen_router_touch_and_ppm_export() {
        let mut router = UiScreenRouter::new();
        assert_eq!(router.active_screen, UiScreenId::Dashboard);

        let make_pt = |x: u16, y: u16| Gt911TouchPoint {
            track_id: 0,
            x,
            y,
            touch_size: 10,
        };

        assert_eq!(
            router.handle_touch_point(&make_pt(40, 250)),
            Some(UiScreenId::Dashboard)
        );
        assert_eq!(
            router.handle_touch_point(&make_pt(120, 250)),
            Some(UiScreenId::FileBrowser)
        );
        assert_eq!(router.active_screen, UiScreenId::FileBrowser);

        assert_eq!(
            router.handle_touch_point(&make_pt(200, 250)),
            Some(UiScreenId::MotionJog)
        );
        assert_eq!(router.active_screen, UiScreenId::MotionJog);

        assert_eq!(
            router.handle_touch_point(&make_pt(280, 250)),
            Some(UiScreenId::Calibration)
        );
        assert_eq!(router.active_screen, UiScreenId::Calibration);

        assert_eq!(
            router.handle_touch_point(&make_pt(360, 250)),
            Some(UiScreenId::SlicerIntent)
        );
        assert_eq!(router.active_screen, UiScreenId::SlicerIntent);

        assert_eq!(
            router.handle_touch_point(&make_pt(440, 250)),
            Some(UiScreenId::NetworkSettings)
        );
        assert_eq!(router.active_screen, UiScreenId::NetworkSettings);

        // Top right E-STOP hit
        assert_eq!(
            router.handle_touch_point(&make_pt(440, 10)),
            Some(UiScreenId::EmergencyFault)
        );
        assert_eq!(router.active_screen, UiScreenId::EmergencyFault);
        assert!(router.fault_banner.contains("EMERGENCY STOP"));

        // Clear fault on Emergency screen
        assert_eq!(
            router.handle_touch_point(&make_pt(240, 200)),
            Some(UiScreenId::Dashboard)
        );
        assert_eq!(router.active_screen, UiScreenId::Dashboard);

        // Jog step size changes
        router.active_screen = UiScreenId::MotionJog;
        router.handle_touch_point(&make_pt(50, 200)); // 0.1 mm
        assert!(router.jog_step_mm > 0.09 && router.jog_step_mm < 0.11);
        router.handle_touch_point(&make_pt(220, 200)); // 10.0 mm
        assert!(router.jog_step_mm > 9.99 && router.jog_step_mm < 10.01);

        // Slicer intent sliders
        router.active_screen = UiScreenId::SlicerIntent;
        router.handle_touch_point(&make_pt(280, 75)); // Strength ~50%
        assert_eq!(router.w_strength_pct, 50);

        // Render all 7 screens to FramebufferRgb565
        let mut fb = FramebufferRgb565::new();
        let state = UiDashboardState::default();

        let screens = [
            UiScreenId::Dashboard,
            UiScreenId::FileBrowser,
            UiScreenId::MotionJog,
            UiScreenId::Calibration,
            UiScreenId::SlicerIntent,
            UiScreenId::NetworkSettings,
            UiScreenId::EmergencyFault,
        ];

        for scr in screens {
            router.active_screen = scr;
            router.render_active_screen(&mut fb, &state);
            assert_eq!(fb.pixels.len(), LCD_WIDTH * LCD_HEIGHT);
        }

        // Binary PPM Export (P6 480 272 255)
        let mut ppm_bytes = Vec::new();
        export_rgb565_to_ppm(&fb, &mut ppm_bytes);
        assert!(ppm_bytes.starts_with(b"P6\n480 272\n255\n"));
        assert_eq!(ppm_bytes.len(), 15 + 480 * 272 * 3);
    }

    #[test]
    fn test_vectra_ir_ring_buffer_zero_copy_batch_slice_and_utilization() {
        let ring = VectraIrRingBuffer::<8>::new();
        assert_eq!(ring.capacity(), 8);
        assert_eq!(ring.len(), 0);
        assert!(ring.is_empty());
        assert!(!ring.is_full());
        assert_eq!(ring.utilization_per_mille(), 0);

        // 1. Bulk push 4 packets
        let mut batch = [ZERO_VECTRA_IR_PACKET; 4];
        for (i, p) in batch.iter_mut().enumerate() {
            p.poly_x[0] = (i + 1) as f32 * 10.0;
            p.duration_ticks = 4;
        }

        let pushed = ring.push_batch_slice(&batch);
        assert_eq!(pushed, 4);
        assert_eq!(ring.len(), 4);
        assert_eq!(ring.utilization_per_mille(), 500); // 4/8 = 50% = 500 per mille

        // 2. Bulk push another 4 packets (fills the ring)
        let pushed2 = ring.push_batch_slice(&batch);
        assert_eq!(pushed2, 4);
        assert_eq!(ring.len(), 8);
        assert!(ring.is_full());
        assert_eq!(ring.utilization_per_mille(), 1000); // 1000 per mille (100%)

        // 3. Overflow prevention: push when full returns 0
        let pushed_overflow = ring.push_batch_slice(&batch[..1]);
        assert_eq!(pushed_overflow, 0);

        // 4. Bulk pop 3 packets
        let mut popped = [ZERO_VECTRA_IR_PACKET; 3];
        let num_popped = ring.pop_batch_slice(&mut popped);
        assert_eq!(num_popped, 3);
        assert_eq!(popped[0].poly_x[0], 10.0);
        assert_eq!(popped[1].poly_x[0], 20.0);
        assert_eq!(popped[2].poly_x[0], 30.0);
        assert_eq!(ring.len(), 5);
        assert_eq!(ring.utilization_per_mille(), 625); // 5/8 = 62.5% = 625 per mille

        // 5. Wrap-around testing: push 3 more packets
        for p in batch[..3].iter_mut() {
            p.poly_x[0] += 100.0;
        }
        let wrap_pushed = ring.push_batch_slice(&batch[..3]);
        assert_eq!(wrap_pushed, 3);
        assert_eq!(ring.len(), 8);
        assert_eq!(ring.utilization_per_mille(), 1000);

        // 6. Pop remaining 8 packets in FIFO order
        let mut all_popped = [ZERO_VECTRA_IR_PACKET; 10];
        let total_popped = ring.pop_batch_slice(&mut all_popped);
        assert_eq!(total_popped, 8);
        assert_eq!(ring.len(), 0);
        assert_eq!(ring.utilization_per_mille(), 0);
        assert!(ring.is_empty());
    }

    #[test]
    fn test_vectra_host_executive_batch_with_vibration_and_purge_hooks() {
        let mut exec = VectraHostExecutive::new();
        assert_eq!(exec.hook_invocation_count, 0);
        assert_eq!(exec.ring.len(), 0);

        // 1. Execute valid batch of packets
        let mut batch = [ZERO_VECTRA_IR_PACKET; 3];
        for (i, p) in batch.iter_mut().enumerate() {
            p.poly_x[0] = 50.0 + (i as f32) * 10.0;
            p.poly_y[0] = 50.0 + (i as f32) * 10.0;
            p.poly_z[0] = 5.0;
            p.target_hotend_temp_c = 210.0;
            p.duration_ticks = 4;
            if i == 0 {
                p.feedforward_flags = FeedforwardEventFlags::PRE_HEAT_VOLUMETRIC_SPIKE;
            }
            p.seal();
        }

        let res = exec.execute_batch_with_vibration_and_purge_hooks(&batch);
        assert_eq!(res, Ok(3));
        assert_eq!(exec.hook_invocation_count, 6); // 2 hooks * 3 packets
        assert_eq!(exec.ring.len(), 3);
        assert!(exec.ring.utilization_per_mille() > 0);

        // 2. Reject out-of-bounds packet
        let mut oob_pkt = [ZERO_VECTRA_IR_PACKET; 1];
        oob_pkt[0].poly_x[0] = 250.0; // exceeds 220 mm!
        oob_pkt[0].poly_y[0] = 50.0;
        oob_pkt[0].target_hotend_temp_c = 210.0;
        let err_oob = exec.execute_batch_with_vibration_and_purge_hooks(&oob_pkt);
        assert!(err_oob.is_err());
        assert_eq!(
            err_oob.unwrap_err(),
            "Toolpath vertex exceeds physical 220x220x220mm build volume"
        );

        // 3. Reject over-temperature hotend packet
        let mut overtemp_pkt = [ZERO_VECTRA_IR_PACKET; 1];
        overtemp_pkt[0].poly_x[0] = 50.0;
        overtemp_pkt[0].poly_y[0] = 50.0;
        overtemp_pkt[0].target_hotend_temp_c = 300.0; // exceeds 280 C!
        let err_temp = exec.execute_batch_with_vibration_and_purge_hooks(&overtemp_pkt);
        assert!(err_temp.is_err());
        assert_eq!(err_temp.unwrap_err(), "Thermal ceiling limit exceeded");
    }

    #[test]
    fn test_ota_bundle_parsing_verification_and_slot_manager() {
        fn make_valid_cortex_m4_binary() -> Vec<u8> {
            let mut bin = vec![0u8; 32];
            // initial SP in 0x2000_0000..=0x2002_4000
            let sp: u32 = 0x2001_0000;
            // reset handler in 0x0800_A000..0x0810_0000 with bit 0 = 1 (Thumb mode)
            let reset: u32 = 0x0800_A001;
            bin[0..4].copy_from_slice(&sp.to_le_bytes());
            bin[4..8].copy_from_slice(&reset.to_le_bytes());
            bin
        }

        let host_code = b"ALLWINNER_T113_HOST_KERNEL_IMAGE_DATA_12345678";
        let main_code = make_valid_cortex_m4_binary();
        let tool_code = make_valid_cortex_m4_binary();

        let host_crc = crc32c(host_code);
        let main_crc = crc32c(&main_code);
        let tool_crc = crc32c(&tool_code);

        // Build raw bundle matching packaging layout
        let mut raw = Vec::new();
        raw.extend_from_slice(b"VFWB");
        raw.extend_from_slice(&1u32.to_le_bytes()); // Version 1
        raw.extend_from_slice(&(host_code.len() as u32).to_le_bytes());
        raw.extend_from_slice(&(main_code.len() as u32).to_le_bytes());
        raw.extend_from_slice(&(tool_code.len() as u32).to_le_bytes());
        raw.extend_from_slice(&host_crc.to_le_bytes());
        raw.extend_from_slice(&main_crc.to_le_bytes());
        raw.extend_from_slice(&tool_crc.to_le_bytes());
        // eGON header bytes: jump (0xEA000016), b"eGON.BT0", check_sum (0x5F0A_6C39), length
        raw.extend_from_slice(&0xEA00_0016u32.to_le_bytes());
        raw.extend_from_slice(b"eGON.BT0");
        raw.extend_from_slice(&0x5F0A_6C39u32.to_le_bytes());
        raw.extend_from_slice(&(host_code.len() as u32).to_le_bytes());
        // Vector offsets (0x0800_A000)
        raw.extend_from_slice(&0x0800_A000u32.to_le_bytes());
        raw.extend_from_slice(&0x0800_A000u32.to_le_bytes());

        let manifest_crc = crc32c(&raw[..60]);
        raw.extend_from_slice(&manifest_crc.to_le_bytes());

        // Append payloads
        raw.extend_from_slice(host_code);
        raw.extend_from_slice(&main_code);
        raw.extend_from_slice(&tool_code);

        // 1. Valid bundle parse
        let bundle = OtaBundle::parse(&raw).expect("Valid bundle must parse");
        assert_eq!(bundle.host_image, host_code);
        assert_eq!(bundle.main_mcu_image, &main_code[..]);
        assert_eq!(bundle.tool_mcu_image, &tool_code[..]);
        assert_eq!(bundle.host_crc32c, host_crc);
        assert_eq!(bundle.main_mcu_crc32c, main_crc);
        assert_eq!(bundle.tool_mcu_crc32c, tool_crc);

        // 2. Corrupted manifest CRC
        let mut corrupted_manifest = raw.clone();
        corrupted_manifest[60] ^= 0xFF;
        assert!(matches!(
            OtaBundle::parse(&corrupted_manifest),
            Err(OtaError::ManifestCrcMismatch { .. })
        ));

        // 3. Corrupted component payload CRC
        let mut corrupted_payload = raw.clone();
        let payload_offset = 64;
        corrupted_payload[payload_offset] ^= 0xAA;
        assert!(matches!(
            OtaBundle::parse(&corrupted_payload),
            Err(OtaError::HostCrcMismatch { .. })
        ));

        // 4. Invalid Cortex-M4 vector table (SP outside SRAM range)
        let mut bad_sp_main = main_code.clone();
        bad_sp_main[0..4].copy_from_slice(&0x1000_0000u32.to_le_bytes());
        let bad_sp_crc = crc32c(&bad_sp_main);
        let mut bad_sp_raw = raw.clone();
        bad_sp_raw[24..28].copy_from_slice(&bad_sp_crc.to_le_bytes());
        let new_manifest_crc = crc32c(&bad_sp_raw[..60]);
        bad_sp_raw[60..64].copy_from_slice(&new_manifest_crc.to_le_bytes());
        let main_start = 64 + host_code.len();
        bad_sp_raw[main_start..main_start + bad_sp_main.len()].copy_from_slice(&bad_sp_main);
        assert!(matches!(
            OtaBundle::parse(&bad_sp_raw),
            Err(OtaError::InvalidVectorTable(_))
        ));

        // 5. Invalid Cortex-M4 vector table (Reset handler bit 0 = 0, ARM mode)
        let mut arm_mode_tool = tool_code.clone();
        arm_mode_tool[4..8].copy_from_slice(&0x0800_A000u32.to_le_bytes()); // even address!
        let arm_crc = crc32c(&arm_mode_tool);
        let mut arm_raw = raw.clone();
        arm_raw[28..32].copy_from_slice(&arm_crc.to_le_bytes());
        let new_manifest_crc2 = crc32c(&arm_raw[..60]);
        arm_raw[60..64].copy_from_slice(&new_manifest_crc2.to_le_bytes());
        let tool_start = 64 + host_code.len() + main_code.len();
        arm_raw[tool_start..tool_start + arm_mode_tool.len()].copy_from_slice(&arm_mode_tool);
        assert!(matches!(
            OtaBundle::parse(&arm_raw),
            Err(OtaError::InvalidVectorTable(_))
        ));

        // 6. OtaSlotManager A/B testing
        let storage = RamOtaStorage::new();
        let mut mgr = OtaSlotManager::new(storage).unwrap();
        assert_eq!(mgr.active_slot(), OtaSlot::SlotA);
        assert_eq!(mgr.pending_slot(), None);
        assert!(!mgr.is_rollback());

        // Stage update to Slot B
        mgr.mark_pending_update(OtaSlot::SlotB).unwrap();
        assert_eq!(mgr.active_slot(), OtaSlot::SlotA);
        assert_eq!(mgr.pending_slot(), Some(OtaSlot::SlotB));
        assert_eq!(mgr.boot_attempts(), 0);

        // Boot attempt 1
        let boot_res = mgr.record_boot_attempt().unwrap();
        assert_eq!(boot_res, OtaSlot::SlotB);
        assert_eq!(mgr.boot_attempts(), 1);

        // Confirm Slot B
        mgr.mark_successful_boot().unwrap();
        assert_eq!(mgr.active_slot(), OtaSlot::SlotB);
        assert_eq!(mgr.pending_slot(), None);
        assert_eq!(mgr.boot_attempts(), 0);

        // Now stage Slot A and test boot attempt failure -> rollback
        mgr.mark_pending_update(OtaSlot::SlotA).unwrap();
        assert_eq!(mgr.pending_slot(), Some(OtaSlot::SlotA));

        // Boot attempts 1, 2, 3
        assert_eq!(mgr.record_boot_attempt().unwrap(), OtaSlot::SlotA);
        assert_eq!(mgr.record_boot_attempt().unwrap(), OtaSlot::SlotA);
        assert_eq!(mgr.record_boot_attempt().unwrap(), OtaSlot::SlotA);
        assert_eq!(mgr.boot_attempts(), 3);

        // 4th attempt exceeds MAX_BOOT_ATTEMPTS (3) -> triggers rollback to active_slot (Slot B)
        let rollback_slot = mgr.record_boot_attempt().unwrap();
        assert_eq!(rollback_slot, OtaSlot::SlotB);
        assert_eq!(mgr.active_slot(), OtaSlot::SlotB);
        assert_eq!(mgr.pending_slot(), None);
        assert!(mgr.is_rollback());
    }

    #[test]
    fn test_event_log_ring_query_severity_and_emmc_flush() {
        let mut log = EventLog::<8>::new();
        assert_eq!(log.len(), 0);
        assert!(log.is_empty());
        assert_eq!(log.capacity(), 8);

        log.push(EventRecord::new(
            100,
            EVENT_CODE_SYSTEM_BOOT,
            EventSeverity::Info,
            0,
        ));
        log.push(EventRecord::new(
            200,
            EVENT_CODE_WATCHDOG_TIMEOUT,
            EventSeverity::Critical,
            0xDEAD,
        ));
        log.push(EventRecord::new(
            300,
            EVENT_CODE_THERMAL_FAULT,
            EventSeverity::Error,
            285,
        ));
        log.push(EventRecord::new(
            400,
            EVENT_CODE_FILAMENT_FAULT,
            EventSeverity::Warning,
            1,
        ));

        assert_eq!(log.len(), 4);
        assert_eq!(log.total_logged(), 4);

        // Query by severity >= Error (should return Critical and Error)
        let errors = log.query_by_severity(EventSeverity::Error);
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0].code, EVENT_CODE_WATCHDOG_TIMEOUT);
        assert_eq!(errors[1].code, EVENT_CODE_THERMAL_FAULT);

        // Ring buffer wrapping: push 10 more records
        for i in 0..10 {
            log.push(EventRecord::new(
                1000 + i,
                0x100 + i as u16,
                EventSeverity::Debug,
                i,
            ));
        }
        assert_eq!(log.len(), 8); // Capacity is 8
        assert_eq!(log.total_logged(), 14);

        // eMMC flush serialization
        let mut emmc_buf = [0u8; 1024]; // 2 sectors
        let written = log.serialize_for_emmc(&mut emmc_buf);
        assert_eq!(written, 8 * EVENT_RECORD_SIZE);

        // Deserialize from eMMC
        let mut restored_log = EventLog::<8>::new();
        let deserialized_count = restored_log.deserialize_from_emmc(&emmc_buf[..written]);
        assert_eq!(deserialized_count, 8);
        assert_eq!(restored_log.len(), 8);

        // Dedicated hook helpers
        let mut hook_log = EventLog::<16>::new();
        hook_log.record_watchdog_timeout(1_000_000, 0, 500);
        hook_log.record_brownout(2_000_000, 3100);
        hook_log.record_thermal_fault(3_000_000, 0x301, 2900);
        hook_log.record_filament_fault(4_000_000, 1);
        assert_eq!(hook_log.len(), 4);
        assert_eq!(hook_log.query_by_severity(EventSeverity::Critical).len(), 3); // watchdog, brownout, thermal
        assert_eq!(hook_log.query_by_severity(EventSeverity::Warning).len(), 4);
        // all 4 are >= Warning
    }

    #[test]
    fn test_job_manager_state_machine_and_plr() {
        let mut jm = JobManager::new();
        assert_eq!(jm.state, JobState::Idle);

        // Illegal transition: cannot resume an idle job
        assert_eq!(
            jm.process_event(JobEvent::Resume),
            Err(JobStateError::InvalidTransition {
                current: JobState::Idle,
                event_name: "Resume",
            })
        );

        // 1. Nominal print flow: Idle -> Heating -> Printing <-> Paused -> Finishing -> Idle
        jm.process_event(JobEvent::Start {
            filename: String::from("ad5m_benchy.gcode"),
            total_layers: 250,
        })
        .unwrap();
        assert_eq!(jm.state, JobState::Heating);
        assert_eq!(jm.filename, "ad5m_benchy.gcode");
        assert_eq!(jm.total_layers, 250);

        jm.process_event(JobEvent::HeatingComplete).unwrap();
        assert_eq!(jm.state, JobState::Printing);

        // Layer completion snapshot
        let snap = jm.maybe_create_plr_snapshot(PlrTick {
            layer_index: 1,
            time_s: 10,
            pos_nm: [110_000_000, 110_000_000, 200_000, 12_500_000],
            hotend_target_c: 215.0,
            bed_target_c: 60.0,
            fan_pwm: 50,
        });
        assert!(snap.is_some());
        assert_eq!(jm.current_layer, 0); // layer updated via CompleteLayer or state
        jm.process_event(JobEvent::CompleteLayer { layer_index: 1 })
            .unwrap();
        assert_eq!(jm.current_layer, 1);
        assert_eq!(jm.latest_snapshot.as_ref().unwrap().layer_index, 1);

        // Pause
        jm.process_event(JobEvent::Pause {
            reason: "User inspection",
        })
        .unwrap();
        assert_eq!(jm.state, JobState::Paused);
        assert_eq!(jm.pause_reason, Some("User inspection"));

        // Resume
        jm.process_event(JobEvent::Resume).unwrap();
        assert_eq!(jm.state, JobState::Printing);
        assert_eq!(jm.pause_reason, None);

        // Blackout and Power Loss Recovery
        jm.process_event(JobEvent::PowerLoss).unwrap();
        assert_eq!(jm.state, JobState::Idle);

        let last_snap = jm.latest_snapshot.expect("Snapshot exists");
        jm.process_event(JobEvent::BeginRecovery {
            snapshot: last_snap,
        })
        .unwrap();
        assert_eq!(jm.state, JobState::Recovering);

        let plan = jm.build_recovery_plan_from_latest().unwrap();
        assert_eq!(plan.steps.len(), 8);

        jm.process_event(JobEvent::RecoveryComplete).unwrap();
        assert_eq!(jm.state, JobState::Printing);

        // Finish job
        jm.process_event(JobEvent::JobFinished).unwrap();
        assert_eq!(jm.state, JobState::Finishing);
        jm.process_event(JobEvent::CleanupDone).unwrap();
        assert_eq!(jm.state, JobState::Idle);

        // 2. Cancellation flow: Idle -> Heating -> Printing -> Cancelling -> Idle
        jm.process_event(JobEvent::Start {
            filename: String::from("cancel_me.gcode"),
            total_layers: 10,
        })
        .unwrap();
        jm.process_event(JobEvent::HeatingComplete).unwrap();
        assert_eq!(jm.state, JobState::Printing);

        jm.process_event(JobEvent::Cancel).unwrap();
        assert_eq!(jm.state, JobState::Cancelling);
        jm.process_event(JobEvent::CleanupDone).unwrap();
        assert_eq!(jm.state, JobState::Idle);

        // 3. Filament health monitor runout hook
        jm.process_event(JobEvent::Start {
            filename: String::from("runout.gcode"),
            total_layers: 20,
        })
        .unwrap();
        jm.process_event(JobEvent::HeatingComplete).unwrap();
        assert_eq!(jm.state, JobState::Printing);

        let handled = jm
            .handle_filament_status(FilamentStatus::RunoutDetected)
            .unwrap();
        assert!(handled);
        assert_eq!(jm.state, JobState::Paused);
        assert_eq!(
            jm.pause_reason,
            Some("M600: Filament Runout Detected - Parked")
        );

        // 4. Sensor-fusion filament verdict hook: Starvation / Break inside PTFE tube
        jm.process_event(JobEvent::Resume).unwrap();
        assert_eq!(jm.state, JobState::Printing);
        let action = jm
            .handle_filament_verdict(vectra_safety::filament_fault::FilamentVerdict::Starved)
            .unwrap();
        assert_eq!(
            action,
            vectra_safety::filament_fault::FilamentAction::StopExtruderPauseStandby
        );
        assert_eq!(jm.state, JobState::Paused);
        assert!(jm.pause_reason.unwrap().contains("PTFE"));

        // 5. Sensor-fusion filament verdict hook: Nozzle Jam
        jm.process_event(JobEvent::Resume).unwrap();
        assert_eq!(jm.state, JobState::Printing);
        let action = jm
            .handle_filament_verdict(vectra_safety::filament_fault::FilamentVerdict::Jam)
            .unwrap();
        assert_eq!(
            action,
            vectra_safety::filament_fault::FilamentAction::StopExtruderPauseStandby
        );
        assert_eq!(jm.state, JobState::Paused);
        assert!(jm.pause_reason.unwrap().contains("Jam"));

        // 6. Sensor-fusion filament verdict hook: High viscous backpressure throttle
        jm.process_event(JobEvent::Resume).unwrap();
        assert_eq!(jm.state, JobState::Printing);
        let action = jm
            .handle_filament_verdict(vectra_safety::filament_fault::FilamentVerdict::HighPressure)
            .unwrap();
        assert_eq!(
            action,
            vectra_safety::filament_fault::FilamentAction::ReduceFlow
        );
        assert_eq!(jm.state, JobState::Printing); // continues printing, does not pause!
    }

    #[test]
    fn test_exclude_objects_and_m486_filtering() {
        let mut eo = ExcludeObjects::new();

        // Register objects
        eo.define_object(1, "gear_A", Some([10.0, 10.0, 50.0, 50.0]));
        eo.define_object(2, "gear_B", Some([60.0, 60.0, 100.0, 100.0]));
        assert_eq!(eo.objects.len(), 2);

        // Flashforge ~M486 commands
        assert!(eo.handle_m486("~M486 S1").contains("ok"));
        assert_eq!(eo.current_object_id, Some(1));
        assert!(!eo.is_current_excluded());

        assert!(eo.handle_m486("~M486 C1").contains("ok"));
        assert!(eo.is_object_excluded(1));
        assert!(eo.is_current_excluded());

        assert!(eo.handle_m486("~M486 U1").contains("ok"));
        assert!(!eo.is_object_excluded(1));

        // Moonraker / Klipper EXCLUDE_OBJECT
        assert!(eo.handle_m486("EXCLUDE_OBJECT NAME=gear_B").contains("ok"));
        assert!(eo.is_object_excluded(2));

        // Spatial bounding box checks
        let mut pkt_in_gear_b = ZERO_VECTRA_IR_PACKET;
        pkt_in_gear_b.poly_x[0] = 75.0; // inside [60, 100]
        pkt_in_gear_b.poly_y[0] = 75.0; // inside [60, 100]
        pkt_in_gear_b.poly_z[0] = 1.0;
        pkt_in_gear_b.target_hotend_temp_c = 210.0;
        pkt_in_gear_b.duration_ticks = 4;
        pkt_in_gear_b.seal();

        let mut pkt_outside = ZERO_VECTRA_IR_PACKET;
        pkt_outside.poly_x[0] = 150.0; // outside both objects
        pkt_outside.poly_y[0] = 150.0;
        pkt_outside.poly_z[0] = 1.0;
        pkt_outside.target_hotend_temp_c = 210.0;
        pkt_outside.duration_ticks = 4;
        pkt_outside.seal();

        eo.set_current_object(None);
        assert!(eo.should_skip_packet(&pkt_in_gear_b));
        assert!(!eo.should_skip_packet(&pkt_outside));

        // Wire into VectraHostExecutive and verify packet filtering
        let mut exec = VectraHostExecutive::new();
        exec.exclude_objects = eo;

        let batch = [pkt_in_gear_b, pkt_outside];
        let res = exec.execute_batch_with_vibration_and_purge_hooks(&batch);
        assert_eq!(res, Ok(1)); // 1 packet executed, 1 packet skipped!
        assert_eq!(exec.hook_invocation_count, 2); // 2 hooks * 1 processed packet
        assert_eq!(exec.ring.len(), 1);

        // Test Moonraker REST API endpoint in api_server
        let mut resp = FixedResponseBuffer::<256>::new();
        let cmd = VectraApiServer::handle_request(
            "POST /printer/gcode/script HTTP/1.1\r\n\r\n{\"script\":\"EXCLUDE_OBJECT NAME=gear_B\"}",
            &exec.core0.snapshot_telemetry(),
            &mut resp,
        );
        assert!(cmd.is_none());
        assert!(resp.as_str().contains("200 OK"));
        assert!(resp.as_str().contains("{\"result\":\"ok\"}"));
    }
}
