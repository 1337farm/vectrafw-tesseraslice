//! End-to-End Hardware-in-the-Loop Integration Test for the `VectraFW` & `TesseraSlice`
//! Bare-Metal Control Stack targeting the Flashforge Adventurer 5M (AD5M Non-Pro).
//!
//! Exercises the complete multi-node topology:
//! 1. Network REST API / GBNF SLM Compiler & $480 \times 272$ Goodix GT911 Touchscreen UI
//! 2. Core 0 (`Core0HostExecutive`): `.vslab` Two-Pass Radix Vault, `TesseraStreamingPipeline`
//!    (Brick Stacking + Open-Frame Aero Windbreak + First-Layer Rheology), `DeterministicSafetyGatekeeper`
//!    (3D Nozzle Clearance Cone + Luenberger Thermal Observer), and `SharedTrajectoryQueue` SPSC push
//! 3. Core 1 (`Core1RealTimeExecutive`): $4\text{ kHz}$ `ProactiveKinodynamicController` + `HiFi4DspRlsTracker`
//!    + `SplitMcuHomingCoordinator`
//! 4. Mainboard MCU (`MainboardMcuExecutive` on `N32G455VEL7`): `UART5` $40\text{ kHz}$ `TIM1` dual-port
//!    `GPIOA/GPIOC->PBSC` DMA sub-ticks, dedicated TMC2209 UART init, and Under-Bed `U7` strain gauge leveling
//! 5. Toolhead E-Board MCU (`ToolheadMcuExecutive`): `UART1` $10\text{ kHz}$ physical endstops, $3.2\text{ kHz}$
//!    `LIS2DW12TR` `SPI1` telemetry, and `eboard:PB14` pancake extruder + 50W ceramic hotend

use tessera_slicer::ingest_vault::{QuantizedTriangleMicron, UsbIngestionStatus};
use tessera_slicer::mesh_slicer::PolygonContour2D;
use vectra_host::api_server::FixedResponseBuffer;
use vectra_host::executive::{Core0HostExecutive, Core1RealTimeExecutive, LayerJobSpec};
use vectra_host::homing_coordinator::SplitMcuHomingState;
use vectra_host::ipc::SharedTrajectoryQueue;
use vectra_host::peripherals::Gt911TouchPoint;
use vectra_host::ui_engine::{LCD_HEIGHT, LCD_WIDTH};
use vectra_mcu_main::protocol_executive::MainboardMcuExecutive;
use vectra_mcu_tool::tool_executive::ToolheadMcuExecutive;

