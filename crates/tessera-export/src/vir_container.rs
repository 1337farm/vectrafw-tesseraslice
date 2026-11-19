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
//!
//! # Role Code Convention (Wall Counts)
//!
//! The `reserved_pad` field of each packet encodes a role code. **Wall counts per role
//! are derived from the slice profile**, not stored per-packet:
//!
//! | Role Code | Role Tag | Wall Count | Notes |
//! |---|---|---|---|
//! | 0 | (unknown/unmapped) | — | Visible fallback; audits should treat as an error signal |
//! | 1 | `Perimeter::Outer` | **1** | Exterior surface wall (always single; pure — overhang walls are code 7) |
//! | 2 | `Perimeter::Inner` | `perimeter_count - 1` | Interior walls |
//! | 3 | `Skin::Solid*` / `Infill::Solid` / `Ironing::*` | 1 per bead | Solid skin / top/bottom surface |
//! | 4 | `Infill::*` | 1 per bead | Sparse infill pattern lines |
//! | 5 | `Bridge::Line` | 1 per bead | Bridge segments |
//! | 6 | `Support::*` | 1 per bead | Support structures |
//! | 7 | `Perimeter::Overhang::*` | 1 per wall | Overhang-speed walls (sub-classified by severity) |
//! | 8 | `Adhesion::Brim*` | 1 per loop | Brim loops |
//! | 9 | `Adhesion::Skirt`/`Raft::*` | 1 per loop | Skirt/raft |
//! | 10 | `Aero::*` / `Fin::*` | 1 per bead | Mouse ears, windbreaks |
//! | 11 | `Perimeter::Hole*` | 1 per wall | Boundary walls of interior holes |
//! | 12 | `Perimeter::Brick*` | 1 per wall | Brick-stacked perimeters |
//!
//! **Renderer formula**: `interior_walls = max(1, profile.perimeter_count - 1)`
//!
//! The slice profile (including `perimeter_count`) is available in `SliceJobReport.profile`
//! and should be passed alongside the `.vir` file to renderers.

extern crate alloc;
use alloc::vec::Vec;
use vectra_core::math::crc32c;
pub use vectra_core::vectra_ir::LayerIndexSpec;
pub use vectra_core::vectra_ir::{
    FeedforwardEventFlags, VectraIrQuinticSplinePacket, VirCompactPacket64, VirFileHeader64,
    VirLayerIndexEntry64, VirSegmentPacket128, VIR_FLAG_LAYER_START, VIR_FLAG_PLR_SYNC,
    VIR_FLAG_SKYHOOK, VIR_FLAG_SYNC_EXT, VIR_PACKET_MAGIC_BYTE, VIR_PACKET_TYPE_COMPACT_64,
    VIR_PACKET_TYPE_SEGMENT_128,
};

pub use vectra_core::vectra_ir::{
    VirCompactPacket64 as VirCompactPacket, VirFileHeader64 as VirHeader,
    VirLayerIndexEntry64 as VirLayerIndex, VirSegmentPacket128 as VirSplinePacket,
};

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

        out.extend_from_slice(&encode_header(layer_count, packet_count));
        assert_eq!(out.len(), VIR_HEADER_SIZE);

        // 2. Per-layer table (layer_count * 32 bytes)
        for entry in &self.layers {
            out.extend_from_slice(&encode_layer_entry(entry));
        }

        // 3. Packet area (packet_count * 132 bytes)
        for pkt in &self.packets {
            out.extend_from_slice(&encode_packet_record(pkt));
        }

        // 4. Footer (8 bytes)
        out.extend_from_slice(&VIR_FOOTER_MAGIC);
        let container_crc = crc32c(&out);
        out.extend_from_slice(&container_crc.to_le_bytes());

        out
    }
}

/// Encodes the 24-byte container header (magic, version, counts, header CRC32C).
/// Shared by the in-memory `VirWriter` and the streaming file writer so both
/// produce byte-identical containers.
pub fn encode_header(layer_count: u32, packet_count: u32) -> [u8; VIR_HEADER_SIZE] {
    let mut out = [0u8; VIR_HEADER_SIZE];
    let mut header_buf = [0u8; 16];
    header_buf[0..4].copy_from_slice(&VIR_MAGIC);
    header_buf[4..6].copy_from_slice(&VIR_VERSION.to_le_bytes());
    header_buf[6..8].copy_from_slice(&[0u8; 2]);
    header_buf[8..12].copy_from_slice(&layer_count.to_le_bytes());
    header_buf[12..16].copy_from_slice(&packet_count.to_le_bytes());
    let header_crc = crc32c(&header_buf);
    out[0..16].copy_from_slice(&header_buf);
    out[16..20].copy_from_slice(&header_crc.to_le_bytes());
    out
}

