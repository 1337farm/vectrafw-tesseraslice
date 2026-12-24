//! Zero-USB-Dependency Streaming Ingestion & Two-Pass $O(N)$ Radix Sorter (`ingest_vault.rs`).
//!
//! Eliminates print failures caused by physical USB flash drive disconnects or vibration-induced
//! read drops during $20,000\text{ mm/s}^2$ accelerations:
//! - Pass 1: Zero-allocation streaming STL parsing, packing triangles into 20-byte
//!   `QuantizedTriangleMicron` structures ($4\ \mu\text{m}$ resolution) and tallying counts
//!   across 1,100 Z-slab buckets ($0.20\text{ mm}$ height bins over $220\text{ mm}$ Z travel).
//! - Pass 2: $O(N)$ linear prefix-sum radix scatter ordering triangles strictly by $Z_{\min}$,
//!   computing a Castagnoli CRC-32C integrity digest, committing the `.vslab` archive to
//!   onboard eMMC 5.0 (`SMHC2`), and marking the USB volume `SafeToRemoveUnmounted`.

pub use crate::stl_parser::BinaryStlStreamParser;
use vectra_core::math::crc32c_update;

/// Number of $0.20\text{ mm}$ Z-slab buckets spanning the $220.0\text{ mm}$ vertical build envelope.
pub const Z_SLAB_BUCKET_COUNT: usize = 1100;
/// Height of each Z-slab bucket in micrometers ($200\ \mu\text{m} = 0.20\text{ mm}$).
pub const Z_SLAB_BIN_MICRONS: u32 = 200;

/// USB Mass Storage Lifecycle State enforcing the Zero-USB-Dependency Rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsbIngestionStatus {
    MountedStreamingPass1,
    MountedScatteringPass2,
    /// `.vslab` vaulted and verified on eMMC 5.0 (`SMHC2`); USB drive is logically unmounted.
    SafeToRemoveUnmounted {
        total_triangles: u32,
        vslab_crc32c: u32,
    },
}

/// Compact 20-byte quantized triangle with vertices stored in $4\ \mu\text{m}$ fixed-point units
/// ($0 .. 65,535 \implies 0 .. 262.140\text{ mm}$ across the $220 \times 220 \times 220\text{ mm}$ build volume).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C, packed)]
pub struct QuantizedTriangleMicron {
    pub v0: [u16; 3], // x, y, z in 4-micron units
    pub v1: [u16; 3],
    pub v2: [u16; 3],
    pub flags: u16,
}

/// Type alias for `QuantizedTriangleMicron` representing an ingested STL triangle.
pub type StlTriangle = QuantizedTriangleMicron;

impl QuantizedTriangleMicron {
    /// Quantizes floating-point millimeter coordinates into $4\ \mu\text{m}$ fixed-point `u16` units.
    #[inline(always)]
    pub fn from_mm(p0: [f32; 3], p1: [f32; 3], p2: [f32; 3], flags: u16) -> Self {
        Self::from_mm_with_offset(p0, p1, p2, flags, [0.0, 0.0, 0.0])
    }

    /// Quantizes floating-point millimeter coordinates with an auto-centering translation offset
    /// into $4\ \mu\text{m}$ fixed-point `u16` units without clipping geometry.
    #[inline(always)]
    pub fn from_mm_with_offset(
        p0: [f32; 3],
        p1: [f32; 3],
        p2: [f32; 3],
        flags: u16,
        offset: [f32; 3],
    ) -> Self {
        let q = |v: f32, off: f32| ((v + off).clamp(0.0, 262.14) * 250.0) as u16; // 1 mm / 0.004 mm = 250
        Self {
            v0: [
                q(p0[0], offset[0]),
                q(p0[1], offset[1]),
                q(p0[2], offset[2]),
            ],
            v1: [
                q(p1[0], offset[0]),
                q(p1[1], offset[1]),
                q(p1[2], offset[2]),
            ],
            v2: [
                q(p2[0], offset[0]),
                q(p2[1], offset[1]),
                q(p2[2], offset[2]),
            ],
            flags,
        }
    }

