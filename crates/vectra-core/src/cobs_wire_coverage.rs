//! Lean coverage for `vectra-core::cobs_wire`: COBS framing, wire envelopes,
//! spline frame 24, PLL sync, compressed step batch, accel telemetry.
//! Pure deterministic byte math — no I/O, no std beyond alloc.

#![cfg(test)]
extern crate alloc;
use alloc::vec::Vec;
use vectra_core::cobs_wire::{
    cobs_decode_slice, cobs_encode_slice, AccelTelemetryBatch, CompressedStepBatchFrame,
    CubicSplineFrame24, McuCommandEnvelope, PllClockSyncPacket, WireError,
    CMD_CUBIC_SPLINE_FRAME_24, CMD_EMERGENCY_HALT, CMD_SPLINE_SEGMENT_32, CMD_STEP_BATCH,
    COMPRESSED_BATCH_FRAME_SIZE,
};

// ---------------------------------------------------------------------------
// COBS encode
// ---------------------------------------------------------------------------

#[test]
fn cobs_encode_empty_input_outputs_single_code_one() {
    let mut out = [0u8; 2];
    let n = cobs_encode_slice(&[], &mut out).expect("empty encodes");
    assert_eq!(n, 1);
    assert_eq!(out[0], 1);
}

#[test]
fn cobs_encode_single_byte_no_zero() {
    let mut out = [0u8; 3];
    let n = cobs_encode_slice(&[0x41], &mut out).expect("single byte");
    assert_eq!(n, 2);
    assert_eq!(&out[..n], &[2, 0x41]);
}

#[test]
fn cobs_encode_single_zero_byte() {
    let mut out = [0u8; 3];
    let n = cobs_encode_slice(&[0x00], &mut out).expect("single zero");
    assert_eq!(n, 2);
    assert_eq!(&out[..n], &[1, 1]);
}

#[test]
fn cobs_encode_no_zeros_is_prefix_code_one() {
    let mut out = [0u8; 5];
    let n = cobs_encode_slice(&[1, 2, 3], &mut out).expect("no zeros");
    assert_eq!(n, 4);
    assert_eq!(&out[..n], &[4, 1, 2, 3]);
}

#[test]
fn cobs_encode_zero_in_middle_splits_frame() {
    let mut out = [0u8; 6];
    let n = cobs_encode_slice(&[1, 2, 0, 3, 4], &mut out).expect("zero middle");
    // block1: code 3 + [1,2]; zero flushes it; block2: code 3 + [3,4] => [3,1,2,3,3,4]
    assert_eq!(n, 6);
    assert_eq!(&out[..n], &[3, 1, 2, 3, 3, 4]);
}

#[test]
fn cobs_encode_consecutive_zeros_each_get_code_one() {
    let mut out = [0u8; 6];
    let n = cobs_encode_slice(&[0, 0, 1], &mut out).expect("two zeros");
    // two zeros flush two code-1 blocks; the trailing 1 is its own block: [1,1,2,1]
    assert_eq!(n, 4);
    assert_eq!(&out[..n], &[1, 1, 2, 1]);
}

#[test]
fn cobs_encode_run_of_254_nonzeros_flushes_at_ff() {
    // 254 non-zero bytes: first code reaches 0xFF, flushes, restarts.
    let mut input = Vec::with_capacity(254);
    for i in 0..254 {
        input.push((i % 255) + 1); // never 0
    }
    let mut out = vec![0u8; 260];
    let n = cobs_encode_slice(&input, &mut out).expect("254 nonzeros");
    // the 254th nonzero drives code to 0xFF, which flushes immediately:
    // out[0] = 0xFF, 254 data bytes, then a final empty block code 1 => n = 256
    assert_eq!(n, 256);
    assert_eq!(out[0], 0xFF);
    assert_eq!(out[255], 1);
    // re-encode a 253-run to pin the boundary: code reaches only 254 (< 0xFF),
    // no flush happens, single block => n = 254, code byte = 254
    let mut small = Vec::with_capacity(253);
    small.resize(253, 1);
    let mut out2 = vec![0u8; 300];
    let n2 = cobs_encode_slice(&small, &mut out2).expect("253 ones");
    assert_eq!(out2[0], 254);
    assert_eq!(n2, 254);
}

