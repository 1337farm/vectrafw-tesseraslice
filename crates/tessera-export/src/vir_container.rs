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
/// The only supported packet-area codec: lossless VPB1 byte-plane blocks.
pub const VIR_PACKET_CODEC_BYTE_PLANES: u16 = 1;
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

    /// Serializes and seals the VPB1 indexed container with CRCs and footer.
    pub fn finish(self) -> Vec<u8> {
        let layer_count = self.layers.len() as u32;
        let packet_count = self.packets.len() as u32;
        let packet_bytes = packet_count as usize * VIR_PACKET_PAYLOAD_SIZE
            + self
                .layers
                .iter()
                .filter(|layer| layer.packet_count > 0)
                .count()
                * VIR_PACKET_BLOCK_HEADER_SIZE;
        let total_size = VIR_HEADER_SIZE
            + (layer_count as usize * VIR_LAYER_ENTRY_SIZE)
            + packet_bytes
            + VIR_FOOTER_SIZE;

        let mut out = Vec::with_capacity(total_size);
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
            out.extend_from_slice(&encode_packet_block(&self.packets[start..end]));
        }

        out.extend_from_slice(&VIR_FOOTER_MAGIC);
        let container_crc = crc32c(&out);
        out.extend_from_slice(&container_crc.to_le_bytes());
        out
    }
}

/// Encodes the 24-byte VPB1 container header (magic, version, counts, CRC32C).
/// Shared by the in-memory `VirWriter` and the streaming file writer so both
/// produce byte-identical containers.
pub fn encode_header(layer_count: u32, packet_count: u32) -> [u8; VIR_HEADER_SIZE] {
    let mut out = [0u8; VIR_HEADER_SIZE];
    let mut header_buf = [0u8; 16];
    header_buf[0..4].copy_from_slice(&VIR_MAGIC);
    header_buf[4..6].copy_from_slice(&VIR_VERSION.to_le_bytes());
    header_buf[6..8].copy_from_slice(&VIR_PACKET_CODEC_BYTE_PLANES.to_le_bytes());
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
        _ => unreachable!(),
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
    let (count, encoded_len) = packet_block_dimensions(packet_count)
        .expect("VPB1 packet count and 108-byte payload length must fit u32");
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
    let (_, encoded_len) = packet_block_dimensions(packets.len())
        .expect("VPB1 packet count and 108-byte payload length must fit u32");
    let encoded_len = encoded_len as usize;
    let mut out = Vec::with_capacity(VIR_PACKET_BLOCK_HEADER_SIZE + encoded_len);
    out.extend_from_slice(&encode_packet_block_header(packets.len(), 0));
    let payload_offset = out.len();
    out.resize(payload_offset + encoded_len, 0);
    for (packet_index, pkt) in packets.iter().enumerate() {
        let raw = encode_packet_payload(pkt);
        for (byte_index, &byte) in raw.iter().enumerate() {
            out[payload_offset + byte_index * packets.len() + packet_index] = byte;
        }
    }
    let crc = crc32c(&out[payload_offset..]);
    out[12..16].copy_from_slice(&crc.to_le_bytes());
    out
}

/// Decodes and verifies one complete VPB1 block. Incorrect count/length pairs,
/// truncation, trailing data, and payload or packet CRC corruption are rejected.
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

    let mut packets = Vec::with_capacity(count);
    for packet_index in 0..count {
        let mut raw = [0u8; VIR_PACKET_PAYLOAD_SIZE];
        for (byte_index, out) in raw.iter_mut().enumerate() {
            *out = payload[byte_index * count + packet_index];
        }
        let pkt = VirReader::decode_packet_payload(&raw)?;
        if !pkt.verify() {
            return Err(VirError::PacketCorrupted(packet_index));
        }
        packets.push(pkt);
    }
    Ok(packets)
}