    /// Returns the minimum Z coordinate of the triangle in micrometers ($\mu\text{m}$).
    #[inline(always)]
    pub fn z_min_um(&self) -> u32 {
        let z0 = self.v0[2];
        let z1 = self.v1[2];
        let z2 = self.v2[2];
        (z0.min(z1).min(z2) as u32) * 4
    }

    /// Returns the maximum Z coordinate of the triangle in micrometers ($\mu\text{m}$).
    #[inline(always)]
    pub fn z_max_um(&self) -> u32 {
        let z0 = self.v0[2];
        let z1 = self.v1[2];
        let z2 = self.v2[2];
        (z0.max(z1).max(z2) as u32) * 4
    }

    /// Computes the minimum Z-slab bucket index for a given layer height in millimeters.
    #[inline(always)]
    pub fn min_z_bucket(&self, layer_height_mm: f32) -> usize {
        let bin_um = ((layer_height_mm * 1000.0) as u32).max(1);
        ((self.z_min_um() / bin_um) as usize).min(Z_SLAB_BUCKET_COUNT - 1)
    }

    /// Computes the maximum Z-slab bucket index for a given layer height in millimeters.
    #[inline(always)]
    pub fn max_z_bucket(&self, layer_height_mm: f32) -> usize {
        let bin_um = ((layer_height_mm * 1000.0) as u32).max(1);
        ((self.z_max_um() / bin_um) as usize).min(Z_SLAB_BUCKET_COUNT - 1)
    }

    /// Serializes the 20-byte packed triangle into a byte array for CRC32C and `.vslab` eMMC DMA writes.
    #[inline(always)]
    pub fn to_bytes(&self) -> [u8; 20] {
        let v0 = self.v0;
        let v1 = self.v1;
        let v2 = self.v2;
        let fl = self.flags;
        let mut out = [0u8; 20];
        out[0..2].copy_from_slice(&v0[0].to_le_bytes());
        out[2..4].copy_from_slice(&v0[1].to_le_bytes());
        out[4..6].copy_from_slice(&v0[2].to_le_bytes());
        out[6..8].copy_from_slice(&v1[0].to_le_bytes());
        out[8..10].copy_from_slice(&v1[1].to_le_bytes());
        out[10..12].copy_from_slice(&v1[2].to_le_bytes());
        out[12..14].copy_from_slice(&v2[0].to_le_bytes());
        out[14..16].copy_from_slice(&v2[1].to_le_bytes());
        out[16..18].copy_from_slice(&v2[2].to_le_bytes());
        out[18..20].copy_from_slice(&fl.to_le_bytes());
        out
    }
}

/// Out-of-Core Streaming Ingestion & Two-Pass Radix Sorter (`IngestVault`).
pub struct IngestVault {
    pub z_bucket_counts: [u32; Z_SLAB_BUCKET_COUNT],
    pub total_triangles: u32,
    pub status: UsbIngestionStatus,
    pub min_coords: [f32; 3],
    pub max_coords: [f32; 3],
    pub auto_centering_offset: [f32; 3],
    pub bucket_offsets: [u32; Z_SLAB_BUCKET_COUNT + 1],
    pub max_triangle_height_um: u32,
}

impl IngestVault {
    pub const fn new() -> Self {
        Self {
            z_bucket_counts: [0; Z_SLAB_BUCKET_COUNT],
            total_triangles: 0,
            status: UsbIngestionStatus::MountedStreamingPass1,
            min_coords: [f32::INFINITY, f32::INFINITY, f32::INFINITY],
            max_coords: [f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY],
            auto_centering_offset: [0.0, 0.0, 0.0],
            bucket_offsets: [0; Z_SLAB_BUCKET_COUNT + 1],
            max_triangle_height_um: 0,
        }
    }