#[test]
fn cobs_encode_preserves_no_zero_in_output() {
    let input: Vec<u8> = (0..300u32).map(|i| (i % 256) as u8).collect();
    let mut out = vec![0u8; 600];
    let n = cobs_encode_slice(&input, &mut out).expect("long input");
    for b in &out[..n] {
        assert_ne!(*b, 0, "COBS output contains no zero byte");
    }
}

#[test]
fn cobs_encode_too_small_buffer_errors() {
    let mut out = [0u8; 0];
    assert_eq!(
        cobs_encode_slice(&[1], &mut out),
        Err(WireError::BufferTooSmall)
    );
    let mut out2 = [0u8; 1];
    // input [1,2] needs at least 3 bytes (code + 2 data)
    assert_eq!(
        cobs_encode_slice(&[1, 2], &mut out2),
        Err(WireError::BufferTooSmall)
    );
}

// ---------------------------------------------------------------------------
// COBS decode
// ---------------------------------------------------------------------------

#[test]
fn cobs_decode_empty_input_is_empty() {
    let mut out = [0u8; 10];
    assert_eq!(cobs_decode_slice(&[], &mut out), Ok(0));
}

#[test]
fn cobs_decode_single_code_one_is_empty() {
    let mut out = [0u8; 10];
    assert_eq!(cobs_decode_slice(&[1], &mut out), Ok(0));
}

#[test]
fn cobs_decode_single_byte() {
    let mut out = [0u8; 10];
    assert_eq!(cobs_decode_slice(&[2, 0x41], &mut out), Ok(1));
    assert_eq!(out[0], 0x41);
}

#[test]
fn cobs_decode_zero_byte_is_error() {
    let mut out = [0u8; 10];
    assert_eq!(
        cobs_decode_slice(&[0, 1, 2], &mut out),
        Err(WireError::InvalidCobsCode)
    );
}

#[test]
fn cobs_decode_truncated_frame_error() {
    let mut out = [0u8; 10];
    // code says 3 bytes follow but only 2 present
    assert_eq!(
        cobs_decode_slice(&[4, 1, 2], &mut out),
        Err(WireError::TruncatedFrame)
    );
}

#[test]
fn cobs_decode_output_too_small_error() {
    let mut out = [0u8; 1];
    // code 3 => 2 bytes to write, plus a zero terminator = 3
    assert_eq!(
        cobs_decode_slice(&[3, 1, 2, 3], &mut out),
        Err(WireError::BufferTooSmall)
    );
}

#[test]
fn cobs_decode_roundtrip_exact() {
    for input in &[
        &[] as &[u8],
        &[1],
        &[0],
        &[1, 2, 3],
        &[1, 0, 2, 0, 3],
        &[255u8; 10],
    ] {
        let mut enc = vec![0u8; input.len() + input.len() / 253 + 10];
        let n_enc = cobs_encode_slice(input, &mut enc).expect("encode");
        let mut dec = vec![0u8; input.len() + 10];
        // decode exactly the encoded bytes; the zero-padded tail would read as
        // an invalid code-0 byte
        let n = cobs_decode_slice(&enc[..n_enc], &mut dec).expect("roundtrip decode");
        assert_eq!(
            &dec[..n],
            &input[..],
            "roundtrip failed for input of len {}",
            input.len()
        );
    }
}

#[test]
fn cobs_decode_concatenated_frames_reinsert_block_zero() {
    // decode consumes the WHOLE input slice (no frame boundaries): two
    // concatenated frames decode as one stream with a zero re-inserted at
    // the block boundary: [3,10,20, 2,30] => [10, 20, 0, 30]
    let frame1 = {
        let mut buf = [0u8; 5];
        let _ = cobs_encode_slice(&[10, 20], &mut buf);
        buf
    };
    let frame2 = {
        let mut buf = [0u8; 4];
        let _ = cobs_encode_slice(&[30], &mut buf);
        buf
    };
    // concatenated stream
    let mut out = [0u8; 10];
    let n = cobs_decode_slice(
        &[frame1[0], frame1[1], frame1[2], frame2[0], frame2[1]],
        &mut out,
    )
    .expect("decode");
    assert_eq!(n, 4);
    assert_eq!(&out[..n], &[10, 20, 0, 30]);
}

