#![no_std]
//! `vectra-core`: Shared bare-metal `no_std` primitives, audited Flashforge Adventurer 5M
//! (AD5M Non-Pro) silicon and pinout maps, `VectraIR` binary quintic spline protocol,
//! and compile-time `HList` lifecycle extensions.

// Test-only shims: the `*_coverage` modules are written against the crate's
// public name (`vectra_core::...`) and use std macros (`vec!`, `format!`).
// Both resolve only when std is linked for the test build; firmware builds
// stay pure `no_std`.
#[cfg(test)]
#[macro_use]
extern crate std;

#[cfg(test)]
extern crate self as vectra_core;

pub mod cobs_wire;
pub mod fixed_point;
pub mod hardware_map;
pub mod lifecycle;
pub mod math;
pub mod bump_alloc;
pub mod mmio;
pub mod spin_cell;

#[cfg(test)]
pub mod cobs_wire_coverage;

#[cfg(test)]
pub mod fixed_point_coverage;

#[cfg(test)]
pub mod vectra_ir_coverage;

#[cfg(test)]
pub mod lifecycle_coverage;
pub mod vectra_ir;

#[cfg(test)]
mod tests {
    use super::hardware_map::*;
    use super::lifecycle::*;
    use super::vectra_ir::*;

    #[test]
    fn test_audited_hardware_constraints_and_clock_divisors() {
        // 1. Memory carve-out invariants (126 MB Cached WBWA + 2 MB Uncached DMA = 128 MB)
        assert_eq!(
            t113_s3::CACHED_WBWA_SIZE + t113_s3::UNCACHED_DMA_ARENA_SIZE,
            t113_s3::DDR3_TOTAL_BYTES
        );
        assert_eq!(t113_s3::CACHED_WBWA_END, t113_s3::UNCACHED_DMA_ARENA_BASE);
        assert_eq!(t113_s3::UNCACHED_DMA_ARENA_BASE, 0x47E0_0000);
        assert_eq!(t113_s3::UNCACHED_DMA_ARENA_END, 0x4800_0000);

        // 2. APB2 Clock & UART Baud Error Elimination (-0.756% error at DLL=41)
        let actual_baud = t113_s3::APB2_CORRECTED_FREQ_HZ as f64
            / (16.0 * t113_s3::UART_DLL_CORRECTED_230400 as f64);
        let rel_error =
            (actual_baud - t113_s3::UART_TARGET_BAUD as f64) / (t113_s3::UART_TARGET_BAUD as f64);
        assert!(
            rel_error.abs() < 0.008,
            "UART baud error must be within 0.8%"
        );

        // 3. Explicit Silicon & Hardware Negative Constraints
        const { assert!(t113_s3::HAS_CADENCE_HIFI4_DSP) };
        const { assert!(!toolhead_eboard::HAS_NOZZLE_LOAD_CELL) };
        const { assert!(n32g455_mainboard::CHAMBER_FAN_PIN_PC6_POPULATED) };

        // 4. Audited Y/Z Stepper and TIM1 40 kHz DMA constants
        assert_eq!(n32g455_mainboard::Y_STEP_PIN, 3); // PA3
        assert_eq!(n32g455_mainboard::Y_DIR_PIN, 2); // PA2
        assert_eq!(n32g455_mainboard::Z_STEP_PIN, 4); // PC4
        assert_eq!(n32g455_mainboard::Z_DIR_PIN, 7); // PA7
        assert_eq!(n32g455_mainboard::TIM1_ARR_40KHZ, 3599);
        assert_eq!(n32g455_mainboard::TIM1_CCR1_1US_CLEAR, 144);
    }

    #[test]
    fn test_split_mcu_homing_interrupt_frame_roundtrip() {
        let frame = SplitMcuHomingInterruptFrame::new(HomingSwitchId::XAxisPa15);
        let wire = frame.to_bytes();
        assert_eq!(wire[0], 0xFF);
        assert_eq!(wire[1], 0xEE);
        assert_eq!(
            SplitMcuHomingInterruptFrame::from_bytes(wire),
            Some(HomingSwitchId::XAxisPa15)
        );

        let mut corrupted = wire;
        corrupted[3] ^= 0x55;
        assert_eq!(SplitMcuHomingInterruptFrame::from_bytes(corrupted), None);
    }