#[test]
fn test_full_multi_mcu_api_ui_slicer_and_kinodynamic_control_stack() {
    let mut core0 = Core0HostExecutive::new();
    let mut core1 = Core1RealTimeExecutive::new();
    let mut main_mcu = MainboardMcuExecutive::new();
    let mut tool_mcu = ToolheadMcuExecutive::new();
    let mut spsc_queue = SharedTrajectoryQueue::new();

    // 1. Verify Mainboard TMC2209 startup sequences (X: PC2, Y: PA4, Z: PC5 at Addr 0x00)
    for seq in main_mcu.startup_tmc2209_sequences() {
        assert!(seq.gconf_dgram.verify());
        assert!(seq.ihold_irun_dgram.verify());
        assert!(seq.chopconf_dgram.verify());
    }

    // 2. Compile a natural-language user prompt via REST API (`POST /api/v1/slm_prompt`)
    let mut api_resp = FixedResponseBuffer::<512>::new();
    core0.on_network_request(
        "POST /api/v1/slm_prompt HTTP/1.1\r\n\r\nStructural bracket with high shear strength and toughness",
        &mut api_resp,
        &mut core1.homing,
    );
    assert!(api_resp.as_str().contains("\"status\":\"prompt_compiled\""));
    assert!(core0.pipeline.profile.enable_brick_stacking);
    assert!(core0.pipeline.profile.perimeter_count >= 3);

    // 3. Execute Split-MCU X/Y Homing Loop across Toolhead MCU (UART1) -> Host Core 1 -> Mainboard MCU (UART5)
    core0.on_network_request(
        "POST /api/v1/homing HTTP/1.1\r\n\r\n",
        &mut api_resp,
        &mut core1.homing,
    );
    assert_eq!(core1.homing.state, SplitMcuHomingState::ZCoarseSearch25MmS);
    core1.homing.on_z_endstop_latch();
    assert_eq!(core1.homing.state, SplitMcuHomingState::CoarseSearch25MmS);

    // Toolhead MCU samples !eboard:PA15 and !eboard:PB11 at 10 kHz and detects switch closure
    tool_mcu.endstops.set_homing_active(true);
    let irq_frame = tool_mcu
        .tick_10khz_endstops(true, true)
        .expect("10 kHz endstop sampler must emit 4-byte interrupt frame");
    let uart5_halt_cmd = core1
        .homing
        .on_uart1_rx_interrupt_frame(irq_frame.to_bytes())
        .expect("Core 1 must intercept UART1 homing interrupt and emit UART5 emergency halt");
    main_mcu
        .process_uart5_frame(&uart5_halt_cmd)
        .expect("Mainboard MCU must process emergency halt frame");
    assert!(main_mcu.emergency_halted);

    // Complete 5 mm retract + 2.5 mm/s fine latch (<= 625 nm spatial uncertainty at 110.0 mm origin)
    core1
        .homing
        .on_uart1_rx_interrupt_frame(irq_frame.to_bytes());
    core1
        .homing
        .on_uart1_rx_interrupt_frame(irq_frame.to_bytes());
    assert_eq!(
        core1.homing.state,
        SplitMcuHomingState::HomedAtOrigin110Mm {
            latched_x_nm: 110_000_000,
            latched_y_nm: 110_000_000,
        }
    );

    // 4. Execute Under-Bed 4-Point Strain Gauge Probing (Sub-MCU U7 H1 Tare + !PB4 208g Trigger)
    let mut u7_tx = [0u8; 8];
    let u7_len = main_mcu.bed_leveling.begin_probe_point(2, 2, &mut u7_tx);
    assert_eq!(&u7_tx[..u7_len], b"H1\r\n");
    main_mcu.bed_leveling.on_h1_tare_acknowledged(2_000_000);
    assert!(main_mcu
        .bed_leveling
        .on_pb4_active_low_interrupt(-8_500, 208));
    core0.bed_mesh_nm = main_mcu.bed_leveling.mesh_z_offsets_nm;

    // 5. Ingest STL Triangles -> Two-Pass Radix `.vslab` Vault -> Slice Layer -> SafetyGatekeeper -> SPSC Queue
    let raw_triangles = [
        QuantizedTriangleMicron::from_mm(
            [90.0, 90.0, 0.0],
            [130.0, 90.0, 0.0],
            [110.0, 130.0, 0.2],
            0,
        ),
        QuantizedTriangleMicron::from_mm(
            [90.0, 90.0, 0.2],
            [130.0, 90.0, 0.2],
            [110.0, 130.0, 0.4],
            0,
        ),
    ];
    let mut sorted_vslab = [QuantizedTriangleMicron::default(); 2];
    let contours = [PolygonContour2D {
        vertices: vec![[90.0, 90.0], [130.0, 90.0], [130.0, 130.0], [90.0, 130.0]],
        signed_area_mm2: 1600.0,
    }];

    let enqueued = core0
        .slice_verify_and_enqueue_layer(
            &raw_triangles,
            &mut sorted_vslab,
            &contours,
            LayerJobSpec {
                layer_index: 0,
                total_layers: 12,
                feedrate_mm_s: 200.0,
            },
            &mut spsc_queue,
        )
        .expect("Slicing and SafetyKernel verification must succeed");
    assert!(enqueued > 0);
    assert!(matches!(
        core0.usb_status,
        UsbIngestionStatus::SafeToRemoveUnmounted {
            total_triangles: 2,
            ..
        }
    ));

    // 6. Stream 3.2 kHz LIS2DW12TR SPI1 Telemetry from Toolhead -> HiFi4 DSP RLS Modal Update
    let accel_frame = tool_mcu.tick_3200hz_accelerometer([0x20, 0x01, 0x10, 0x01, 0x00, 0x04]);
    assert!(accel_frame.verify());
    let (fx_hz, fy_hz) = core0.dsp_rls.update_rls_sample(
        [accel_frame.accel_x_mg as f32, accel_frame.accel_y_mg as f32],
        [500.0, 250.0],
        61.8,
        46.5,
    );
    core1
        .controller
        .modal_map
        .apply_dsp_rls_update(fx_hz, fy_hz);

    // 7. Step Core 1 at 4 kHz (250 us) and dispatch UART5 delta-step frames to Mainboard MCU
    for _ in 0..10 {
        let (motor_cmd, uart5_frame) = core1.step_4khz_tick(&mut spsc_queue);
        main_mcu
            .process_uart5_frame(&uart5_frame)
            .expect("Mainboard MCU must accept 4 kHz UART5 step frame");
        let _ = tool_mcu.tick_4khz_extruder_and_fan(motor_cmd.extruder_cmd_nm, 180);
    }
    assert!(!main_mcu.emergency_halted);
    assert!(main_mcu.steppers_enabled);

    // 8. Render the 480x272 ARGB8888 Touchscreen UI Framebuffer & Test Goodix GT911 Touch Interaction
    let mut framebuffer = vec![0u32; LCD_WIDTH * LCD_HEIGHT];
    let snap = core0.snapshot_telemetry();
    core0.ui.render_frame(&mut framebuffer, &snap);

    // Switch across all 4 UI tabs via simulated Goodix GT911 touch events and render each screen
    for tap_x in [50u16, 150, 260, 360] {
        core0.on_touch_event(
            Gt911TouchPoint {
                track_id: 1,
                x: tap_x,
                y: 18,
                touch_size: 10,
            },
            &mut core1.homing,
        );
        let snap_tab = core0.snapshot_telemetry();
        core0.ui.render_frame(&mut framebuffer, &snap_tab);
    }
    assert_eq!(core0.ui.frame_counter, 5);

    // 9. Exercise Streaming Binary STL & 3MF Parsers, Gyroid TPMS Infill, Overhang Supports,
    //    Bresenham Nanostep Accumulator, GIC-400 ISR Dispatcher, and Dual-Core Watchdog
    use tessera_slicer::gyroid_infill::GyroidLatticeInfillPass;
    use tessera_slicer::ingest_vault::IngestVault;
    use tessera_slicer::overhang_support::OverhangSupportPass;
    use tessera_slicer::stl_parser::{write_binary_stl_buffer, BinaryStlStreamParser};
    use tessera_slicer::threemf_parser::ThreeMfXmlStreamParser;
    use vectra_host::interrupts::{DispatchedIrq, Gic400InterruptDispatcher, IRQ_UART1_TOOLHEAD};
    use vectra_host::registers::{GicCpuInterfaceBlock, T113WatchdogBlock};
    use vectra_host::watchdog::T113HardwareWatchdog;
    use vectra_motion::proactive_controller::BresenhamNanostepAccumulator;

    let mut stl_bytes = Vec::new();
    write_binary_stl_buffer(
        &[(
            [[90.0, 90.0, 0.0], [130.0, 90.0, 0.0], [110.0, 130.0, 0.4]],
            0,
        )],
        &mut stl_bytes,
    );
    let mut stl_parser = BinaryStlStreamParser::new();
    let mut stl_vault = IngestVault::new();
    for chunk in stl_bytes.chunks(23) {
        stl_vault.stream_feed_pass1(&mut stl_parser, chunk).unwrap();
    }
    assert_eq!(stl_vault.total_triangles, 1);

    let mut threemf_parser = ThreeMfXmlStreamParser::new();
    let mut threemf_vault = IngestVault::new();
    threemf_parser
        .parse_model_xml(
            r#"<mesh><vertices><vertex x="90" y="90" z="0"/><vertex x="130" y="90" z="0"/><vertex x="110" y="130" z="0.4"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh>"#,
            &mut threemf_vault,
        )
        .unwrap();
    assert_eq!(threemf_vault.total_triangles, 1);

    let gyroid_count = GyroidLatticeInfillPass::new_default().run_pass(
        &mut core0.pipeline.world,
        &contours,
        0,
        0.20,
        0.20,
        0.45,
    );
    assert!(gyroid_count > 0);

    let _ = OverhangSupportPass::new_default().run_pass(
        &mut core0.pipeline.world,
        &raw_triangles,
        core0.intent,
        0.20,
    );

    let mut bres = BresenhamNanostepAccumulator::new();
    let (da, _db, _dz) = bres.step_delta_microsteps(12_500, 0, 0, 12_500, 2_500);
    assert_eq!(da, 1);

    let gicc = GicCpuInterfaceBlock::default();
    gicc.iar.write(IRQ_UART1_TOOLHEAD);
    let mut gic_disp = Gic400InterruptDispatcher::new();
    assert_eq!(
        gic_disp.dispatch_irq(&gicc, 1000, 8),
        DispatchedIrq::ToolheadUart1
    );

    let wdog_reg = T113WatchdogBlock::default();
    let mut wdog = T113HardwareWatchdog::new();
    wdog.init(&wdog_reg, 0);
    wdog.heartbeat_core0(200);
    wdog.heartbeat_core1(200);
    assert!(wdog.check_and_kick(&wdog_reg, 250).is_ok());
}