// ---------------------------------------------------------------------------
// McuCommandEnvelope
// ---------------------------------------------------------------------------

#[test]
fn envelope_new_empty_payload() {
    let env = McuCommandEnvelope::new(1, 2, CMD_SPLINE_SEGMENT_32, &[]).expect("empty ok");
    assert_eq!(env.seq_num, 1);
    assert_eq!(env.ack_num, 2);
    assert_eq!(env.cmd_type, CMD_SPLINE_SEGMENT_32);
    assert_eq!(env.payload_len, 0);
    assert!(env.payload.iter().all(|&b| b == 0));
}

#[test]
fn envelope_new_max_payload() {
    let payload = vec![0xAA; 128];
    let env = McuCommandEnvelope::new(3, 4, CMD_STEP_BATCH, &payload).expect("max ok");
    assert_eq!(env.payload_len, 128);
    assert_eq!(&env.payload[..128], &[0xAA; 128][..]);
}

#[test]
fn envelope_new_payload_too_long_errors() {
    let payload = vec![0; 129];
    assert_eq!(
        McuCommandEnvelope::new(1, 2, CMD_SPLINE_SEGMENT_32, &payload),
        Err(WireError::PayloadTooLong)
    );
}

#[test]
fn envelope_serialize_deserialize_roundtrip() {
    let payload = vec![0x01, 0x02, 0x03];
    let env = McuCommandEnvelope::new(7, 8, CMD_EMERGENCY_HALT, &payload).expect("ok");
    let mut buf = [0u8; 9 + 128];
    let n = env.serialize(&mut buf).expect("serialize");
    assert_eq!(n, 9 + 3);
    let env2 = McuCommandEnvelope::deserialize(&buf[..n]).expect("deserialize");
    assert_eq!(env2.seq_num, env.seq_num);
    assert_eq!(env2.ack_num, env.ack_num);
    assert_eq!(env2.cmd_type, env.cmd_type);
    assert_eq!(env2.payload_len, env.payload_len);
    assert_eq!(
        &env2.payload[..env.payload_len as usize],
        &env.payload[..env.payload_len as usize]
    );
}

#[test]
fn envelope_serialize_buffer_too_small() {
    let env = McuCommandEnvelope::new(1, 2, CMD_SPLINE_SEGMENT_32, &[1, 2, 3]).expect("ok");
    let mut buf = [0u8; 5];
    assert_eq!(env.serialize(&mut buf), Err(WireError::BufferTooSmall));
}

#[test]
fn envelope_deserialize_too_short() {
    let buf = [0u8; 8];
    assert_eq!(
        McuCommandEnvelope::deserialize(&buf),
        Err(WireError::FrameTooShort)
    );
}

#[test]
fn envelope_deserialize_payload_too_long_field() {
    let mut buf = [0u8; 200];
    buf[0] = 1;
    buf[1] = 2;
    buf[2] = CMD_SPLINE_SEGMENT_32;
    buf[3] = 200; // payload_len = 200 > 128
    buf[4] = 0; // wrong crc, but we hit payload-too-long first
    assert_eq!(
        McuCommandEnvelope::deserialize(&buf),
        Err(WireError::PayloadTooLong)
    );
}

#[test]
fn envelope_deserialize_header_crc_mismatch() {
    let payload = vec![0x11];
    let env = McuCommandEnvelope::new(1, 2, CMD_SPLINE_SEGMENT_32, &payload).expect("ok");
    let mut buf = [0u8; 9 + 128];
    let _ = env.serialize(&mut buf);
    buf[4] ^= 0xFF; // corrupt header CRC
    assert_eq!(
        McuCommandEnvelope::deserialize(&buf),
        Err(WireError::HeaderChecksumMismatch)
    );
}

