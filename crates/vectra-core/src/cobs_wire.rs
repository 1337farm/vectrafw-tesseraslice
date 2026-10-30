//! Zero-allocation COBS (Consistent Overhead Byte Stuffing) wire framing and
//! robust command/telemetry envelope serialization for Split-MCU interconnects.
//!
//! Provides deterministic framing across `/dev/ttyS1` (230,400 baud) and `/dev/ttyS2` (115,200 baud)
//! with dual CRC-8-ATM header protection and Castagnoli CRC-32C payload verification.

use crate::math::{crc32c, crc8_tmc2209};

/// Maximum payload capacity per envelope in bytes.
pub const MAX_ENVELOPE_PAYLOAD: usize = 128;

/// Minimum serialized raw wire envelope size (5-byte header + 0-byte payload + 4-byte CRC32C).
pub const MIN_RAW_ENVELOPE_LEN: usize = 9;

/// Failure modes for COBS framing and wire-envelope (de)serialisation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
    /// The destination slice could not hold the encoded, decoded or serialised bytes.
    BufferTooSmall,
    /// A COBS code byte was zero, which cannot occur inside an encoded frame.
    InvalidCobsCode,
    /// A COBS code promised more bytes than the input slice contains.
    TruncatedFrame,
    /// A payload exceeded [`MAX_ENVELOPE_PAYLOAD`] bytes.
    PayloadTooLong,
    /// The input was shorter than [`MIN_RAW_ENVELOPE_LEN`].
    FrameTooShort,
    /// The header CRC-8-ATM did not match the header bytes.
    HeaderChecksumMismatch,
    /// The payload CRC-32C did not match the trailer.
    PayloadChecksumMismatch,
    /// The envelope's command/status type did not match the requested decoding.
    WrongFrameType,
}

impl core::fmt::Display for WireError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let msg = match self {
            Self::BufferTooSmall => "destination buffer is too small",
            Self::InvalidCobsCode => "COBS code byte was zero",
            Self::TruncatedFrame => "frame ended before the COBS code promised",
            Self::PayloadTooLong => "payload exceeds MAX_ENVELOPE_PAYLOAD",
            Self::FrameTooShort => "frame is shorter than MIN_RAW_ENVELOPE_LEN",
            Self::HeaderChecksumMismatch => "header CRC-8 mismatch",
            Self::PayloadChecksumMismatch => "payload CRC-32C mismatch",
            Self::WrongFrameType => "envelope type does not match the requested decode",
        };
        f.write_str(msg)
    }
}

impl core::error::Error for WireError {}

/// Encodes an arbitrary byte slice `input` into `output` using zero-allocation Consistent
/// Overhead Byte Stuffing (COBS).
///
/// Returns the number of bytes written to `output`. Output contains NO zero (`0x00`) bytes,
/// allowing unambiguous delimiter-based stream framing.
pub fn cobs_encode_slice(input: &[u8], output: &mut [u8]) -> Result<usize, WireError> {
    if output.is_empty() {
        return Err(WireError::BufferTooSmall);
    }

    let mut read_idx = 0;
    let mut write_idx = 1;
    let mut code_idx = 0;
    let mut code: u8 = 1;

    while read_idx < input.len() {
        if input[read_idx] == 0 {
            output[code_idx] = code;
            code_idx = write_idx;
            if write_idx >= output.len() {
                return Err(WireError::BufferTooSmall);
            }
            write_idx += 1;
            code = 1;
        } else {
            if write_idx >= output.len() {
                return Err(WireError::BufferTooSmall);
            }
            output[write_idx] = input[read_idx];
            write_idx += 1;
            code += 1;
            if code == 0xFF {
                output[code_idx] = code;
                code_idx = write_idx;
                if write_idx >= output.len() {
                    return Err(WireError::BufferTooSmall);
                }
                write_idx += 1;
                code = 1;
            }
        }
        read_idx += 1;
    }

    output[code_idx] = code;
    Ok(write_idx)
}