/// Encodes one 32-byte per-layer offset-table entry.
pub fn encode_layer_entry(entry: &VirLayerEntry) -> [u8; VIR_LAYER_ENTRY_SIZE] {
    let mut out = [0u8; VIR_LAYER_ENTRY_SIZE];
    out[0..4].copy_from_slice(&entry.layer_index.to_le_bytes());
    out[4..8].copy_from_slice(&entry.first_packet_idx.to_le_bytes());
    out[8..12].copy_from_slice(&entry.packet_count.to_le_bytes());
    // [12..16] reserved
    out[16..24].copy_from_slice(&entry.z_nm.to_le_bytes());
    out[24..32].copy_from_slice(&entry.cumulative_time_us.to_le_bytes());
    out
}

/// Encodes a `VectraIrQuinticSplinePacket` into a 132-byte binary slot
/// (108-byte payload + 24-byte zero padding). Shared by `VirWriter` and the
/// streaming file writer.
pub fn encode_packet_record(pkt: &VectraIrQuinticSplinePacket) -> [u8; VIR_PACKET_RECORD_SIZE] {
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

/// Appends the 132-byte record for `pkt` to `out` — the exact byte sequence
/// `encode_packet_record` returns, so a chunked `write_all` over many of these
/// is byte-identical to writing the records one at a time (CLAIM-366).
/// On little-endian hosts the four `f32` arrays and the scalar fields are
/// copied as raw native slices (native order == little-endian wire order);
/// on big-endian hosts we fall back to the scalar `to_le_bytes` path.
/// `encode_packet_record_into_matches_record_bytes` pins the two paths.
pub fn encode_packet_record_into(pkt: &VectraIrQuinticSplinePacket, out: &mut Vec<u8>) {
    #[cfg(target_endian = "little")]
    {
        out.extend_from_slice(bytemuck::cast_slice(&pkt.poly_x));
        out.extend_from_slice(bytemuck::cast_slice(&pkt.poly_y));
        out.extend_from_slice(bytemuck::cast_slice(&pkt.poly_z));
        out.extend_from_slice(bytemuck::cast_slice(&pkt.area_poly));
        out.extend_from_slice(bytemuck::bytes_of(&pkt.duration_ticks));
        out.extend_from_slice(bytemuck::bytes_of(&pkt.target_extruder_mm));
        out.extend_from_slice(bytemuck::bytes_of(&pkt.target_hotend_temp_c));
        out.push(pkt.part_fan_pwm);
        out.push(pkt.reserved_pad);
        out.extend_from_slice(bytemuck::bytes_of(&pkt.feedforward_flags.0));
        out.extend_from_slice(bytemuck::bytes_of(&pkt.crc32c));
        out.extend_from_slice(&[0u8; VIR_PACKET_RECORD_SIZE - VIR_PACKET_PAYLOAD_SIZE]);
    }
    #[cfg(not(target_endian = "little"))]
    {
        out.extend_from_slice(&encode_packet_record(pkt));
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

        // Reject absurd counts before any multiplication can wrap on wasm32
        // (usize is 32 bits there). All size math is done in u64.
        let expected_size = VIR_HEADER_SIZE as u64
            + (layer_count as u64 * VIR_LAYER_ENTRY_SIZE as u64)
            + (packet_count as u64 * VIR_PACKET_RECORD_SIZE as u64)
            + VIR_FOOTER_SIZE as u64;

        if (bytes.len() as u64) < expected_size {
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
            let entry =
                Self::parse_layer_entry(&bytes[table_offset..table_offset + VIR_LAYER_ENTRY_SIZE]);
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

        let offset = self.packet_area_offset as u64 + idx as u64 * VIR_PACKET_RECORD_SIZE as u64;
        if offset + VIR_PACKET_RECORD_SIZE as u64 > self.data.len() as u64 {
            return Err(VirError::Truncated);
        }
        let offset = offset as usize;

        let pkt =
            Self::decode_packet_payload(&self.data[offset..offset + VIR_PACKET_PAYLOAD_SIZE])?;
        if !pkt.verify() {
            return Err(VirError::PacketCorrupted(idx));
        }
        Ok(pkt)
    }

    /// Returns all `VectraIrQuinticSplinePacket`s associated with `layer`.
    pub fn packets_from(&self, layer: u32) -> Result<Vec<VectraIrQuinticSplinePacket>, VirError> {
        let entry = self.layer_entry(layer).ok_or(VirError::InvalidLayerIndex)?;
        let packet_count = self.packet_count as usize;
        let start = entry.first_packet_idx as usize;
        let end = start
            .checked_add(entry.packet_count as usize)
            .ok_or(VirError::InvalidLayerIndex)?;
        if start > packet_count || end > packet_count {
            return Err(VirError::InvalidLayerIndex);
        }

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
            cumulative_time_us: u64::from_le_bytes([
                b[24], b[25], b[26], b[27], b[28], b[29], b[30], b[31],
            ]),
        }
    }

    fn decode_packet_payload(buf: &[u8]) -> Result<VectraIrQuinticSplinePacket, VirError> {
        if buf.len() < VIR_PACKET_PAYLOAD_SIZE {
            return Err(VirError::Truncated);
        }

        let mut offset = 0;
        let mut poly_x = [0.0f32; 6];
        for v in &mut poly_x {
            *v = f32::from_le_bytes([
                buf[offset],
                buf[offset + 1],
                buf[offset + 2],
                buf[offset + 3],
            ]);
            offset += 4;
        }
        let mut poly_y = [0.0f32; 6];
        for v in &mut poly_y {
            *v = f32::from_le_bytes([
                buf[offset],
                buf[offset + 1],
                buf[offset + 2],
                buf[offset + 3],
            ]);
            offset += 4;
        }
        let mut poly_z = [0.0f32; 6];
        for v in &mut poly_z {
            *v = f32::from_le_bytes([
                buf[offset],
                buf[offset + 1],
                buf[offset + 2],
                buf[offset + 3],
            ]);
            offset += 4;
        }
        let mut area_poly = [0.0f32; 4];
        for v in &mut area_poly {
            *v = f32::from_le_bytes([
                buf[offset],
                buf[offset + 1],
                buf[offset + 2],
                buf[offset + 3],
            ]);
            offset += 4;
        }

        let duration_ticks = u32::from_le_bytes([
            buf[offset],
            buf[offset + 1],
            buf[offset + 2],
            buf[offset + 3],
        ]);
        offset += 4;
        let target_extruder_mm = f32::from_le_bytes([
            buf[offset],
            buf[offset + 1],
            buf[offset + 2],
            buf[offset + 3],
        ]);
        offset += 4;
        let target_hotend_temp_c = f32::from_le_bytes([
            buf[offset],
            buf[offset + 1],
            buf[offset + 2],
            buf[offset + 3],
        ]);
        offset += 4;
        let part_fan_pwm = buf[offset];
        let reserved_pad = buf[offset + 1];
        offset += 2;
        let feedforward_raw = u16::from_le_bytes([buf[offset], buf[offset + 1]]);
        offset += 2;
        let crc32c_val = u32::from_le_bytes([
            buf[offset],
            buf[offset + 1],
            buf[offset + 2],
            buf[offset + 3],
        ]);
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

/// Streaming binary container writer for 128-byte cache-aligned spline streams and O(1) layer index table.
pub struct VirStreamContainerWriter {
    pub header: VirFileHeader64,
    pub layer_entries: Vec<VirLayerIndexEntry64>,
    pub packets: Vec<VirSegmentPacket128>,
}

impl Default for VirStreamContainerWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl VirStreamContainerWriter {
    pub fn new() -> Self {
        Self {
            header: VirFileHeader64::default(),
            layer_entries: Vec::new(),
            packets: Vec::new(),
        }
    }

    pub fn push_layer(
        &mut self,
        z_min_mm: f32,
        z_max_mm: f32,
        cum_extrusion_mm3: f64,
        cum_time_sec: f64,
        bbox_xy_mm: [f32; 4],
        packets: &[VirSegmentPacket128],
    ) {
        let layer_index = self.layer_entries.len() as u32;
        let first_segment_id = if let Some(p) = packets.first() {
            p.segment_id
        } else {
            self.packets.len() as u32
        };
        let segment_count = packets.len() as u32;

        // Byte offset to first packet of this layer: 64-byte Header + (packets * 128B)
        let byte_offset = 64 + (self.packets.len() as u64) * 128;

        let mut entry = VirLayerIndexEntry64::new(LayerIndexSpec {
            layer_index,
            first_segment_id,
            segment_count,
            byte_offset,
            z_min_mm,
            z_max_mm,
            cum_extrusion_mm3,
            cum_time_sec,
            bbox_xy_mm,
        });
        entry.seal();
        self.layer_entries.push(entry);

        for mut pkt in packets.iter().copied() {
            pkt.seal();
            self.packets.push(pkt);
        }
    }

    pub fn finish(mut self) -> Vec<u8> {
        let total_packets = self.packets.len() as u32;
        let total_layers = self.layer_entries.len() as u32;
        let layer_index_offset = 64 + (total_packets as u64) * 128;

        self.header.layer_count = total_layers;
        self.header.total_segment_count = total_packets;
        self.header.layer_index_offset = layer_index_offset;
        self.header.seal();

        let total_bytes = 64 + (total_packets as usize * 128) + (total_layers as usize * 64);
        let mut out = Vec::with_capacity(total_bytes);

        // 1. 64-byte Header
        out.extend_from_slice(&self.header.to_bytes());

        // 2. 128-byte Packets
        for pkt in &self.packets {
            out.extend_from_slice(&pkt.to_bytes());
        }

        // 3. 64-byte Layer Index Table
        for entry in &self.layer_entries {
            out.extend_from_slice(&entry.to_bytes());
        }

        out
    }
}

/// Zero-copy reader for 128-byte cache-aligned `.vir` binary streams with O(1) seeking.
#[derive(Debug)]
pub struct VirStreamContainerReader<'a> {
    data: &'a [u8],
    header: VirFileHeader64,
    layer_entries: Vec<VirLayerIndexEntry64>,
}

impl<'a> VirStreamContainerReader<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self, VirError> {
        if data.len() < 64 {
            return Err(VirError::Truncated);
        }
        let mut hdr_bytes = [0u8; 64];
        hdr_bytes.copy_from_slice(&data[0..64]);
        if &hdr_bytes[0..4] != b"VIR\x01" {
            return Err(VirError::InvalidMagic);
        }
        let header = VirFileHeader64 {
            magic: [hdr_bytes[0], hdr_bytes[1], hdr_bytes[2], hdr_bytes[3]],
            version: u16::from_le_bytes([hdr_bytes[4], hdr_bytes[5]]),
            flags: u16::from_le_bytes([hdr_bytes[6], hdr_bytes[7]]),
            layer_count: u32::from_le_bytes([
                hdr_bytes[8],
                hdr_bytes[9],
                hdr_bytes[10],
                hdr_bytes[11],
            ]),
            total_segment_count: u32::from_le_bytes([
                hdr_bytes[12],
                hdr_bytes[13],
                hdr_bytes[14],
                hdr_bytes[15],
            ]),
            layer_index_offset: u64::from_le_bytes([
                hdr_bytes[16],
                hdr_bytes[17],
                hdr_bytes[18],
                hdr_bytes[19],
                hdr_bytes[20],
                hdr_bytes[21],
                hdr_bytes[22],
                hdr_bytes[23],
            ]),
            bed_temp_target_c: f32::from_le_bytes([
                hdr_bytes[24],
                hdr_bytes[25],
                hdr_bytes[26],
                hdr_bytes[27],
            ]),
            nozzle_temp_target_c: f32::from_le_bytes([
                hdr_bytes[28],
                hdr_bytes[29],
                hdr_bytes[30],
                hdr_bytes[31],
            ]),
            build_volume_min: [
                f32::from_le_bytes([hdr_bytes[32], hdr_bytes[33], hdr_bytes[34], hdr_bytes[35]]),
                f32::from_le_bytes([hdr_bytes[36], hdr_bytes[37], hdr_bytes[38], hdr_bytes[39]]),
                f32::from_le_bytes([hdr_bytes[40], hdr_bytes[41], hdr_bytes[42], hdr_bytes[43]]),
            ],
            build_volume_max: [
                f32::from_le_bytes([hdr_bytes[44], hdr_bytes[45], hdr_bytes[46], hdr_bytes[47]]),
                f32::from_le_bytes([hdr_bytes[48], hdr_bytes[49], hdr_bytes[50], hdr_bytes[51]]),
                f32::from_le_bytes([hdr_bytes[52], hdr_bytes[53], hdr_bytes[54], hdr_bytes[55]]),
            ],
            reserved: [hdr_bytes[56], hdr_bytes[57], hdr_bytes[58], hdr_bytes[59]],
            crc32c: u32::from_le_bytes([
                hdr_bytes[60],
                hdr_bytes[61],
                hdr_bytes[62],
                hdr_bytes[63],
            ]),
        };
        if !header.verify() {
            return Err(VirError::InvalidHeaderCrc);
        }

        let layer_table_offset = header.layer_index_offset as u64;
        let expected_table_bytes = header.layer_count as u64 * 64;
        // SECURITY (CLI-01): header fields are untrusted. `layer_table_offset +
        // expected_table_bytes` in u64 can wrap (e.g. offset near u64::MAX),
        // defeating the length gate and panicking on `data[start..start+64]`.
        let table_end = layer_table_offset
            .checked_add(expected_table_bytes)
            .ok_or(VirError::Truncated)?;
        if (data.len() as u64) < table_end {
            return Err(VirError::Truncated);
        }

        let layer_table_offset = layer_table_offset as usize;
        let mut layer_entries = Vec::with_capacity(header.layer_count as usize);
        for i in 0..header.layer_count as usize {
            let start = layer_table_offset + i * 64;
            let mut entry_bytes = [0u8; 64];
            entry_bytes.copy_from_slice(&data[start..start + 64]);
            let entry = VirLayerIndexEntry64::from_bytes(&entry_bytes);
            if !entry.verify() {
                return Err(VirError::InvalidFooterCrc);
            }
            layer_entries.push(entry);
        }

        Ok(Self {
            data,
            header,
            layer_entries,
        })
    }

    #[inline(always)]
    pub fn layer_count(&self) -> u32 {
        self.header.layer_count
    }

    #[inline(always)]
    pub fn total_segment_count(&self) -> u32 {
        self.header.total_segment_count
    }

    #[inline(always)]
    pub fn header(&self) -> &VirFileHeader64 {
        &self.header
    }

    #[inline(always)]
    pub fn layer_entry(&self, layer: u32) -> Option<&VirLayerIndexEntry64> {
        self.layer_entries.get(layer as usize)
    }

    /// Performs an O(1) seek directly to the segment packet within the container.
    pub fn seek_segment(
        &self,
        layer: u32,
        segment_id: u32,
    ) -> Result<VirSegmentPacket128, VirError> {
        let entry = self.layer_entry(layer).ok_or(VirError::InvalidLayerIndex)?;
        let offset = entry.seek_segment_offset(segment_id, 128);
        if offset
            .checked_add(128)
            .map(|e| e > self.data.len() as u64)
            .unwrap_or(true)
        {
            return Err(VirError::PacketIndexOutOfBounds);
        }
        let offset = offset as usize;
        let mut buf = [0u8; 128];
        buf.copy_from_slice(&self.data[offset..offset + 128]);
        let pkt = VirSegmentPacket128::from_bytes(&buf);
        if !pkt.verify() {
            return Err(VirError::PacketCorrupted(segment_id as usize));
        }
        Ok(pkt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectra_core::math::crc32c;

    #[test]
    fn encode_packet_record_into_matches_record_bytes() {
        // CLAIM-366: the appending encoder must emit byte-for-byte what
        // encode_packet_record returns, and chunked appends must concatenate
        // to the same stream as whole-record appends.
        let pkt = VectraIrQuinticSplinePacket {
            poly_x: [1.0, -2.5, 3.25, 0.0, -0.5, 1e-7],
            poly_y: [0.1, 0.2, -0.3, 4.0, 5.5, -6.25],
            poly_z: [0.0, 1.0, 2.0, 3.0, 4.0, 5.0],
            area_poly: [0.09, 0.01, 0.0, 0.0],
            duration_ticks: 1234,
            target_extruder_mm: 987.5,
            target_hotend_temp_c: 210.0,
            part_fan_pwm: 77,
            reserved_pad: 3,
            feedforward_flags: FeedforwardEventFlags(0xA55A),
            crc32c: 0xDEADBEEF,
        };
        let mut buf = Vec::new();
        encode_packet_record_into(&pkt, &mut buf);
        assert_eq!(buf.len(), VIR_PACKET_RECORD_SIZE);
        assert_eq!(&buf[..], &encode_packet_record(&pkt)[..]);
        let mut chunked = Vec::new();
        let mut whole = Vec::new();
        for _ in 0..3 {
            encode_packet_record_into(&pkt, &mut chunked);
            whole.extend_from_slice(&encode_packet_record(&pkt));
        }
        assert_eq!(chunked, whole);
    }

    fn header_bytes(layer_count: u32, packet_count: u32) -> [u8; VIR_HEADER_SIZE] {
        let mut b = [0u8; VIR_HEADER_SIZE];
        b[0..4].copy_from_slice(&VIR_MAGIC);
        b[4..6].copy_from_slice(&VIR_VERSION.to_le_bytes());
        b[8..12].copy_from_slice(&layer_count.to_le_bytes());
        b[12..16].copy_from_slice(&packet_count.to_le_bytes());
        let crc = crc32c(&b[0..16]);
        b[16..20].copy_from_slice(&crc.to_le_bytes());
        b
    }

    fn footer(bytes_without_footer: &mut Vec<u8>) {
        bytes_without_footer.extend_from_slice(&VIR_FOOTER_MAGIC);
        let crc = crc32c(bytes_without_footer);
        bytes_without_footer.extend_from_slice(&crc.to_le_bytes());
    }

    #[test]
    fn open_rejects_huge_counts_without_overflow() {
        // Smallest buffer that satisfies len >= header+footer; the huge
        // declared counts must fail the size gate (and must not wrap usize).
        let mut b = header_bytes(u32::MAX, u32::MAX).to_vec();
        footer(&mut b);
        assert_eq!(VirReader::open(&b), Err(VirError::Truncated));
        let mut b = header_bytes(u32::MAX, 0).to_vec();
        footer(&mut b);
        assert_eq!(VirReader::open(&b), Err(VirError::Truncated));
    }

    #[test]
    fn packets_from_rejects_layer_range_outside_packet_area() {
        // Header says: one layer, zero packets. Table claims one packet:
        // packets_from must reject the range instead of walking OOB memory.
        let mut b = header_bytes(1, 0).to_vec();
        let mut entry = [0u8; VIR_LAYER_ENTRY_SIZE];
        entry[0..4].copy_from_slice(&0u32.to_le_bytes()); // layer_index
        entry[4..8].copy_from_slice(&0u32.to_le_bytes()); // first_packet_idx
        entry[8..12].copy_from_slice(&1u32.to_le_bytes()); // packet_count
        b.extend_from_slice(&entry);
        footer(&mut b);
        let reader = VirReader::open(&b).expect("container passes size gates");
        assert_eq!(reader.packets_from(0), Err(VirError::InvalidLayerIndex));
    }

    #[test]
    fn packets_from_rejects_first_packet_idx_out_of_bounds() {
        let mut b = header_bytes(1, 1).to_vec();
        let mut entry = [0u8; VIR_LAYER_ENTRY_SIZE];
        entry[0..4].copy_from_slice(&0u32.to_le_bytes());
        entry[4..8].copy_from_slice(&1u32.to_le_bytes()); // first == packet_count
        entry[8..12].copy_from_slice(&1u32.to_le_bytes()); // end == 2 > 1
        b.extend_from_slice(&entry);
        b.resize(b.len() + VIR_PACKET_RECORD_SIZE, 0); // one packet-sized hole
        footer(&mut b);
        let reader = VirReader::open(&b).expect("container passes size gates");
        assert_eq!(reader.packets_from(0), Err(VirError::InvalidLayerIndex));
    }
}

#[cfg(test)]
mod cli01_security_tests {
    use super::*;
    use alloc::vec;

    /// CLI-01: a stream-container header with layer_index_offset near
    /// u64::MAX must be rejected (Truncated), not wrap the bounds check and
    /// panic on `data[start..start+64]`.
    #[test]
    fn stream_reader_offset_near_u64_max_is_rejected() {
        let mut buf = vec![0u8; 64];
        buf[0..4].copy_from_slice(b"VIR\x01");
        buf[4..6].copy_from_slice(&1u16.to_le_bytes());
        buf[8..12].copy_from_slice(&1u32.to_le_bytes());
        buf[16..24].copy_from_slice(&(u64::MAX - 10).to_le_bytes());
        // header crc32c lives at [60..64] over bytes [0..60] — set it valid so
        // the test reaches the (fixed) offset bounds check.
        let crc = vectra_core::math::crc32c(&buf[0..60]);
        buf[60..64].copy_from_slice(&crc.to_le_bytes());
        let r = VirStreamContainerReader::open(&buf);
        assert!(
            matches!(r, Err(VirError::Truncated)),
            "got {:?}",
            r.map(|_| ())
        );
    }
}