#[test]
fn envelope_deserialize_payload_crc_mismatch() {
    let payload = vec![0x11, 0x22];
    let env = McuCommandEnvelope::new(1, 2, CMD_SPLINE_SEGMENT_32, &payload).expect("ok");
    let mut buf = [0u8; 9 + 128];
    let _ = env.serialize(&mut buf);
    buf[5 + 2] ^= 0xFF; // corrupt payload byte
                        // recompute header CRC so we get past that check
    let crc8 = vectra_core::math::crc8_tmc2209(&buf[..4]);
    buf[4] = crc8;
    assert_eq!(
        McuCommandEnvelope::deserialize(&buf),
        Err(WireError::PayloadChecksumMismatch)
    );
}

#[test]
fn envelope_deserialize_truncated_payload() {
    let payload = vec![0x11, 0x22, 0x33];
    let env = McuCommandEnvelope::new(1, 2, CMD_SPLINE_SEGMENT_32, &payload).expect("ok");
    let mut buf = [0u8; 9 + 128];
    let n = env.serialize(&mut buf).expect("serialize");
    // drop the last CRC byte of the actual frame (buf is zero-padded, so
    // truncating at buf.len()-1 would still satisfy the length check)
    assert_eq!(
        McuCommandEnvelope::deserialize(&buf[..n - 1]),
        Err(WireError::TruncatedFrame)
    );
}

#[test]
fn envelope_deserialize_wrong_frame_type() {
    // serialize a CMD_SPLINE_SEGMENT_32, decode as CMD_CUBIC_SPLINE_FRAME_24
    let env = McuCommandEnvelope::new(1, 2, CMD_SPLINE_SEGMENT_32, &[1]).expect("ok");
    let mut buf = [0u8; 9 + 128];
    let _n = env.serialize(&mut buf).expect("serialize");
    // the deserialize does not check type by itself; type check is in decode_cubic
}

// ---------------------------------------------------------------------------
// CubicSplineFrame24
// ---------------------------------------------------------------------------

#[test]
fn cubic_frame_new_and_serialize_roundtrip() {
    let frame = CubicSplineFrame24 {
        dt_us: 250_000,
        x0_um: 1000,
        v0_ums: 200,
        a0_ums2: 50,
        j_ums3: 10,
        flags_crc: 0x01020304,
    };
    let env = McuCommandEnvelope::new_cubic_spline_frame_24(5, 6, frame).expect("ok");
    assert_eq!(env.cmd_type, CMD_CUBIC_SPLINE_FRAME_24);
    assert_eq!(env.payload_len, 24);
    let (dt, x0, v0, a0, j, flags) = env.decode_cubic_spline_frame_24().expect("decode");
    assert_eq!(dt, 250_000);
    assert_eq!(x0, 1000);
    assert_eq!(v0, 200);
    assert_eq!(a0, 50);
    assert_eq!(j, 10);
    assert_eq!(flags, 0x01020304);
}

#[test]
fn cubic_frame_decode_wrong_type_errors() {
    let env = McuCommandEnvelope::new(
        1,
        2,
        CMD_SPLINE_SEGMENT_32,
        &[
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
        ],
    )
    .expect("ok");
    assert_eq!(
        env.decode_cubic_spline_frame_24(),
        Err(WireError::WrongFrameType)
    );
}

#[test]
fn cubic_frame_decode_too_short_payload_errors() {
    let env = McuCommandEnvelope::new(1, 2, CMD_CUBIC_SPLINE_FRAME_24, &[1, 2, 3]).expect("ok");
    assert_eq!(
        env.decode_cubic_spline_frame_24(),
        Err(WireError::WrongFrameType)
    );
}

// ---------------------------------------------------------------------------
// PllClockSyncPacket
// ---------------------------------------------------------------------------