/// Decodes a COBS-encoded byte slice `input` into `output`.
///
/// Returns the number of bytes written to `output`, or [`WireError`] if input contains invalid
/// framing or exceeds output buffer capacity.
pub fn cobs_decode_slice(input: &[u8], output: &mut [u8]) -> Result<usize, WireError> {
    if input.is_empty() {
        return Ok(0);
    }

    let mut read_idx = 0;
    let mut write_idx = 0;

    while read_idx < input.len() {
        let code = input[read_idx];
        if code == 0 {
            return Err(WireError::InvalidCobsCode);
        }
        read_idx += 1;
        let len = (code - 1) as usize;
        if read_idx + len > input.len() {
            return Err(WireError::TruncatedFrame);
        }
        if write_idx + len > output.len() {
            return Err(WireError::BufferTooSmall);
        }
        output[write_idx..write_idx + len].copy_from_slice(&input[read_idx..read_idx + len]);
        write_idx += len;
        read_idx += len;

        if code < 0xFF && read_idx < input.len() {
            if write_idx >= output.len() {
                return Err(WireError::BufferTooSmall);
            }
            output[write_idx] = 0;
            write_idx += 1;
        }
    }

    Ok(write_idx)
}

/// Host-to-MCU Command Type: Legacy 32-byte polynomial spline command frame.
pub const CMD_SPLINE_SEGMENT_32: u8 = 0x10;

/// Host-to-MCU Command Type: End-to-end 24-byte packed cubic kinematic spline frame
/// (`CubicKinematicSplineFrame24`: dt_us, x0_um, v0_ums, a0_ums2, j_ums3, flags_crc).
pub const CMD_CUBIC_SPLINE_FRAME_24: u8 = 0x18;

/// Host-to-MCU Command Type: Step Batch.
pub const CMD_STEP_BATCH: u8 = 0x20;

/// Host-to-MCU Command Type: PLL Clock Sync.
pub const CMD_PLL_CLOCK_SYNC: u8 = 0x30;

/// Host-to-MCU Command Type: Emergency Halt.
pub const CMD_EMERGENCY_HALT: u8 = 0xEE;

/// Host-to-MCU Command Envelope with sequence numbering, acknowledgement,
/// CRC-8-ATM header integrity, and CRC-32C payload verification.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct McuCommandEnvelope {
    pub seq_num: u8,
    pub ack_num: u8,
    pub cmd_type: u8,
    pub payload_len: u8,
    pub payload: [u8; MAX_ENVELOPE_PAYLOAD],
    pub crc8_header: u8,
    pub crc32c_payload: u32,
}

/// Payload fields of a `CubicKinematicSplineFrame24` command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CubicSplineFrame24 {
    pub dt_us: u32,
    pub x0_um: i32,
    pub v0_ums: i32,
    pub a0_ums2: i32,
    pub j_ums3: i32,
    pub flags_crc: u32,
}

impl McuCommandEnvelope {
    pub fn new(
        seq_num: u8,
        ack_num: u8,
        cmd_type: u8,
        payload_slice: &[u8],
    ) -> Result<Self, WireError> {
        if payload_slice.len() > MAX_ENVELOPE_PAYLOAD {
            return Err(WireError::PayloadTooLong);
        }
        let mut payload = [0u8; MAX_ENVELOPE_PAYLOAD];
        payload[..payload_slice.len()].copy_from_slice(payload_slice);
        let payload_len = payload_slice.len() as u8;

        let header = [seq_num, ack_num, cmd_type, payload_len];
        let crc8_header = crc8_tmc2209(&header);
        let crc32c_payload = crc32c(&payload[..payload_len as usize]);

        Ok(Self {
            seq_num,
            ack_num,
            cmd_type,
            payload_len,
            payload,
            crc8_header,
            crc32c_payload,
        })
    }

    /// Constructs a `CubicKinematicSplineFrame24` command envelope (24 bytes payload).
    pub fn new_cubic_spline_frame_24(
        seq_num: u8,
        ack_num: u8,
        frame: CubicSplineFrame24,
    ) -> Result<Self, WireError> {
        let mut payload = [0u8; 24];
        payload[0..4].copy_from_slice(&frame.dt_us.to_le_bytes());
        payload[4..8].copy_from_slice(&frame.x0_um.to_le_bytes());
        payload[8..12].copy_from_slice(&frame.v0_ums.to_le_bytes());
        payload[12..16].copy_from_slice(&frame.a0_ums2.to_le_bytes());
        payload[16..20].copy_from_slice(&frame.j_ums3.to_le_bytes());
        payload[20..24].copy_from_slice(&frame.flags_crc.to_le_bytes());
        Self::new(seq_num, ack_num, CMD_CUBIC_SPLINE_FRAME_24, &payload)
    }

