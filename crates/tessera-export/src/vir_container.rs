//! Indexed `.vir` Spline Container (`vir_container.rs`).
//!
//! Binary container packaging $C^4$-continuous `VectraIrQuinticSplinePacket` streams
//! with an O(1) per-layer index table enabling instantaneous Power Loss Recovery (PLR) seeks.
//!
//! # Container Layout:
//! 1. Container Header (24 bytes):
//!    - `magic`: `"VIRC"` (`0x56, 0x49, 0x52, 0x43`)
//!    - `version`: `u16`
//!    - `packet_codec`: `u16` (always 1 = VPB1 byte planes)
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
//! 3. Packet Area: one `VPB1` block per nonempty layer. Each 16-byte header
//!    stores packet count, encoded byte length, and payload CRC-32C; its payload
//!    is a lossless byte-plane transpose of the 108-byte packet payloads.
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
/// Raw wire payload size of a `VectraIrQuinticSplinePacket` inside VPB1.
pub const VIR_PACKET_PAYLOAD_SIZE: usize = 108;
/// Per-layer packet block magic and format version.
pub const VIR_PACKET_BLOCK_MAGIC: [u8; 4] = *b"VPB1";
/// Fixed byte size of a packet block header.
pub const VIR_PACKET_BLOCK_HEADER_SIZE: usize = 16;
/// Lossless VPB1 byte-plane packet-area codec (`packet_codec = 1`).
pub const VIR_PACKET_CODEC_BYTE_PLANES: u16 = 1;
/// Per-layer packet block magic for quantized C0-chained Hermite knots (`VHK1`).
pub const VIR_PACKET_BLOCK_MAGIC_VHK1: [u8; 4] = *b"VHK1";
/// Compact quantized Hermite-knot codec (`packet_codec = 4`, with per-layer VPB1 fallback).
pub const VIR_PACKET_CODEC_VHK1: u16 = 4;
/// Fixed byte size of container footer.
pub const VIR_FOOTER_SIZE: usize = 8;

/// Errors returned by the `.vir` container parser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirError {
    Truncated,
    InvalidMagic,
    UnsupportedVersion(u16),
    InvalidHeaderCrc,
    InvalidFooterMagic,
    InvalidFooterCrc,
    InvalidLayerIndex,
    PacketIndexOutOfBounds,
    PacketCorrupted(usize),
    UnsupportedPacketCodec(u16),
    InvalidPacketBlock,
    InvalidPacketBlockCrc,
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

    /// Serializes and seals the VPB3 indexed container with CRCs and footer.
    pub fn finish(self) -> Vec<u8> {
        let layer_count = self.layers.len() as u32;
        let packet_count = self.packets.len() as u32;
        let nonempty_layers = self
            .layers
            .iter()
            .filter(|layer| layer.packet_count > 0)
            .count();
        // Estimate VPB3 size (~50% of VPB1) to avoid over-allocation while minimizing reallocs.
        let est_packet_bytes = (packet_count as usize * VIR_PACKET_PAYLOAD_SIZE) / 2
            + nonempty_layers * (VIR_PACKET_BLOCK_HEADER_SIZE + VIR_VPB3_WORD_COUNT + 64);
        let est_total = VIR_HEADER_SIZE
            + (layer_count as usize * VIR_LAYER_ENTRY_SIZE)
            + est_packet_bytes
            + VIR_FOOTER_SIZE;

        let mut out = Vec::with_capacity(est_total);
        out.extend_from_slice(&encode_header(layer_count, packet_count));
        assert_eq!(out.len(), VIR_HEADER_SIZE);

        for entry in &self.layers {
            out.extend_from_slice(&encode_layer_entry(entry));
        }
        for entry in &self.layers {
            if entry.packet_count == 0 {
                continue;
            }
            let start = entry.first_packet_idx as usize;
            let end = start + entry.packet_count as usize;
            out.extend_from_slice(&encode_vpb3_block(&self.packets[start..end]));
        }

        out.extend_from_slice(&VIR_FOOTER_MAGIC);
        let container_crc = crc32c(&out);
        out.extend_from_slice(&container_crc.to_le_bytes());
        out
    }

    /// Test helper: serializes as VPB1 (`packet_codec = 1`) for stored-packet-CRC tests.
    #[cfg(test)]
    pub(crate) fn finish_vpb1(self) -> Vec<u8> {
        let layer_count = self.layers.len() as u32;
        let packet_count = self.packets.len() as u32;
        let mut out = Vec::new();
        out.extend_from_slice(&encode_header_with_codec(
            layer_count,
            packet_count,
            VIR_PACKET_CODEC_BYTE_PLANES,
        ));
        for entry in &self.layers {
            out.extend_from_slice(&encode_layer_entry(entry));
        }
        for entry in &self.layers {
            if entry.packet_count == 0 {
                continue;
            }
            let start = entry.first_packet_idx as usize;
            let end = start + entry.packet_count as usize;
            out.extend_from_slice(&encode_packet_block(&self.packets[start..end]));
        }
        out.extend_from_slice(&VIR_FOOTER_MAGIC);
        let container_crc = crc32c(&out);
        out.extend_from_slice(&container_crc.to_le_bytes());
        out
    }

    /// Test helper: serializes as VPB2 (`packet_codec = 2`) for VPB2 stored-packet-CRC tests.
    #[cfg(test)]
    pub(crate) fn finish_vpb2(self) -> Vec<u8> {
        let layer_count = self.layers.len() as u32;
        let packet_count = self.packets.len() as u32;
        let mut out = Vec::new();
        out.extend_from_slice(&encode_header_with_codec(
            layer_count,
            packet_count,
            VIR_PACKET_CODEC_CONST_PLANES,
        ));
        for entry in &self.layers {
            out.extend_from_slice(&encode_layer_entry(entry));
        }
        for entry in &self.layers {
            if entry.packet_count == 0 {
                continue;
            }
            let start = entry.first_packet_idx as usize;
            let end = start + entry.packet_count as usize;
            out.extend_from_slice(&encode_vpb2_block(&self.packets[start..end]));
        }
        out.extend_from_slice(&VIR_FOOTER_MAGIC);
        let container_crc = crc32c(&out);
        out.extend_from_slice(&container_crc.to_le_bytes());
        out
    }

    /// Serializes and seals a compact `VHK1` indexed container (`packet_codec = 4`,
    /// automatic lossless `VPB1` fallback per layer) with CRCs and footer.
    pub fn finish_vhk1(self) -> Vec<u8> {
        let layer_count = self.layers.len() as u32;
        let packet_count = self.packets.len() as u32;
        let est_packet_bytes = packet_count as usize * 30
            + self
                .layers
                .iter()
                .filter(|layer| layer.packet_count > 0)
                .count()
                * (VIR_PACKET_BLOCK_HEADER_SIZE + 128);
        let mut out = Vec::with_capacity(
            VIR_HEADER_SIZE
                + (layer_count as usize * VIR_LAYER_ENTRY_SIZE)
                + est_packet_bytes
                + VIR_FOOTER_SIZE,
        );
        out.extend_from_slice(&encode_header_with_codec(
            layer_count,
            packet_count,
            VIR_PACKET_CODEC_VHK1,
        ));
        assert_eq!(out.len(), VIR_HEADER_SIZE);

        for entry in &self.layers {
            out.extend_from_slice(&encode_layer_entry(entry));
        }
        let mut scratch = Vec::new();
        for entry in &self.layers {
            if entry.packet_count == 0 {
                continue;
            }
            let start = entry.first_packet_idx as usize;
            let end = start + entry.packet_count as usize;
            if encode_vhk1_or_vpb1_block_into(&self.packets[start..end], &mut scratch).is_ok() {
                out.extend_from_slice(&scratch);
            }
        }

        out.extend_from_slice(&VIR_FOOTER_MAGIC);
        let container_crc = crc32c(&out);
        out.extend_from_slice(&container_crc.to_le_bytes());
        out
    }
}

/// Encodes a 24-byte `.vir` container header with an explicit `packet_codec`.
pub fn encode_header_with_codec(
    layer_count: u32,
    packet_count: u32,
    packet_codec: u16,
) -> [u8; VIR_HEADER_SIZE] {
    let mut out = [0u8; VIR_HEADER_SIZE];
    let mut header_buf = [0u8; 16];
    header_buf[0..4].copy_from_slice(&VIR_MAGIC);
    header_buf[4..6].copy_from_slice(&VIR_VERSION.to_le_bytes());
    header_buf[6..8].copy_from_slice(&packet_codec.to_le_bytes());
    header_buf[8..12].copy_from_slice(&layer_count.to_le_bytes());
    header_buf[12..16].copy_from_slice(&packet_count.to_le_bytes());
    let header_crc = crc32c(&header_buf);
    out[0..16].copy_from_slice(&header_buf);
    out[16..20].copy_from_slice(&header_crc.to_le_bytes());
    out
}