    #[test]
    fn test_crc32c_update_matches_one_shot_at_every_split() {
        assert_eq!(crate::math::crc32c(b"123456789"), 0xE306_9283);
        assert_eq!(crate::math::crc32c(&[]), 0);
        let bytes = b"ordered vault bytes\x00\xff";
        let whole = crate::math::crc32c(bytes);
        assert_eq!(crate::math::crc32c_update(whole, &[]), whole);
        for split in 0..=bytes.len() {
            let first = crate::math::crc32c(&bytes[..split]);
            assert_eq!(crate::math::crc32c_update(first, &bytes[split..]), whole);
        }
    }

    #[test]
    fn test_vectra_ir_quintic_spline_and_crc32c() {
        let mut pkt = VectraIrQuinticSplinePacket {
            poly_x: [10.0, 20.0, 0.0, 0.0, 0.0, 0.0],
            poly_y: [5.0, 15.0, 0.0, 0.0, 0.0, 0.0],
            poly_z: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
            area_poly: [0.08, 0.0, 0.0, 0.0],
            duration_ticks: 400,
            target_extruder_mm: 1.25,
            target_hotend_temp_c: 220.0,
            part_fan_pwm: 200,
            reserved_pad: 0,
            feedforward_flags: FeedforwardEventFlags::BRICK_STACKED_PERIMETER,
            crc32c: 0,
        };
        pkt.seal();
        assert!(pkt.verify());
        let p_mid = pkt.eval_position(0.5);
        assert!((p_mid[0] - 20.0).abs() < 1e-5);
        assert!((p_mid[1] - 12.5).abs() < 1e-5);
        assert!((p_mid[2] - 0.2).abs() < 1e-5);
    }

    struct Dummy4kHzExt(u32);
    impl LifecycleExtension for Dummy4kHzExt {
        const HAS_4KHZ_TICK: bool = true;
        fn on_4khz_tick(&mut self) {
            self.0 += 1;
        }
    }

    struct DummySliceExt(u32);
    impl LifecycleExtension for DummySliceExt {
        const HAS_SLICE_PASS: bool = true;
        fn on_slice_pass(&mut self) {
            self.0 += 10;
        }
    }

    #[test]
    fn test_hlist_lifecycle_extension_monomorphization() {
        type ComposedPipeline = (Dummy4kHzExt, (DummySliceExt, ()));
        const { assert!(ComposedPipeline::HAS_4KHZ_TICK) };
        const { assert!(ComposedPipeline::HAS_SLICE_PASS) };
        const { assert!(!ComposedPipeline::HAS_10KHZ_POLL) };

        let mut pipeline: ComposedPipeline = (Dummy4kHzExt(0), (DummySliceExt(0), ()));
        pipeline.on_4khz_tick();
        pipeline.on_slice_pass();
        assert_eq!(pipeline.0 .0, 1);
        assert_eq!(pipeline.1 .0 .0, 10);
    }

    #[test]
    fn test_volatile_register_read_write_modify() {
        let mut reg = super::mmio::VolatileRegister::new(0x1234_5678u32);
        assert_eq!(reg.read(), 0x1234_5678);

        reg.write(0xDEAD_BEEF);
        assert_eq!(reg.read(), 0xDEAD_BEEF);

        reg.modify(|v| v ^ 0x0000_FFFF);
        assert_eq!(reg.read(), 0xDEAD_4110);
    }