    /// Decodes a 24-byte `CubicKinematicSplineFrame24` payload into `(dt_us, x0_um, v0_ums, a0_ums2, j_ums3, flags_crc)`.
    pub fn decode_cubic_spline_frame_24(
        &self,
    ) -> Result<(u32, i32, i32, i32, i32, u32), WireError> {
        if self.cmd_type != CMD_CUBIC_SPLINE_FRAME_24 || self.payload_len < 24 {
            return Err(WireError::WrongFrameType);
        }
        let dt_us = u32::from_le_bytes(
            self.payload[0..4]
                .try_into()
                .map_err(|_| WireError::TruncatedFrame)?,
        );
        let x0_um = i32::from_le_bytes(
            self.payload[4..8]
                .try_into()
                .map_err(|_| WireError::TruncatedFrame)?,
        );
        let v0_ums = i32::from_le_bytes(
            self.payload[8..12]
                .try_into()
                .map_err(|_| WireError::TruncatedFrame)?,
        );
        let a0_ums2 = i32::from_le_bytes(
            self.payload[12..16]
                .try_into()
                .map_err(|_| WireError::TruncatedFrame)?,
        );
        let j_ums3 = i32::from_le_bytes(
            self.payload[16..20]
                .try_into()
                .map_err(|_| WireError::TruncatedFrame)?,
        );
        let flags_crc = u32::from_le_bytes(
            self.payload[20..24]
                .try_into()
                .map_err(|_| WireError::TruncatedFrame)?,
        );
        Ok((dt_us, x0_um, v0_ums, a0_ums2, j_ums3, flags_crc))
    }

    /// Serializes envelope into raw binary format:
    /// `[seq_num, ack_num, cmd_type, payload_len, crc8_header, payload..., crc32c(4 bytes LE)]`.
    pub fn serialize(&self, out: &mut [u8]) -> Result<usize, WireError> {
        let plen = self.payload_len as usize;
        let total_len = MIN_RAW_ENVELOPE_LEN + plen;
        if plen > MAX_ENVELOPE_PAYLOAD {
            return Err(WireError::PayloadTooLong);
        }
        if out.len() < total_len {
            return Err(WireError::BufferTooSmall);
        }

        out[0] = self.seq_num;
        out[1] = self.ack_num;
        out[2] = self.cmd_type;
        out[3] = self.payload_len;
        out[4] = crc8_tmc2209(&out[..4]);

        out[5..5 + plen].copy_from_slice(&self.payload[..plen]);
        let crc = crc32c(&self.payload[..plen]);
        out[5 + plen..5 + plen + 4].copy_from_slice(&crc.to_le_bytes());

        Ok(total_len)
    }

    /// Deserializes and validates raw binary envelope bytes.
    pub fn deserialize(input: &[u8]) -> Result<Self, WireError> {
        if input.len() < MIN_RAW_ENVELOPE_LEN {
            return Err(WireError::FrameTooShort);
        }

        let seq_num = input[0];
        let ack_num = input[1];
        let cmd_type = input[2];
        let payload_len = input[3];
        let plen = payload_len as usize;

        if plen > MAX_ENVELOPE_PAYLOAD {
            return Err(WireError::PayloadTooLong);
        }
        if input.len() < MIN_RAW_ENVELOPE_LEN + plen {
            return Err(WireError::TruncatedFrame);
        }

        let crc8_header = input[4];
        if crc8_tmc2209(&input[..4]) != crc8_header {
            return Err(WireError::HeaderChecksumMismatch);
        }

        let payload_slice = &input[5..5 + plen];
        let expected_crc32 = u32::from_le_bytes([
            input[5 + plen],
            input[6 + plen],
            input[7 + plen],
            input[8 + plen],
        ]);
        let computed_crc32 = crc32c(payload_slice);
        if computed_crc32 != expected_crc32 {
            return Err(WireError::PayloadChecksumMismatch);
        }

        let mut payload = [0u8; MAX_ENVELOPE_PAYLOAD];
        payload[..plen].copy_from_slice(payload_slice);

        Ok(Self {
            seq_num,
            ack_num,
            cmd_type,
            payload_len,
            payload,
            crc8_header,
            crc32c_payload: expected_crc32,
        })
    }
}

/// MCU-to-Host Telemetry Envelope with sequence numbering, acknowledgement,
/// status code, CRC-8-ATM header integrity, and CRC-32C payload verification.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct McuTelemetryEnvelope {
    pub seq_num: u8,
    pub ack_num: u8,
    pub status_code: u8,
    pub payload_len: u8,
    pub payload: [u8; MAX_ENVELOPE_PAYLOAD],
    pub crc8_header: u8,
    pub crc32c_payload: u32,
}