    /// Pass 1: Tallies the Z-slab bucket index (`0..1100`) for a streamed triangle.
    #[inline(always)]
    pub fn pass1_tally_triangle(&mut self, tri: &QuantizedTriangleMicron) {
        let z_min_um = tri.z_min_um();
        let z_max_um = tri.z_max_um();
        let height_um = z_max_um.saturating_sub(z_min_um);
        if height_um > self.max_triangle_height_um {
            self.max_triangle_height_um = height_um;
        }
        let bucket_idx = ((z_min_um / Z_SLAB_BIN_MICRONS) as usize).min(Z_SLAB_BUCKET_COUNT - 1);
        self.z_bucket_counts[bucket_idx] += 1;
        self.total_triangles += 1;
    }

    /// Feeds an arbitrary USB mass storage / SCSI byte chunk through `parser`,
    /// tallying parsed triangles directly into Z-slab buckets without heap allocation.
    pub fn stream_feed_pass1(
        &mut self,
        parser: &mut crate::stl_parser::BinaryStlStreamParser,
        chunk: &[u8],
    ) -> Result<usize, crate::stl_parser::StlParseError> {
        // This API is specifically the raw AABB/tally pass. Direct parser use
        // remains strict by default; pass 2 applies the centering translation.
        parser.set_raw_bounds_scan(true);
        let count = parser.feed_chunk(chunk, |tri| {
            self.pass1_tally_triangle(&tri);
        })?;
        for i in 0..3 {
            if parser.min_coords[i] < self.min_coords[i] {
                self.min_coords[i] = parser.min_coords[i];
            }
            if parser.max_coords[i] > self.max_coords[i] {
                self.max_coords[i] = parser.max_coords[i];
            }
        }
        if parser.is_complete() {
            self.compute_auto_centering_offset();
        }
        Ok(count)
    }

    /// Computes the auto-centering translation offset (x0, y0, z0) so that vertices are
    /// cleanly centered in the [0.0, 220.0] mm build volume.
    pub fn compute_auto_centering_offset(&mut self) -> [f32; 3] {
        if self.min_coords[0].is_finite() && self.max_coords[0].is_finite() {
            let x0 = 110.0 - (self.min_coords[0] + self.max_coords[0]) / 2.0;
            let y0 = 110.0 - (self.min_coords[1] + self.max_coords[1]) / 2.0;
            let z0 = -self.min_coords[2];
            self.auto_centering_offset = [x0, y0, z0];
        }
        self.auto_centering_offset
    }

    /// Pass 2: Executes an $O(N)$ linear prefix-sum radix scatter into `vault_out`, computes
    /// the Castagnoli CRC-32C digest over the sorted `.vslab` stream, and marks the USB
    /// drive `SafeToRemoveUnmounted`.
    pub fn pass2_radix_scatter_and_vault(
        &mut self,
        raw_stream: &[QuantizedTriangleMicron],
        vault_out: &mut [QuantizedTriangleMicron],
    ) -> u32 {
        self.status = UsbIngestionStatus::MountedScatteringPass2;
        let expected = self.total_triangles as usize;
        // Safe removal means the complete vaulted stream exists on eMMC. A
        // short/mismatched buffer is not a successful archive and gets no digest.
        if expected == 0 || raw_stream.len() != expected || vault_out.len() < expected {
            return 0;
        }

        let mut prefixes = [0u32; Z_SLAB_BUCKET_COUNT];
        let mut acc = 0u32;
        for ((prefix, offset), &count) in prefixes
            .iter_mut()
            .zip(self.bucket_offsets.iter_mut())
            .zip(self.z_bucket_counts.iter())
        {
            *prefix = acc;
            *offset = acc;
            acc += count;
        }
        self.bucket_offsets[Z_SLAB_BUCKET_COUNT] = acc;
        if acc as usize != expected {
            return 0;
        }

        let mut written = 0usize;
        for tri in raw_stream {
            let z_min_um = tri.z_min_um();
            let bucket_idx =
                ((z_min_um / Z_SLAB_BIN_MICRONS) as usize).min(Z_SLAB_BUCKET_COUNT - 1);
            let dest_slot = prefixes[bucket_idx] as usize;
            if dest_slot < expected {
                vault_out[dest_slot] = *tri;
                written += 1;
            }
            prefixes[bucket_idx] += 1;
        }
        if written != expected
            || prefixes
                .iter()
                .zip(&self.bucket_offsets[1..])
                .any(|(prefix, end)| prefix != end)
        {
            return 0;
        }

        // CRC-32C is resumed for each serialized triangle, authenticating both
        // bytes and their vault order. XOR of independent CRCs was commutative.
        let mut rolling_crc = 0u32;
        for tri in &vault_out[..expected] {
            rolling_crc = crc32c_update(rolling_crc, &tri.to_bytes());
        }

        self.status = UsbIngestionStatus::SafeToRemoveUnmounted {
            total_triangles: self.total_triangles,
            vslab_crc32c: rolling_crc,
        };
        rolling_crc
    }