    #[test]
    fn test_math_atan2_hypot_asin_acos() {
        use super::math::*;
        use core::f32::consts::PI;

        assert_eq!(atan2_f32(0.0, 0.0), 0.0);
        assert_eq!(atan2_f64(0.0, 0.0), 0.0);

        assert!((atan2_f32(1.0, 0.0) - PI * 0.5).abs() < 1e-4);
        assert!((atan2_f32(-1.0, 0.0) - (-PI * 0.5)).abs() < 1e-4);
        assert!(atan2_f32(0.0, 1.0).abs() < 1e-4);
        assert!((atan2_f32(0.0, -1.0) - PI).abs() < 1e-4);
        assert!((atan2_f32(1.0, 1.0) - PI * 0.25).abs() < 1e-4);
        assert!((atan2_f32(-1.0, -1.0) - (-3.0 * PI * 0.25)).abs() < 1e-4);

        let pi_64 = core::f64::consts::PI;
        assert!((atan2_f64(1.0, 1.0) - pi_64 * 0.25).abs() < 1e-5);
        assert!((atan2_f64(-1.0, 0.0) - (-pi_64 * 0.5)).abs() < 1e-5);

        assert!((hypot_f32(3.0, 4.0) - 5.0).abs() < 1e-5);
        assert!((hypot_f32(0.0, 0.0)).abs() < 1e-5);

        assert!(asin_f32(0.0).abs() < 1e-4);
        assert!((asin_f32(0.5) - PI / 6.0).abs() < 1e-3);
        assert!((asin_f32(1.0) - PI * 0.5).abs() < 1e-4);
        assert!((asin_f32(-1.0) - (-PI * 0.5)).abs() < 1e-4);

        assert!(acos_f32(1.0).abs() < 1e-4);
        assert!((acos_f32(0.0) - PI * 0.5).abs() < 1e-4);
        assert!((acos_f32(-1.0) - PI).abs() < 1e-4);
    }

    #[test]
    fn test_math_ln_exp_pow_cbrt_inv_sqrt() {
        use super::math::*;

        assert!(ln_f32(1.0).abs() < 1e-5);
        assert!((exp_f32(0.0) - 1.0).abs() < 1e-5);
        assert!((exp_f32(1.0) - core::f32::consts::E).abs() < 1e-4);

        // ln(exp(x)) == x roundtrip
        for &val in &[0.25f32, 0.5, 1.0, 2.0, 4.5, 10.0] {
            let e = exp_f32(val);
            let roundtrip = ln_f32(e);
            assert!(
                (roundtrip - val).abs() < 0.01,
                "Failed for val={val}: ln(exp(val))={roundtrip}"
            );
        }

        assert!((pow_f32(2.0, 3.0) - 8.0).abs() < 0.05);
        assert!((pow_f32(5.0, 0.0) - 1.0).abs() < 1e-5);
        assert_eq!(pow_f32(0.0, 2.0), 0.0);

        assert!((cbrt_f32(27.0) - 3.0).abs() < 1e-4);
        assert!((cbrt_f32(-8.0) - (-2.0)).abs() < 1e-4);
        assert_eq!(cbrt_f32(0.0), 0.0);

        assert!((inv_sqrt_f32(4.0) - 0.5).abs() < 1e-4);
        assert!((inv_sqrt_f32(100.0) - 0.1).abs() < 1e-4);
        assert_eq!(inv_sqrt_f32(0.0), 0.0);
    }

    #[test]
    fn test_fixed_point_q16_and_q32_and_vectors() {
        use super::fixed_point::*;

        // FixedQ16_16
        let a16 = FixedQ16_16::from_int(7);
        assert_eq!(a16.to_int(), 7);
        let b16 = FixedQ16_16::from_f32(2.5);
        assert!((b16.to_f32() - 2.5).abs() < 1e-4);
        let sum16 = a16.saturating_add(b16);
        assert!((sum16.to_f32() - 9.5).abs() < 1e-4);
        let mul16 = a16.mul_fixed(b16);
        assert!((mul16.to_f32() - 17.5).abs() < 1e-3);
        let div16 = a16.div_fixed(b16);
        assert!((div16.to_f32() - 2.8).abs() < 1e-3);
        let sqrt16 = FixedQ16_16::from_f32(4.0).sqrt_fixed();
        assert!((sqrt16.to_f32() - 2.0).abs() < 1e-4);

        // FixedQ32_32
        let a32 = FixedQ32_32::from_int(42);
        assert_eq!(a32.to_int(), 42);
        let b32 = FixedQ32_32::from_f32(1.25);
        assert!((b32.to_f32() - 1.25).abs() < 1e-6);
        let sum32 = a32.saturating_add(b32);
        assert!((sum32.to_f32() - 43.25).abs() < 1e-6);
        let mul32 = a32.mul_fixed(b32);
        assert!((mul32.to_f32() - 52.5).abs() < 1e-5);
        let div32 = FixedQ32_32::from_f32(10.0).div_fixed(FixedQ32_32::from_f32(4.0));
        assert!((div32.to_f32() - 2.5).abs() < 1e-5);
        let sqrt32 = FixedQ32_32::from_f32(9.0).sqrt_fixed();
        assert!((sqrt32.to_f32() - 3.0).abs() < 1e-5);
        assert_eq!(FixedQ32_32::from_int(-5).abs().to_int(), 5);

        // FixedVec2Q32_32
        let v2 = FixedVec2Q32_32::from_f32(3.0, 4.0);
        let mag2 = v2.magnitude();
        assert!((mag2.to_f32() - 5.0).abs() < 1e-4);

        // FixedVec3Q32_32
        let v3 = FixedVec3Q32_32::from_f32(1.0, 2.0, 2.0);
        let mag3 = v3.magnitude();
        assert!((mag3.to_f32() - 3.0).abs() < 1e-4);
    }

