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
use alloc::vec::Vec;
use crate::ingest_vault::QuantizedTriangleMicron;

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
}

/// Zero-allocation streaming binary STL parser with 50-byte spillover buffer.
pub struct BinaryStlStreamParser {
    pub state: StlParserState,
    pub spillover_buf: [u8; 50],
    pub spillover_len: usize,
    pub total_facets: u32,
    pub facets_parsed: u32,
    pub header_bytes_read: usize,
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
        }
    }

    /// Returns `true` once all declared facets have been successfully parsed.
    #[inline(always)]
    pub fn is_complete(&self) -> bool {
        self.state == StlParserState::Complete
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
                return Ok(0);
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
                    let tri = Self::parse_facet(&self.spillover_buf)?;
                    self.spillover_len = 0;
                    self.facets_parsed += 1;
                    count += 1;
                    on_triangle(tri);
                } else {
                    break;
                }
            } else if chunk.len() >= 50 {
                let tri = Self::parse_facet(&chunk[..50])?;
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
        }

        Ok(count)
    }

    #[inline(always)]
    fn parse_facet(b: &[u8]) -> Result<QuantizedTriangleMicron, StlParseError> {
        let read_f32 = |offset: usize| -> f32 {
            f32::from_le_bytes([b[offset], b[offset + 1], b[offset + 2], b[offset + 3]])
        };
        let read_vertex = |offset: usize| -> Result<[f32; 3], StlParseError> {
            let x = read_f32(offset);
            let y = read_f32(offset + 4);
            let z = read_f32(offset + 8);
            for &c in &[x, y, z] {
                if !c.is_finite() {
                    return Err(StlParseError::NonFiniteCoordinate);
                }
                if c < 0.0 || c > 220.0 {
                    return Err(StlParseError::CoordinateOutOfBounds);
                }
            }
            Ok([x, y, z])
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
pub fn write_binary_stl_buffer(
    triangles_mm: &[([[f32; 3]; 3], u16)],
    out_buf: &mut Vec<u8>,
) {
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