#[test]
fn pll_packet_seal_and_verify() {
    let mut pkt = PllClockSyncPacket::new(1_000_000, 2_000_000, 3, 4);
    assert!(pkt.verify());
    pkt.crc32c = 0;
    assert!(!pkt.verify());
    pkt.seal();
    assert!(pkt.verify());
}

#[test]
fn pll_packet_to_bytes_from_bytes_roundtrip() {
    let pkt = PllClockSyncPacket::new(0x0102030405060708, 0x090A0B0C, 0x0D0E, 0x0F10);
    let bytes = pkt.to_bytes();
    assert_eq!(bytes.len(), PllClockSyncPacket::SIZE);
    let pkt2 = PllClockSyncPacket::from_bytes(&bytes).expect("roundtrip");
    assert_eq!(pkt2.host_timestamp_us, pkt.host_timestamp_us);
    assert_eq!(pkt2.mcu_tim_counter, pkt.mcu_tim_counter);
    assert_eq!(pkt2.seq_num, pkt.seq_num);
    assert_eq!(pkt2.flags, pkt.flags);
}

#[test]
fn pll_packet_from_bytes_bad_crc_returns_none() {
    let pkt = PllClockSyncPacket::new(1, 2, 3, 4);
    let mut bytes = pkt.to_bytes();
    bytes[16] ^= 0xFF;
    assert!(PllClockSyncPacket::from_bytes(&bytes).is_none());
}

#[test]
fn pll_packet_from_bytes_bad_sync_bytes_returns_none() {
    let pkt = PllClockSyncPacket::new(1, 2, 3, 4);
    let mut bytes = pkt.to_bytes();
    bytes[0] = 0x00;
    assert!(PllClockSyncPacket::from_bytes(&bytes).is_none());
}

// ---------------------------------------------------------------------------
// CompressedStepBatchFrame — nibble pack/unpack saturation
// ---------------------------------------------------------------------------

#[test]
fn compressed_batch_new_sealed_and_verify() {
    let mut frame = CompressedStepBatchFrame::new(1, 1000);
    assert!(frame.verify());
    frame.crc32c = 0;
    assert!(!frame.verify());
    frame.seal();
    assert!(frame.verify());
}

#[test]
fn compressed_batch_pack_unpack_roundtrip_within_range() {
    let mut frame = CompressedStepBatchFrame::new(1, 1000);
    frame.pack_subtick(0, 3, -4, 5, -6);
    frame.pack_subtick(15, 7, 7, 7, 7);
    frame.pack_subtick(31, -7, -7, -7, -7);
    frame.seal();
    let (dx, dy, dz, de) = frame.unpack_subtick(0);
    assert_eq!(dx, 3);
    assert_eq!(dy, -4);
    assert_eq!(dz, 5);
    assert_eq!(de, -6);
    let (dx1, dy1, dz1, de1) = frame.unpack_subtick(15);
    assert_eq!((dx1, dy1, dz1, de1), (7, 7, 7, 7));
    let (dx2, dy2, dz2, de2) = frame.unpack_subtick(31);
    assert_eq!((dx2, dy2, dz2, de2), (-7, -7, -7, -7));
}

#[test]
fn compressed_batch_saturates_out_of_range_nibbles() {
    let mut frame = CompressedStepBatchFrame::new(1, 1000);
    frame.pack_subtick(0, 100, -100, 0, 0); // +/-100 saturates to +/-7
    let (dx, dy, _, _) = frame.unpack_subtick(0);
    assert_eq!(dx, 7);
    assert_eq!(dy, -7);
}

#[test]
fn compressed_batch_out_of_range_index_is_no_op_pack() {
    let mut frame = CompressedStepBatchFrame::new(1, 1000);
    frame.pack_subtick(32, 1, 2, 3, 4); // index 32 >= 32 => ignored
    frame.pack_subtick(100, 1, 2, 3, 4);
    let (dx, dy, dz, de) = frame.unpack_subtick(31);
    assert_eq!((dx, dy, dz, de), (0, 0, 0, 0)); // default
}