    #[test]
    fn test_cobs_wire_roundtrip_and_envelope_integrity() {
        use super::cobs_wire::*;

        // Raw COBS slice roundtrip with zeroes
        let original_data = [0x00, 0x11, 0x00, 0x22, 0x33, 0x00, 0x44, 0x55];
        let mut encoded = [0u8; 32];
        let enc_len = cobs_encode_slice(&original_data, &mut encoded).expect("encode failed");
        assert!(
            encoded[..enc_len].iter().all(|&b| b != 0),
            "COBS must have no zeroes"
        );

        let mut decoded = [0u8; 32];
        let dec_len = cobs_decode_slice(&encoded[..enc_len], &mut decoded).expect("decode failed");
        assert_eq!(dec_len, original_data.len());
        assert_eq!(&decoded[..dec_len], &original_data);

        // McuCommandEnvelope roundtrip
        let cmd_payload = [0xAA, 0xBB, 0x00, 0xCC, 0xDD];
        let cmd =
            McuCommandEnvelope::new(42, 17, 0x05, &cmd_payload).expect("new cmd envelope failed");
        let mut wire_buf = [0u8; 64];
        let wire_len = cmd.serialize(&mut wire_buf).expect("serialize failed");

        let recovered_cmd =
            McuCommandEnvelope::deserialize(&wire_buf[..wire_len]).expect("deserialize failed");
        assert_eq!(recovered_cmd.seq_num, 42);
        assert_eq!(recovered_cmd.ack_num, 17);
        assert_eq!(recovered_cmd.cmd_type, 0x05);
        assert_eq!(recovered_cmd.payload_len, 5);
        assert_eq!(&recovered_cmd.payload[..5], &cmd_payload);

        // CubicKinematicSplineFrame24 24-byte envelope roundtrip
        let spline_cmd = McuCommandEnvelope::new_cubic_spline_frame_24(
            12,
            11,
            CubicSplineFrame24 {
                dt_us: 50_000,
                x0_um: 100_000,
                v0_ums: 50_000,
                a0_ums2: 2_000_000,
                j_ums3: 10_000_000,
                flags_crc: 0x1234_5678,
            },
        )
        .expect("spline 24 cmd failed");
        assert_eq!(spline_cmd.cmd_type, CMD_CUBIC_SPLINE_FRAME_24);
        assert_eq!(spline_cmd.payload_len, 24);
        let decoded_spline = spline_cmd
            .decode_cubic_spline_frame_24()
            .expect("decode spline 24 failed");
        assert_eq!(
            decoded_spline,
            (50_000, 100_000, 50_000, 2_000_000, 10_000_000, 0x1234_5678)
        );

        // McuTelemetryEnvelope roundtrip and corruption test
        let telem_payload = [1, 2, 3, 4, 5, 6, 7, 8];
        let telem = McuTelemetryEnvelope::new(100, 99, 0x00, &telem_payload)
            .expect("new telem envelope failed");
        let mut telem_buf = [0u8; 64];
        let telem_len = telem
            .serialize(&mut telem_buf)
            .expect("serialize telem failed");

        let recovered_telem = McuTelemetryEnvelope::deserialize(&telem_buf[..telem_len])
            .expect("deserialize telem failed");
        assert_eq!(recovered_telem.seq_num, 100);
        assert_eq!(recovered_telem.ack_num, 99);
        assert_eq!(recovered_telem.status_code, 0x00);
        assert_eq!(&recovered_telem.payload[..8], &telem_payload);

        // Corrupt a byte in payload
        telem_buf[6] ^= 0xFF;
        assert!(McuTelemetryEnvelope::deserialize(&telem_buf[..telem_len]).is_err());
    }