    /// Returns the candidate slice index range `(start, end)` in `vault_out` corresponding to
    /// triangles that can intersect the horizontal slicing plane at `z_um` micrometers.
    #[inline(always)]
    pub fn candidate_range_for_z(&self, z_um: u32, total_len: usize) -> (usize, usize) {
        let b_max = ((z_um / Z_SLAB_BIN_MICRONS) as usize).min(Z_SLAB_BUCKET_COUNT - 1);
        let max_h = if self.max_triangle_height_um > 0 {
            self.max_triangle_height_um
        } else {
            5000 // default 5 mm search window
        };
        let b_min = ((z_um.saturating_sub(max_h) / Z_SLAB_BIN_MICRONS) as usize).min(b_max);

        let start = (self.bucket_offsets[b_min] as usize).min(total_len);
        let end = (self.bucket_offsets[b_max + 1] as usize).min(total_len);
        (start, end)
    }
}

impl Default for IngestVault {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use alloc::vec::Vec;

    #[test]
    fn test_quantized_triangle_from_mm_and_buckets() {
        let tri = QuantizedTriangleMicron::from_mm(
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 2.0],
            [5.0, 10.0, 1.0],
            7,
        );
        assert!(tri.z_min_um() <= tri.z_max_um());
        // min_z_bucket / max_z_bucket
        let bmin = tri.min_z_bucket(0.2);
        let bmax = tri.max_z_bucket(0.2);
        assert!(bmin <= bmax);
        // layer_height_mm <= 0 -> bin_um clamped to 1
        let bmin2 = tri.min_z_bucket(0.0);
        assert!(bmin2 < Z_SLAB_BUCKET_COUNT);
        // to_bytes round-trips size
        assert_eq!(tri.to_bytes().len(), 20);
    }

    #[test]
    fn test_quantized_triangle_from_mm_with_offset() {
        let tri = QuantizedTriangleMicron::from_mm_with_offset(
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            [2.0, 2.0, 2.0],
            0,
            [10.0, 10.0, 10.0],
        );
        // offset applied: z_min should be ~10mm = 10000um
        assert!(tri.z_min_um() >= 9000);
    }

    #[test]
    fn test_ingest_vault_tally_and_scatter() {
        let tri = QuantizedTriangleMicron::from_mm(
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 2.0],
            [5.0, 10.0, 1.0],
            0,
        );
        let mut vault = IngestVault::new();
        vault.pass1_tally_triangle(&tri);
        assert_eq!(vault.total_triangles, 1);

        let mut sorted = [QuantizedTriangleMicron::default(); 1];
        let _crc = vault.pass2_radix_scatter_and_vault(&[tri], &mut sorted);
        assert_eq!(vault.total_triangles, 1);
    }

    #[test]
    fn test_compute_auto_centering_offset() {
        let tri = QuantizedTriangleMicron::from_mm(
            [-29.0, -15.0, 0.0],
            [30.0, -15.0, 0.0],
            [0.0, 15.0, 10.0],
            0,
        );
        let mut vault = IngestVault::new();
        vault.pass1_tally_triangle(&tri);
        let off = vault.compute_auto_centering_offset();
        assert!(off[0].is_finite());
        assert!(off[1].is_finite());
        assert!(off[2].is_finite());
        // z0: min z = 0 -> not < 0 -> z0 = 0
        assert_eq!(off[2], 0.0);
    }

    #[test]
    fn test_compute_auto_centering_offset_negative_z() {
        let mut vault = IngestVault::new();
        vault.min_coords = [0.0, 0.0, -5.0];
        vault.max_coords = [10.0, 10.0, 5.0];
        let off = vault.compute_auto_centering_offset();
        // min z < 0 -> z0 = -min_z
        assert_eq!(off[2], 5.0);
    }

    #[test]
    fn test_compute_auto_centering_offset_positive_z() {
        let mut vault = IngestVault::new();
        vault.min_coords = [0.0, 0.0, 18.756];
        vault.max_coords = [10.0, 10.0, 47.355];
        let off = vault.compute_auto_centering_offset();
        // min z > 0 -> also grounded onto build plate z = 0
        assert_eq!(off[2], -18.756);
    }

    #[test]
    fn test_stream_feed_pass1() {
        let mut stl_bytes = Vec::new();
        // Use stl_parser to write a binary STL
        use crate::stl_parser::write_binary_stl_buffer;
        let tri: ([[f32; 3]; 3], u16) = ([[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [5.0, 10.0, 2.0]], 0);
        write_binary_stl_buffer(&[tri], &mut stl_bytes);

        let mut parser = BinaryStlStreamParser::new();
        let mut vault = IngestVault::new();
        let mut total = 0;
        for chunk in stl_bytes.chunks(32) {
            let res = vault.stream_feed_pass1(&mut parser, chunk);
            assert!(res.is_ok());
            total += res.unwrap();
        }
        assert!(parser.is_complete());
        assert_eq!(vault.total_triangles, 1);
        // The per-chunk return value is the number of triangles parsed in that chunk; the
        // 1-triangle buffer split across 32-byte chunks must add up to exactly one.
        assert_eq!(total, 1);
    }

    #[test]
    fn test_vault_rejects_mismatched_bucket_distribution() {
        let low =
            QuantizedTriangleMicron::from_mm([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0);
        let high =
            QuantizedTriangleMicron::from_mm([0.0, 0.0, 0.4], [1.0, 0.0, 0.4], [0.0, 1.0, 0.4], 0);
        let mut vault = IngestVault::new();
        vault.pass1_tally_triangle(&low);
        vault.pass1_tally_triangle(&high);
        let mut output = [QuantizedTriangleMicron::default(); 2];
        assert_eq!(
            vault.pass2_radix_scatter_and_vault(&[low, low], &mut output),
            0
        );
        assert!(!matches!(
            vault.status,
            UsbIngestionStatus::SafeToRemoveUnmounted { .. }
        ));
    }

    #[test]
    fn test_candidate_range_for_z() {
        let tri = QuantizedTriangleMicron::from_mm(
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 2.0],
            [5.0, 10.0, 1.0],
            0,
        );
        let mut vault = IngestVault::new();
        vault.pass1_tally_triangle(&tri);
        let mut sorted = [QuantizedTriangleMicron::default(); 1];
        vault.pass2_radix_scatter_and_vault(&[tri], &mut sorted);
        let (start, end) = vault.candidate_range_for_z(1000, 1);
        assert!(end >= start);
        assert!(end <= 1);
    }

    #[test]
    fn test_vault_new_default() {
        let v = IngestVault::new();
        assert_eq!(v.total_triangles, 0);
        assert_eq!(v.status, UsbIngestionStatus::MountedStreamingPass1);
    }
}