impl McuTelemetryEnvelope {
    pub fn new(
        seq_num: u8,
        ack_num: u8,
        status_code: u8,
        payload_slice: &[u8],
    ) -> Result<Self, WireError> {
        if payload_slice.len() > MAX_ENVELOPE_PAYLOAD {
            return Err(WireError::PayloadTooLong);
        }
        let mut payload = [0u8; MAX_ENVELOPE_PAYLOAD];
        payload[..payload_slice.len()].copy_from_slice(payload_slice);
        let payload_len = payload_slice.len() as u8;

        let header = [seq_num, ack_num, status_code, payload_len];
        let crc8_header = crc8_tmc2209(&header);
        let crc32c_payload = crc32c(&payload[..payload_len as usize]);

        Ok(Self {
            seq_num,
            ack_num,
            status_code,
            payload_len,
            payload,
            crc8_header,
            crc32c_payload,
        })
    }

    /// Serializes envelope into raw binary format:
    /// `[seq_num, ack_num, status_code, payload_len, crc8_header, payload..., crc32c(4 bytes LE)]`.
    pub fn serialize(&self, out: &mut [u8]) -> Result<usize, WireError> {
        let plen = self.payload_len as usize;
        let total_len = MIN_RAW_ENVELOPE_LEN + plen;
        if plen > MAX_ENVELOPE_PAYLOAD {
            return Err(WireError::PayloadTooLong);
        }
        if out.len() < total_len {
            return Err(WireError::BufferTooSmall);
        }

        out[0] = self.seq_num;
        out[1] = self.ack_num;
        out[2] = self.status_code;
        out[3] = self.payload_len;
        out[4] = crc8_tmc2209(&out[..4]);

        out[5..5 + plen].copy_from_slice(&self.payload[..plen]);
        let crc = crc32c(&self.payload[..plen]);
        out[5 + plen..5 + plen + 4].copy_from_slice(&crc.to_le_bytes());

        Ok(total_len)
    }

    /// Deserializes and validates raw binary envelope bytes.
    pub fn deserialize(input: &[u8]) -> Result<Self, WireError> {
        if input.len() < MIN_RAW_ENVELOPE_LEN {
            return Err(WireError::FrameTooShort);
        }

        let seq_num = input[0];
        let ack_num = input[1];
        let status_code = input[2];
        let payload_len = input[3];
        let plen = payload_len as usize;

        if plen > MAX_ENVELOPE_PAYLOAD {
            return Err(WireError::PayloadTooLong);
        }
        if input.len() < MIN_RAW_ENVELOPE_LEN + plen {
            return Err(WireError::TruncatedFrame);
        }

        let crc8_header = input[4];
        if crc8_tmc2209(&input[..4]) != crc8_header {
            return Err(WireError::HeaderChecksumMismatch);
        }

        let payload_slice = &input[5..5 + plen];
        let expected_crc32 = u32::from_le_bytes([
            input[5 + plen],
            input[6 + plen],
            input[7 + plen],
            input[8 + plen],
        ]);
        let computed_crc32 = crc32c(payload_slice);
        if computed_crc32 != expected_crc32 {
            return Err(WireError::PayloadChecksumMismatch);
        }

        let mut payload = [0u8; MAX_ENVELOPE_PAYLOAD];
        payload[..plen].copy_from_slice(payload_slice);

        Ok(Self {
            seq_num,
            ack_num,
            status_code,
            payload_len,
            payload,
            crc8_header,
            crc32c_payload: expected_crc32,
        })
    }
}

/// High-precision Phase-Locked Loop (PLL) Clock Synchronization Datagram.
///
/// Disciplines MCU hardware timer phase against Allwinner T113-S3 Host Core 1 master clock
/// to eliminate microsecond-level time drift across asynchronous UART interconnects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct PllClockSyncPacket {
    pub host_timestamp_us: u64,
    pub mcu_tim_counter: u32,
    pub seq_num: u16,
    pub flags: u16,
    pub crc32c: u32,
}

impl PllClockSyncPacket {
    pub const SIZE: usize = 20;

    pub fn new(host_timestamp_us: u64, mcu_tim_counter: u32, seq_num: u16, flags: u16) -> Self {
        let mut pkt = Self {
            host_timestamp_us,
            mcu_tim_counter,
            seq_num,
            flags,
            crc32c: 0,
        };
        pkt.seal();
        pkt
    }

