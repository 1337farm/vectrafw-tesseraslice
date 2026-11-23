//! Zero-Allocation Chunk-Agnostic Streaming Binary STL Parser (`stl_parser.rs`).
//!
//! Designed for real-time USB Bulk-Only Transport (BOT) and SCSI mass-storage ingestion
//! on the Flashforge Adventurer 5M (AD5M):
//! - Streams arbitrary byte buffers (e.g., 512-byte SCSI sectors) without allocating memory.
//! - Skips the 80-byte header, reads the 4-byte little-endian `u32` facet count, and
//!   emits 50-byte facet records (`QuantizedTriangleMicron`).
//! - Employs a 50-byte internal `spillover_buf` to handle facets straddling arbitrary chunk boundaries.
//! - Enforces physical coordinate validation ($0.0 \dots 220.0\text{ mm}$ build envelope).

extern crate alloc;
use crate::ingest_vault::QuantizedTriangleMicron;
use alloc::vec::Vec;

/// Current lifecycle state of the streaming binary STL parser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StlParserState {
    /// Reading the 80-byte binary STL header.
    ReadingHeader,
    /// Reading the 4-byte little-endian `u32` facet count.
    ReadingFacetCount,
    /// Streaming 50-byte facet records into `QuantizedTriangleMicron`.
    StreamingFacets,
    /// Ingestion complete: all declared facets successfully parsed.
    Complete,
}

/// Errors emitted during streaming binary STL ingestion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StlParseError {
    /// Coordinate is NaN, infinity, or subnormal.
    NonFiniteCoordinate,
    /// Coordinate falls outside the physical $0.0 \dots 220.0\text{ mm}$ build volume.
    CoordinateOutOfBounds,
    /// Unexpected trailing data after the declared facet count was exhausted.
    UnexpectedTrailingData,
    /// The stream ended before the header, facet count, or all declared facets were read.
    UnexpectedEndOfFile,
}

/// Zero-allocation streaming binary STL parser with 50-byte spillover buffer.
pub struct BinaryStlStreamParser {
    pub state: StlParserState,
    pub spillover_buf: [u8; 50],
    pub spillover_len: usize,
    pub total_facets: u32,
    pub facets_parsed: u32,
    pub header_bytes_read: usize,
    pub translation_offset: [f32; 3],
    /// Pass-1 raw AABB scans may observe CAD-world coordinates before centering.
    /// Normal parsing leaves this false so quantization never clamps silently.
    raw_bounds_scan: bool,
    pub min_coords: [f32; 3],
    pub max_coords: [f32; 3],
}

impl BinaryStlStreamParser {
    pub const fn new() -> Self {
        Self {
            state: StlParserState::ReadingHeader,
            spillover_buf: [0u8; 50],
            spillover_len: 0,
            total_facets: 0,
            facets_parsed: 0,
            header_bytes_read: 0,
            translation_offset: [0.0, 0.0, 0.0],
            raw_bounds_scan: false,
            min_coords: [f32::INFINITY, f32::INFINITY, f32::INFINITY],
            max_coords: [f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY],
        }
    }

    /// Sets the 3D translation offset applied to vertices before quantization.
    #[inline(always)]
    pub fn set_translation_offset(&mut self, offset: [f32; 3]) {
        self.translation_offset = offset;
    }

    /// Enables raw CAD-world coordinates for the first, bounds-only ingest pass.
    /// The second pass must leave this disabled and set its centering offset.
    pub fn set_raw_bounds_scan(&mut self, enabled: bool) {
        self.raw_bounds_scan = enabled;
    }

    /// Computes the auto-centering bed translation offset `(x0, y0, z0)` from observed bounds.
    #[inline(always)]
    pub fn auto_centering_offset(&self) -> [f32; 3] {
        if self.min_coords[0].is_finite() && self.max_coords[0].is_finite() {
            let x0 = 110.0 - (self.min_coords[0] + self.max_coords[0]) / 2.0;
            let y0 = 110.0 - (self.min_coords[1] + self.max_coords[1]) / 2.0;
            let z0 = if self.min_coords[2] < 0.0 {
                -self.min_coords[2]
            } else {
                0.0
            };
            [x0, y0, z0]
        } else {
            [0.0, 0.0, 0.0]
        }
    }

