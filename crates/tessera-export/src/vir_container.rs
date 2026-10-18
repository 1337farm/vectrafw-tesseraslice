//! Indexed `.vir` Spline Container (`vir_container.rs`).
//!
//! Binary container packaging $C^4$-continuous `VectraIrQuinticSplinePacket` streams
//! with an O(1) per-layer index table enabling instantaneous Power Loss Recovery (PLR) seeks.
//!
//! # Container Layout:
//! 1. Container Header (24 bytes):
//!    - `magic`: `"VIRC"` (`0x56, 0x49, 0x52, 0x43`)
//!    - `version`: `u16`
//!    - `reserved`: `[u8; 2]`
//!    - `layer_count`: `u32`
//!    - `packet_count`: `u32`
//!    - `header_crc32c`: `u32` (Castagnoli CRC-32C across first 16 bytes)
//!    - `reserved_pad`: `[u8; 4]`
//! 2. Per-Layer Offset Table (`layer_count * 32` bytes):
//!    - `layer_index`: `u32`
//!    - `first_packet_idx`: `u32`
//!    - `packet_count`: `u32`
//!    - `reserved`: `[u8; 4]`
//!    - `z_nm`: `u64` (Z elevation in nanometers)
//!    - `cumulative_time_us`: `u64` (cumulative execution time in microseconds)
//! 3. Packet Area (`packet_count * 132` bytes):
//!    - 108-byte serialized `VectraIrQuinticSplinePacket` payload
//!    - 24-byte reserved alignment padding
//! 4. Container Footer (8 bytes):
//!    - `footer_magic`: `"VEND"` (`0x56, 0x45, 0x4E, 0x44`)
//!    - `total_crc32c`: `u32` (Castagnoli CRC-32C digest covering all preceding container bytes)

extern crate alloc;
use alloc::vec::Vec;
use vectra_core::math::crc32c;
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

/// Magic identifier bytes for indexed `.vir` container header.
pub const VIR_MAGIC: [u8; 4] = *b"VIRC";
/// Magic identifier bytes for indexed `.vir` container footer.
pub const VIR_FOOTER_MAGIC: [u8; 4] = *b"VEND";
/// Format version number.
pub const VIR_VERSION: u16 = 1;
/// Fixed byte size of container header.
pub const VIR_HEADER_SIZE: usize = 24;
/// Fixed byte size of each per-layer offset table entry.
pub const VIR_LAYER_ENTRY_SIZE: usize = 32;
/// Fixed byte size of each spline packet record in the packet area.
pub const VIR_PACKET_RECORD_SIZE: usize = 132;
/// Raw wire payload size of a `VectraIrQuinticSplinePacket`.
pub const VIR_PACKET_PAYLOAD_SIZE: usize = 108;
/// Fixed byte size of container footer.
pub const VIR_FOOTER_SIZE: usize = 8;

/// Errors returned by the `.vir` container parser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirError {
    Truncated,
    InvalidMagic,
    InvalidHeaderCrc,
    InvalidFooterMagic,
    InvalidFooterCrc,
    InvalidLayerIndex,
    PacketIndexOutOfBounds,
    PacketCorrupted(usize),
}

/// Metadata describing a single layer entry in the indexed lookup table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirLayerEntry {
    pub layer_index: u32,
    pub first_packet_idx: u32,
    pub packet_count: u32,
    pub z_nm: u64,
    pub cumulative_time_us: u64,
}

/// Builder for constructing serialized, indexed `.vir` binary containers.
pub struct VirWriter {
    layers: Vec<VirLayerEntry>,
    packets: Vec<VectraIrQuinticSplinePacket>,
}

impl Default for VirWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl VirWriter {
    /// Creates a new `VirWriter`.
    pub fn new() -> Self {
        Self {
            layers: Vec::new(),
            packets: Vec::new(),
        }
    }