#[derive(Debug, PartialEq)]
struct VirPacketBlock {
    first_packet_idx: u32,
    packet_count: u32,
    payload_offset: usize,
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
    data_start: usize,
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
    if packet_codec != VIR_PACKET_CODEC_BYTE_PLANES {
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
    let data_start = off;
    // Walk the leading run of fully-present blocks (same contiguity +
    // geometry invariants as `VirReader::open`, minus the footer).
    let mut avail = 0u32;
    let mut cursor = data_start;
    let mut next_packet = 0u64;
    for entry in &entries {
        let layer_end = (entry.first_packet_idx as u64) + (entry.packet_count as u64);
        if entry.first_packet_idx as u64 != next_packet {
            break; // table lies ahead of the bytes: stop, don't error
        }
        next_packet = layer_end;
        if entry.packet_count == 0 {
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
        if header[0..4] != VIR_PACKET_BLOCK_MAGIC {
            return Err(VirError::InvalidPacketBlock);
        }
        let block_count = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let encoded_len = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
        let expected_len = (block_count as u64) * (VIR_PACKET_PAYLOAD_SIZE as u64);
        if block_count != entry.packet_count || encoded_len as u64 != expected_len {
            return Err(VirError::InvalidPacketBlock);
        }
        let Some(block_end) = header_end.checked_add(encoded_len as usize) else {
            return Err(VirError::Truncated);
        };
        if bytes.len() < block_end {
            break;
        }
        cursor = block_end;
        avail += 1;
    }
    Ok(VirPrefix { data: bytes, layer_count, entries, data_start, avail })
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
        let entry = self.entries.get(layer as usize)?;
        if entry.packet_count == 0 {
            return None;
        }
        let mut cursor = self.data_start;
        for e in self.entries.iter().take(layer as usize) {
            if e.packet_count == 0 {
                continue;
            }
            let encoded = (e.packet_count as usize) * VIR_PACKET_PAYLOAD_SIZE;
            cursor += VIR_PACKET_BLOCK_HEADER_SIZE + encoded;
        }
        let encoded = (entry.packet_count as usize) * VIR_PACKET_PAYLOAD_SIZE;
        let end = cursor + VIR_PACKET_BLOCK_HEADER_SIZE + encoded;
        self.data.get(cursor..end)
    }

    /// Decoded packets for an available layer (`Ok(vec![])` for empty
    /// layers). Errors mirror `decode_packet_block` (bad CRC/corruption).
    pub fn packets_for(&self, layer: u32) -> Result<Vec<VectraIrQuinticSplinePacket>, VirError> {
        if layer >= self.avail {
            return Err(VirError::Truncated);
        }
        match self.block_bytes(layer) {
            Some(b) => decode_packet_block(b),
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
        if packet_codec != VIR_PACKET_CODEC_BYTE_PLANES {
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

        let mut packet_blocks = Vec::new();
        let mut cursor = table_offset;
        let mut next_packet = 0u64;
        for entry in &layers {
            let layer_end = (entry.first_packet_idx as u64) + (entry.packet_count as u64);
            if entry.first_packet_idx as u64 != next_packet || layer_end > packet_count as u64 {
                return Err(VirError::InvalidLayerIndex);
            }
            next_packet = layer_end;
            if entry.packet_count == 0 {
                continue;
            }
            let header_end = cursor
                .checked_add(VIR_PACKET_BLOCK_HEADER_SIZE)
                .ok_or(VirError::Truncated)?;
            if header_end > footer_offset {
                return Err(VirError::Truncated);
            }
            let header = &bytes[cursor..header_end];
            if header[0..4] != VIR_PACKET_BLOCK_MAGIC {
                return Err(VirError::InvalidPacketBlock);
            }
            let block_count = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
            let encoded_len = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
            let expected_len = (block_count as u64) * (VIR_PACKET_PAYLOAD_SIZE as u64);
            if block_count != entry.packet_count
                || encoded_len as u64 != expected_len
                || expected_len > usize::MAX as u64
            {
                return Err(VirError::InvalidPacketBlock);
            }
            let payload_end = header_end
                .checked_add(encoded_len as usize)
                .ok_or(VirError::Truncated)?;
            if payload_end > footer_offset {
                return Err(VirError::Truncated);
            }
            let stored_crc =
                u32::from_le_bytes([header[12], header[13], header[14], header[15]]);
            if crc32c(&bytes[header_end..payload_end]) != stored_crc {
                return Err(VirError::InvalidPacketBlockCrc);
            }
            packet_blocks.push(VirPacketBlock {
                first_packet_idx: entry.first_packet_idx,
                packet_count: block_count,
                payload_offset: header_end,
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
        let mut raw = [0u8; VIR_PACKET_PAYLOAD_SIZE];
        for (byte_index, out) in raw.iter_mut().enumerate() {
            *out = self.data[block.payload_offset + byte_index * count + local_idx];
        }
        let pkt = Self::decode_packet_payload(&raw)?;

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
            VIR_PACKET_CODEC_BYTE_PLANES
        );
        assert_eq!(compact.len(), VIR_HEADER_SIZE + 3 * VIR_LAYER_ENTRY_SIZE
            + packets.len() * VIR_PACKET_PAYLOAD_SIZE + 2 * VIR_PACKET_BLOCK_HEADER_SIZE
            + VIR_FOOTER_SIZE);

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
    fn open_rejects_every_non_vpb1_packet_codec() {
        for codec in [0, 2, 99, u16::MAX] {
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