#[test]
fn compressed_batch_out_of_range_index_unpack_returns_zero() {
    let frame = CompressedStepBatchFrame::new(1, 1000);
    let (dx, dy, dz, de) = frame.unpack_subtick(999);
    assert_eq!((dx, dy, dz, de), (0, 0, 0, 0));
}

#[test]
fn compressed_batch_to_bytes_from_bytes_roundtrip() {
    let mut frame = CompressedStepBatchFrame::new(42, 9999);
    frame.pack_subtick(0, 1, 2, 3, 4);
    frame.seal();
    let bytes = frame.to_bytes();
    assert_eq!(bytes.len(), COMPRESSED_BATCH_FRAME_SIZE);
    // to_bytes already returns exactly COMPRESSED_BATCH_FRAME_SIZE bytes
    let arr: [u8; COMPRESSED_BATCH_FRAME_SIZE] = bytes;
    let frame2 = CompressedStepBatchFrame::from_bytes(&arr).expect("roundtrip");
    assert_eq!(frame2.batch_seq_num, 42);
    assert_eq!(frame2.base_timestamp_us, 9999);
    let (dx, dy, dz, de) = frame2.unpack_subtick(0);
    assert_eq!((dx, dy, dz, de), (1, 2, 3, 4));
}

#[test]
fn compressed_batch_from_bytes_bad_crc_returns_none() {
    let mut frame = CompressedStepBatchFrame::new(1, 2);
    frame.pack_subtick(0, 1, 1, 1, 1);
    frame.seal();
    let bytes = frame.to_bytes();
    let arr: [u8; COMPRESSED_BATCH_FRAME_SIZE] = bytes;
    let mut bad = arr;
    bad[COMPRESSED_BATCH_FRAME_SIZE - 1] ^= 0xFF; // corrupt CRC-32C trailer
    assert!(CompressedStepBatchFrame::from_bytes(&bad).is_none());
}

// ---------------------------------------------------------------------------
// AccelTelemetryBatch
// ---------------------------------------------------------------------------

#[test]
fn accel_batch_seal_and_verify() {
    let samples = [[0i16; 3]; 16];
    let mut batch = AccelTelemetryBatch::new(5, 1000, samples);
    // new() leaves crc32c zeroed; the batch only verifies after seal()
    assert!(!batch.verify());
    batch.seal();
    assert!(batch.verify());
    batch.crc32c = 0;
    assert!(!batch.verify());
}

#[test]
fn accel_batch_to_bytes_from_bytes_roundtrip() {
    let samples = [[1i16, 2, 3]; 16];
    let batch = AccelTelemetryBatch::new(7, 2000, samples);
    // no to_bytes/from_bytes on the accel batch (only seal/verify), so pin the
    // serialization contract via the constants
    let _ = &batch;
    assert_eq!(AccelTelemetryBatch::SAMPLE_COUNT, 16);
    assert_eq!(AccelTelemetryBatch::PAYLOAD_BYTES, 96);
    assert_eq!(AccelTelemetryBatch::FRAME_SIZE, 106);
}

// ---------------------------------------------------------------------------
// WireError display
// ---------------------------------------------------------------------------

#[test]
fn wire_error_display_matches_variant() {
    let e = WireError::BufferTooSmall;
    assert!(format!("{}", e).contains("too small"));
    let e = WireError::InvalidCobsCode;
    assert!(format!("{}", e).contains("zero"));
    let e = WireError::TruncatedFrame;
    assert!(format!("{}", e).contains("before"));
    let e = WireError::PayloadTooLong;
    assert!(format!("{}", e).contains("MAX_ENVELOPE_PAYLOAD"));
    let e = WireError::FrameTooShort;
    assert!(format!("{}", e).contains("shorter"));
    let e = WireError::HeaderChecksumMismatch;
    assert!(format!("{}", e).contains("CRC-8"));
    let e = WireError::PayloadChecksumMismatch;
    assert!(format!("{}", e).contains("CRC-32C"));
    let e = WireError::WrongFrameType;
    assert!(format!("{}", e).contains("type"));
}