    /// Returns `true` once all declared facets have been successfully parsed.
    #[inline(always)]
    pub fn is_complete(&self) -> bool {
        self.state == StlParserState::Complete
    }

    /// Validates that EOF occurred exactly after the declared facet records.
    pub fn finish(&self) -> Result<(), StlParseError> {
        if self.is_complete() {
            Ok(())
        } else {
            Err(StlParseError::UnexpectedEndOfFile)
        }
    }

    /// Feeds an arbitrary byte chunk into the parser, invoking `on_triangle` for each
    /// complete facet and returning the count of facets emitted from this chunk.
    pub fn feed_chunk<F>(
        &mut self,
        mut chunk: &[u8],
        mut on_triangle: F,
    ) -> Result<usize, StlParseError>
    where
        F: FnMut(QuantizedTriangleMicron),
    {
        if self.state == StlParserState::Complete && !chunk.is_empty() {
            return Err(StlParseError::UnexpectedTrailingData);
        }

        let mut count = 0usize;

        // 1. Process 80-byte header
        if self.header_bytes_read < 80 {
            let needed = 80 - self.header_bytes_read;
            let take = chunk.len().min(needed);
            self.header_bytes_read += take;
            chunk = &chunk[take..];
            if self.header_bytes_read < 80 {
                return Ok(0);
            }
            self.state = StlParserState::ReadingFacetCount;
        }

        // 2. Process 4-byte facet count
        if self.header_bytes_read < 84 {
            let needed = 84 - self.header_bytes_read;
            let take = chunk.len().min(needed);
            self.spillover_buf[self.spillover_len..self.spillover_len + take]
                .copy_from_slice(&chunk[..take]);
            self.spillover_len += take;
            self.header_bytes_read += take;
            chunk = &chunk[take..];
            if self.header_bytes_read < 84 {
                return Ok(0);
            }
            self.total_facets = u32::from_le_bytes([
                self.spillover_buf[0],
                self.spillover_buf[1],
                self.spillover_buf[2],
                self.spillover_buf[3],
            ]);
            self.spillover_len = 0;
            if self.total_facets == 0 {
                self.state = StlParserState::Complete;
                return if chunk.is_empty() {
                    Ok(0)
                } else {
                    Err(StlParseError::UnexpectedTrailingData)
                };
            }
            self.state = StlParserState::StreamingFacets;
        }

        // 3. Process 50-byte facet records
        while self.facets_parsed < self.total_facets {
            if self.spillover_len > 0 {
                let needed = 50 - self.spillover_len;
                let take = chunk.len().min(needed);
                self.spillover_buf[self.spillover_len..self.spillover_len + take]
                    .copy_from_slice(&chunk[..take]);
                self.spillover_len += take;
                chunk = &chunk[take..];

                if self.spillover_len == 50 {
                    let mut buf = [0u8; 50];
                    buf.copy_from_slice(&self.spillover_buf);
                    let tri = self.parse_facet(&buf)?;
                    self.spillover_len = 0;
                    self.facets_parsed += 1;
                    count += 1;
                    on_triangle(tri);
                } else {
                    break;
                }
            } else if chunk.len() >= 50 {
                let tri = self.parse_facet(&chunk[..50])?;
                chunk = &chunk[50..];
                self.facets_parsed += 1;
                count += 1;
                on_triangle(tri);
            } else if !chunk.is_empty() {
                self.spillover_buf[..chunk.len()].copy_from_slice(chunk);
                self.spillover_len = chunk.len();
                break;
            } else {
                break;
            }
        }

        if self.facets_parsed == self.total_facets {
            self.state = StlParserState::Complete;
            if !chunk.is_empty() {
                return Err(StlParseError::UnexpectedTrailingData);
            }
        }

        Ok(count)
    }