    pub fn compute_crc32c(&self) -> u32 {
        let mut buf = [0u8; 16];
        buf[0..8].copy_from_slice(&self.host_timestamp_us.to_le_bytes());
        buf[8..12].copy_from_slice(&self.mcu_tim_counter.to_le_bytes());
        buf[12..14].copy_from_slice(&self.seq_num.to_le_bytes());
        buf[14..16].copy_from_slice(&self.flags.to_le_bytes());
        crc32c(&buf)
    }

    pub fn seal(&mut self) {
        self.crc32c = self.compute_crc32c();
    }

    pub fn verify(&self) -> bool {
        self.crc32c == self.compute_crc32c()
    }

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut buf = [0u8; Self::SIZE];
        buf[0..8].copy_from_slice(&self.host_timestamp_us.to_le_bytes());
        buf[8..12].copy_from_slice(&self.mcu_tim_counter.to_le_bytes());
        buf[12..14].copy_from_slice(&self.seq_num.to_le_bytes());
        buf[14..16].copy_from_slice(&self.flags.to_le_bytes());
        buf[16..20].copy_from_slice(&self.crc32c.to_le_bytes());
        buf
    }

    pub fn from_bytes(bytes: &[u8; Self::SIZE]) -> Option<Self> {
        let host_timestamp_us = u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]);
        let mcu_tim_counter = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let seq_num = u16::from_le_bytes([bytes[12], bytes[13]]);
        let flags = u16::from_le_bytes([bytes[14], bytes[15]]);
        let expected_crc = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);

        let pkt = Self {
            host_timestamp_us,
            mcu_tim_counter,
            seq_num,
            flags,
            crc32c: expected_crc,
        };
        if pkt.verify() {
            Some(pkt)
        } else {
            None
        }
    }
}

pub const COMPRESSED_BATCH_SUBTICKS: usize = 32;
pub const COMPRESSED_BATCH_PAYLOAD_BYTES: usize = 64; // 32 subticks * 2 bytes
pub const COMPRESSED_BATCH_FRAME_SIZE: usize = 76; // 4 + 4 + 64 + 4

/// 4-Bit Signed Nibble Delta-Compressed Step Batch Frame.
///
/// Compresses 32 real-time sub-ticks (8 ms of motion @ 4 kHz) of 4-axis stepper step deltas
/// `(dx, dy, dz, de)` into 4-bit signed nibbles `[-7..+7]`, cutting UART wire bandwidth by 4x.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct CompressedStepBatchFrame {
    pub batch_seq_num: u32,
    pub base_timestamp_us: u32,
    pub packed_nibbles: [u8; COMPRESSED_BATCH_PAYLOAD_BYTES],
    pub crc32c: u32,
}

#[inline(always)]
fn pack_signed_nibble(v: i8) -> u8 {
    let clamped = v.clamp(-7, 7);
    (clamped as u8) & 0x0F
}

#[inline(always)]
fn unpack_signed_nibble(n: u8) -> i8 {
    let raw = (n & 0x0F) as i8;
    if (raw & 0x08) != 0 {
        raw | -16
    } else {
        raw
    }
}

impl CompressedStepBatchFrame {
    pub fn new(batch_seq_num: u32, base_timestamp_us: u32) -> Self {
        let mut frame = Self {
            batch_seq_num,
            base_timestamp_us,
            packed_nibbles: [0u8; COMPRESSED_BATCH_PAYLOAD_BYTES],
            crc32c: 0,
        };
        frame.seal();
        frame
    }

    /// Sets the step delta for sub-tick `index` (`0..32`) with signed values in `[-7..+7]`.
    #[inline]
    pub fn pack_subtick(&mut self, index: usize, dx: i8, dy: i8, dz: i8, de: i8) {
        if index >= COMPRESSED_BATCH_SUBTICKS {
            return;
        }
        let offset = index * 2;
        let nx = pack_signed_nibble(dx);
        let ny = pack_signed_nibble(dy);
        let nz = pack_signed_nibble(dz);
        let ne = pack_signed_nibble(de);

        self.packed_nibbles[offset] = (nx << 4) | ny;
        self.packed_nibbles[offset + 1] = (nz << 4) | ne;
    }