/// Encodes the 24-byte VPB3 container header (magic, version, codec=3, counts, CRC32C).
/// Shared by the in-memory `VirWriter` and the streaming file writer so both
/// produce byte-identical containers.
pub fn encode_header(layer_count: u32, packet_count: u32) -> [u8; VIR_HEADER_SIZE] {
    encode_header_with_codec(layer_count, packet_count, VIR_PACKET_CODEC_VPB3)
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

/// Encodes the exact 108-byte packet payload stored in VPB1 byte planes.
pub fn encode_packet_payload(pkt: &VectraIrQuinticSplinePacket) -> [u8; VIR_PACKET_PAYLOAD_SIZE] {
    let mut buf = [0u8; VIR_PACKET_PAYLOAD_SIZE];
    let mut offset = 0;

    for arr in [&pkt.poly_x, &pkt.poly_y, &pkt.poly_z] {
        for &v in arr {
            buf[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
            offset += 4;
        }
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
    buf
}

/// Returns one byte of [`encode_packet_payload`] without staging the packet.
/// This lets the incremental writer emit global VPB1 planes in one pass with
/// bounded memory; the tests pin every index against the whole-payload encoder.
pub fn encode_packet_payload_byte(
    pkt: &VectraIrQuinticSplinePacket,
    byte_index: usize,
) -> u8 {
    assert!(byte_index < VIR_PACKET_PAYLOAD_SIZE);
    if byte_index < 72 {
        let coefficient = byte_index / 4;
        let value = if coefficient < 6 {
            pkt.poly_x[coefficient]
        } else if coefficient < 12 {
            pkt.poly_y[coefficient - 6]
        } else {
            pkt.poly_z[coefficient - 12]
        };
        return value.to_le_bytes()[byte_index % 4];
    }
    if byte_index < 88 {
        let offset = byte_index - 72;
        return pkt.area_poly[offset / 4].to_le_bytes()[offset % 4];
    }
    match byte_index {
        88..=91 => pkt.duration_ticks.to_le_bytes()[byte_index - 88],
        92..=95 => pkt.target_extruder_mm.to_le_bytes()[byte_index - 92],
        96..=99 => pkt.target_hotend_temp_c.to_le_bytes()[byte_index - 96],
        100 => pkt.part_fan_pwm,
        101 => pkt.reserved_pad,
        102..=103 => pkt.feedforward_flags.0.to_le_bytes()[byte_index - 102],
        104..=107 => pkt.crc32c.to_le_bytes()[byte_index - 104],
        _ => 0,
    }
}

/// VPB1 stores both packet count and transposed payload length as `u32`.
/// Reject oversize blocks before allocation instead of truncating either field.
fn packet_block_dimensions(packet_count: usize) -> Option<(u32, u32)> {
    let count = u32::try_from(packet_count).ok()?;
    let encoded_len = count.checked_mul(VIR_PACKET_PAYLOAD_SIZE as u32)?;
    Some((count, encoded_len))
}

/// Encodes a VPB1 header after the caller has computed the payload CRC32C.
/// Shared by the whole-block and bounded incremental writers.
pub fn encode_packet_block_header(
    packet_count: usize,
    payload_crc: u32,
) -> [u8; VIR_PACKET_BLOCK_HEADER_SIZE] {
    let (count, encoded_len) = packet_block_dimensions(packet_count).unwrap_or((0, 0));
    let mut out = [0u8; VIR_PACKET_BLOCK_HEADER_SIZE];
    out[..4].copy_from_slice(&VIR_PACKET_BLOCK_MAGIC);
    out[4..8].copy_from_slice(&count.to_le_bytes());
    out[8..12].copy_from_slice(&encoded_len.to_le_bytes());
    out[12..16].copy_from_slice(&payload_crc.to_le_bytes());
    out
}

/// Encodes one self-checking, lossless VPB1 byte-plane block. For each payload
/// byte column `b`, all packet bytes `packet[b]` are contiguous. Every float and
/// integer bit survives, including non-canonical NaN payloads.
pub fn encode_packet_block(packets: &[VectraIrQuinticSplinePacket]) -> Vec<u8> {
    let mut out = Vec::new();
    if encode_packet_block_into(packets, &mut out).is_err() {
        return Vec::new();
    }
    out
}

/// Like [`encode_packet_block`] but writes into `out`, clearing it first and
/// reusing its capacity. The streaming `.vir` file writer uses this so one
/// reusable scratch buffer serves every layer instead of a fresh allocation
/// per block. Returns `Err(())` when the packet count or encoded length
/// overflows the VPB1 `u32` count/length fields (same condition under which
/// [`encode_packet_block`] returns an empty vec).
pub fn encode_packet_block_into(
    packets: &[VectraIrQuinticSplinePacket],
    out: &mut Vec<u8>,
) -> Result<(), ()> {
    let count = packets.len();
    let Some((_, encoded_len)) = packet_block_dimensions(count) else {
        return Err(());
    };
    let encoded_len = encoded_len as usize;
    out.clear();
    out.reserve(VIR_PACKET_BLOCK_HEADER_SIZE + encoded_len);
    out.extend_from_slice(&encode_packet_block_header(count, 0));
    let payload_offset = out.len();
    out.resize(payload_offset + encoded_len, 0);
    if count > 0 {
        let payload = &mut out[payload_offset..];
        const BATCH: usize = 16;
        let mut raws = [[0u8; VIR_PACKET_PAYLOAD_SIZE]; BATCH];
        for (chunk_idx, pkt_chunk) in packets.chunks(BATCH).enumerate() {
            let base = chunk_idx * BATCH;
            let n = pkt_chunk.len();
            for (k, pkt) in pkt_chunk.iter().enumerate() {
                raws[k] = encode_packet_payload(pkt);
            }
            for (byte_index, plane) in payload
                .chunks_exact_mut(count)
                .take(VIR_PACKET_PAYLOAD_SIZE)
                .enumerate()
            {
                let dst = &mut plane[base..base + n];
                for (dst_byte, raw) in dst.iter_mut().zip(&raws[..n]) {
                    *dst_byte = raw[byte_index];
                }
            }
        }
    }
    let crc = crc32c(&out[payload_offset..]);
    out[12..16].copy_from_slice(&crc.to_le_bytes());
    Ok(())
}

fn decode_vpb1_payload(
    payload: &[u8],
    count: usize,
    base_packet_idx: usize,
) -> Result<Vec<VectraIrQuinticSplinePacket>, VirError> {
    let mut packets = Vec::with_capacity(count);
    if count == 0 {
        return Ok(packets);
    }
    debug_assert_eq!(payload.len(), count * VIR_PACKET_PAYLOAD_SIZE);
    const BATCH: usize = 16;
    let mut raws = [[0u8; VIR_PACKET_PAYLOAD_SIZE]; BATCH];
    let mut base = 0;
    while base < count {
        let n = (count - base).min(BATCH);
        for (byte_index, plane) in payload
            .chunks_exact(count)
            .take(VIR_PACKET_PAYLOAD_SIZE)
            .enumerate()
        {
            let src = &plane[base..base + n];
            for (raw, &b) in raws[..n].iter_mut().zip(src) {
                raw[byte_index] = b;
            }
        }
        for (k, raw) in raws[..n].iter().enumerate() {
            let pkt = VirReader::decode_packet_payload(raw)?;
            if !pkt.verify() {
                return Err(VirError::PacketCorrupted(base_packet_idx + base + k));
            }
            packets.push(pkt);
        }
        base += n;
    }
    Ok(packets)
}

/// Decodes and verifies one complete VPB1 block. Incorrect count/length pairs,
/// truncation, trailing data, and payload or packet CRC corruption are rejected.
/// Magic identifier for lossless VPB2 constant-plane-eliminated packet blocks.
pub const VIR_PACKET_BLOCK_MAGIC_V2: [u8; 4] = *b"VPB2";
/// Codec identifier for additive VPB2 constant-plane blocks (`packet_codec = 2`).
pub const VIR_PACKET_CODEC_CONST_PLANES: u16 = 2;
/// Byte length of the 108-bit constant-plane bitmap in a non-empty VPB2 block.
pub const VIR_VPB2_MASK_BYTES: usize = 14;

/// Encodes one self-checking, lossless **VPB2** byte-plane block with
/// constant-plane elimination (pure `no_std`, zero extra allocations on decode).
///
/// Layout (after the standard 16-byte `[magic, count, encoded_len, crc32c]` header):
/// - If `packets.is_empty()`: empty payload (`encoded_len == 0`).
/// - Otherwise: a 14-byte (`108`-bit, upper 4 padding bits `0`) bitmap where bit
///   `plane` is `1` iff every packet in the block shares the exact same byte at
///   offset `plane`. Each constant plane is stored as **1 byte**; each varying
///   plane is stored verbatim as `packets.len()` bytes.
///
/// On `Dragon_High_Poly.stl` (1.24M packets, 0.004 mm), 36/108 planes are
/// constant in every nonempty layer block, cutting payload bytes by **-35.4%**.
/// Encodes a 16-byte VPB2 packet block header (`[b"VPB2", count, payload_len, payload_crc]`).
/// Shared by the in-memory `VirWriter` and streaming `VirFileWriter`.
pub fn encode_vpb2_block_header(
    packet_count: usize,
    payload_len: usize,
    payload_crc: u32,
) -> [u8; VIR_PACKET_BLOCK_HEADER_SIZE] {
    let count = u32::try_from(packet_count).unwrap_or(0);
    let len = u32::try_from(payload_len).unwrap_or(0);
    let mut out = [0u8; VIR_PACKET_BLOCK_HEADER_SIZE];
    out[..4].copy_from_slice(&VIR_PACKET_BLOCK_MAGIC_V2);
    out[4..8].copy_from_slice(&count.to_le_bytes());
    out[8..12].copy_from_slice(&len.to_le_bytes());
    out[12..16].copy_from_slice(&payload_crc.to_le_bytes());
    out
}

/// Extracts all 27 little-endian `u32` words of a packet's 108-byte wire payload.
/// Byte `b` (`0..4`) of word `w` (`0..27`) equals `encode_packet_payload(pkt)[w * 4 + b]`.
#[inline(always)]
pub fn packet_payload_words(pkt: &VectraIrQuinticSplinePacket) -> [u32; 27] {
    let flags_word = u32::from_le_bytes([
        pkt.part_fan_pwm,
        pkt.reserved_pad,
        (pkt.feedforward_flags.0 & 0xFF) as u8,
        (pkt.feedforward_flags.0 >> 8) as u8,
    ]);
    [
        pkt.poly_x[0].to_bits(),
        pkt.poly_x[1].to_bits(),
        pkt.poly_x[2].to_bits(),
        pkt.poly_x[3].to_bits(),
        pkt.poly_x[4].to_bits(),
        pkt.poly_x[5].to_bits(),
        pkt.poly_y[0].to_bits(),
        pkt.poly_y[1].to_bits(),
        pkt.poly_y[2].to_bits(),
        pkt.poly_y[3].to_bits(),
        pkt.poly_y[4].to_bits(),
        pkt.poly_y[5].to_bits(),
        pkt.poly_z[0].to_bits(),
        pkt.poly_z[1].to_bits(),
        pkt.poly_z[2].to_bits(),
        pkt.poly_z[3].to_bits(),
        pkt.poly_z[4].to_bits(),
        pkt.poly_z[5].to_bits(),
        pkt.area_poly[0].to_bits(),
        pkt.area_poly[1].to_bits(),
        pkt.area_poly[2].to_bits(),
        pkt.area_poly[3].to_bits(),
        pkt.duration_ticks,
        pkt.target_extruder_mm.to_bits(),
        pkt.target_hotend_temp_c.to_bits(),
        flags_word,
        pkt.crc32c,
    ]
}

/// Branchless single-pass constancy scan over `packets`: returns `(first_words, diff_words, mask, payload_len)`.
/// Byte `b` of word `w` is constant across all packets iff `((diff_words[w] >> (b * 8)) & 0xFF) == 0`.
pub fn vpb2_scan_constant_planes(
    packets: &[VectraIrQuinticSplinePacket],
) -> ([u32; 27], [u32; 27], [u8; VIR_VPB2_MASK_BYTES], usize) {
    let count = packets.len();
    let first = packet_payload_words(&packets[0]);
    let mut diff = [0u32; 27];
    for pkt in &packets[1..] {
        let w = packet_payload_words(pkt);
        for i in 0..27 {
            diff[i] |= w[i] ^ first[i];
        }
    }
    let mut mask = [0u8; VIR_VPB2_MASK_BYTES];
    let mut payload_len = VIR_VPB2_MASK_BYTES;
    for w in 0..27 {
        let d = diff[w];
        for b in 0..4 {
            let plane = w * 4 + b;
            if ((d >> (b * 8)) & 0xFF) == 0 {
                mask[plane >> 3] |= 1u8 << (plane & 7);
                payload_len += 1;
            } else {
                payload_len += count;
            }
        }
    }
    (first, diff, mask, payload_len)
}

pub fn encode_vpb2_block(packets: &[VectraIrQuinticSplinePacket]) -> Vec<u8> {
    let count = packets.len();
    if u32::try_from(count).is_err() {
        return Vec::new();
    }
    if count == 0 {
        return encode_vpb2_block_header(0, 0, crc32c(&[])).to_vec();
    }

    let (first, diff, mask, payload_len) = vpb2_scan_constant_planes(packets);
    if u32::try_from(payload_len).is_err() {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(VIR_PACKET_BLOCK_HEADER_SIZE + payload_len);
    out.extend_from_slice(&encode_vpb2_block_header(count, payload_len, 0));
    out.extend_from_slice(&mask);
    for w in 0..27 {
        let d = diff[w];
        if d == 0 {
            out.extend_from_slice(&first[w].to_le_bytes());
            continue;
        }
        for b in 0..4 {
            let sh = b * 8;
            if ((d >> sh) & 0xFF) == 0 {
                out.push((first[w] >> sh) as u8);
            } else {
                let plane = w * 4 + b;
                for pkt in packets {
                    out.push(encode_packet_payload_byte(pkt, plane));
                }
            }
        }
    }

    let crc = crc32c(&out[VIR_PACKET_BLOCK_HEADER_SIZE..]);
    out[12..16].copy_from_slice(&crc.to_le_bytes());
    out
}

/// Decodes and strictly verifies one complete **VPB2** constant-plane block.
/// Rejects bad magic, truncation, trailing bytes, non-zero bitmap padding bits,
/// inconsistent `encoded_len`, and payload or packet CRC-32C corruption.
fn validate_vpb2_payload_layout(payload: &[u8], count: usize) -> Result<(), VirError> {
    if count == 0 {
        return if payload.is_empty() {
            Ok(())
        } else {
            Err(VirError::InvalidPacketBlock)
        };
    }
    if payload.len() < VIR_VPB2_MASK_BYTES {
        return Err(VirError::InvalidPacketBlock);
    }
    let mask = &payload[..VIR_VPB2_MASK_BYTES];
    // Bits 108..111 of the 14-byte bitmap are padding and must be zero.
    if (mask[VIR_VPB2_MASK_BYTES - 1] & 0xF0) != 0 {
        return Err(VirError::InvalidPacketBlock);
    }
    let mut expected_payload_len = VIR_VPB2_MASK_BYTES;
    for plane in 0..VIR_PACKET_PAYLOAD_SIZE {
        let is_const = (mask[plane >> 3] & (1u8 << (plane & 7))) != 0;
        let add = if is_const { 1 } else { count };
        expected_payload_len = expected_payload_len
            .checked_add(add)
            .ok_or(VirError::InvalidPacketBlock)?;
    }
    if payload.len() != expected_payload_len {
        return Err(VirError::InvalidPacketBlock);
    }
    Ok(())
}

fn decode_vpb2_packet_at(
    payload: &[u8],
    count: usize,
    local_idx: usize,
) -> Result<[u8; VIR_PACKET_PAYLOAD_SIZE], VirError> {
    debug_assert!(local_idx < count);
    let mask = &payload[..VIR_VPB2_MASK_BYTES];
    let mut raw = [0u8; VIR_PACKET_PAYLOAD_SIZE];
    let mut cursor = VIR_VPB2_MASK_BYTES;
    for (plane, out) in raw.iter_mut().enumerate() {
        let is_const = (mask[plane >> 3] & (1u8 << (plane & 7))) != 0;
        if is_const {
            *out = payload[cursor];
            cursor += 1;
        } else {
            *out = payload[cursor + local_idx];
            cursor += count;
        }
    }
    Ok(raw)
}

fn decode_vpb2_payload(
    payload: &[u8],
    count: usize,
    base_packet_idx: usize,
) -> Result<Vec<VectraIrQuinticSplinePacket>, VirError> {
    validate_vpb2_payload_layout(payload, count)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let mask = &payload[..VIR_VPB2_MASK_BYTES];
    let mut packets = Vec::with_capacity(count);
    const BATCH: usize = 16;
    let mut raws = [[0u8; VIR_PACKET_PAYLOAD_SIZE]; BATCH];
    let mut base = 0;
    while base < count {
        let n = (count - base).min(BATCH);
        let mut cursor = VIR_VPB2_MASK_BYTES;
        for plane in 0..VIR_PACKET_PAYLOAD_SIZE {
            let is_const = (mask[plane >> 3] & (1u8 << (plane & 7))) != 0;
            if is_const {
                let v = payload[cursor];
                cursor += 1;
                for raw in &mut raws[..n] {
                    raw[plane] = v;
                }
            } else {
                let src = &payload[cursor + base..cursor + base + n];
                cursor += count;
                for (raw, &v) in raws[..n].iter_mut().zip(src) {
                    raw[plane] = v;
                }
            }
        }
        for (k, raw) in raws[..n].iter().enumerate() {
            let pkt = VirReader::decode_packet_payload(raw)?;
            if !pkt.verify() {
                return Err(VirError::PacketCorrupted(base_packet_idx + base + k));
            }
            packets.push(pkt);
        }
        base += n;
    }
    Ok(packets)
}

pub fn decode_vpb2_block(bytes: &[u8]) -> Result<Vec<VectraIrQuinticSplinePacket>, VirError> {
    if bytes.len() < VIR_PACKET_BLOCK_HEADER_SIZE {
        return Err(VirError::Truncated);
    }
    if bytes[0..4] != VIR_PACKET_BLOCK_MAGIC_V2 {
        return Err(VirError::InvalidPacketBlock);
    }
    let count = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let encoded_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let expected_size = VIR_PACKET_BLOCK_HEADER_SIZE
        .checked_add(encoded_len)
        .ok_or(VirError::Truncated)?;
    if bytes.len() != expected_size {
        return Err(if bytes.len() < expected_size {
            VirError::Truncated
        } else {
            VirError::InvalidPacketBlock
        });
    }
    let payload = &bytes[VIR_PACKET_BLOCK_HEADER_SIZE..];
    let stored_crc = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    if crc32c(payload) != stored_crc {
        return Err(VirError::InvalidPacketBlockCrc);
    }
    decode_vpb2_payload(payload, count, 0)
}


/// Magic identifier for lossless VPB3 zero-overhead columnar/palette/runspan blocks.
pub const VIR_PACKET_BLOCK_MAGIC_V3: [u8; 4] = *b"VPB3";
/// Codec identifier for lossless VPB3 blocks (`packet_codec = 3`).
pub const VIR_PACKET_CODEC_VPB3: u16 = 3;
/// Number of 32-bit wire payload words per `VectraIrQuinticSplinePacket` (108 / 4).
pub const VIR_VPB3_WORD_COUNT: usize = 27;

pub const VPB3_MODE_CONST_WORD: u8 = 0x00;
pub const VPB3_MODE_PALETTE_U8: u8 = 0x10;
pub const VPB3_MODE_RUNSPAN_PAL_U16: u8 = 0x20;
pub const VPB3_MODE_RUNSPAN_PAL_U32: u8 = 0x21;
pub const VPB3_MODE_BYTE_RUNSPAN_U16: u8 = 0x30;
pub const VPB3_MODE_BYTE_RUNSPAN_U32: u8 = 0x31;
pub const VPB3_MODE_OMITTED_CRC: u8 = 0x40;

/// Encodes a 16-byte VPB3 packet block header (`[b"VPB3", count, payload_len, payload_crc]`).
pub fn encode_vpb3_block_header(
    packet_count: usize,
    payload_len: usize,
    payload_crc: u32,
) -> [u8; VIR_PACKET_BLOCK_HEADER_SIZE] {
    let count = u32::try_from(packet_count).unwrap_or(0);
    let len = u32::try_from(payload_len).unwrap_or(0);
    let mut out = [0u8; VIR_PACKET_BLOCK_HEADER_SIZE];
    out[..4].copy_from_slice(&VIR_PACKET_BLOCK_MAGIC_V3);
    out[4..8].copy_from_slice(&count.to_le_bytes());
    out[8..12].copy_from_slice(&len.to_le_bytes());
    out[12..16].copy_from_slice(&payload_crc.to_le_bytes());
    out
}

/// Stack-resident O(1) open-addressed palette table for up to 256 unique `u32` values.
/// Stores `(key, idx_plus_1)` inline per bucket (`u64`) for a single-load cache-line hit.
#[derive(Clone)]
pub struct Vpb3WordPalette {
    pub entries: [u32; 256],
    /// Low 32 bits = key (`u32`), high 32 bits = `idx + 1` (`0` = empty slot).
    ht: [u64; 512],
    pub len: usize,
    pub overflow: bool,
    pub runs: u32,
    last_val: u32,
    last_idx: u8,
}

impl Vpb3WordPalette {
    #[inline]
    pub fn new(first: u32) -> Self {
        let mut p = Self {
            entries: [0u32; 256],
            ht: [0u64; 512],
            len: 1,
            overflow: false,
            runs: 1,
            last_val: first,
            last_idx: 0,
        };
        p.entries[0] = first;
        let slot = Self::hash(first);
        p.ht[slot] = (1u64 << 32) | (first as u64);
        p
    }

    #[inline(always)]
    fn hash(v: u32) -> usize {
        (v.wrapping_mul(0x9E37_79B1) >> 23) as usize & 511
    }

    #[inline]
    pub fn reset(&mut self, first: u32) {
        self.ht.fill(0);
        self.entries[0] = first;
        self.len = 1;
        self.overflow = false;
        self.runs = 1;
        self.last_val = first;
        self.last_idx = 0;
        let slot = Self::hash(first);
        self.ht[slot] = (1u64 << 32) | (first as u64);
    }

    #[inline(always)]
    pub fn observe_idx(&mut self, v: u32) -> u8 {
        if v == self.last_val {
            return self.last_idx;
        }
        self.runs = self.runs.saturating_add(1);
        self.last_val = v;
        if self.overflow {
            return 0;
        }
        let mut slot = Self::hash(v);
        loop {
            let entry = self.ht[slot];
            let tag = (entry >> 32) as u32;
            if tag == 0 {
                if self.len == 256 {
                    self.overflow = true;
                    return 0;
                }
                let idx = self.len;
                self.entries[idx] = v;
                self.ht[slot] = (((idx + 1) as u64) << 32) | (v as u64);
                self.len = idx + 1;
                self.last_idx = idx as u8;
                return idx as u8;
            }
            if (entry as u32) == v {
                let idx = (tag - 1) as u8;
                self.last_idx = idx;
                return idx;
            }
            slot = (slot + 1) & 511;
        }
    }

    #[inline(always)]
    pub fn observe(&mut self, v: u32) {
        let _ = self.observe_idx(v);
    }

    #[inline(always)]
    pub fn lookup(&self, v: u32) -> u8 {
        let mut slot = Self::hash(v);
        loop {
            let entry = self.ht[slot];
            let tag = (entry >> 32) as u32;
            debug_assert!(tag != 0);
            if (entry as u32) == v {
                return (tag - 1) as u8;
            }
            slot = (slot + 1) & 511;
        }
    }
}

/// Candidate palette word indices (4 high-payoff metadata words: z0, area0, area1, fan_pad_flags).
pub const VPB3_PAL_WORDS: [usize; 4] = [12, 18, 19, 25];

/// Complete stack-resident encoding plan for one non-empty VPB3 layer block.
pub struct Vpb3LayerPlan {
    pub first_words: [u32; VIR_VPB3_WORD_COUNT],
    pub diff_words: [u32; VIR_VPB3_WORD_COUNT],
    pub word_modes: [u8; VIR_VPB3_WORD_COUNT],
    pub palettes: [Vpb3WordPalette; 4],
    pub ext_sub_mode: u8,
    pub ext_runs: [u32; 4],
    pub expected_payload_len: usize,
}

#[inline(always)]
fn raw_planes_mode_and_size(diff: u32, count: usize) -> (u8, usize) {
    if diff == 0 {
        return (VPB3_MODE_CONST_WORD, 4);
    }
    let mut mode = 0u8;
    let mut sz = 0usize;
    for b in 0..4 {
        if ((diff >> (b * 8)) & 0xFF) != 0 {
            mode |= 1u8 << b;
            sz += count;
        } else {
            sz += 1;
        }
    }
    (mode, sz)
}

impl Vpb3LayerPlan {
    pub fn empty() -> Self {
        Self {
            first_words: [0u32; VIR_VPB3_WORD_COUNT],
            diff_words: [0u32; VIR_VPB3_WORD_COUNT],
            word_modes: [0u8; VIR_VPB3_WORD_COUNT],
            palettes: [
                Vpb3WordPalette::new(0),
                Vpb3WordPalette::new(0),
                Vpb3WordPalette::new(0),
                Vpb3WordPalette::new(0),
            ],
            ext_sub_mode: 0,
            ext_runs: [1u32; 4],
            expected_payload_len: 0,
        }
    }
}

/// Single-pass branchless constancy + stack-palette + byte-runspan analyzer for VPB3.
/// When `pal_idx_out` is `Some([a0, a1, dur])` with each slice `len >= packets.len()`,
/// records palette indices for words 18 (`area_poly[0]`), 19 (`area_poly[1]`), and 22 (`duration_ticks`)
/// directly during the single analysis pass, eliminating second-pass `pal.lookup()` calls during emission.
pub fn vpb3_analyze_layer_into(
    packets: &[VectraIrQuinticSplinePacket],
    plan: &mut Vpb3LayerPlan,
    pal_idx_out: Option<(&mut [u8], &mut [u8])>,
) {
    let count = packets.len();
    let first = packet_payload_words(&packets[0]);
    let mut diff = [0u32; VIR_VPB3_WORD_COUNT];

    plan.palettes[0].reset(first[12]);
    plan.palettes[1].reset(first[18]);
    plan.palettes[2].reset(first[19]);
    plan.palettes[3].reset(first[25]);

    let mut prev_ext = first[23];
    let mut ext_runs = [1u32; 4];

    if let Some((out_a0, out_a1)) = pal_idx_out {
        out_a0[0] = 0;
        out_a1[0] = 0;
        let (p0, rest) = plan.palettes.split_at_mut(1);
        let (p1, rest) = rest.split_at_mut(1);
        let (p2, p3) = rest.split_at_mut(1);
        let (pal_z0, pal_a0, pal_a1, pal_flg) = (&mut p0[0], &mut p1[0], &mut p2[0], &mut p3[0]);
        for ((pkt, dst_a0), dst_a1) in packets[1..]
            .iter()
            .zip(out_a0[1..count].iter_mut())
            .zip(out_a1[1..count].iter_mut())
        {
            let w = packet_payload_words(pkt);
            for k in 0..26 {
                diff[k] |= w[k] ^ first[k];
            }
            pal_z0.observe(w[12]);
            *dst_a0 = pal_a0.observe_idx(w[18]);
            *dst_a1 = pal_a1.observe_idx(w[19]);
            pal_flg.observe(w[25]);

            let ex = w[23] ^ prev_ext;
            prev_ext = w[23];
            ext_runs[0] += u32::from((ex & 0x0000_00FF) != 0);
            ext_runs[1] += u32::from((ex & 0x0000_FF00) != 0);
            ext_runs[2] += u32::from((ex & 0x00FF_0000) != 0);
            ext_runs[3] += u32::from((ex & 0xFF00_0000) != 0);
        }
    } else {
        let (p0, rest) = plan.palettes.split_at_mut(1);
        let (p1, rest) = rest.split_at_mut(1);
        let (p2, p3) = rest.split_at_mut(1);
        let (pal_z0, pal_a0, pal_a1, pal_flg) = (&mut p0[0], &mut p1[0], &mut p2[0], &mut p3[0]);
        for pkt in &packets[1..] {
            let w = packet_payload_words(pkt);
            for k in 0..26 {
                diff[k] |= w[k] ^ first[k];
            }
            pal_z0.observe(w[12]);
            pal_a0.observe(w[18]);
            pal_a1.observe(w[19]);
            pal_flg.observe(w[25]);

            let ex = w[23] ^ prev_ext;
            prev_ext = w[23];
            ext_runs[0] += u32::from((ex & 0x0000_00FF) != 0);
            ext_runs[1] += u32::from((ex & 0x0000_FF00) != 0);
            ext_runs[2] += u32::from((ex & 0x00FF_0000) != 0);
            ext_runs[3] += u32::from((ex & 0xFF00_0000) != 0);
        }
    }

    let idx_bytes: usize = if count <= 65536 { 2 } else { 4 };
    let runspan_pal_mode = if count <= 65536 {
        VPB3_MODE_RUNSPAN_PAL_U16
    } else {
        VPB3_MODE_RUNSPAN_PAL_U32
    };
    let byte_runspan_mode = if count <= 65536 {
        VPB3_MODE_BYTE_RUNSPAN_U16
    } else {
        VPB3_MODE_BYTE_RUNSPAN_U32
    };

    let mut word_modes = [0u8; VIR_VPB3_WORD_COUNT];
    let mut payload_len = VIR_VPB3_WORD_COUNT;

    for w in 0..26 {
        let (m, sz) = raw_planes_mode_and_size(diff[w], count);
        word_modes[w] = m;
        payload_len += sz;
    }

    for (p_idx, &w) in VPB3_PAL_WORDS.iter().enumerate() {
        let (_, raw_sz) = raw_planes_mode_and_size(diff[w], count);
        let pal = &plan.palettes[p_idx];
        if diff[w] == 0 || pal.overflow {
            continue;
        }
        let pal_u8_sz = 1 + pal.len * 4 + count;
        let runspan_sz = 1 + 4 + pal.len * 4 + (pal.runs as usize) * (idx_bytes + 1);

        let mut best_sz = raw_sz;
        let mut best_mode = word_modes[w];
        if pal_u8_sz < best_sz {
            best_sz = pal_u8_sz;
            best_mode = VPB3_MODE_PALETTE_U8;
        }
        if runspan_sz < best_sz {
            best_sz = runspan_sz;
            best_mode = runspan_pal_mode;
        }
        if best_mode != word_modes[w] {
            payload_len = payload_len - raw_sz + best_sz;
            word_modes[w] = best_mode;
        }
    }

    let mut ext_sub_mode = 0u8;
    if diff[23] != 0 {
        let (_, raw_sz) = raw_planes_mode_and_size(diff[23], count);
        let mut br_sz = 1usize;
        let mut any_runspan = false;
        for b in 0..4 {
            if ((diff[23] >> (b * 8)) & 0xFF) == 0 {
                ext_sub_mode |= 1u8 << b;
                br_sz += 1;
            } else {
                let rs_cost = 4 + (ext_runs[b] as usize) * (idx_bytes + 1);
                if rs_cost < count {
                    ext_sub_mode |= 1u8 << (4 + b);
                    br_sz += rs_cost;
                    any_runspan = true;
                } else {
                    br_sz += count;
                }
            }
        }
        if any_runspan && br_sz < raw_sz {
            payload_len = payload_len - raw_sz + br_sz;
            word_modes[23] = byte_runspan_mode;
        }
    }

    word_modes[26] = VPB3_MODE_OMITTED_CRC;

    plan.first_words = first;
    plan.diff_words = diff;
    plan.word_modes = word_modes;
    plan.ext_sub_mode = ext_sub_mode;
    plan.ext_runs = ext_runs;
    plan.expected_payload_len = payload_len;
}

/// Convenience wrapper returning a freshly constructed `Vpb3LayerPlan`.
pub fn vpb3_analyze_layer(packets: &[VectraIrQuinticSplinePacket]) -> Vpb3LayerPlan {
    let mut plan = Vpb3LayerPlan::empty();
    vpb3_analyze_layer_into(packets, &mut plan, None);
    plan
}

/// Encodes one self-checking, 100% bit-exact lossless **VPB3** block.
pub fn encode_vpb3_block(packets: &[VectraIrQuinticSplinePacket]) -> Vec<u8> {
    let count = packets.len();
    if u32::try_from(count).is_err() {
        return Vec::new();
    }
    if count == 0 {
        return encode_vpb3_block_header(0, 0, crc32c(&[])).to_vec();
    }

    let plan = vpb3_analyze_layer(packets);
    if u32::try_from(plan.expected_payload_len).is_err() {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(VIR_PACKET_BLOCK_HEADER_SIZE + plan.expected_payload_len);
    out.extend_from_slice(&encode_vpb3_block_header(count, plan.expected_payload_len, 0));
    out.extend_from_slice(&plan.word_modes);

    for w in 0..VIR_VPB3_WORD_COUNT {
        let mode = plan.word_modes[w];
        match mode {
            VPB3_MODE_OMITTED_CRC => {}
            VPB3_MODE_CONST_WORD => {
                out.extend_from_slice(&plan.first_words[w].to_le_bytes());
            }
            0x01..=0x0F => {
                let first_b = plan.first_words[w].to_le_bytes();
                for b in 0..4 {
                    if (mode & (1u8 << b)) == 0 {
                        out.push(first_b[b]);
                    } else {
                        let plane = w * 4 + b;
                        for pkt in packets {
                            out.push(encode_packet_payload_byte(pkt, plane));
                        }
                    }
                }
            }
            VPB3_MODE_PALETTE_U8 => {
                let p_idx = VPB3_PAL_WORDS.iter().position(|&pw| pw == w).unwrap();
                let pal = &plan.palettes[p_idx];
                out.push((pal.len - 1) as u8);
                for &entry in &pal.entries[..pal.len] {
                    out.extend_from_slice(&entry.to_le_bytes());
                }
                let mut last_v = plan.first_words[w];
                let mut last_i = 0u8;
                out.push(0u8);
                for pkt in &packets[1..] {
                    let v = packet_payload_words(pkt)[w];
                    if v != last_v {
                        last_v = v;
                        last_i = pal.lookup(v);
                    }
                    out.push(last_i);
                }
            }
            VPB3_MODE_RUNSPAN_PAL_U16 | VPB3_MODE_RUNSPAN_PAL_U32 => {
                let p_idx = VPB3_PAL_WORDS.iter().position(|&pw| pw == w).unwrap();
                let pal = &plan.palettes[p_idx];
                let is_u16 = mode == VPB3_MODE_RUNSPAN_PAL_U16;
                out.push((pal.len - 1) as u8);
                out.extend_from_slice(&pal.runs.to_le_bytes());
                for &entry in &pal.entries[..pal.len] {
                    out.extend_from_slice(&entry.to_le_bytes());
                }
                // Pass 1: run_starts, then run_pal_idx
                let mut last_v = plan.first_words[w];
                let mut run_vals = Vec::with_capacity(pal.runs as usize);
                if is_u16 {
                    out.extend_from_slice(&0u16.to_le_bytes());
                } else {
                    out.extend_from_slice(&0u32.to_le_bytes());
                }
                run_vals.push(0u8);
                for (i, pkt) in packets.iter().enumerate().skip(1) {
                    let v = packet_payload_words(pkt)[w];
                    if v != last_v {
                        last_v = v;
                        if is_u16 {
                            out.extend_from_slice(&(i as u16).to_le_bytes());
                        } else {
                            out.extend_from_slice(&(i as u32).to_le_bytes());
                        }
                        run_vals.push(pal.lookup(v));
                    }
                }
                out.extend_from_slice(&run_vals);
            }
            VPB3_MODE_BYTE_RUNSPAN_U16 | VPB3_MODE_BYTE_RUNSPAN_U32 => {
                let is_u16 = mode == VPB3_MODE_BYTE_RUNSPAN_U16;
                let sub = plan.ext_sub_mode;
                out.push(sub);
                let first_b = plan.first_words[w].to_le_bytes();
                for b in 0..4 {
                    if (sub & (1u8 << b)) != 0 {
                        out.push(first_b[b]);
                    } else if (sub & (1u8 << (4 + b))) != 0 {
                        let runs = plan.ext_runs[b];
                        out.extend_from_slice(&runs.to_le_bytes());
                        let plane = w * 4 + b;
                        let mut last_byte = first_b[b];
                        let mut rvals = Vec::with_capacity(runs as usize);
                        if is_u16 {
                            out.extend_from_slice(&0u16.to_le_bytes());
                        } else {
                            out.extend_from_slice(&0u32.to_le_bytes());
                        }
                        rvals.push(last_byte);
                        for (i, pkt) in packets.iter().enumerate().skip(1) {
                            let bv = encode_packet_payload_byte(pkt, plane);
                            if bv != last_byte {
                                last_byte = bv;
                                if is_u16 {
                                    out.extend_from_slice(&(i as u16).to_le_bytes());
                                } else {
                                    out.extend_from_slice(&(i as u32).to_le_bytes());
                                }
                                rvals.push(bv);
                            }
                        }
                        out.extend_from_slice(&rvals);
                    } else {
                        let plane = w * 4 + b;
                        for pkt in packets {
                            out.push(encode_packet_payload_byte(pkt, plane));
                        }
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    debug_assert_eq!(out.len(), VIR_PACKET_BLOCK_HEADER_SIZE + plan.expected_payload_len);
    let crc = crc32c(&out[VIR_PACKET_BLOCK_HEADER_SIZE..]);
    out[12..16].copy_from_slice(&crc.to_le_bytes());
    out
}

fn read_u32_le(slice: &[u8], off: usize) -> Result<u32, VirError> {
    let end = off.checked_add(4).ok_or(VirError::InvalidPacketBlock)?;
    if end > slice.len() {
        return Err(VirError::InvalidPacketBlock);
    }
    Ok(u32::from_le_bytes([
        slice[off],
        slice[off + 1],
        slice[off + 2],
        slice[off + 3],
    ]))
}

fn validate_run_starts(
    bytes: &[u8],
    run_count: usize,
    is_u16: bool,
    count: usize,
) -> Result<(), VirError> {
    if run_count == 0 || run_count > count {
        return Err(VirError::InvalidPacketBlock);
    }
    let idx_sz = if is_u16 { 2 } else { 4 };
    if bytes.len() != run_count * idx_sz {
        return Err(VirError::InvalidPacketBlock);
    }
    let first = if is_u16 {
        u16::from_le_bytes([bytes[0], bytes[1]]) as usize
    } else {
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize
    };
    if first != 0 {
        return Err(VirError::InvalidPacketBlock);
    }
    let mut prev = 0usize;
    for r in 1..run_count {
        let cur = if is_u16 {
            u16::from_le_bytes([bytes[r * 2], bytes[r * 2 + 1]]) as usize
        } else {
            u32::from_le_bytes([
                bytes[r * 4],
                bytes[r * 4 + 1],
                bytes[r * 4 + 2],
                bytes[r * 4 + 3],
            ]) as usize
        };
        if cur <= prev || cur >= count {
            return Err(VirError::InvalidPacketBlock);
        }
        prev = cur;
    }
    Ok(())
}

fn find_run_index(starts: &[u8], run_count: usize, is_u16: bool, local_idx: usize) -> usize {
    let mut lo = 0usize;
    let mut hi = run_count;
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        let s = if is_u16 {
            u16::from_le_bytes([starts[mid * 2], starts[mid * 2 + 1]]) as usize
        } else {
            u32::from_le_bytes([
                starts[mid * 4],
                starts[mid * 4 + 1],
                starts[mid * 4 + 2],
                starts[mid * 4 + 3],
            ]) as usize
        };
        if s <= local_idx {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

fn validate_vpb3_payload_layout(payload: &[u8], count: usize) -> Result<(), VirError> {
    if count == 0 {
        return if payload.is_empty() {
            Ok(())
        } else {
            Err(VirError::InvalidPacketBlock)
        };
    }
    if payload.len() < VIR_VPB3_WORD_COUNT {
        return Err(VirError::InvalidPacketBlock);
    }
    let modes = &payload[..VIR_VPB3_WORD_COUNT];
    let mut cursor = VIR_VPB3_WORD_COUNT;
    for w in 0..VIR_VPB3_WORD_COUNT {
        let mode = modes[w];
        match mode {
            VPB3_MODE_OMITTED_CRC => {
                if w != 26 {
                    return Err(VirError::InvalidPacketBlock);
                }
            }
            VPB3_MODE_CONST_WORD => {
                cursor = cursor.checked_add(4).ok_or(VirError::InvalidPacketBlock)?;
            }
            0x01..=0x0F => {
                for b in 0..4 {
                    let add = if (mode & (1u8 << b)) != 0 { count } else { 1 };
                    cursor = cursor.checked_add(add).ok_or(VirError::InvalidPacketBlock)?;
                }
            }
            VPB3_MODE_PALETTE_U8 => {
                if cursor >= payload.len() {
                    return Err(VirError::InvalidPacketBlock);
                }
                let pal_len = payload[cursor] as usize + 1;
                cursor += 1;
                let pal_bytes = pal_len * 4;
                let idx_start = cursor.checked_add(pal_bytes).ok_or(VirError::InvalidPacketBlock)?;
                let idx_end = idx_start.checked_add(count).ok_or(VirError::InvalidPacketBlock)?;
                if idx_end > payload.len() {
                    return Err(VirError::InvalidPacketBlock);
                }
                if pal_len < 256 {
                    for &idx in &payload[idx_start..idx_end] {
                        if (idx as usize) >= pal_len {
                            return Err(VirError::InvalidPacketBlock);
                        }
                    }
                }
                cursor = idx_end;
            }
            VPB3_MODE_RUNSPAN_PAL_U16 | VPB3_MODE_RUNSPAN_PAL_U32 => {
                let is_u16 = mode == VPB3_MODE_RUNSPAN_PAL_U16;
                let idx_sz = if is_u16 { 2 } else { 4 };
                if cursor + 5 > payload.len() {
                    return Err(VirError::InvalidPacketBlock);
                }
                let pal_len = payload[cursor] as usize + 1;
                let run_count = read_u32_le(payload, cursor + 1)? as usize;
                cursor += 5;
                let pal_end = cursor.checked_add(pal_len * 4).ok_or(VirError::InvalidPacketBlock)?;
                let starts_bytes = run_count.checked_mul(idx_sz).ok_or(VirError::InvalidPacketBlock)?;
                let starts_end = pal_end.checked_add(starts_bytes).ok_or(VirError::InvalidPacketBlock)?;
                let vals_end = starts_end.checked_add(run_count).ok_or(VirError::InvalidPacketBlock)?;
                if vals_end > payload.len() {
                    return Err(VirError::InvalidPacketBlock);
                }
                validate_run_starts(&payload[pal_end..starts_end], run_count, is_u16, count)?;
                if pal_len < 256 {
                    for &idx in &payload[starts_end..vals_end] {
                        if (idx as usize) >= pal_len {
                            return Err(VirError::InvalidPacketBlock);
                        }
                    }
                }
                cursor = vals_end;
            }
            VPB3_MODE_BYTE_RUNSPAN_U16 | VPB3_MODE_BYTE_RUNSPAN_U32 => {
                let is_u16 = mode == VPB3_MODE_BYTE_RUNSPAN_U16;
                let idx_sz = if is_u16 { 2 } else { 4 };
                if cursor >= payload.len() {
                    return Err(VirError::InvalidPacketBlock);
                }
                let sub = payload[cursor];
                cursor += 1;
                for b in 0..4 {
                    let is_c = (sub & (1u8 << b)) != 0;
                    let is_r = (sub & (1u8 << (4 + b))) != 0;
                    if is_c && is_r {
                        return Err(VirError::InvalidPacketBlock);
                    }
                    if is_c {
                        cursor = cursor.checked_add(1).ok_or(VirError::InvalidPacketBlock)?;
                    } else if is_r {
                        let run_count = read_u32_le(payload, cursor)? as usize;
                        cursor += 4;
                        let starts_bytes = run_count.checked_mul(idx_sz).ok_or(VirError::InvalidPacketBlock)?;
                        let starts_end = cursor.checked_add(starts_bytes).ok_or(VirError::InvalidPacketBlock)?;
                        let vals_end = starts_end.checked_add(run_count).ok_or(VirError::InvalidPacketBlock)?;
                        if vals_end > payload.len() {
                            return Err(VirError::InvalidPacketBlock);
                        }
                        validate_run_starts(&payload[cursor..starts_end], run_count, is_u16, count)?;
                        cursor = vals_end;
                    } else {
                        cursor = cursor.checked_add(count).ok_or(VirError::InvalidPacketBlock)?;
                    }
                }
            }
            _ => return Err(VirError::InvalidPacketBlock),
        }
        if cursor > payload.len() {
            return Err(VirError::InvalidPacketBlock);
        }
    }
    if cursor != payload.len() {
        return Err(VirError::InvalidPacketBlock);
    }
    Ok(())
}

fn decode_vpb3_packet_at(
    payload: &[u8],
    count: usize,
    local_idx: usize,
) -> Result<[u8; VIR_PACKET_PAYLOAD_SIZE], VirError> {
    debug_assert!(local_idx < count);
    let modes = &payload[..VIR_VPB3_WORD_COUNT];
    let mut raw = [0u8; VIR_PACKET_PAYLOAD_SIZE];
    let mut cursor = VIR_VPB3_WORD_COUNT;
    let mut omitted_crc = false;

    for w in 0..VIR_VPB3_WORD_COUNT {
        let base_off = w * 4;
        let mode = modes[w];
        match mode {
            VPB3_MODE_OMITTED_CRC => {
                omitted_crc = true;
            }
            VPB3_MODE_CONST_WORD => {
                raw[base_off..base_off + 4].copy_from_slice(&payload[cursor..cursor + 4]);
                cursor += 4;
            }
            0x01..=0x0F => {
                for b in 0..4 {
                    if (mode & (1u8 << b)) != 0 {
                        raw[base_off + b] = payload[cursor + local_idx];
                        cursor += count;
                    } else {
                        raw[base_off + b] = payload[cursor];
                        cursor += 1;
                    }
                }
            }
            VPB3_MODE_PALETTE_U8 => {
                let pal_len = payload[cursor] as usize + 1;
                cursor += 1;
                let pal_start = cursor;
                cursor += pal_len * 4;
                let idx = payload[cursor + local_idx] as usize;
                let entry_off = pal_start + idx * 4;
                raw[base_off..base_off + 4].copy_from_slice(&payload[entry_off..entry_off + 4]);
                cursor += count;
            }
            VPB3_MODE_RUNSPAN_PAL_U16 | VPB3_MODE_RUNSPAN_PAL_U32 => {
                let is_u16 = mode == VPB3_MODE_RUNSPAN_PAL_U16;
                let idx_sz = if is_u16 { 2 } else { 4 };
                let pal_len = payload[cursor] as usize + 1;
                let run_count = read_u32_le(payload, cursor + 1)? as usize;
                cursor += 5;
                let pal_start = cursor;
                let starts_start = pal_start + pal_len * 4;
                let vals_start = starts_start + run_count * idx_sz;
                let r = find_run_index(&payload[starts_start..vals_start], run_count, is_u16, local_idx);
                let pal_idx = payload[vals_start + r] as usize;
                let entry_off = pal_start + pal_idx * 4;
                raw[base_off..base_off + 4].copy_from_slice(&payload[entry_off..entry_off + 4]);
                cursor = vals_start + run_count;
            }
            VPB3_MODE_BYTE_RUNSPAN_U16 | VPB3_MODE_BYTE_RUNSPAN_U32 => {
                let is_u16 = mode == VPB3_MODE_BYTE_RUNSPAN_U16;
                let idx_sz = if is_u16 { 2 } else { 4 };
                let sub = payload[cursor];
                cursor += 1;
                for b in 0..4 {
                    if (sub & (1u8 << b)) != 0 {
                        raw[base_off + b] = payload[cursor];
                        cursor += 1;
                    } else if (sub & (1u8 << (4 + b))) != 0 {
                        let run_count = read_u32_le(payload, cursor)? as usize;
                        cursor += 4;
                        let starts_end = cursor + run_count * idx_sz;
                        let r = find_run_index(&payload[cursor..starts_end], run_count, is_u16, local_idx);
                        raw[base_off + b] = payload[starts_end + r];
                        cursor = starts_end + run_count;
                    } else {
                        raw[base_off + b] = payload[cursor + local_idx];
                        cursor += count;
                    }
                }
            }
            _ => return Err(VirError::InvalidPacketBlock),
        }
    }

    if omitted_crc {
        let crc = crc32c(&raw[..104]);
        raw[104..108].copy_from_slice(&crc.to_le_bytes());
    }
    Ok(raw)
}

fn decode_vpb3_payload(
    payload: &[u8],
    count: usize,
    base_packet_idx: usize,
) -> Result<Vec<VectraIrQuinticSplinePacket>, VirError> {
    validate_vpb3_payload_layout(payload, count)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut raws = alloc::vec![[0u8; VIR_PACKET_PAYLOAD_SIZE]; count];
    let modes = &payload[..VIR_VPB3_WORD_COUNT];
    let mut cursor = VIR_VPB3_WORD_COUNT;
    let mut omitted_crc = false;

    for w in 0..VIR_VPB3_WORD_COUNT {
        let base_off = w * 4;
        let mode = modes[w];
        match mode {
            VPB3_MODE_OMITTED_CRC => {
                omitted_crc = true;
            }
            VPB3_MODE_CONST_WORD => {
                let bytes = &payload[cursor..cursor + 4];
                for raw in &mut raws {
                    raw[base_off..base_off + 4].copy_from_slice(bytes);
                }
                cursor += 4;
            }
            0x01..=0x0F => {
                for b in 0..4 {
                    if (mode & (1u8 << b)) != 0 {
                        let src = &payload[cursor..cursor + count];
                        for (raw, &v) in raws.iter_mut().zip(src) {
                            raw[base_off + b] = v;
                        }
                        cursor += count;
                    } else {
                        let v = payload[cursor];
                        for raw in &mut raws {
                            raw[base_off + b] = v;
                        }
                        cursor += 1;
                    }
                }
            }
            VPB3_MODE_PALETTE_U8 => {
                let pal_len = payload[cursor] as usize + 1;
                cursor += 1;
                let pal_start = cursor;
                cursor += pal_len * 4;
                let indices = &payload[cursor..cursor + count];
                for (raw, &idx) in raws.iter_mut().zip(indices) {
                    let e = pal_start + (idx as usize) * 4;
                    raw[base_off..base_off + 4].copy_from_slice(&payload[e..e + 4]);
                }
                cursor += count;
            }
            VPB3_MODE_RUNSPAN_PAL_U16 | VPB3_MODE_RUNSPAN_PAL_U32 => {
                let is_u16 = mode == VPB3_MODE_RUNSPAN_PAL_U16;
                let idx_sz = if is_u16 { 2 } else { 4 };
                let pal_len = payload[cursor] as usize + 1;
                let run_count = read_u32_le(payload, cursor + 1)? as usize;
                cursor += 5;
                let pal_start = cursor;
                let starts_start = pal_start + pal_len * 4;
                let vals_start = starts_start + run_count * idx_sz;
                let starts = &payload[starts_start..vals_start];
                for r in 0..run_count {
                    let s = if is_u16 {
                        u16::from_le_bytes([starts[r * 2], starts[r * 2 + 1]]) as usize
                    } else {
                        u32::from_le_bytes([
                            starts[r * 4],
                            starts[r * 4 + 1],
                            starts[r * 4 + 2],
                            starts[r * 4 + 3],
                        ]) as usize
                    };
                    let end = if r + 1 < run_count {
                        if is_u16 {
                            u16::from_le_bytes([starts[(r + 1) * 2], starts[(r + 1) * 2 + 1]])
                                as usize
                        } else {
                            u32::from_le_bytes([
                                starts[(r + 1) * 4],
                                starts[(r + 1) * 4 + 1],
                                starts[(r + 1) * 4 + 2],
                                starts[(r + 1) * 4 + 3],
                            ]) as usize
                        }
                    } else {
                        count
                    };
                    let e = pal_start + (payload[vals_start + r] as usize) * 4;
                    let bytes = &payload[e..e + 4];
                    for raw in &mut raws[s..end] {
                        raw[base_off..base_off + 4].copy_from_slice(bytes);
                    }
                }
                cursor = vals_start + run_count;
            }
            VPB3_MODE_BYTE_RUNSPAN_U16 | VPB3_MODE_BYTE_RUNSPAN_U32 => {
                let is_u16 = mode == VPB3_MODE_BYTE_RUNSPAN_U16;
                let idx_sz = if is_u16 { 2 } else { 4 };
                let sub = payload[cursor];
                cursor += 1;
                for b in 0..4 {
                    if (sub & (1u8 << b)) != 0 {
                        let v = payload[cursor];
                        for raw in &mut raws {
                            raw[base_off + b] = v;
                        }
                        cursor += 1;
                    } else if (sub & (1u8 << (4 + b))) != 0 {
                        let run_count = read_u32_le(payload, cursor)? as usize;
                        cursor += 4;
                        let starts_end = cursor + run_count * idx_sz;
                        let starts = &payload[cursor..starts_end];
                        for r in 0..run_count {
                            let s = if is_u16 {
                                u16::from_le_bytes([starts[r * 2], starts[r * 2 + 1]]) as usize
                            } else {
                                u32::from_le_bytes([
                                    starts[r * 4],
                                    starts[r * 4 + 1],
                                    starts[r * 4 + 2],
                                    starts[r * 4 + 3],
                                ]) as usize
                            };
                            let end = if r + 1 < run_count {
                                if is_u16 {
                                    u16::from_le_bytes([
                                        starts[(r + 1) * 2],
                                        starts[(r + 1) * 2 + 1],
                                    ]) as usize
                                } else {
                                    u32::from_le_bytes([
                                        starts[(r + 1) * 4],
                                        starts[(r + 1) * 4 + 1],
                                        starts[(r + 1) * 4 + 2],
                                        starts[(r + 1) * 4 + 3],
                                    ]) as usize
                                }
                            } else {
                                count
                            };
                            let v = payload[starts_end + r];
                            for raw in &mut raws[s..end] {
                                raw[base_off + b] = v;
                            }
                        }
                        cursor = starts_end + run_count;
                    } else {
                        let src = &payload[cursor..cursor + count];
                        for (raw, &v) in raws.iter_mut().zip(src) {
                            raw[base_off + b] = v;
                        }
                        cursor += count;
                    }
                }
            }
            _ => return Err(VirError::InvalidPacketBlock),
        }
    }

    let mut packets = Vec::with_capacity(count);
    for (k, raw) in raws.iter_mut().enumerate() {
        if omitted_crc {
            let crc = crc32c(&raw[..104]);
            raw[104..108].copy_from_slice(&crc.to_le_bytes());
        }
        let pkt = VirReader::decode_packet_payload(raw)?;
        if !pkt.verify() {
            return Err(VirError::PacketCorrupted(base_packet_idx + k));
        }
        packets.push(pkt);
    }
    Ok(packets)
}

/// Decodes and strictly verifies one complete **VPB3** block.
pub fn decode_vpb3_block(bytes: &[u8]) -> Result<Vec<VectraIrQuinticSplinePacket>, VirError> {
    if bytes.len() < VIR_PACKET_BLOCK_HEADER_SIZE {
        return Err(VirError::Truncated);
    }
    if bytes[0..4] != VIR_PACKET_BLOCK_MAGIC_V3 {
        return Err(VirError::InvalidPacketBlock);
    }
    let count = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let encoded_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let stored_crc = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    let payload = &bytes[VIR_PACKET_BLOCK_HEADER_SIZE..];
    if payload.len() != encoded_len {
        return Err(VirError::InvalidPacketBlock);
    }
    if crc32c(payload) != stored_crc {
        return Err(VirError::InvalidPacketBlockCrc);
    }
    decode_vpb3_payload(payload, count, 0)
}

pub fn decode_packet_block(bytes: &[u8]) -> Result<Vec<VectraIrQuinticSplinePacket>, VirError> {
    if bytes.len() < VIR_PACKET_BLOCK_HEADER_SIZE {
        return Err(VirError::Truncated);
    }
    if bytes[0..4] != VIR_PACKET_BLOCK_MAGIC {
        return Err(VirError::InvalidPacketBlock);
    }
    let count = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let encoded_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let expected_len = count
        .checked_mul(VIR_PACKET_PAYLOAD_SIZE)
        .ok_or(VirError::InvalidPacketBlock)?;
    if encoded_len != expected_len {
        return Err(VirError::InvalidPacketBlock);
    }
    let expected_size = VIR_PACKET_BLOCK_HEADER_SIZE
        .checked_add(expected_len)
        .ok_or(VirError::Truncated)?;
    if bytes.len() != expected_size {
        return Err(if bytes.len() < expected_size {
            VirError::Truncated
        } else {
            VirError::InvalidPacketBlock
        });
    }
    let payload = &bytes[VIR_PACKET_BLOCK_HEADER_SIZE..];
    let stored_crc = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    if crc32c(payload) != stored_crc {
        return Err(VirError::InvalidPacketBlockCrc);
    }

    decode_vpb1_payload(payload, count, 0)
}


/// Fixed byte size of the VHK1 sub-header inside a non-empty VHK1 block payload.
const VIR_VHK1_SUBHEADER_SIZE: usize = 48;
/// Fixed byte size of each VHK1 packet record (byte-aligned, zero bit-unpacking loops).
const VIR_VHK1_RECORD_SIZE: usize = 27;
/// Fixed byte size of each C0-break table entry (`pkt_idx: u32, x0: u16, y0: u16`).
const VIR_VHK1_BREAK_SIZE: usize = 8;

#[inline(always)]
fn abs_f32(x: f32) -> f32 {
    if x < 0.0 { -x } else { x }
}

#[inline(always)]
fn quantize_u16(val: f32, origin: f32, inv_scale: f32) -> u16 {
    if inv_scale == 0.0 {
        return 0;
    }
    let q = (val - origin) * inv_scale;
    if q <= 0.0 {
        0
    } else if q >= 65535.0 {
        65535
    } else {
        (q + 0.5) as u16
    }
}

#[inline(always)]
fn quantize_i16(val: f32, inv_scale: f32) -> i16 {
    if inv_scale == 0.0 {
        return 0;
    }
    let q = val * inv_scale;
    if q <= -32767.0 {
        -32767
    } else if q >= 32767.0 {
        32767
    } else if q >= 0.0 {
        (q + 0.5) as i16
    } else {
        (q - 0.5) as i16
    }
}

#[inline(always)]
fn quintic_to_hermite(c: &[f32; 6]) -> (f32, f32, f32, f32, f32, f32) {
    let p0 = c[0];
    let v0 = c[1];
    let a0 = 2.0 * c[2];
    let p1 = c[0] + c[1] + c[2] + c[3] + c[4] + c[5];
    let v1 = c[1] + 2.0 * c[2] + 3.0 * c[3] + 4.0 * c[4] + 5.0 * c[5];
    let a1 = 2.0 * c[2] + 6.0 * c[3] + 12.0 * c[4] + 20.0 * c[5];
    (p0, p1, v0, v1, a0, a1)
}

#[inline(always)]
fn hermite_to_quintic(p0: f32, p1: f32, v0: f32, v1: f32, a0: f32, a1: f32) -> [f32; 6] {
    let d = p1 - p0;
    let c0 = p0;
    let c1 = v0;
    let c2 = 0.5 * a0;
    let c3 = 10.0 * d - 6.0 * v0 - 4.0 * v1 - 1.5 * a0 + 0.5 * a1;
    let c4 = -15.0 * d + 8.0 * v0 + 7.0 * v1 + 1.5 * a0 - a1;
    let c5 = 6.0 * d - 3.0 * v0 - 3.0 * v1 - 0.5 * a0 + 0.5 * a1;
    [c0, c1, c2, c3, c4, c5]
}

#[inline(always)]
fn vhk1_area_hash(a0_bits: u32, a1_bits: u32) -> usize {
    (a0_bits.wrapping_mul(0x9E37_79B1) ^ a1_bits.wrapping_mul(0x85EB_CA77)) as usize & 511
}

/// Encodes one layer as a compact `VHK1` quantized C0-chained Hermite-knot block,
/// automatically falling back to lossless `VPB1` if any packet violates `VHK1`
/// preconditions (non-flat Z, >4 Z values, >256 area pairs, non-constant temp/fan,
/// duration > 65535, role >= 16, flags >= 512, or non-finite floats).
///
/// Writes directly into `out` (reusing its allocation, zero secondary heap allocs).
pub fn encode_vhk1_or_vpb1_block_into(
    packets: &[VectraIrQuinticSplinePacket],
    out: &mut Vec<u8>,
) -> Result<(), ()> {
    let count = packets.len();
    let count_u32 = u32::try_from(count).map_err(|_| ())?;
    if count == 0 {
        out.clear();
        out.reserve(VIR_PACKET_BLOCK_HEADER_SIZE);
        out.extend_from_slice(&VIR_PACKET_BLOCK_MAGIC_VHK1);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc32c(&[]).to_le_bytes());
        return Ok(());
    }

    // Pass 1: validate VHK1 preconditions, gather layer extents, Z palette (<=4),
    // and area palette (<=256) in a single stack-only pass.
    let hotend_temp_c = packets[0].target_hotend_temp_c;
    if !hotend_temp_c.is_finite() {
        return encode_packet_block_into(packets, out);
    }
    let hotend_bits = hotend_temp_c.to_bits();
    let part_fan_pwm = packets[0].part_fan_pwm;

    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut max_v = 0.0f32;
    let mut max_a = 0.0f32;
    let mut e_min = f32::INFINITY;
    let mut e_max = f32::NEG_INFINITY;

    let mut z_bits_tbl = [0u32; 4];
    let mut z_count = 0usize;

    let mut area_keys = [(0u32, 0u32); 256];
    let mut area_count = 0usize;
    let mut area_hash = [u16::MAX; 512];

    for pkt in packets {
        if pkt.duration_ticks > u16::MAX as u32
            || pkt.reserved_pad >= 16
            || pkt.feedforward_flags.0 >= 512
            || pkt.part_fan_pwm != part_fan_pwm
            || pkt.target_hotend_temp_c.to_bits() != hotend_bits
            || pkt.poly_z[1] != 0.0
            || pkt.poly_z[2] != 0.0
            || pkt.poly_z[3] != 0.0
            || pkt.poly_z[4] != 0.0
            || pkt.poly_z[5] != 0.0
            || pkt.area_poly[2] != 0.0
            || pkt.area_poly[3] != 0.0
            || !pkt.poly_z[0].is_finite()
            || !pkt.area_poly[0].is_finite()
            || !pkt.area_poly[1].is_finite()
            || !pkt.target_extruder_mm.is_finite()
        {
            return encode_packet_block_into(packets, out);
        }

        let (x0, x1, vx0, vx1, ax0, ax1) = quintic_to_hermite(&pkt.poly_x);
        let (y0, y1, vy0, vy1, ay0, ay1) = quintic_to_hermite(&pkt.poly_y);
        if !x0.is_finite()
            || !x1.is_finite()
            || !vx0.is_finite()
            || !vx1.is_finite()
            || !ax0.is_finite()
            || !ax1.is_finite()
            || !y0.is_finite()
            || !y1.is_finite()
            || !vy0.is_finite()
            || !vy1.is_finite()
            || !ay0.is_finite()
            || !ay1.is_finite()
        {
            return encode_packet_block_into(packets, out);
        }

        if x0 < min_x { min_x = x0; }
        if x0 > max_x { max_x = x0; }
        if x1 < min_x { min_x = x1; }
        if x1 > max_x { max_x = x1; }
        if y0 < min_y { min_y = y0; }
        if y0 > max_y { max_y = y0; }
        if y1 < min_y { min_y = y1; }
        if y1 > max_y { max_y = y1; }

        let v_hi = abs_f32(vx0)
            .max(abs_f32(vy0))
            .max(abs_f32(vx1))
            .max(abs_f32(vy1));
        if v_hi > max_v { max_v = v_hi; }
        let a_hi = abs_f32(ax0)
            .max(abs_f32(ay0))
            .max(abs_f32(ax1))
            .max(abs_f32(ay1));
        if a_hi > max_a { max_a = a_hi; }

        let e = pkt.target_extruder_mm;
        if e < e_min { e_min = e; }
        if e > e_max { e_max = e; }

        let zb = pkt.poly_z[0].to_bits();
        let mut z_found = false;
        for &existing in &z_bits_tbl[..z_count] {
            if existing == zb {
                z_found = true;
                break;
            }
        }
        if !z_found {
            if z_count >= 4 {
                return encode_packet_block_into(packets, out);
            }
            z_bits_tbl[z_count] = zb;
            z_count += 1;
        }

        let key = (pkt.area_poly[0].to_bits(), pkt.area_poly[1].to_bits());
        let mut slot = vhk1_area_hash(key.0, key.1);
        loop {
            let entry = area_hash[slot];
            if entry == u16::MAX {
                if area_count >= 256 {
                    return encode_packet_block_into(packets, out);
                }
                area_keys[area_count] = key;
                area_hash[slot] = area_count as u16;
                area_count += 1;
                break;
            }
            if area_keys[entry as usize] == key {
                break;
            }
            slot = (slot + 1) & 511;
        }
    }

    let span_x = max_x - min_x;
    let span_y = max_y - min_y;
    let span_e = e_max - e_min;
    if !span_x.is_finite() || !span_y.is_finite() || !span_e.is_finite() {
        return encode_packet_block_into(packets, out);
    }

    let sx = if span_x > 0.0 { span_x / 65535.0 } else { 0.0 };
    let sy = if span_y > 0.0 { span_y / 65535.0 } else { 0.0 };
    let v_scale = if max_v > 0.0 { max_v / 32767.0 } else { 0.0 };
    let a_scale = if max_a > 0.0 { max_a / 32767.0 } else { 0.0 };
    let e_scale = if span_e > 0.0 { span_e / 65535.0 } else { 0.0 };

    let inv_sx = if sx > 0.0 { 1.0 / sx } else { 0.0 };
    let inv_sy = if sy > 0.0 { 1.0 / sy } else { 0.0 };
    let inv_v = if v_scale > 0.0 { 1.0 / v_scale } else { 0.0 };
    let inv_a = if a_scale > 0.0 { 1.0 / a_scale } else { 0.0 };
    let inv_e = if e_scale > 0.0 { 1.0 / e_scale } else { 0.0 };

    let tables_len = z_count * 4 + area_count * 8;
    let records_len = match count.checked_mul(VIR_VHK1_RECORD_SIZE) {
        Some(n) => n,
        None => return encode_packet_block_into(packets, out),
    };
    let breaks_offset = match VIR_VHK1_SUBHEADER_SIZE
        .checked_add(tables_len)
        .and_then(|n| n.checked_add(records_len))
    {
        Some(n) if n <= u32::MAX as usize => n,
        _ => return encode_packet_block_into(packets, out),
    };

    out.clear();
    // Reserve records + ~10% breaks up front to avoid reallocs inside the loop.
    let est_breaks = (count / 10 + 16) * VIR_VHK1_BREAK_SIZE;
    out.reserve(VIR_PACKET_BLOCK_HEADER_SIZE + breaks_offset + est_breaks);

    // 16-byte block header placeholder
    out.extend_from_slice(&VIR_PACKET_BLOCK_MAGIC_VHK1);
    out.extend_from_slice(&count_u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // encoded_len patched below
    out.extend_from_slice(&0u32.to_le_bytes()); // crc32c patched below

    let payload_start = out.len();
    // 48-byte VHK1 sub-header
    out.extend_from_slice(&min_x.to_le_bytes());
    out.extend_from_slice(&sx.to_le_bytes());
    out.extend_from_slice(&min_y.to_le_bytes());
    out.extend_from_slice(&sy.to_le_bytes());
    out.extend_from_slice(&v_scale.to_le_bytes());
    out.extend_from_slice(&a_scale.to_le_bytes());
    out.extend_from_slice(&e_min.to_le_bytes());
    out.extend_from_slice(&e_scale.to_le_bytes());
    out.extend_from_slice(&hotend_temp_c.to_le_bytes());
    out.push(part_fan_pwm);
    out.push(z_count as u8);
    out.push((area_count - 1) as u8);
    out.push(0u8); // reserved
    out.extend_from_slice(&0u32.to_le_bytes()); // break_count patched below
    out.extend_from_slice(&(breaks_offset as u32).to_le_bytes());
    debug_assert_eq!(out.len() - payload_start, VIR_VHK1_SUBHEADER_SIZE);

    for &zb in &z_bits_tbl[..z_count] {
        out.extend_from_slice(&zb.to_le_bytes());
    }
    for &(a0b, a1b) in &area_keys[..area_count] {
        out.extend_from_slice(&a0b.to_le_bytes());
        out.extend_from_slice(&a1b.to_le_bytes());
    }

    let records_start = out.len();
    out.resize(records_start + records_len, 0);
    debug_assert_eq!(out.len() - payload_start, breaks_offset);

    // Pass 2: quantize and write 27-byte records in-place; append 8-byte C0 breaks.
    let mut break_count = 0u32;
    let mut prev_x1_q = 0u16;
    let mut prev_y1_q = 0u16;

    for (i, pkt) in packets.iter().enumerate() {
        let (x0, x1, vx0, vx1, ax0, ax1) = quintic_to_hermite(&pkt.poly_x);
        let (y0, y1, vy0, vy1, ay0, ay1) = quintic_to_hermite(&pkt.poly_y);

        let x0_q = quantize_u16(x0, min_x, inv_sx);
        let y0_q = quantize_u16(y0, min_y, inv_sy);
        let x1_q = quantize_u16(x1, min_x, inv_sx);
        let y1_q = quantize_u16(y1, min_y, inv_sy);

        let is_break = i == 0 || x0_q != prev_x1_q || y0_q != prev_y1_q;
        if is_break {
            out.extend_from_slice(&(i as u32).to_le_bytes());
            out.extend_from_slice(&x0_q.to_le_bytes());
            out.extend_from_slice(&y0_q.to_le_bytes());
            break_count += 1;
        }
        prev_x1_q = x1_q;
        prev_y1_q = y1_q;

        let zb = pkt.poly_z[0].to_bits();
        let mut z_idx = 0u16;
        for (idx, &existing) in z_bits_tbl[..z_count].iter().enumerate() {
            if existing == zb {
                z_idx = idx as u16;
                break;
            }
        }

        let key = (pkt.area_poly[0].to_bits(), pkt.area_poly[1].to_bits());
        let mut slot = vhk1_area_hash(key.0, key.1);
        let area_idx = loop {
            let entry = area_hash[slot];
            if area_keys[entry as usize] == key {
                break entry as u8;
            }
            slot = (slot + 1) & 511;
        };

        let meta: u16 = (pkt.reserved_pad as u16 & 0x0F)
            | ((pkt.feedforward_flags.0 & 0x01FF) << 4)
            | ((z_idx & 0x03) << 13)
            | ((is_break as u16) << 15);

        let rec_off = records_start + i * VIR_VHK1_RECORD_SIZE;
        let rec = &mut out[rec_off..rec_off + VIR_VHK1_RECORD_SIZE];
        rec[0..2].copy_from_slice(&x1_q.to_le_bytes());
        rec[2..4].copy_from_slice(&y1_q.to_le_bytes());
        rec[4..6].copy_from_slice(&quantize_i16(vx0, inv_v).to_le_bytes());
        rec[6..8].copy_from_slice(&quantize_i16(vy0, inv_v).to_le_bytes());
        rec[8..10].copy_from_slice(&quantize_i16(vx1, inv_v).to_le_bytes());
        rec[10..12].copy_from_slice(&quantize_i16(vy1, inv_v).to_le_bytes());
        rec[12..14].copy_from_slice(&quantize_i16(ax0, inv_a).to_le_bytes());
        rec[14..16].copy_from_slice(&quantize_i16(ay0, inv_a).to_le_bytes());
        rec[16..18].copy_from_slice(&quantize_i16(ax1, inv_a).to_le_bytes());
        rec[18..20].copy_from_slice(&quantize_i16(ay1, inv_a).to_le_bytes());
        rec[20..22].copy_from_slice(&(pkt.duration_ticks as u16).to_le_bytes());
        rec[22..24].copy_from_slice(&quantize_u16(pkt.target_extruder_mm, e_min, inv_e).to_le_bytes());
        rec[24] = area_idx;
        rec[25..27].copy_from_slice(&meta.to_le_bytes());
    }

    let payload_len = out.len() - payload_start;
    let Ok(payload_len_u32) = u32::try_from(payload_len) else {
        return encode_packet_block_into(packets, out);
    };

    // Patch break_count in sub-header, then encoded_len + CRC32C in block header.
    out[payload_start + 40..payload_start + 44].copy_from_slice(&break_count.to_le_bytes());
    out[8..12].copy_from_slice(&payload_len_u32.to_le_bytes());
    let crc = crc32c(&out[payload_start..]);
    out[12..16].copy_from_slice(&crc.to_le_bytes());
    Ok(())
}

#[derive(Clone, Copy)]
struct Vhk1Header {
    ox: f32,
    sx: f32,
    oy: f32,
    sy: f32,
    v_scale: f32,
    a_scale: f32,
    e0: f32,
    e_scale: f32,
    hotend_temp_c: f32,
    part_fan_pwm: u8,
    z_count: usize,
    area_count: usize,
    break_count: usize,
    z_offset: usize,
    area_offset: usize,
    records_offset: usize,
    breaks_offset: usize,
}

fn parse_and_validate_vhk1_header(payload: &[u8], count: usize) -> Result<Vhk1Header, VirError> {
    if payload.len() < VIR_VHK1_SUBHEADER_SIZE {
        return Err(VirError::InvalidPacketBlock);
    }
    let ox = f32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
    let sx = f32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
    let oy = f32::from_le_bytes([payload[8], payload[9], payload[10], payload[11]]);
    let sy = f32::from_le_bytes([payload[12], payload[13], payload[14], payload[15]]);
    let v_scale = f32::from_le_bytes([payload[16], payload[17], payload[18], payload[19]]);
    let a_scale = f32::from_le_bytes([payload[20], payload[21], payload[22], payload[23]]);
    let e0 = f32::from_le_bytes([payload[24], payload[25], payload[26], payload[27]]);
    let e_scale = f32::from_le_bytes([payload[28], payload[29], payload[30], payload[31]]);
    let hotend_temp_c = f32::from_le_bytes([payload[32], payload[33], payload[34], payload[35]]);
    let part_fan_pwm = payload[36];
    let z_count = payload[37] as usize;
    let area_count = payload[38] as usize + 1;
    let reserved = payload[39];
    let break_count = u32::from_le_bytes([payload[40], payload[41], payload[42], payload[43]]) as usize;
    let breaks_offset = u32::from_le_bytes([payload[44], payload[45], payload[46], payload[47]]) as usize;

    if z_count == 0 || z_count > 4 || reserved != 0 || break_count == 0 || break_count > count {
        return Err(VirError::InvalidPacketBlock);
    }
    let z_offset = VIR_VHK1_SUBHEADER_SIZE;
    let area_offset = z_offset + z_count * 4;
    let records_offset = area_offset + area_count * 8;
    let expected_breaks_offset = count
        .checked_mul(VIR_VHK1_RECORD_SIZE)
        .and_then(|n| records_offset.checked_add(n))
        .ok_or(VirError::InvalidPacketBlock)?;
    if breaks_offset != expected_breaks_offset {
        return Err(VirError::InvalidPacketBlock);
    }
    let expected_len = break_count
        .checked_mul(VIR_VHK1_BREAK_SIZE)
        .and_then(|n| breaks_offset.checked_add(n))
        .ok_or(VirError::InvalidPacketBlock)?;
    if payload.len() != expected_len {
        return Err(VirError::InvalidPacketBlock);
    }
    Ok(Vhk1Header {
        ox,
        sx,
        oy,
        sy,
        v_scale,
        a_scale,
        e0,
        e_scale,
        hotend_temp_c,
        part_fan_pwm,
        z_count,
        area_count,
        break_count,
        z_offset,
        area_offset,
        records_offset,
        breaks_offset,
    })
}

fn validate_vhk1_payload_layout(payload: &[u8], count: usize) -> Result<(), VirError> {
    if count == 0 {
        return if payload.is_empty() {
            Ok(())
        } else {
            Err(VirError::InvalidPacketBlock)
        };
    }
    let hdr = parse_and_validate_vhk1_header(payload, count)?;
    // Verify breaks table is sorted by pkt_idx, starts at 0, and stays < count.
    let mut prev_idx = 0u32;
    for b in 0..hdr.break_count {
        let off = hdr.breaks_offset + b * VIR_VHK1_BREAK_SIZE;
        let idx = u32::from_le_bytes([
            payload[off],
            payload[off + 1],
            payload[off + 2],
            payload[off + 3],
        ]);
        if idx as usize >= count {
            return Err(VirError::InvalidPacketBlock);
        }
        if b == 0 {
            if idx != 0 {
                return Err(VirError::InvalidPacketBlock);
            }
        } else if idx <= prev_idx {
            return Err(VirError::InvalidPacketBlock);
        }
        prev_idx = idx;
    }
    Ok(())
}

#[inline(always)]
fn decode_vhk1_record(
    payload: &[u8],
    hdr: &Vhk1Header,
    rec_off: usize,
    x0_q: u16,
    y0_q: u16,
) -> Result<VectraIrQuinticSplinePacket, VirError> {
    let rec = &payload[rec_off..rec_off + VIR_VHK1_RECORD_SIZE];
    let x1_q = u16::from_le_bytes([rec[0], rec[1]]);
    let y1_q = u16::from_le_bytes([rec[2], rec[3]]);
    let vx0_q = i16::from_le_bytes([rec[4], rec[5]]);
    let vy0_q = i16::from_le_bytes([rec[6], rec[7]]);
    let vx1_q = i16::from_le_bytes([rec[8], rec[9]]);
    let vy1_q = i16::from_le_bytes([rec[10], rec[11]]);
    let ax0_q = i16::from_le_bytes([rec[12], rec[13]]);
    let ay0_q = i16::from_le_bytes([rec[14], rec[15]]);
    let ax1_q = i16::from_le_bytes([rec[16], rec[17]]);
    let ay1_q = i16::from_le_bytes([rec[18], rec[19]]);
    let dur = u16::from_le_bytes([rec[20], rec[21]]) as u32;
    let ext_q = u16::from_le_bytes([rec[22], rec[23]]);
    let area_idx = rec[24] as usize;
    let meta = u16::from_le_bytes([rec[25], rec[26]]);

    let role = (meta & 0x0F) as u8;
    let flags = (meta >> 4) & 0x01FF;
    let z_idx = ((meta >> 13) & 0x03) as usize;
    if z_idx >= hdr.z_count || area_idx >= hdr.area_count {
        return Err(VirError::InvalidPacketBlock);
    }

    let z_off = hdr.z_offset + z_idx * 4;
    let z0 = f32::from_le_bytes([
        payload[z_off],
        payload[z_off + 1],
        payload[z_off + 2],
        payload[z_off + 3],
    ]);
    let a_off = hdr.area_offset + area_idx * 8;
    let a0 = f32::from_le_bytes([
        payload[a_off],
        payload[a_off + 1],
        payload[a_off + 2],
        payload[a_off + 3],
    ]);
    let a1 = f32::from_le_bytes([
        payload[a_off + 4],
        payload[a_off + 5],
        payload[a_off + 6],
        payload[a_off + 7],
    ]);

    let x0 = hdr.ox + (x0_q as f32) * hdr.sx;
    let x1 = hdr.ox + (x1_q as f32) * hdr.sx;
    let y0 = hdr.oy + (y0_q as f32) * hdr.sy;
    let y1 = hdr.oy + (y1_q as f32) * hdr.sy;
    let vx0 = (vx0_q as f32) * hdr.v_scale;
    let vy0 = (vy0_q as f32) * hdr.v_scale;
    let vx1 = (vx1_q as f32) * hdr.v_scale;
    let vy1 = (vy1_q as f32) * hdr.v_scale;
    let ax0 = (ax0_q as f32) * hdr.a_scale;
    let ay0 = (ay0_q as f32) * hdr.a_scale;
    let ax1 = (ax1_q as f32) * hdr.a_scale;
    let ay1 = (ay1_q as f32) * hdr.a_scale;

    let mut pkt = VectraIrQuinticSplinePacket {
        poly_x: hermite_to_quintic(x0, x1, vx0, vx1, ax0, ax1),
        poly_y: hermite_to_quintic(y0, y1, vy0, vy1, ay0, ay1),
        poly_z: [z0, 0.0, 0.0, 0.0, 0.0, 0.0],
        area_poly: [a0, a1, 0.0, 0.0],
        duration_ticks: dur,
        target_extruder_mm: hdr.e0 + (ext_q as f32) * hdr.e_scale,
        target_hotend_temp_c: hdr.hotend_temp_c,
        part_fan_pwm: hdr.part_fan_pwm,
        reserved_pad: role,
        feedforward_flags: FeedforwardEventFlags(flags),
        crc32c: 0,
    };
    pkt.seal();
    Ok(pkt)
}

fn decode_vhk1_packet_at(
    payload: &[u8],
    count: usize,
    local_idx: usize,
) -> Result<VectraIrQuinticSplinePacket, VirError> {
    let hdr = parse_and_validate_vhk1_header(payload, count)?;
    let rec_off = hdr.records_offset + local_idx * VIR_VHK1_RECORD_SIZE;
    let meta = u16::from_le_bytes([payload[rec_off + 25], payload[rec_off + 26]]);
    let is_break = (meta & 0x8000) != 0;
    let (x0_q, y0_q) = if is_break {
        // Binary search breaks table for local_idx.
        let target = local_idx as u32;
        let mut lo = 0usize;
        let mut hi = hdr.break_count;
        let mut found = None;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let off = hdr.breaks_offset + mid * VIR_VHK1_BREAK_SIZE;
            let idx = u32::from_le_bytes([
                payload[off],
                payload[off + 1],
                payload[off + 2],
                payload[off + 3],
            ]);
            if idx == target {
                found = Some((
                    u16::from_le_bytes([payload[off + 4], payload[off + 5]]),
                    u16::from_le_bytes([payload[off + 6], payload[off + 7]]),
                ));
                break;
            } else if idx < target {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        found.ok_or(VirError::InvalidPacketBlock)?
    } else {
        if local_idx == 0 {
            return Err(VirError::InvalidPacketBlock);
        }
        let prev_off = hdr.records_offset + (local_idx - 1) * VIR_VHK1_RECORD_SIZE;
        (
            u16::from_le_bytes([payload[prev_off], payload[prev_off + 1]]),
            u16::from_le_bytes([payload[prev_off + 2], payload[prev_off + 3]]),
        )
    };
    decode_vhk1_record(payload, &hdr, rec_off, x0_q, y0_q)
}

fn decode_vhk1_payload(
    payload: &[u8],
    count: usize,
) -> Result<Vec<VectraIrQuinticSplinePacket>, VirError> {
    validate_vhk1_payload_layout(payload, count)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let hdr = parse_and_validate_vhk1_header(payload, count)?;
    let mut packets = Vec::with_capacity(count);
    let mut break_cursor = 0usize;
    let mut prev_x1_q = 0u16;
    let mut prev_y1_q = 0u16;

    for i in 0..count {
        let rec_off = hdr.records_offset + i * VIR_VHK1_RECORD_SIZE;
        let meta = u16::from_le_bytes([payload[rec_off + 25], payload[rec_off + 26]]);
        let is_break = (meta & 0x8000) != 0;
        let (x0_q, y0_q) = if is_break {
            if break_cursor >= hdr.break_count {
                return Err(VirError::InvalidPacketBlock);
            }
            let off = hdr.breaks_offset + break_cursor * VIR_VHK1_BREAK_SIZE;
            let b_idx = u32::from_le_bytes([
                payload[off],
                payload[off + 1],
                payload[off + 2],
                payload[off + 3],
            ]);
            if b_idx as usize != i {
                return Err(VirError::InvalidPacketBlock);
            }
            break_cursor += 1;
            (
                u16::from_le_bytes([payload[off + 4], payload[off + 5]]),
                u16::from_le_bytes([payload[off + 6], payload[off + 7]]),
            )
        } else {
            if i == 0 {
                return Err(VirError::InvalidPacketBlock);
            }
            (prev_x1_q, prev_y1_q)
        };
        let pkt = decode_vhk1_record(payload, &hdr, rec_off, x0_q, y0_q)?;
        prev_x1_q = u16::from_le_bytes([payload[rec_off], payload[rec_off + 1]]);
        prev_y1_q = u16::from_le_bytes([payload[rec_off + 2], payload[rec_off + 3]]);
        packets.push(pkt);
    }
    if break_cursor != hdr.break_count {
        return Err(VirError::InvalidPacketBlock);
    }
    Ok(packets)
}

/// Decodes and strictly verifies one complete `VHK1` block.
pub fn decode_vhk1_block(bytes: &[u8]) -> Result<Vec<VectraIrQuinticSplinePacket>, VirError> {
    if bytes.len() < VIR_PACKET_BLOCK_HEADER_SIZE {
        return Err(VirError::Truncated);
    }
    if bytes[0..4] != VIR_PACKET_BLOCK_MAGIC_VHK1 {
        return Err(VirError::InvalidPacketBlock);
    }
    let count = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let encoded_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let expected_size = VIR_PACKET_BLOCK_HEADER_SIZE
        .checked_add(encoded_len)
        .ok_or(VirError::Truncated)?;
    if bytes.len() != expected_size {
        return Err(if bytes.len() < expected_size {
            VirError::Truncated
        } else {
            VirError::InvalidPacketBlock
        });
    }
    let payload = &bytes[VIR_PACKET_BLOCK_HEADER_SIZE..];
    let stored_crc = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    if crc32c(payload) != stored_crc {
        return Err(VirError::InvalidPacketBlockCrc);
    }
    decode_vhk1_payload(payload, count)
}

#[derive(Debug, PartialEq)]
struct VirPacketBlock {
    first_packet_idx: u32,
    packet_count: u32,
    payload_offset: usize,
    encoded_len: usize,
    block_codec: u8,
}

/// Prefix-tolerant view of a `.vir` container that is still downloading.
///
/// Validates magic, version, codec, header CRC and the offset table up
/// front, then indexes whichever packet blocks are FULLY present — no
/// footer check (the tail hasn't arrived). Stream loaders parse the
/// leading run of complete layers as bytes land and run
/// [`VirReader::open`] on the finished buffer for the container CRC.
/// Empty layers consume no block bytes and are always available.
#[derive(Debug)]
pub struct VirPrefix<'a> {
    data: &'a [u8],
    layer_count: u32,
    entries: Vec<VirLayerEntry>,
    block_ranges: Vec<(usize, usize)>,
    avail: u32,
}

/// Open the longest fully-present prefix of a (possibly partial)
/// `.vir` buffer. `Truncated` until the header + full offset table have
/// arrived; later pushes only extend the available leading run.
pub fn open_prefix(bytes: &[u8]) -> Result<VirPrefix<'_>, VirError> {
    if bytes.len() < VIR_HEADER_SIZE {
        return Err(VirError::Truncated);
    }
    if bytes[0..4] != VIR_MAGIC {
        return Err(VirError::InvalidMagic);
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != VIR_VERSION {
        return Err(VirError::UnsupportedVersion(version));
    }
    let packet_codec = u16::from_le_bytes([bytes[6], bytes[7]]);
    if packet_codec != VIR_PACKET_CODEC_BYTE_PLANES
        && packet_codec != VIR_PACKET_CODEC_CONST_PLANES
        && packet_codec != VIR_PACKET_CODEC_VPB3
        && packet_codec != VIR_PACKET_CODEC_VHK1
    {
        return Err(VirError::UnsupportedPacketCodec(packet_codec));
    }
    let layer_count = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let stored_header_crc = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    if crc32c(&bytes[0..16]) != stored_header_crc {
        return Err(VirError::InvalidHeaderCrc);
    }
    // Absurd layer counts must not wrap the table math on wasm32.
    let table_end = VIR_HEADER_SIZE as u64 + (layer_count as u64 * VIR_LAYER_ENTRY_SIZE as u64);
    if table_end > usize::MAX as u64 || bytes.len() < table_end as usize {
        return Err(VirError::Truncated);
    }
    let mut entries = Vec::with_capacity(layer_count as usize);
    let mut off = VIR_HEADER_SIZE;
    for _ in 0..layer_count {
        entries.push(VirReader::parse_layer_entry(&bytes[off..off + VIR_LAYER_ENTRY_SIZE]));
        off += VIR_LAYER_ENTRY_SIZE;
    }
    // Walk the leading run of fully-present blocks (same contiguity +
    // geometry invariants as `VirReader::open`, minus the footer).
    let mut block_ranges = Vec::with_capacity(layer_count as usize);
    let mut avail = 0u32;
    let mut cursor = off;
    let mut next_packet = 0u64;
    for entry in &entries {
        let layer_end = (entry.first_packet_idx as u64) + (entry.packet_count as u64);
        if entry.first_packet_idx as u64 != next_packet {
            break; // table lies ahead of the bytes: stop, don't error
        }
        next_packet = layer_end;
        if entry.packet_count == 0 {
            block_ranges.push((0, 0));
            avail += 1;
            continue;
        }
        let Some(header_end) = cursor.checked_add(VIR_PACKET_BLOCK_HEADER_SIZE) else {
            break;
        };
        if bytes.len() < header_end {
            break;
        }
        let header = &bytes[cursor..header_end];
        let block_codec = match packet_codec {
            VIR_PACKET_CODEC_BYTE_PLANES => {
                if header[0..4] != VIR_PACKET_BLOCK_MAGIC {
                    return Err(VirError::InvalidPacketBlock);
                }
                1u8
            }
            VIR_PACKET_CODEC_CONST_PLANES => {
                if header[0..4] != VIR_PACKET_BLOCK_MAGIC_V2 {
                    return Err(VirError::InvalidPacketBlock);
                }
                2u8
            }
            VIR_PACKET_CODEC_VPB3 => {
                if header[0..4] != VIR_PACKET_BLOCK_MAGIC_V3 {
                    return Err(VirError::InvalidPacketBlock);
                }
                3u8
            }
            VIR_PACKET_CODEC_VHK1 => {
                if header[0..4] == VIR_PACKET_BLOCK_MAGIC_VHK1 {
                    4u8
                } else if header[0..4] == VIR_PACKET_BLOCK_MAGIC {
                    1u8
                } else {
                    return Err(VirError::InvalidPacketBlock);
                }
            }
            _ => return Err(VirError::UnsupportedPacketCodec(packet_codec)),
        };
        let block_count = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let encoded_len = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
        if block_count != entry.packet_count {
            return Err(VirError::InvalidPacketBlock);
        }
        if block_codec == 1 {
            let expected_len = (block_count as u64) * (VIR_PACKET_PAYLOAD_SIZE as u64);
            if encoded_len as u64 != expected_len {
                return Err(VirError::InvalidPacketBlock);
            }
        } else if block_codec == 2 && (encoded_len as usize) < VIR_VPB2_MASK_BYTES {
            return Err(VirError::InvalidPacketBlock);
        } else if block_codec == 3 && (encoded_len as usize) < VIR_VPB3_WORD_COUNT {
            return Err(VirError::InvalidPacketBlock);
        } else if block_codec == 4 && (encoded_len as usize) < VIR_VHK1_SUBHEADER_SIZE {
            return Err(VirError::InvalidPacketBlock);
        }
        let Some(block_end) = header_end.checked_add(encoded_len as usize) else {
            return Err(VirError::Truncated);
        };
        if bytes.len() < block_end {
            break;
        }
        if block_codec == 2 {
            validate_vpb2_payload_layout(&bytes[header_end..block_end], block_count as usize)?;
        } else if block_codec == 3 {
            validate_vpb3_payload_layout(&bytes[header_end..block_end], block_count as usize)?;
        } else if block_codec == 4 {
            validate_vhk1_payload_layout(&bytes[header_end..block_end], block_count as usize)?;
        }
        block_ranges.push((cursor, block_end));
        cursor = block_end;
        avail += 1;
    }
    Ok(VirPrefix {
        data: bytes,
        layer_count,
        entries,
        block_ranges,
        avail,
    })
}

impl<'a> VirPrefix<'a> {
    /// Total layers once the download finishes (known after the table).
    pub fn layer_count(&self) -> u32 {
        self.layer_count
    }

    /// Leading run of fully-present layers (parseable right now).
    pub fn available_layers(&self) -> u32 {
        self.avail
    }

    /// Offset-table entry for `layer` (`None` when out of range).
    pub fn layer_entry(&self, layer: u32) -> Option<&VirLayerEntry> {
        self.entries.get(layer as usize)
    }

    /// Exact block bytes for an available layer, ready for
    /// [`decode_packet_block`] (per-block CRC + per-packet verify inside).
    /// `None` for empty layers (no block), unavailable layers, or gaps.
    pub fn block_bytes(&self, layer: u32) -> Option<&'a [u8]> {
        if layer >= self.avail {
            return None;
        }
        let &(start, end) = self.block_ranges.get(layer as usize)?;
        if start == end {
            return None;
        }
        self.data.get(start..end)
    }

    /// Decoded packets for an available layer (`Ok(vec![])` for empty
    /// layers). Errors mirror `decode_packet_block` (bad CRC/corruption).
    pub fn packets_for(&self, layer: u32) -> Result<Vec<VectraIrQuinticSplinePacket>, VirError> {
        if layer >= self.avail {
            return Err(VirError::Truncated);
        }
        match self.block_bytes(layer) {
            Some(b) => {
                if b.len() >= 4 && b[0..4] == VIR_PACKET_BLOCK_MAGIC_VHK1 {
                    decode_vhk1_block(b)
                } else if b.len() >= 4 && b[0..4] == VIR_PACKET_BLOCK_MAGIC_V3 {
                    decode_vpb3_block(b)
                } else if b.len() >= 4 && b[0..4] == VIR_PACKET_BLOCK_MAGIC_V2 {
                    decode_vpb2_block(b)
                } else {
                    decode_packet_block(b)
                }
            }
            None => {
                // Empty layer: no block, but the entry must exist.
                if self.entries.get(layer as usize).is_some() {
                    Ok(Vec::new())
                } else {
                    Err(VirError::InvalidLayerIndex)
                }
            }
        }
    }
}

/// Zero-copy reader and validator for VPB1 indexed `.vir` binary containers.
#[derive(Debug, PartialEq)]
pub struct VirReader<'a> {
    data: &'a [u8],
    layer_count: u32,
    packet_count: u32,
    layers: Vec<VirLayerEntry>,
    packet_blocks: Vec<VirPacketBlock>,
    layer_to_block: Vec<u32>,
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
            return Err(VirError::UnsupportedVersion(version));
        }
        let packet_codec = u16::from_le_bytes([bytes[6], bytes[7]]);
        if packet_codec != VIR_PACKET_CODEC_BYTE_PLANES
            && packet_codec != VIR_PACKET_CODEC_CONST_PLANES
            && packet_codec != VIR_PACKET_CODEC_VPB3
            && packet_codec != VIR_PACKET_CODEC_VHK1
        {
            return Err(VirError::UnsupportedPacketCodec(packet_codec));
        }

        let layer_count = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let packet_count = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        let stored_header_crc = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);

        let computed_header_crc = crc32c(&bytes[0..16]);
        if stored_header_crc != computed_header_crc {
            return Err(VirError::InvalidHeaderCrc);
        }

        // Reject absurd layer counts before any multiplication can wrap on
        // wasm32. VPB1 blocks carry their own checked packet lengths below.
        let expected_size = VIR_HEADER_SIZE as u64
            + (layer_count as u64 * VIR_LAYER_ENTRY_SIZE as u64)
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

        let mut packet_blocks = Vec::with_capacity(layer_count as usize);
        let mut layer_to_block = Vec::with_capacity(layer_count as usize);
        let mut cursor = table_offset;
        let mut next_packet = 0u64;
        for entry in &layers {
            let layer_end = (entry.first_packet_idx as u64) + (entry.packet_count as u64);
            if entry.first_packet_idx as u64 != next_packet || layer_end > packet_count as u64 {
                return Err(VirError::InvalidLayerIndex);
            }
            next_packet = layer_end;
            if entry.packet_count == 0 {
                layer_to_block.push(u32::MAX);
                continue;
            }
            let header_end = cursor
                .checked_add(VIR_PACKET_BLOCK_HEADER_SIZE)
                .ok_or(VirError::Truncated)?;
            if header_end > footer_offset {
                return Err(VirError::Truncated);
            }
            let header = &bytes[cursor..header_end];
            let block_codec = match packet_codec {
                VIR_PACKET_CODEC_BYTE_PLANES => {
                    if header[0..4] != VIR_PACKET_BLOCK_MAGIC {
                        return Err(VirError::InvalidPacketBlock);
                    }
                    1u8
                }
                VIR_PACKET_CODEC_CONST_PLANES => {
                    if header[0..4] != VIR_PACKET_BLOCK_MAGIC_V2 {
                        return Err(VirError::InvalidPacketBlock);
                    }
                    2u8
                }
                VIR_PACKET_CODEC_VPB3 => {
                    if header[0..4] != VIR_PACKET_BLOCK_MAGIC_V3 {
                        return Err(VirError::InvalidPacketBlock);
                    }
                    3u8
                }
                VIR_PACKET_CODEC_VHK1 => {
                    if header[0..4] == VIR_PACKET_BLOCK_MAGIC_VHK1 {
                        4u8
                    } else if header[0..4] == VIR_PACKET_BLOCK_MAGIC {
                        1u8
                    } else {
                        return Err(VirError::InvalidPacketBlock);
                    }
                }
                _ => return Err(VirError::UnsupportedPacketCodec(packet_codec)),
            };
            let block_count = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
            let encoded_len = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
            if block_count != entry.packet_count {
                return Err(VirError::InvalidPacketBlock);
            }
            if block_codec == 1 {
                let expected_len = (block_count as u64) * (VIR_PACKET_PAYLOAD_SIZE as u64);
                if encoded_len as u64 != expected_len || expected_len > usize::MAX as u64 {
                    return Err(VirError::InvalidPacketBlock);
                }
            } else if block_codec == 2 {
                if (encoded_len as usize) < VIR_VPB2_MASK_BYTES {
                    return Err(VirError::InvalidPacketBlock);
                }
            } else if block_codec == 3 {
                if (encoded_len as usize) < VIR_VPB3_WORD_COUNT {
                    return Err(VirError::InvalidPacketBlock);
                }
            } else if block_codec == 4 && (encoded_len as usize) < VIR_VHK1_SUBHEADER_SIZE {
                return Err(VirError::InvalidPacketBlock);
            }
            let payload_end = header_end
                .checked_add(encoded_len as usize)
                .ok_or(VirError::Truncated)?;
            if payload_end > footer_offset {
                return Err(VirError::Truncated);
            }
            let payload = &bytes[header_end..payload_end];
            let stored_crc =
                u32::from_le_bytes([header[12], header[13], header[14], header[15]]);
            if crc32c(payload) != stored_crc {
                return Err(VirError::InvalidPacketBlockCrc);
            }
            if block_codec == 2 {
                validate_vpb2_payload_layout(payload, block_count as usize)?;
            } else if block_codec == 3 {
                validate_vpb3_payload_layout(payload, block_count as usize)?;
            } else if block_codec == 4 {
                validate_vhk1_payload_layout(payload, block_count as usize)?;
            }
            layer_to_block.push(packet_blocks.len() as u32);
            packet_blocks.push(VirPacketBlock {
                first_packet_idx: entry.first_packet_idx,
                packet_count: block_count,
                payload_offset: header_end,
                encoded_len: encoded_len as usize,
                block_codec,
            });
            cursor = payload_end;
        }
        if next_packet != packet_count as u64 || cursor != footer_offset {
            return Err(VirError::InvalidPacketBlock);
        }

        Ok(Self {
            data: bytes,
            layer_count,
            packet_count,
            layers,
            packet_blocks,
            layer_to_block,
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

        let block_index = self
            .packet_blocks
            .binary_search_by(|block| {
                let start = block.first_packet_idx as usize;
                let end = start + block.packet_count as usize;
                if idx < start {
                    core::cmp::Ordering::Greater
                } else if idx >= end {
                    core::cmp::Ordering::Less
                } else {
                    core::cmp::Ordering::Equal
                }
            })
            .map_err(|_| VirError::PacketIndexOutOfBounds)?;
        let block = &self.packet_blocks[block_index];
        let local_idx = idx - block.first_packet_idx as usize;
        let count = block.packet_count as usize;
        if block.block_codec == 4 {
            let payload = &self.data[block.payload_offset..block.payload_offset + block.encoded_len];
            return decode_vhk1_packet_at(payload, count, local_idx);
        }
        let raw = if block.block_codec == 3 {
            let payload = &self.data[block.payload_offset..block.payload_offset + block.encoded_len];
            decode_vpb3_packet_at(payload, count, local_idx)?
        } else if block.block_codec == 2 {
            let payload = &self.data[block.payload_offset..block.payload_offset + block.encoded_len];
            decode_vpb2_packet_at(payload, count, local_idx)?
        } else {
            let mut raw = [0u8; VIR_PACKET_PAYLOAD_SIZE];
            for (byte_index, out) in raw.iter_mut().enumerate() {
                *out = self.data[block.payload_offset + byte_index * count + local_idx];
            }
            raw
        };
        let pkt = Self::decode_packet_payload(&raw)?;

        if !pkt.verify() {
            return Err(VirError::PacketCorrupted(idx));
        }
        Ok(pkt)
    }

    /// Returns all `VectraIrQuinticSplinePacket`s associated with `layer`.
    pub fn packets_from(&self, layer: u32) -> Result<Vec<VectraIrQuinticSplinePacket>, VirError> {
        let entry = self.layer_entry(layer).ok_or(VirError::InvalidLayerIndex)?;
        let block_idx = *self
            .layer_to_block
            .get(layer as usize)
            .ok_or(VirError::InvalidLayerIndex)?;
        if block_idx == u32::MAX {
            return Ok(Vec::new());
        }
        let block = &self.packet_blocks[block_idx as usize];
        let count = block.packet_count as usize;
        let payload_end = block.payload_offset + block.encoded_len;
        let payload = &self.data[block.payload_offset..payload_end];
        if block.block_codec == 4 {
            decode_vhk1_payload(payload, count)
        } else if block.block_codec == 3 {
            decode_vpb3_payload(payload, count, entry.first_packet_idx as usize)
        } else if block.block_codec == 2 {
            decode_vpb2_payload(payload, count, entry.first_packet_idx as usize)
        } else {
            decode_vpb1_payload(payload, count, entry.first_packet_idx as usize)
        }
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

        let mut cur = PayloadCursor::new(&buf[..VIR_PACKET_PAYLOAD_SIZE]);
        let mut poly_x = [0.0f32; 6];
        for v in &mut poly_x {
            *v = cur.read_f32();
        }
        let mut poly_y = [0.0f32; 6];
        for v in &mut poly_y {
            *v = cur.read_f32();
        }
        let mut poly_z = [0.0f32; 6];
        for v in &mut poly_z {
            *v = cur.read_f32();
        }
        let mut area_poly = [0.0f32; 4];
        for v in &mut area_poly {
            *v = cur.read_f32();
        }

        let duration_ticks = cur.read_u32();
        let target_extruder_mm = cur.read_f32();
        let target_hotend_temp_c = cur.read_f32();
        let part_fan_pwm = cur.read_u8();
        let reserved_pad = cur.read_u8();
        let feedforward_raw = cur.read_u16();
        let crc32c_val = cur.read_u32();

        assert_eq!(cur.offset, VIR_PACKET_PAYLOAD_SIZE);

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

struct PayloadCursor<'a> {
    buf: &'a [u8],
    offset: usize,
}

impl<'a> PayloadCursor<'a> {
    #[inline(always)]
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, offset: 0 }
    }

    #[inline(always)]
    fn read_u8(&mut self) -> u8 {
        let v = self.buf[self.offset];
        self.offset += 1;
        v
    }

    #[inline(always)]
    fn read_u16(&mut self) -> u16 {
        let i = self.offset;
        self.offset += 2;
        u16::from_le_bytes([self.buf[i], self.buf[i + 1]])
    }

    #[inline(always)]
    fn read_4(&mut self) -> [u8; 4] {
        let i = self.offset;
        self.offset += 4;
        [
            self.buf[i],
            self.buf[i + 1],
            self.buf[i + 2],
            self.buf[i + 3],
        ]
    }

    #[inline(always)]
    fn read_u32(&mut self) -> u32 {
        u32::from_le_bytes(self.read_4())
    }

    #[inline(always)]
    fn read_f32(&mut self) -> f32 {
        f32::from_le_bytes(self.read_4())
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
        if header.version != VIR_VERSION {
            return Err(VirError::UnsupportedVersion(header.version));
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
    #[test]
    fn vpb2_roundtrip_and_const_plane_savings() {
        let empty = encode_vpb2_block(&[]);
        assert_eq!(empty.len(), VIR_PACKET_BLOCK_HEADER_SIZE);
        assert!(decode_vpb2_block(&empty).unwrap().is_empty());

        let p0 = sample_packet(1);
        let p1 = sample_packet(2);
        let p2 = sample_packet(3);
        let vpb1 = encode_packet_block(&[p0, p1, p2]);
        let vpb2 = encode_vpb2_block(&[p0, p1, p2]);
        assert!(
            vpb2.len() < vpb1.len(),
            "VPB2 ({} B) should shrink constant planes vs VPB1 ({} B)",
            vpb2.len(),
            vpb1.len()
        );
        let decoded = decode_vpb2_block(&vpb2).expect("valid VPB2 block");
        let expected = [p0, p1, p2];
        assert_eq!(decoded.len(), expected.len());
        for (a, b) in decoded.iter().zip(expected.iter()) {
            assert_eq!(encode_packet_payload(a), encode_packet_payload(b));
        }
    }

    #[test]
    fn vpb2_rejects_corrupt_header_mask_length_and_crc() {
        let p0 = sample_packet(42);
        let block = encode_vpb2_block(&[p0]);
        assert_eq!(decode_vpb2_block(&block[..15]), Err(VirError::Truncated));

        let mut bad_magic = block.clone();
        bad_magic[3] = b'9';
        assert_eq!(
            decode_vpb2_block(&bad_magic),
            Err(VirError::InvalidPacketBlock)
        );

        let mut bad_crc = block.clone();
        bad_crc[VIR_PACKET_BLOCK_HEADER_SIZE] ^= 0x01;
        assert_eq!(
            decode_vpb2_block(&bad_crc),
            Err(VirError::InvalidPacketBlockCrc)
        );

        let mut bad_pad_bits = block.clone();
        bad_pad_bits[VIR_PACKET_BLOCK_HEADER_SIZE + VIR_VPB2_MASK_BYTES - 1] |= 0x80;
        let new_crc = crc32c(&bad_pad_bits[VIR_PACKET_BLOCK_HEADER_SIZE..]);
        bad_pad_bits[12..16].copy_from_slice(&new_crc.to_le_bytes());
        assert_eq!(
            decode_vpb2_block(&bad_pad_bits),
            Err(VirError::InvalidPacketBlock)
        );
    }
    use vectra_core::math::crc32c;

    fn header_bytes(layer_count: u32, packet_count: u32) -> [u8; VIR_HEADER_SIZE] {
        let mut b = [0u8; VIR_HEADER_SIZE];
        b[0..4].copy_from_slice(&VIR_MAGIC);
        b[4..6].copy_from_slice(&VIR_VERSION.to_le_bytes());
        b[6..8].copy_from_slice(&VIR_PACKET_CODEC_BYTE_PLANES.to_le_bytes());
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

    fn sample_packet(seed: u8) -> VectraIrQuinticSplinePacket {
        let mut pkt = VectraIrQuinticSplinePacket {
            poly_x: [0.0; 6],
            poly_y: [0.0; 6],
            poly_z: [0.0; 6],
            area_poly: [0.084, 0.001, 0.0, 0.0],
            duration_ticks: 40 + seed as u32,
            target_extruder_mm: seed as f32 * 0.25,
            target_hotend_temp_c: 215.0,
            part_fan_pwm: seed,
            reserved_pad: 1 + seed % 12,
            feedforward_flags: FeedforwardEventFlags(seed as u16),
            crc32c: 0,
        };
        for axis in [&mut pkt.poly_x, &mut pkt.poly_y, &mut pkt.poly_z] {
            for (i, coefficient) in axis.iter_mut().enumerate() {
                *coefficient = (seed as f32 + 1.0) * (i as f32 + 0.25);
            }
        }
        // A non-canonical NaN payload pins bit-exact rather than numerical-only
        // roundtripping; equality is checked through the encoded bytes below.
        pkt.poly_x[5] = f32::from_bits(0x7fc1_2345 + seed as u32);
        pkt.seal();
        pkt
    }

    #[test]
    fn packet_block_dimensions_are_checked_before_allocation() {
        assert_eq!(packet_block_dimensions(0), Some((0, 0)));
        assert_eq!(packet_block_dimensions(2), Some((2, 216)));
        let max_packets = u32::MAX / VIR_PACKET_PAYLOAD_SIZE as u32;
        assert_eq!(
            packet_block_dimensions(max_packets as usize),
            Some((max_packets, max_packets * VIR_PACKET_PAYLOAD_SIZE as u32))
        );
        assert_eq!(packet_block_dimensions(max_packets as usize + 1), None);
        if usize::BITS > 32 {
            assert_eq!(packet_block_dimensions(u32::MAX as usize + 1), None);
        }
    }

    #[test]
    fn packet_block_roundtrip_is_bit_exact_and_empty() {
        let packets = [sample_packet(1), sample_packet(2), sample_packet(3)];
        let block = encode_packet_block(&packets);
        let decoded = decode_packet_block(&block).expect("valid packet block");
        assert_eq!(decoded.len(), packets.len());
        for (actual, expected) in decoded.iter().zip(&packets) {
            assert_eq!(
                encode_packet_payload(actual),
                encode_packet_payload(expected)
            );
        }
        for pkt in &packets {
            let whole = encode_packet_payload(pkt);
            for (byte_index, expected) in whole.iter().enumerate() {
                assert_eq!(encode_packet_payload_byte(pkt, byte_index), *expected);
            }
        }
        assert!(decode_packet_block(&encode_packet_block(&[]))
            .expect("empty block")
            .is_empty());
    }

    #[test]
    fn packet_block_rejects_truncation_trailing_and_corruption() {
        let block = encode_packet_block(&[sample_packet(1), sample_packet(2)]);
        assert_eq!(
            decode_packet_block(&block[..block.len() - 1]),
            Err(VirError::Truncated)
        );
        let mut trailing = block.clone();
        trailing.push(0);
        assert_eq!(
            decode_packet_block(&trailing),
            Err(VirError::InvalidPacketBlock)
        );
        let mut magic = block.clone();
        magic[0] = b'X';
        assert_eq!(
            decode_packet_block(&magic),
            Err(VirError::InvalidPacketBlock)
        );
        let mut legacy_rle = block.clone();
        legacy_rle[..4].copy_from_slice(b"VPR1");
        assert_eq!(
            decode_packet_block(&legacy_rle),
            Err(VirError::InvalidPacketBlock)
        );
        let mut count = block.clone();
        count[4..8].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(
            decode_packet_block(&count),
            Err(VirError::InvalidPacketBlock)
        );
        let mut length = block.clone();
        length[8..12].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            decode_packet_block(&length),
            Err(VirError::InvalidPacketBlock)
        );
        let mut crc = block.clone();
        crc[VIR_PACKET_BLOCK_HEADER_SIZE] ^= 0x80;
        assert_eq!(
            decode_packet_block(&crc),
            Err(VirError::InvalidPacketBlockCrc)
        );
    }

    #[test]
    fn vpb1_container_random_access_and_empty_layers() {
        let packets = [sample_packet(1), sample_packet(2), sample_packet(3)];
        let mut writer = VirWriter::new();
        writer.push_layer(200_000, 10_000, &packets[..2]);
        writer.push_layer(400_000, 10_000, &[]);
        writer.push_layer(600_000, 20_000, &packets[2..]);
        let compact = writer.finish();
        assert_eq!(
            u16::from_le_bytes([compact[6], compact[7]]),
            VIR_PACKET_CODEC_VPB3
        );
        let vpb1_len = VIR_HEADER_SIZE + 3 * VIR_LAYER_ENTRY_SIZE
            + packets.len() * VIR_PACKET_PAYLOAD_SIZE + 2 * VIR_PACKET_BLOCK_HEADER_SIZE
            + VIR_FOOTER_SIZE;
        assert!(compact.len() <= vpb1_len + 2 * VIR_VPB2_MASK_BYTES);

        let reader = VirReader::open(&compact).expect("VPB1 container");
        assert!(reader.verify());
        assert_eq!(reader.packets_from(1), Ok(Vec::new()));
        for (idx, expected) in packets.iter().enumerate() {
            let actual = reader.packet_at(idx).expect("VPB1 random-access packet");
            assert_eq!(encode_packet_payload(&actual), encode_packet_payload(expected));
        }

        let block_offset = VIR_HEADER_SIZE + 3 * VIR_LAYER_ENTRY_SIZE;
        let mut wrong_magic = compact.clone();
        wrong_magic[block_offset + 2] = b'R'; // VPR1 is not a supported alias.
        let reseal = |mut bytes: Vec<u8>| {
            bytes.truncate(bytes.len() - VIR_FOOTER_SIZE);
            footer(&mut bytes);
            bytes
        };
        assert_eq!(
            VirReader::open(&reseal(wrong_magic)),
            Err(VirError::InvalidPacketBlock)
        );
        let mut bad_crc = compact;
        bad_crc[block_offset + VIR_PACKET_BLOCK_HEADER_SIZE] ^= 1;
        assert_eq!(
            VirReader::open(&reseal(bad_crc)),
            Err(VirError::InvalidPacketBlockCrc)
        );
    }

    #[test]
    fn vpb1_container_rejects_malformed_blocks() {
        let packets = [sample_packet(1), sample_packet(2)];
        let mut writer = VirWriter::new();
        writer.push_layer(200_000, 10_000, &packets);
        let compact = writer.finish();
        let block_offset = VIR_HEADER_SIZE + VIR_LAYER_ENTRY_SIZE;
        let reseal = |mut bytes: Vec<u8>| {
            bytes.truncate(bytes.len() - VIR_FOOTER_SIZE);
            footer(&mut bytes);
            bytes
        };

        let mut magic = compact.clone();
        magic[block_offset] = b'X';
        assert_eq!(
            VirReader::open(&reseal(magic)),
            Err(VirError::InvalidPacketBlock)
        );

        let mut count = compact.clone();
        count[block_offset + 4..block_offset + 8].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(
            VirReader::open(&reseal(count)),
            Err(VirError::InvalidPacketBlock)
        );

        let mut length = compact.clone();
        length[block_offset + 8..block_offset + 12].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            VirReader::open(&reseal(length)),
            Err(VirError::InvalidPacketBlock)
        );

        let mut crc = compact.clone();
        crc[block_offset + VIR_PACKET_BLOCK_HEADER_SIZE] ^= 0x80;
        assert_eq!(
            VirReader::open(&reseal(crc)),
            Err(VirError::InvalidPacketBlockCrc)
        );

        let mut truncated = compact.clone();
        truncated.remove(truncated.len() - VIR_FOOTER_SIZE - 1);
        assert_eq!(
            VirReader::open(&reseal(truncated)),
            Err(VirError::Truncated)
        );

        let mut trailing = compact;
        let payload_end = trailing.len() - VIR_FOOTER_SIZE;
        trailing.insert(payload_end, 0);
        assert_eq!(
            VirReader::open(&reseal(trailing)),
            Err(VirError::InvalidPacketBlock)
        );
    }

    #[test]
    fn open_rejects_unsupported_indexed_version() {
        let mut bytes = encode_header(0, 0).to_vec();
        bytes[4..6].copy_from_slice(&(VIR_VERSION + 1).to_le_bytes());
        let crc = crc32c(&bytes[..16]);
        bytes[16..20].copy_from_slice(&crc.to_le_bytes());
        footer(&mut bytes);
        assert_eq!(
            VirReader::open(&bytes),
            Err(VirError::UnsupportedVersion(VIR_VERSION + 1))
        );
    }

    #[test]
    fn open_and_prefix_roundtrip_vpb2_container() {
        let p0 = sample_packet(10);
        let p1 = sample_packet(11);
        let p2 = sample_packet(12);
        let block0 = encode_vpb2_block(&[p0, p1]);
        let block1 = encode_vpb2_block(&[p2]);

        let mut bytes = encode_header(2, 3).to_vec();
        bytes[6..8].copy_from_slice(&VIR_PACKET_CODEC_CONST_PLANES.to_le_bytes());
        let hcrc = crc32c(&bytes[..16]);
        bytes[16..20].copy_from_slice(&hcrc.to_le_bytes());

        let mut e0 = [0u8; VIR_LAYER_ENTRY_SIZE];
        e0[0..4].copy_from_slice(&0u32.to_le_bytes());
        e0[4..8].copy_from_slice(&0u32.to_le_bytes());
        e0[8..12].copy_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&e0);

        let mut e1 = [0u8; VIR_LAYER_ENTRY_SIZE];
        e1[0..4].copy_from_slice(&1u32.to_le_bytes());
        e1[4..8].copy_from_slice(&2u32.to_le_bytes());
        e1[8..12].copy_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&e1);

        bytes.extend_from_slice(&block0);
        bytes.extend_from_slice(&block1);
        footer(&mut bytes);

        let reader = VirReader::open(&bytes).expect("VPB2 container opens");
        assert_eq!(reader.layer_count(), 2);
        assert_eq!(reader.packet_count(), 3);
        assert!(reader.verify());

        let expected = [p0, p1, p2];
        for (i, exp) in expected.iter().enumerate() {
            let got = reader.packet_at(i).expect("packet_at VPB2");
            assert_eq!(encode_packet_payload(&got), encode_packet_payload(exp));
        }

        let l0 = reader.packets_from(0).expect("layer 0 VPB2");
        assert_eq!(l0.len(), 2);
        assert_eq!(encode_packet_payload(&l0[0]), encode_packet_payload(&p0));
        assert_eq!(encode_packet_payload(&l0[1]), encode_packet_payload(&p1));

        let l1 = reader.packets_from(1).expect("layer 1 VPB2");
        assert_eq!(l1.len(), 1);
        assert_eq!(encode_packet_payload(&l1[0]), encode_packet_payload(&p2));

        // Partial prefix with only layer 0 present.
        let prefix_len = VIR_HEADER_SIZE + 2 * VIR_LAYER_ENTRY_SIZE + block0.len() + 3;
        let prefix = open_prefix(&bytes[..prefix_len]).expect("VPB2 prefix opens");
        assert_eq!(prefix.layer_count(), 2);
        assert_eq!(prefix.available_layers(), 1);
        let p_l0 = prefix.packets_for(0).expect("prefix layer 0 VPB2");
        assert_eq!(p_l0.len(), 2);
        assert_eq!(encode_packet_payload(&p_l0[1]), encode_packet_payload(&p1));
    }

    #[test]
    fn open_rejects_every_unsupported_packet_codec() {
        for codec in [0, 5, 99, u16::MAX] {
            let mut bytes = encode_header(0, 0).to_vec();
            bytes[6..8].copy_from_slice(&codec.to_le_bytes());
            let crc = crc32c(&bytes[..16]);
            bytes[16..20].copy_from_slice(&crc.to_le_bytes());
            footer(&mut bytes);
            assert_eq!(
                VirReader::open(&bytes),
                Err(VirError::UnsupportedPacketCodec(codec))
            );
        }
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
    fn open_rejects_layer_range_outside_packet_area() {
        let mut b = header_bytes(1, 0).to_vec();
        let mut entry = [0u8; VIR_LAYER_ENTRY_SIZE];
        entry[0..4].copy_from_slice(&0u32.to_le_bytes()); // layer_index
        entry[4..8].copy_from_slice(&0u32.to_le_bytes()); // first_packet_idx
        entry[8..12].copy_from_slice(&1u32.to_le_bytes()); // packet_count
        b.extend_from_slice(&entry);
        footer(&mut b);
        assert_eq!(VirReader::open(&b), Err(VirError::InvalidLayerIndex));
    }

    #[test]
    fn open_rejects_non_contiguous_first_packet_idx() {
        let mut b = header_bytes(1, 1).to_vec();
        let mut entry = [0u8; VIR_LAYER_ENTRY_SIZE];
        entry[0..4].copy_from_slice(&0u32.to_le_bytes());
        entry[4..8].copy_from_slice(&1u32.to_le_bytes());
        entry[8..12].copy_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&entry);
        footer(&mut b);
        assert_eq!(VirReader::open(&b), Err(VirError::InvalidLayerIndex));
    }

    #[test]
    fn vir_prefix_block_bytes_and_packets_for_empty_nonempty_and_truncated() {
        let p0 = sample_packet(1);
        let p1 = sample_packet(2);
        let p2 = sample_packet(3);
        let p3 = sample_packet(4);
        let p4 = sample_packet(5);
        let p5 = sample_packet(6);

        let mut writer = VirWriter::new();
        writer.push_layer(200_000, 10_000, &[p0, p1]);
        writer.push_layer(400_000, 10_000, &[]);
        writer.push_layer(600_000, 20_000, &[p2, p3, p4]);
        writer.push_layer(800_000, 20_000, &[]);
        writer.push_layer(1_000_000, 30_000, &[p5]);
        let full = writer.finish();

        // Truncated header / offset table
        assert_eq!(open_prefix(&full[..VIR_HEADER_SIZE - 1]).unwrap_err(), VirError::Truncated);
        let table_end = VIR_HEADER_SIZE + 5 * VIR_LAYER_ENTRY_SIZE;
        assert_eq!(open_prefix(&full[..table_end - 1]).unwrap_err(), VirError::Truncated);

        // Full prefix (with or without footer) makes all 5 layers available
        let p_full = open_prefix(&full[..full.len() - VIR_FOOTER_SIZE]).expect("prefix without footer");
        assert_eq!(p_full.layer_count(), 5);
        assert_eq!(p_full.available_layers(), 5);
        assert!(p_full.block_bytes(0).is_some());
        assert!(p_full.block_bytes(1).is_none());
        assert!(p_full.block_bytes(2).is_some());
        assert!(p_full.block_bytes(3).is_none());
        assert!(p_full.block_bytes(4).is_some());
        assert!(p_full.block_bytes(5).is_none());

        let d0 = p_full.packets_for(0).expect("layer 0");
        assert_eq!(d0.len(), 2);
        assert_eq!(encode_packet_payload(&d0[0]), encode_packet_payload(&p0));
        assert_eq!(encode_packet_payload(&d0[1]), encode_packet_payload(&p1));
        assert_eq!(p_full.packets_for(1), Ok(Vec::new()));
        let d2 = p_full.packets_for(2).expect("layer 2");
        assert_eq!(d2.len(), 3);
        assert_eq!(encode_packet_payload(&d2[2]), encode_packet_payload(&p4));
        assert_eq!(p_full.packets_for(3), Ok(Vec::new()));
        let d4 = p_full.packets_for(4).expect("layer 4");
        assert_eq!(d4.len(), 1);
        assert_eq!(encode_packet_payload(&d4[0]), encode_packet_payload(&p5));
        assert_eq!(p_full.packets_for(5), Err(VirError::Truncated));

        // Truncated mid-way through layer 2's VPB2 block: layers 0 and 1 (empty) remain available
        let l0_encoded_len = u32::from_le_bytes(full[table_end + 8..table_end + 12].try_into().unwrap()) as usize;
        let l0_block_len = VIR_PACKET_BLOCK_HEADER_SIZE + l0_encoded_len;
        let mid_l2 = table_end + l0_block_len + VIR_PACKET_BLOCK_HEADER_SIZE + 10;
        let p_mid = open_prefix(&full[..mid_l2]).expect("partial prefix");
        assert_eq!(p_mid.available_layers(), 2);
        assert!(p_mid.block_bytes(0).is_some());
        assert!(p_mid.block_bytes(1).is_none());
        assert!(p_mid.block_bytes(2).is_none());
        assert_eq!(p_mid.packets_for(0).unwrap().len(), 2);
        assert_eq!(p_mid.packets_for(1), Ok(Vec::new()));
        assert_eq!(p_mid.packets_for(2), Err(VirError::Truncated));
        assert!(p_mid.layer_entry(2).is_some());
        assert!(p_mid.layer_entry(4).is_some());
        assert!(p_mid.layer_entry(5).is_none());
    }

    #[test]
    fn vir_prefix_corrupted_block_crc_and_packet_crc() {
        let p0 = sample_packet(10);
        let p1 = sample_packet(11);
        let mut writer = VirWriter::new();
        writer.push_layer(200_000, 10_000, &[p0, p1]);
        let full = writer.finish_vpb2();
        let block_off = VIR_HEADER_SIZE + VIR_LAYER_ENTRY_SIZE;

        // Corrupt VPB1 payload without updating block CRC
        let mut bad_block_crc = full.clone();
        bad_block_crc[block_off + VIR_PACKET_BLOCK_HEADER_SIZE + VIR_VPB2_MASK_BYTES] ^= 0x01;
        let prefix = open_prefix(&bad_block_crc).expect("open_prefix only validates headers");
        assert_eq!(prefix.packets_for(0), Err(VirError::InvalidPacketBlockCrc));

        // Corrupt packet 1 payload byte (first varying plane, local_idx=1) and recompute block CRC
        let mut bad_pkt_crc = full.clone();
        let payload_start = block_off + VIR_PACKET_BLOCK_HEADER_SIZE;
        let encoded_len = u32::from_le_bytes(bad_pkt_crc[block_off + 8..block_off + 12].try_into().unwrap()) as usize;
        let payload_end = payload_start + encoded_len;
        let mask = &bad_pkt_crc[payload_start..payload_start + VIR_VPB2_MASK_BYTES];
        let mut cursor = payload_start + VIR_VPB2_MASK_BYTES;
        for plane in 0..VIR_PACKET_PAYLOAD_SIZE {
            if (mask[plane >> 3] & (1u8 << (plane & 7))) == 0 {
                bad_pkt_crc[cursor + 1] ^= 0x40;
                break;
            }
            cursor += 1;
        }
        let new_crc = crc32c(&bad_pkt_crc[payload_start..payload_end]);
        bad_pkt_crc[block_off + 12..block_off + 16].copy_from_slice(&new_crc.to_le_bytes());
        let prefix_pkt = open_prefix(&bad_pkt_crc).expect("prefix opens");
        assert_eq!(prefix_pkt.packets_for(0), Err(VirError::PacketCorrupted(1)));

        // Corrupt VPB1 magic -> open_prefix fails immediately
        let mut bad_magic = full;
        bad_magic[block_off] = b'Z';
        assert_eq!(open_prefix(&bad_magic).unwrap_err(), VirError::InvalidPacketBlock);
    }

    #[test]
    fn vir_prefix_1500_layer_streaming_linear_scaling() {
        let build_container = |layers: u32| -> Vec<u8> {
            let p_a = sample_packet(1);
            let p_b = sample_packet(2);
            let mut writer = VirWriter::new();
            for l in 0..layers {
                if l % 5 == 0 {
                    writer.push_layer((l as u64 + 1) * 200_000, l as u64 * 1000, &[]);
                } else {
                    writer.push_layer((l as u64 + 1) * 200_000, l as u64 * 1000, &[p_a, p_b]);
                }
            }
            writer.finish()
        };

        let bytes_300 = build_container(300);
        let bytes_1500 = build_container(1500);

        let t0 = std::time::Instant::now();
        let p300 = open_prefix(&bytes_300).expect("300-layer prefix");
        let mut count_300 = 0usize;
        for l in 0..p300.available_layers() {
            let pkts = p300.packets_for(l).expect("300-layer decode");
            count_300 += pkts.len();
        }
        let dt_300 = t0.elapsed();
        assert_eq!(count_300, 240 * 2);

        let t1 = std::time::Instant::now();
        let p1500 = open_prefix(&bytes_1500).expect("1500-layer prefix");
        let mut count_1500 = 0usize;
        for l in 0..p1500.available_layers() {
            let pkts = p1500.packets_for(l).expect("1500-layer decode");
            count_1500 += pkts.len();
        }
        let dt_1500 = t1.elapsed();
        assert_eq!(count_1500, 1200 * 2);

        // O(L) linear scaling: 1500 layers must finish quickly (< 2s even in unoptimized dev builds).
        assert!(
            dt_1500.as_secs_f64() < 2.0,
            "1500-layer streaming took too long: {:?} (300-layer: {:?})",
            dt_1500,
            dt_300
        );
    }

    #[test]
    fn vir_reader_packets_from_parity_with_packet_at_interleaved_empty_layers() {
        let packets: Vec<VectraIrQuinticSplinePacket> = (0..6u8).map(sample_packet).collect();
        let mut writer = VirWriter::new();
        writer.push_layer(200_000, 1_000, &packets[0..2]); // layer 0: global 0, 1
        writer.push_layer(400_000, 1_000, &[]);            // layer 1: empty
        writer.push_layer(600_000, 2_000, &packets[2..3]); // layer 2: global 2
        writer.push_layer(800_000, 2_000, &[]);            // layer 3: empty
        writer.push_layer(1_000_000, 2_000, &[]);          // layer 4: empty
        writer.push_layer(1_200_000, 5_000, &packets[3..6]); // layer 5: global 3, 4, 5
        writer.push_layer(1_400_000, 5_000, &[]);          // layer 6: empty
        let bytes = writer.finish();

        let reader = VirReader::open(&bytes).expect("open container");
        assert_eq!(reader.layer_count(), 7);
        assert_eq!(reader.packet_count(), 6);

        for layer in 0..reader.layer_count() {
            let entry = reader.layer_entry(layer).unwrap();
            let from_layer = reader.packets_from(layer).expect("packets_from ok");
            assert_eq!(from_layer.len(), entry.packet_count as usize);
            for (local_idx, pkt) in from_layer.iter().enumerate() {
                let global_idx = entry.first_packet_idx as usize + local_idx;
                let single = reader.packet_at(global_idx).expect("packet_at ok");
                assert_eq!(encode_packet_payload(pkt), encode_packet_payload(&single));
            }
        }
    }

    #[test]
    fn vir_reader_packets_from_out_of_range_and_corrupted_packet_global_index() {
        let packets: Vec<VectraIrQuinticSplinePacket> = (0..6u8).map(sample_packet).collect();
        let mut writer = VirWriter::new();
        writer.push_layer(200_000, 1_000, &packets[0..2]);   // layer 0: global 0, 1
        writer.push_layer(400_000, 1_000, &[]);              // layer 1: empty
        writer.push_layer(600_000, 2_000, &packets[2..3]);   // layer 2: global 2
        writer.push_layer(800_000, 5_000, &packets[3..6]);   // layer 3: global 3, 4, 5
        let mut bytes = writer.finish_vpb2();

        // Find layer 3's VPB2 block offset by stepping encoded block lengths
        let table_end = VIR_HEADER_SIZE + 4 * VIR_LAYER_ENTRY_SIZE;
        let b0_enc = u32::from_le_bytes(bytes[table_end + 8..table_end + 12].try_into().unwrap()) as usize;
        let b2_off = table_end + VIR_PACKET_BLOCK_HEADER_SIZE + b0_enc;
        let b2_enc = u32::from_le_bytes(bytes[b2_off + 8..b2_off + 12].try_into().unwrap()) as usize;
        let b3_off = b2_off + VIR_PACKET_BLOCK_HEADER_SIZE + b2_enc;
        let b3_enc = u32::from_le_bytes(bytes[b3_off + 8..b3_off + 12].try_into().unwrap()) as usize;
        let b3_payload_start = b3_off + VIR_PACKET_BLOCK_HEADER_SIZE;
        let b3_payload_end = b3_payload_start + b3_enc;

        // Corrupt local_idx = 1 of layer 3 in first varying plane (global packet index 3 + 1 = 4)
        let b3_mask = &bytes[b3_payload_start..b3_payload_start + VIR_VPB2_MASK_BYTES];
        let mut cursor = b3_payload_start + VIR_VPB2_MASK_BYTES;
        for plane in 0..VIR_PACKET_PAYLOAD_SIZE {
            if (b3_mask[plane >> 3] & (1u8 << (plane & 7))) == 0 {
                bytes[cursor + 1] ^= 0x80;
                break;
            }
            cursor += 1;
        }
        let block_crc = crc32c(&bytes[b3_payload_start..b3_payload_end]);
        bytes[b3_off + 12..b3_off + 16].copy_from_slice(&block_crc.to_le_bytes());

        // Re-seal container footer CRC
        let footer_off = bytes.len() - VIR_FOOTER_SIZE;
        bytes.truncate(footer_off);
        footer(&mut bytes);

        let reader = VirReader::open(&bytes).expect("open with resealed CRCs");
        assert_eq!(reader.packets_from(4), Err(VirError::InvalidLayerIndex));
        assert_eq!(reader.packets_from(u32::MAX), Err(VirError::InvalidLayerIndex));
        assert_eq!(reader.packets_from(0).unwrap().len(), 2);
        assert_eq!(reader.packets_from(1), Ok(Vec::new()));
        assert_eq!(reader.packets_from(2).unwrap().len(), 1);
        assert_eq!(reader.packet_at(4), Err(VirError::PacketCorrupted(4)));
        assert_eq!(reader.packets_from(3), Err(VirError::PacketCorrupted(4)));
    }

    #[test]
    fn stream_container_open_error_edges_overflow_crc_version_magic_truncated() {
        let mut w = VirStreamContainerWriter::new();
        let mut pkt = VirSegmentPacket128::default();
        pkt.seal();
        w.push_layer(0.0, 0.2, 1.0, 0.5, [0.0; 4], &[pkt]);
        let valid = w.finish();

        // Truncated (< 64 bytes)
        assert_eq!(VirStreamContainerReader::open(&valid[..63]).unwrap_err(), VirError::Truncated);

        // InvalidMagic
        let mut bad_magic = valid.clone();
        bad_magic[0] = b'X';
        assert_eq!(VirStreamContainerReader::open(&bad_magic).unwrap_err(), VirError::InvalidMagic);

        // InvalidHeaderCrc
        let mut bad_hcrc = valid.clone();
        bad_hcrc[60] ^= 0xFF;
        assert_eq!(VirStreamContainerReader::open(&bad_hcrc).unwrap_err(), VirError::InvalidHeaderCrc);

        // UnsupportedVersion (0 and VIR_VERSION + 1) with valid CRC
        for bad_ver in [0u16, VIR_VERSION + 1] {
            let mut bv = valid.clone();
            bv[4..6].copy_from_slice(&bad_ver.to_le_bytes());
            let crc = crc32c(&bv[0..60]);
            bv[60..64].copy_from_slice(&crc.to_le_bytes());
            assert_eq!(
                VirStreamContainerReader::open(&bv).unwrap_err(),
                VirError::UnsupportedVersion(bad_ver)
            );
        }

        // Overflow / wrap-around in layer_index_offset + layer_count * 64
        let mut overflow = valid.clone();
        overflow[8..12].copy_from_slice(&2u32.to_le_bytes());
        overflow[16..24].copy_from_slice(&(u64::MAX - 64).to_le_bytes());
        let crc = crc32c(&overflow[0..60]);
        overflow[60..64].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(VirStreamContainerReader::open(&overflow).unwrap_err(), VirError::Truncated);

        // InvalidFooterCrc (corrupted VirLayerIndexEntry64 CRC)
        let mut bad_entry_crc = valid;
        let last = bad_entry_crc.len() - 1;
        bad_entry_crc[last] ^= 0x55;
        assert_eq!(
            VirStreamContainerReader::open(&bad_entry_crc).unwrap_err(),
            VirError::InvalidFooterCrc
        );
    }

    #[test]
    fn vpb1_batch_transpose_roundtrip_and_corruption_above_batch_size() {
        // 37 packets exercises multiple 16-packet batches plus a 5-packet remainder.
        let packets: Vec<VectraIrQuinticSplinePacket> =
            (0..37u8).map(sample_packet).collect();
        let block = encode_packet_block(&packets);
        let decoded = decode_packet_block(&block).expect("37-packet block decodes");
        assert_eq!(decoded.len(), 37);
        for (idx, (actual, expected)) in decoded.iter().zip(&packets).enumerate() {
            assert_eq!(
                encode_packet_payload(actual),
                encode_packet_payload(expected),
                "packet {idx} mismatch"
            );
        }

        // Verify VirReader::packets_from matches packet_at for >16 packets and reports
        // corruption in the second batch (local_idx = 25, global_idx = 27).
        let prefix_pkts = [sample_packet(100), sample_packet(101)];
        let mut writer = VirWriter::new();
        writer.push_layer(200_000, 1_000, &prefix_pkts);
        writer.push_layer(400_000, 2_000, &packets);
        let mut bytes = writer.finish_vpb1();

        let reader = VirReader::open(&bytes).expect("open 39-packet container");
        let l1 = reader.packets_from(1).expect("layer 1 decodes");
        assert_eq!(l1.len(), 37);
        for (i, pkt) in l1.iter().enumerate() {
            let single = reader.packet_at(2 + i).unwrap();
            assert_eq!(encode_packet_payload(pkt), encode_packet_payload(&single));
        }

        // Corrupt packet 25 in layer 1 (global index 27) across byte plane 5, reseal CRCs.
        let b1_off = VIR_HEADER_SIZE
            + 2 * VIR_LAYER_ENTRY_SIZE
            + VIR_PACKET_BLOCK_HEADER_SIZE
            + 2 * VIR_PACKET_PAYLOAD_SIZE;
        let b1_payload_start = b1_off + VIR_PACKET_BLOCK_HEADER_SIZE;
        let b1_payload_end = b1_payload_start + 37 * VIR_PACKET_PAYLOAD_SIZE;
        bytes[b1_payload_start + 5 * 37 + 25] ^= 0x20;
        let b1_crc = crc32c(&bytes[b1_payload_start..b1_payload_end]);
        bytes[b1_off + 12..b1_off + 16].copy_from_slice(&b1_crc.to_le_bytes());
        let footer_off = bytes.len() - VIR_FOOTER_SIZE;
        bytes.truncate(footer_off);
        footer(&mut bytes);

        let corrupt_reader = VirReader::open(&bytes).expect("resealed container opens");
        assert_eq!(corrupt_reader.packet_at(27), Err(VirError::PacketCorrupted(27)));
        assert_eq!(corrupt_reader.packets_from(1), Err(VirError::PacketCorrupted(27)));
    }

    #[test]
    fn open_prefix_zero_layers_and_u32_max_table_overflow() {
        // 1. Valid 0-layer container
        let empty_bytes = VirWriter::new().finish();
        let prefix = open_prefix(&empty_bytes).expect("0-layer prefix opens");
        assert_eq!(prefix.layer_count(), 0);
        assert_eq!(prefix.available_layers(), 0);
        assert!(prefix.block_bytes(0).is_none());
        assert_eq!(prefix.packets_for(0), Err(VirError::Truncated));

        // 2. Forged header with layer_count = u32::MAX and valid CRC must reject with Truncated
        let mut forged = empty_bytes[..VIR_HEADER_SIZE].to_vec();
        forged[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        let hcrc = crc32c(&forged[0..16]);
        forged[16..20].copy_from_slice(&hcrc.to_le_bytes());
        assert_eq!(open_prefix(&forged).unwrap_err(), VirError::Truncated);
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

    #[test]
    fn cli06_stream_reader_rejects_unsupported_version_with_valid_crc() {
        let mut buf = VirStreamContainerWriter::new().finish();
        VirStreamContainerReader::open(&buf).expect("current stream version must open");

        buf[4..6].copy_from_slice(&(VIR_VERSION + 1).to_le_bytes());
        let crc = vectra_core::math::crc32c(&buf[0..60]);
        buf[60..64].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(
            VirStreamContainerReader::open(&buf).map(|_| ()),
            Err(VirError::UnsupportedVersion(VIR_VERSION + 1))
        );
    }

}

#[cfg(test)]
mod vhk1_tests {
    use super::*;

    fn make_hermite_pkt(
        x0: f32,
        x1: f32,
        y0: f32,
        y1: f32,
        z: f32,
        e: f32,
        dur: u32,
        role: u8,
        flags: u16,
    ) -> VectraIrQuinticSplinePacket {
        let mut p = VectraIrQuinticSplinePacket {
            poly_x: hermite_to_quintic(x0, x1, (x1 - x0) * 1.1, (x1 - x0) * 0.9, 0.2, -0.2),
            poly_y: hermite_to_quintic(y0, y1, (y1 - y0) * 0.9, (y1 - y0) * 1.1, -0.1, 0.1),
            poly_z: [z, 0.0, 0.0, 0.0, 0.0, 0.0],
            area_poly: [0.084, 0.0, 0.0, 0.0],
            duration_ticks: dur,
            target_extruder_mm: e,
            target_hotend_temp_c: 215.0,
            part_fan_pwm: 200,
            reserved_pad: role,
            feedforward_flags: FeedforwardEventFlags(flags),
            crc32c: 0,
        };
        p.seal();
        p
    }

    #[test]
    fn vhk1_roundtrip_c0_chain_and_random_access_parity() {
        let p0 = make_hermite_pkt(10.0, 20.0, 15.0, 25.0, 0.2, 0.0, 500, 1, 0x0004);
        let p1 = make_hermite_pkt(20.0, 35.0, 25.0, 30.0, 0.2, 1.2, 700, 2, 0x000c);
        let p2 = make_hermite_pkt(50.0, 60.0, 10.0, 12.0, 0.24, 1.2, 300, 4, 0x0000);

        let mut writer = VirWriter::new();
        writer.push_layer(200_000, 1_500_000, &[p0, p1, p2]);
        let bytes = writer.finish_vhk1();

        assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), VIR_PACKET_CODEC_VHK1);
        let reader = VirReader::open(&bytes).expect("VHK1 container must open");
        assert!(reader.verify());
        assert_eq!(reader.layer_count(), 1);
        assert_eq!(reader.packet_count(), 3);

        let layer_pkts = reader.packets_from(0).unwrap();
        assert_eq!(layer_pkts.len(), 3);
        for (i, orig) in [p0, p1, p2].iter().enumerate() {
            let at = reader.packet_at(i).unwrap();
            assert_eq!(encode_packet_payload(&at), encode_packet_payload(&layer_pkts[i]));
            for &u in &[0.0f32, 0.25, 0.5, 0.75, 1.0] {
                let a = orig.eval_position(u);
                let b = at.eval_position(u);
                let dx = abs_f32(a[0] - b[0]);
                let dy = abs_f32(a[1] - b[1]);
                assert!(dx < 0.002 && dy < 0.002, "XY error too large: dx={dx}, dy={dy}");
                assert_eq!(a[2], b[2]);
            }
            assert_eq!(at.duration_ticks, orig.duration_ticks);
            assert_eq!(at.reserved_pad, orig.reserved_pad);
            assert_eq!(at.feedforward_flags, orig.feedforward_flags);
            assert_eq!(at.part_fan_pwm, orig.part_fan_pwm);
            assert_eq!(at.target_hotend_temp_c, orig.target_hotend_temp_c);
            assert!(abs_f32(at.target_extruder_mm - orig.target_extruder_mm) < 0.001);
        }

        let prefix = open_prefix(&bytes).unwrap();
        assert_eq!(prefix.available_layers(), 1);
        assert_eq!(prefix.packets_for(0).unwrap(), layer_pkts);
    }

    #[test]
    fn vhk1_falls_back_to_vpb1_when_z_moves() {
        let mut p = make_hermite_pkt(0.0, 10.0, 0.0, 10.0, 0.2, 0.5, 200, 1, 0);
        p.poly_z[1] = 0.2;
        p.seal();

        let mut writer = VirWriter::new();
        writer.push_layer(200_000, 200_000, &[p]);
        let bytes = writer.finish_vhk1();
        assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), VIR_PACKET_CODEC_VHK1);
        let block_off = VIR_HEADER_SIZE + VIR_LAYER_ENTRY_SIZE;
        assert_eq!(&bytes[block_off..block_off + 4], &VIR_PACKET_BLOCK_MAGIC);

        let reader = VirReader::open(&bytes).unwrap();
        assert!(reader.verify());
        let decoded = reader.packet_at(0).unwrap();
        assert_eq!(encode_packet_payload(&decoded), encode_packet_payload(&p));
    }

    #[test]
    fn vhk1_rejects_corrupted_crc_and_truncation() {
        let p0 = make_hermite_pkt(1.0, 2.0, 3.0, 4.0, 0.2, 0.1, 100, 1, 0);
        let mut block = Vec::new();
        encode_vhk1_or_vpb1_block_into(&[p0], &mut block).unwrap();
        assert_eq!(&block[0..4], &VIR_PACKET_BLOCK_MAGIC_VHK1);
        assert_eq!(decode_vhk1_block(&block).unwrap().len(), 1);

        let mut bad = block.clone();
        let last = bad.len() - 1;
        bad[last] ^= 0xFF;
        assert_eq!(decode_vhk1_block(&bad), Err(VirError::InvalidPacketBlockCrc));
        assert_eq!(
            decode_vhk1_block(&block[..block.len() - 1]),
            Err(VirError::Truncated)
        );
    }
}