    #[inline(always)]
    fn parse_facet(&mut self, b: &[u8]) -> Result<QuantizedTriangleMicron, StlParseError> {
        let read_f32 = |offset: usize| -> f32 {
            f32::from_le_bytes([b[offset], b[offset + 1], b[offset + 2], b[offset + 3]])
        };
        let mut read_vertex = |offset: usize| -> Result<[f32; 3], StlParseError> {
            let x = read_f32(offset);
            let y = read_f32(offset + 4);
            let z = read_f32(offset + 8);
            for &c in &[x, y, z] {
                if !c.is_finite() {
                    return Err(StlParseError::NonFiniteCoordinate);
                }
            }
            if x < self.min_coords[0] {
                self.min_coords[0] = x;
            }
            if x > self.max_coords[0] {
                self.max_coords[0] = x;
            }
            if y < self.min_coords[1] {
                self.min_coords[1] = y;
            }
            if y > self.max_coords[1] {
                self.max_coords[1] = y;
            }
            if z < self.min_coords[2] {
                self.min_coords[2] = z;
            }
            if z > self.max_coords[2] {
                self.max_coords[2] = z;
            }

            let tx = x + self.translation_offset[0];
            let ty = y + self.translation_offset[1];
            let tz = z + self.translation_offset[2];

            if !tx.is_finite() || !ty.is_finite() || !tz.is_finite() {
                return Err(StlParseError::NonFiniteCoordinate);
            }
            // Default parsing must reject, never silently clamp into u16 fixed
            // point. Only the explicit raw first pass may observe uncentered
            // CAD-world coordinates; pass 2 validates the translated result.
            let out_of_bounds = if self.translation_offset == [0.0, 0.0, 0.0] {
                tx < 0.0 || tx > 220.0 || ty < 0.0 || ty > 220.0 || tz < 0.0 || tz > 220.0
            } else {
                tx < -0.5 || tx > 220.5 || ty < -0.5 || ty > 220.5 || tz < -0.5 || tz > 220.5
            };
            if out_of_bounds && !self.raw_bounds_scan {
                return Err(StlParseError::CoordinateOutOfBounds);
            }

            Ok([tx, ty, tz])
        };

        let v0 = read_vertex(12)?;
        let v1 = read_vertex(24)?;
        let v2 = read_vertex(36)?;
        let attr = u16::from_le_bytes([b[48], b[49]]);

        Ok(QuantizedTriangleMicron::from_mm(v0, v1, v2, attr))
    }
}

impl Default for BinaryStlStreamParser {
    fn default() -> Self {
        Self::new()
    }
}