    /// Retrieves the unpacked signed step deltas `(dx, dy, dz, de)` for sub-tick `index`.
    #[inline]
    pub fn unpack_subtick(&self, index: usize) -> (i8, i8, i8, i8) {
        if index >= COMPRESSED_BATCH_SUBTICKS {
            return (0, 0, 0, 0);
        }
        let offset = index * 2;
        let b0 = self.packed_nibbles[offset];
        let b1 = self.packed_nibbles[offset + 1];

        let dx = unpack_signed_nibble(b0 >> 4);
        let dy = unpack_signed_nibble(b0 & 0x0F);
        let dz = unpack_signed_nibble(b1 >> 4);
        let de = unpack_signed_nibble(b1 & 0x0F);

        (dx, dy, dz, de)
    }

    pub fn compute_crc32c(&self) -> u32 {
        let mut buf = [0u8; 72];
        buf[0..4].copy_from_slice(&self.batch_seq_num.to_le_bytes());
        buf[4..8].copy_from_slice(&self.base_timestamp_us.to_le_bytes());
        buf[8..72].copy_from_slice(&self.packed_nibbles);
        crc32c(&buf)
    }

    pub fn seal(&mut self) {
        self.crc32c = self.compute_crc32c();
    }

    pub fn verify(&self) -> bool {
        self.crc32c == self.compute_crc32c()
    }

    pub fn to_bytes(&self) -> [u8; COMPRESSED_BATCH_FRAME_SIZE] {
        let mut buf = [0u8; COMPRESSED_BATCH_FRAME_SIZE];
        buf[0..4].copy_from_slice(&self.batch_seq_num.to_le_bytes());
        buf[4..8].copy_from_slice(&self.base_timestamp_us.to_le_bytes());
        buf[8..72].copy_from_slice(&self.packed_nibbles);
        buf[72..76].copy_from_slice(&self.crc32c.to_le_bytes());
        buf
    }

    pub fn from_bytes(bytes: &[u8; COMPRESSED_BATCH_FRAME_SIZE]) -> Option<Self> {
        let batch_seq_num = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let base_timestamp_us = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let mut packed_nibbles = [0u8; COMPRESSED_BATCH_PAYLOAD_BYTES];
        packed_nibbles.copy_from_slice(&bytes[8..72]);
        let expected_crc = u32::from_le_bytes([bytes[72], bytes[73], bytes[74], bytes[75]]);

        let frame = Self {
            batch_seq_num,
            base_timestamp_us,
            packed_nibbles,
            crc32c: expected_crc,
        };
        if frame.verify() {
            Some(frame)
        } else {
            None
        }
    }
}

/// Telemetry batch frame packing 16 samples of 3-axis accelerometer readings
/// (16 * 6 bytes = 96 bytes payload) from the Toolhead LIS2DW12TR over UART1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct AccelTelemetryBatch {
    pub seq_num: u8,
    pub sample_count: u8,
    pub start_timestamp_us: u32,
    pub samples: [[i16; 3]; 16],
    pub crc32c: u32,
}

impl AccelTelemetryBatch {
    pub const SAMPLE_COUNT: usize = 16;
    pub const PAYLOAD_BYTES: usize = 96; // 16 * 6 bytes
    pub const FRAME_SIZE: usize = 1 + 1 + 4 + 96 + 4; // 106 bytes

    pub const fn new(seq_num: u8, start_timestamp_us: u32, samples: [[i16; 3]; 16]) -> Self {
        Self {
            seq_num,
            sample_count: 16,
            start_timestamp_us,
            samples,
            crc32c: 0,
        }
    }

    pub fn compute_crc32c(&self) -> u32 {
        let mut buf = [0u8; 1 + 1 + 4 + 96];
        buf[0] = self.seq_num;
        buf[1] = self.sample_count;
        buf[2..6].copy_from_slice(&self.start_timestamp_us.to_le_bytes());
        for (i, sample) in self.samples.iter().enumerate() {
            let offset = 6 + i * 6;
            buf[offset..offset + 2].copy_from_slice(&sample[0].to_le_bytes());
            buf[offset + 2..offset + 4].copy_from_slice(&sample[1].to_le_bytes());
            buf[offset + 4..offset + 6].copy_from_slice(&sample[2].to_le_bytes());
        }
        crc32c(&buf)
    }

    pub fn seal(&mut self) {
        self.crc32c = self.compute_crc32c();
    }

    pub fn verify(&self) -> bool {
        self.crc32c == self.compute_crc32c()
    }
}