    struct CountingPlugin {
        counts: [u32; 7],
    }

    impl CountingPlugin {
        fn new() -> Self {
            Self { counts: [0; 7] }
        }
    }

    impl FirmwarePluginHook for CountingPlugin {
        fn on_hook(&mut self, phase: HookPhase, _context_val: i64) -> Result<(), &'static str> {
            let idx = match phase {
                HookPhase::BootInit => 0,
                HookPhase::PreSplineEval => 1,
                HookPhase::PostKinodynamicStep => 2,
                HookPhase::ThermalTick => 3,
                HookPhase::RetractAntiOoze => 4,
                HookPhase::PurgeCycle => 5,
                HookPhase::EmergencyFault => 6,
            };
            self.counts[idx] += 1;
            Ok(())
        }
    }

    struct ErrorPlugin;
    impl FirmwarePluginHook for ErrorPlugin {
        fn on_hook(&mut self, phase: HookPhase, _context_val: i64) -> Result<(), &'static str> {
            if phase == HookPhase::EmergencyFault {
                Err("Fault intercepted")
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn test_firmware_plugin_hook_hlist_all_phases() {
        use super::lifecycle::*;

        let p1 = CountingPlugin::new();
        let p2 = CountingPlugin::new();
        let mut chain = HCons::new(p1, HCons::new(p2, HNil));

        let all_phases = [
            HookPhase::BootInit,
            HookPhase::PreSplineEval,
            HookPhase::PostKinodynamicStep,
            HookPhase::ThermalTick,
            HookPhase::RetractAntiOoze,
            HookPhase::PurgeCycle,
            HookPhase::EmergencyFault,
        ];

        for (idx, &phase) in all_phases.iter().enumerate() {
            let res = chain.on_hook(phase, idx as i64 * 100);
            assert!(res.is_ok());
            assert_eq!(chain.0.counts[idx], 1);
            assert_eq!(chain.1 .0.counts[idx], 1);
        }

        // Test error propagation through HList
        let mut err_chain = HCons::new(CountingPlugin::new(), HCons::new(ErrorPlugin, HNil));
        assert!(err_chain.on_hook(HookPhase::BootInit, 0).is_ok());
        assert_eq!(
            err_chain.on_hook(HookPhase::EmergencyFault, 0),
            Err("Fault intercepted")
        );
    }

    #[test]
    fn test_pll_clock_sync_and_compressed_step_batch() {
        use super::cobs_wire::*;

        // 1. PllClockSyncPacket roundtrip and verification
        let pll = PllClockSyncPacket::new(1_700_000_123_456, 144_000, 42, 0x0001);
        assert!(pll.verify());

        let pll_bytes = pll.to_bytes();
        let recovered_pll =
            PllClockSyncPacket::from_bytes(&pll_bytes).expect("PLL packet parse failed");
        assert_eq!(recovered_pll.host_timestamp_us, 1_700_000_123_456);
        assert_eq!(recovered_pll.mcu_tim_counter, 144_000);
        assert_eq!(recovered_pll.seq_num, 42);
        assert_eq!(recovered_pll.flags, 0x0001);

        let mut corrupted_pll_bytes = pll_bytes;
        corrupted_pll_bytes[5] ^= 0xAA;
        assert!(PllClockSyncPacket::from_bytes(&corrupted_pll_bytes).is_none());

        // 2. CompressedStepBatchFrame nibble packing/unpacking and CRC32C seal
        let mut frame = CompressedStepBatchFrame::new(101, 8_000_000);

        // Pack all 32 subticks with varying steps in [-7..+7]
        for i in 0..COMPRESSED_BATCH_SUBTICKS {
            let dx = (i as i8 % 15) - 7; // -7..+7
            let dy = -dx;
            let dz = if i % 2 == 0 { 1 } else { -1 };
            let de = if i % 4 == 0 { 3 } else { 0 };
            frame.pack_subtick(i, dx, dy, dz, de);
        }
        frame.seal();
        assert!(frame.verify());

        let frame_bytes = frame.to_bytes();
        assert_eq!(frame_bytes.len(), COMPRESSED_BATCH_FRAME_SIZE);

        let recovered_frame =
            CompressedStepBatchFrame::from_bytes(&frame_bytes).expect("Frame parse failed");
        assert_eq!(recovered_frame.batch_seq_num, 101);
        assert_eq!(recovered_frame.base_timestamp_us, 8_000_000);

        // Verify unpacked steps match exactly
        for i in 0..COMPRESSED_BATCH_SUBTICKS {
            let (dx, dy, dz, de) = recovered_frame.unpack_subtick(i);
            let expected_dx = (i as i8 % 15) - 7;
            let expected_dy = -expected_dx;
            let expected_dz = if i % 2 == 0 { 1 } else { -1 };
            let expected_de = if i % 4 == 0 { 3 } else { 0 };

            assert_eq!(dx, expected_dx, "Subtick {} dx mismatch", i);
            assert_eq!(dy, expected_dy, "Subtick {} dy mismatch", i);
            assert_eq!(dz, expected_dz, "Subtick {} dz mismatch", i);
            assert_eq!(de, expected_de, "Subtick {} de mismatch", i);
        }

        // Test corruption detection
        let mut corrupted_frame_bytes = frame_bytes;
        corrupted_frame_bytes[20] ^= 0x55;
        assert!(CompressedStepBatchFrame::from_bytes(&corrupted_frame_bytes).is_none());
    }

    #[test]
    fn test_vectra_ir_packet_size_is_pinned() {
        use super::vectra_ir::VectraIrQuinticSplinePacket;
        // 18 poly f32 + 4 area f32 + duration u32 + target_e f32 + temp f32 (= 25 words = 100 B)
        // + fan u8 + pad u8 + flags (u16) + crc32c u32 = 108 bytes, align 4.
        assert_eq!(core::mem::size_of::<VectraIrQuinticSplinePacket>(), 108);
        assert_eq!(core::mem::align_of::<VectraIrQuinticSplinePacket>(), 4);
    }

    #[test]
    fn test_pillar5_cache_aligned_vir_packets_and_o1_plr_seek() {
        use super::vectra_ir::{
            VirCompactPacket64, VirFileHeader64, VirLayerIndexEntry64, VirSegmentPacket128,
            VIR_FLAG_LAYER_START, VIR_FLAG_PLR_SYNC, VIR_PACKET_MAGIC_BYTE,
            VIR_PACKET_TYPE_COMPACT_64, VIR_PACKET_TYPE_SEGMENT_128,
        };

        // 1. Exact Cache-Alignment & Size Verification (64B / 128B)
        assert_eq!(core::mem::size_of::<VirSegmentPacket128>(), 128);
        assert_eq!(core::mem::align_of::<VirSegmentPacket128>(), 64);

        assert_eq!(core::mem::size_of::<VirCompactPacket64>(), 64);
        assert_eq!(core::mem::align_of::<VirCompactPacket64>(), 64);

        assert_eq!(core::mem::size_of::<VirLayerIndexEntry64>(), 64);
        assert_eq!(core::mem::align_of::<VirLayerIndexEntry64>(), 64);

        assert_eq!(core::mem::size_of::<VirFileHeader64>(), 64);
        assert_eq!(core::mem::align_of::<VirFileHeader64>(), 64);

        // 2. VirSegmentPacket128 CRC32-C Sealing, Corruption Detection & Eval
        let mut pkt128 = VirSegmentPacket128 {
            segment_id: 42,
            flags: VIR_FLAG_LAYER_START | VIR_FLAG_PLR_SYNC,
            x_c: [10.0, 50.0, 0.0, 0.0, 0.0, 0.0],
            y_c: [20.0, 30.0, 0.0, 0.0, 0.0, 0.0],
            z_c: [0.20, 0.0, 0.0, 0.0, 0.0, 0.0],
            ..Default::default()
        };
        pkt128.seal();
        assert!(pkt128.verify(), "Sealed 128B packet must verify CRC-32C");

        let p_mid = pkt128.eval_position(0.5);
        assert!((p_mid[0] - 35.0).abs() < 1e-4);
        assert!((p_mid[1] - 35.0).abs() < 1e-4);
        assert!((p_mid[2] - 0.20).abs() < 1e-4);

        let bytes128 = pkt128.to_bytes();
        assert_eq!(bytes128[0], VIR_PACKET_MAGIC_BYTE);
        assert_eq!(bytes128[1], VIR_PACKET_TYPE_SEGMENT_128);
        let recovered128 = VirSegmentPacket128::from_bytes(&bytes128);
        assert_eq!(recovered128, pkt128);

        // Tamper test
        let mut bad_bytes128 = bytes128;
        bad_bytes128[30] ^= 0x55;
        let corrupted128 = VirSegmentPacket128::from_bytes(&bad_bytes128);
        assert!(
            !corrupted128.verify(),
            "Tampered 128B packet must fail CRC verification"
        );

        // 3. VirCompactPacket64 CRC32-C Sealing & Roundtrip
        let mut pkt64 = VirCompactPacket64 {
            segment_id: 100,
            xyz_start_mm: [15.0, 25.0, 0.40],
            ..Default::default()
        };
        pkt64.seal();
        assert!(pkt64.verify(), "Sealed 64B packet must verify CRC-32C");

        let bytes64 = pkt64.to_bytes();
        assert_eq!(bytes64[0], VIR_PACKET_MAGIC_BYTE);
        assert_eq!(bytes64[1], VIR_PACKET_TYPE_COMPACT_64);
        let recovered64 = VirCompactPacket64::from_bytes(&bytes64);
        assert_eq!(recovered64, pkt64);

        // 4. VirLayerIndexEntry64 O(1) Seek & CRC32-C
        let mut layer_entry = VirLayerIndexEntry64::new(LayerIndexSpec {
            layer_index: 5,
            first_segment_id: 500,
            segment_count: 80,
            byte_offset: 64_000,
            z_min_mm: 1.00,
            z_max_mm: 1.20,
            cum_extrusion_mm3: 450.5,
            cum_time_sec: 120.0,
            bbox_xy_mm: [10.0, 10.0, 210.0, 210.0],
        });
        layer_entry.seal();
        assert!(
            layer_entry.verify(),
            "Sealed layer entry must verify CRC-32C"
        );

        // Transparent field access and accessor methods
        assert_eq!(layer_entry.layer_index(), 5);
        assert_eq!(layer_entry.first_segment_id(), 500);
        assert_eq!(layer_entry.segment_count(), 80);
        assert_eq!(layer_entry.byte_offset(), 64_000);

        // O(1) seek formula: byte_offset + (seg_id - first_segment_id) * 128
        let seek_500 = layer_entry.seek_segment_offset(500, 128);
        assert_eq!(seek_500, 64_000);

        let seek_550 = layer_entry.seek_segment_offset(550, 128);
        assert_eq!(seek_550, 64_000 + 50 * 128);

        let entry_bytes = layer_entry.to_bytes();
        let recovered_entry = VirLayerIndexEntry64::from_bytes(&entry_bytes);
        assert_eq!(recovered_entry, layer_entry);
        assert!(recovered_entry.verify());

        // 5. VirFileHeader64
        let mut hdr = VirFileHeader64 {
            layer_count: 100,
            total_segment_count: 10_000,
            layer_index_offset: 128_000,
            ..Default::default()
        };
        hdr.seal();
        assert!(hdr.verify());
        let hdr_bytes = hdr.to_bytes();
        assert_eq!(&hdr_bytes[0..4], b"VIR\x01");
    }
}