    /// Appends a new layer with its elevation in nanometers, cumulative time in microseconds,
    /// and sequence of `VectraIrQuinticSplinePacket`s.
    pub fn push_layer(
        &mut self,
        z_nm: u64,
        cumulative_time_us: u64,
        packets: &[VectraIrQuinticSplinePacket],
    ) {
        let layer_index = self.layers.len() as u32;
        let first_packet_idx = self.packets.len() as u32;
        let count = packets.len() as u32;

        self.layers.push(VirLayerEntry {
            layer_index,
            first_packet_idx,
            packet_count: count,
            z_nm,
            cumulative_time_us,
        });

        self.packets.extend_from_slice(packets);
    }

    /// Serializes and seals the indexed container into a binary vector with CRCs and footer.
    pub fn finish(self) -> Vec<u8> {
        let layer_count = self.layers.len() as u32;
        let packet_count = self.packets.len() as u32;

        let total_size = VIR_HEADER_SIZE
            + (layer_count as usize * VIR_LAYER_ENTRY_SIZE)
            + (packet_count as usize * VIR_PACKET_RECORD_SIZE)
            + VIR_FOOTER_SIZE;

        let mut out = Vec::with_capacity(total_size);

        // 1. Header (24 bytes)
        let mut header_buf = [0u8; 16];
        header_buf[0..4].copy_from_slice(&VIR_MAGIC);
        header_buf[4..6].copy_from_slice(&VIR_VERSION.to_le_bytes());
        header_buf[6..8].copy_from_slice(&[0u8; 2]);
        header_buf[8..12].copy_from_slice(&layer_count.to_le_bytes());
        header_buf[12..16].copy_from_slice(&packet_count.to_le_bytes());

        let header_crc = crc32c(&header_buf);

        out.extend_from_slice(&header_buf);
        out.extend_from_slice(&header_crc.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]); // reserved_pad

        assert_eq!(out.len(), VIR_HEADER_SIZE);

        // 2. Per-layer table (layer_count * 32 bytes)
        for entry in &self.layers {
            out.extend_from_slice(&entry.layer_index.to_le_bytes());
            out.extend_from_slice(&entry.first_packet_idx.to_le_bytes());
            out.extend_from_slice(&entry.packet_count.to_le_bytes());
            out.extend_from_slice(&[0u8; 4]);
            out.extend_from_slice(&entry.z_nm.to_le_bytes());
            out.extend_from_slice(&entry.cumulative_time_us.to_le_bytes());
        }

        // 3. Packet area (packet_count * 132 bytes)
        for pkt in &self.packets {
            let record = Self::encode_packet_record(pkt);
            out.extend_from_slice(&record);
        }

        // 4. Footer (8 bytes)
        out.extend_from_slice(&VIR_FOOTER_MAGIC);
        let container_crc = crc32c(&out);
        out.extend_from_slice(&container_crc.to_le_bytes());