/// Helper to serialize a slice of floating-point triangles into binary STL byte format.
pub fn write_binary_stl_buffer(triangles_mm: &[([[f32; 3]; 3], u16)], out_buf: &mut Vec<u8>) {
    // 80-byte header
    let header = [0u8; 80];
    out_buf.extend_from_slice(&header);

    // 4-byte little-endian facet count
    let count = triangles_mm.len() as u32;
    out_buf.extend_from_slice(&count.to_le_bytes());

    // 50-byte facet records
    for &(verts, attr) in triangles_mm {
        // 12-byte normal vector (0.0, 0.0, 0.0)
        out_buf.extend_from_slice(&0.0f32.to_le_bytes());
        out_buf.extend_from_slice(&0.0f32.to_le_bytes());
        out_buf.extend_from_slice(&0.0f32.to_le_bytes());

        // 3x 12-byte vertices
        for v in &verts {
            out_buf.extend_from_slice(&v[0].to_le_bytes());
            out_buf.extend_from_slice(&v[1].to_le_bytes());
            out_buf.extend_from_slice(&v[2].to_le_bytes());
        }

        // 2-byte attribute byte count
        out_buf.extend_from_slice(&attr.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn test_default() {
        let p = BinaryStlStreamParser::default();
        assert_eq!(p.state, BinaryStlStreamParser::new().state);
    }

    #[test]
    fn test_auto_centering_offset_finite() {
        let mut p = BinaryStlStreamParser::new();
        p.min_coords = [0.0, 0.0, -5.0];
        p.max_coords = [10.0, 10.0, 5.0];
        let off = p.auto_centering_offset();
        assert_eq!(off[0], 110.0 - 5.0);
        assert_eq!(off[1], 110.0 - 5.0);
        assert_eq!(off[2], 5.0);
    }

    #[test]
    fn test_auto_centering_offset_non_finite() {
        let p = BinaryStlStreamParser::new();
        let off = p.auto_centering_offset();
        assert_eq!(off, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn test_feed_chunk_empty_file() {
        // A file with 0 facets
        let mut bytes = Vec::new();
        // 80-byte header
        bytes.extend_from_slice(&[0u8; 80]);
        // 4-byte facet count = 0
        bytes.extend_from_slice(&0u32.to_le_bytes());
        let mut parser = BinaryStlStreamParser::new();
        let mut count = 0;
        for chunk in bytes.chunks(32) {
            count += parser.feed_chunk(chunk, |_| {}).unwrap();
        }
        assert!(parser.is_complete());
        assert_eq!(count, 0);
    }

    #[test]
    fn test_feed_chunk_non_finite_coordinate() {
        // Build a minimal STL with a NaN vertex
        let tri: ([[f32; 3]; 3], u16) = (
            [[f32::NAN, 0.0, 0.0], [10.0, 0.0, 0.0], [5.0, 10.0, 2.0]],
            0,
        );
        let mut stl_bytes = Vec::new();
        write_binary_stl_buffer(&[tri], &mut stl_bytes);
        let mut parser = BinaryStlStreamParser::new();
        let mut result = Ok(0);
        for chunk in stl_bytes.chunks(512) {
            result = parser.feed_chunk(chunk, |_| {});
            if result.is_err() {
                break;
            }
        }
        assert_eq!(result, Err(StlParseError::NonFiniteCoordinate));
    }

    #[test]
    fn test_feed_chunk_coordinate_out_of_bounds() {
        // Use a translation offset to trigger bounds check
        let tri: ([[f32; 3]; 3], u16) = ([[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [5.0, 10.0, 2.0]], 0);
        let mut stl_bytes = Vec::new();
        write_binary_stl_buffer(&[tri], &mut stl_bytes);
        let mut parser = BinaryStlStreamParser::new();
        parser.set_translation_offset([219.0, 0.0, 0.0]); // pushes x out of bounds
        let mut result = Ok(0);
        for chunk in stl_bytes.chunks(512) {
            result = parser.feed_chunk(chunk, |_| {});
            if result.is_err() {
                break;
            }
        }
        assert_eq!(result, Err(StlParseError::CoordinateOutOfBounds));
    }

    #[test]
    fn test_feed_chunk_spillover() {
        // Feed in 1-byte chunks to exercise spillover path
        let tri: ([[f32; 3]; 3], u16) = ([[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [5.0, 10.0, 2.0]], 0);
        let mut stl_bytes = Vec::new();
        write_binary_stl_buffer(&[tri], &mut stl_bytes);
        let mut parser = BinaryStlStreamParser::new();
        let mut total = 0;
        for chunk in stl_bytes.chunks(1) {
            let res = parser.feed_chunk(chunk, |_| {}).unwrap();
            total += res;
        }
        assert!(parser.is_complete());
        assert_eq!(total, 1);
    }

    #[test]
    fn test_finish_rejects_truncated_facets_across_chunk_splits() {
        let tri: ([[f32; 3]; 3], u16) = ([[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [5.0, 10.0, 2.0]], 0);
        let mut stl_bytes = Vec::new();
        write_binary_stl_buffer(&[tri], &mut stl_bytes);
        stl_bytes[80..84].copy_from_slice(&2u32.to_le_bytes());

        for chunk_size in [1, 7, 49, 50, 83, 84, 134] {
            let mut parser = BinaryStlStreamParser::new();
            for chunk in stl_bytes.chunks(chunk_size) {
                parser.feed_chunk(chunk, |_| {}).unwrap();
            }
            assert_eq!(parser.finish(), Err(StlParseError::UnexpectedEndOfFile));
        }
    }

    #[test]
    fn test_trailing_data_rejected_across_chunk_splits_including_zero_facets() {
        let tri: ([[f32; 3]; 3], u16) = ([[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [5.0, 10.0, 2.0]], 0);
        let one_triangle = [tri];
        for facet_count in [0, 1] {
            let triangles = if facet_count == 0 {
                &[][..]
            } else {
                &one_triangle[..]
            };
            let mut stl_bytes = Vec::new();
            write_binary_stl_buffer(triangles, &mut stl_bytes);
            stl_bytes.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef]);

            for chunk_size in [1, 7, 83, 84, 85, 134, 138] {
                let mut parser = BinaryStlStreamParser::new();
                let mut result = Ok(0);
                for chunk in stl_bytes.chunks(chunk_size) {
                    result = parser.feed_chunk(chunk, |_| {});
                    if result.is_err() {
                        break;
                    }
                }
                assert_eq!(result, Err(StlParseError::UnexpectedTrailingData));
            }
        }
    }
}