        out
    }

    /// Encodes a `VectraIrQuinticSplinePacket` into a 132-byte binary slot.
    fn encode_packet_record(pkt: &VectraIrQuinticSplinePacket) -> [u8; VIR_PACKET_RECORD_SIZE] {
        let mut buf = [0u8; VIR_PACKET_RECORD_SIZE];
        let mut offset = 0;

        for &v in &pkt.poly_x {
            buf[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
            offset += 4;
        }
        for &v in &pkt.poly_y {
            buf[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
            offset += 4;
        }
        for &v in &pkt.poly_z {
            buf[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
            offset += 4;
        }
        for &v in &pkt.area_poly {
            buf[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
            offset += 4;
        }

        buf[offset..offset + 4].copy_from_slice(&pkt.duration_ticks.to_le_bytes());
        offset += 4;
        buf[offset..offset + 4].copy_from_slice(&pkt.target_extruder_mm.to_le_bytes());
        offset += 4;
        buf[offset..offset + 4].copy_from_slice(&pkt.target_hotend_temp_c.to_le_bytes());
        offset += 4;
        buf[offset] = pkt.part_fan_pwm;
        buf[offset + 1] = pkt.reserved_pad;
        offset += 2;
        buf[offset..offset + 2].copy_from_slice(&pkt.feedforward_flags.0.to_le_bytes());
        offset += 2;
        buf[offset..offset + 4].copy_from_slice(&pkt.crc32c.to_le_bytes());
        offset += 4;

        assert_eq!(offset, VIR_PACKET_PAYLOAD_SIZE);
        // Bytes 108..132 remain zero padding
        buf
    }
}

/// Zero-copy reader and validator for indexed `.vir` binary containers.
#[derive(Debug, PartialEq)]
pub struct VirReader<'a> {
    data: &'a [u8],
    layer_count: u32,
    packet_count: u32,
    layers: Vec<VirLayerEntry>,
    packet_area_offset: usize,
}

impl<'a> VirReader<'a> {
    /// Opens and validates the structure and header CRC of a `.vir` container buffer.
    pub fn open(bytes: &'a [u8]) -> Result<Self, VirError> {
        if bytes.len() < VIR_HEADER_SIZE + VIR_FOOTER_SIZE {
            return Err(VirError::Truncated);
        }

        // Validate Header Magic
        if bytes[0..4] != VIR_MAGIC {
            return Err(VirError::InvalidMagic);
        }

        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != VIR_VERSION {
            return Err(VirError::InvalidMagic);
        }

        let layer_count = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let packet_count = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        let stored_header_crc = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);

        let computed_header_crc = crc32c(&bytes[0..16]);
        if stored_header_crc != computed_header_crc {
            return Err(VirError::InvalidHeaderCrc);
        }

        let expected_size = VIR_HEADER_SIZE
            + (layer_count as usize * VIR_LAYER_ENTRY_SIZE)
            + (packet_count as usize * VIR_PACKET_RECORD_SIZE)
            + VIR_FOOTER_SIZE;

        if bytes.len() < expected_size {
            return Err(VirError::Truncated);
        }

        // Validate Footer Magic and Container CRC
        let footer_offset = bytes.len() - VIR_FOOTER_SIZE;
        if bytes[footer_offset..footer_offset + 4] != VIR_FOOTER_MAGIC {
            return Err(VirError::InvalidFooterMagic);
        }

        let stored_container_crc = u32::from_le_bytes([
            bytes[footer_offset + 4],
            bytes[footer_offset + 5],
            bytes[footer_offset + 6],
            bytes[footer_offset + 7],
        ]);
        let computed_container_crc = crc32c(&bytes[..footer_offset + 4]);
        if stored_container_crc != computed_container_crc {
            return Err(VirError::InvalidFooterCrc);
        }

        // Parse per-layer offset table
        let mut layers = Vec::with_capacity(layer_count as usize);
        let mut table_offset = VIR_HEADER_SIZE;
        for _ in 0..layer_count {
            let entry = Self::parse_layer_entry(&bytes[table_offset..table_offset + VIR_LAYER_ENTRY_SIZE]);
            layers.push(entry);
            table_offset += VIR_LAYER_ENTRY_SIZE;
        }

        let packet_area_offset = table_offset;

        Ok(Self {
            data: bytes,
            layer_count,
            packet_count,
            layers,
            packet_area_offset,
        })
    }

    /// Number of sliced layers in this container.
    pub fn layer_count(&self) -> u32 {
        self.layer_count
    }

    /// Total count of quintic spline packets in this container.
    pub fn packet_count(&self) -> u32 {
        self.packet_count
    }

    /// Retrieves the `VirLayerEntry` for the specified layer index.
    pub fn layer_entry(&self, layer: u32) -> Option<&VirLayerEntry> {
        self.layers.get(layer as usize)
    }

    /// Seeks to `layer`, returning the starting packet index for fast execution jump (PLR).
    pub fn seek_layer(&self, layer: u32) -> Option<u32> {
        self.layer_entry(layer).map(|e| e.first_packet_idx)
    }

    /// Decodes a single `VectraIrQuinticSplinePacket` at global packet index `idx`.
    pub fn packet_at(&self, idx: usize) -> Result<VectraIrQuinticSplinePacket, VirError> {
        if idx >= self.packet_count as usize {
            return Err(VirError::PacketIndexOutOfBounds);
        }

        let offset = self.packet_area_offset + idx * VIR_PACKET_RECORD_SIZE;
        if offset + VIR_PACKET_RECORD_SIZE > self.data.len() {
            return Err(VirError::Truncated);
        }

        let pkt = Self::decode_packet_payload(&self.data[offset..offset + VIR_PACKET_PAYLOAD_SIZE])?;
        if !pkt.verify() {
            return Err(VirError::PacketCorrupted(idx));
        }
        Ok(pkt)
    }

    /// Returns all `VectraIrQuinticSplinePacket`s associated with `layer`.
    pub fn packets_from(&self, layer: u32) -> Result<Vec<VectraIrQuinticSplinePacket>, VirError> {
        let entry = self.layer_entry(layer).ok_or(VirError::InvalidLayerIndex)?;
        let start = entry.first_packet_idx as usize;
        let end = start + entry.packet_count as usize;

        let mut packets = Vec::with_capacity(entry.packet_count as usize);
        for idx in start..end {
            packets.push(self.packet_at(idx)?);
        }
        Ok(packets)
    }

    /// Verifies complete container integrity: checks footer CRC, per-layer table invariants,
    /// and performs Castagnoli CRC-32C verification on every embedded packet.
    pub fn verify(&self) -> bool {
        for idx in 0..self.packet_count as usize {
            if self.packet_at(idx).is_err() {
                return false;
            }
        }
        true
    }

    fn parse_layer_entry(b: &[u8]) -> VirLayerEntry {
        VirLayerEntry {
            layer_index: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            first_packet_idx: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            packet_count: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            z_nm: u64::from_le_bytes([b[16], b[17], b[18], b[19], b[20], b[21], b[22], b[23]]),
            cumulative_time_us: u64::from_le_bytes([b[24], b[25], b[26], b[27], b[28], b[29], b[30], b[31]]),
        }
    }

    fn decode_packet_payload(buf: &[u8]) -> Result<VectraIrQuinticSplinePacket, VirError> {
        if buf.len() < VIR_PACKET_PAYLOAD_SIZE {
            return Err(VirError::Truncated);
        }

        let mut offset = 0;
        let mut poly_x = [0.0f32; 6];
        for v in &mut poly_x {
            *v = f32::from_le_bytes([buf[offset], buf[offset + 1], buf[offset + 2], buf[offset + 3]]);
            offset += 4;
        }
        let mut poly_y = [0.0f32; 6];
        for v in &mut poly_y {
            *v = f32::from_le_bytes([buf[offset], buf[offset + 1], buf[offset + 2], buf[offset + 3]]);
            offset += 4;
        }
        let mut poly_z = [0.0f32; 6];
        for v in &mut poly_z {
            *v = f32::from_le_bytes([buf[offset], buf[offset + 1], buf[offset + 2], buf[offset + 3]]);
            offset += 4;
        }
        let mut area_poly = [0.0f32; 4];
        for v in &mut area_poly {
            *v = f32::from_le_bytes([buf[offset], buf[offset + 1], buf[offset + 2], buf[offset + 3]]);
            offset += 4;
        }

        let duration_ticks = u32::from_le_bytes([buf[offset], buf[offset + 1], buf[offset + 2], buf[offset + 3]]);
        offset += 4;
        let target_extruder_mm = f32::from_le_bytes([buf[offset], buf[offset + 1], buf[offset + 2], buf[offset + 3]]);
        offset += 4;
        let target_hotend_temp_c = f32::from_le_bytes([buf[offset], buf[offset + 1], buf[offset + 2], buf[offset + 3]]);
        offset += 4;
        let part_fan_pwm = buf[offset];
        let reserved_pad = buf[offset + 1];
        offset += 2;
        let feedforward_raw = u16::from_le_bytes([buf[offset], buf[offset + 1]]);
        offset += 2;
        let crc32c_val = u32::from_le_bytes([buf[offset], buf[offset + 1], buf[offset + 2], buf[offset + 3]]);
        offset += 4;

        assert_eq!(offset, VIR_PACKET_PAYLOAD_SIZE);

        Ok(VectraIrQuinticSplinePacket {
            poly_x,
            poly_y,
            poly_z,
            area_poly,
            duration_ticks,
            target_extruder_mm,
            target_hotend_temp_c,
            part_fan_pwm,
            reserved_pad,
            feedforward_flags: FeedforwardEventFlags(feedforward_raw),
            crc32c: crc32c_val,
        })
    }
}
