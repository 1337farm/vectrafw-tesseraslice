//! Streaming 3MF `/3D/3dmodel.model` XML Mesh Parser (`threemf_parser.rs`).
//!
//! Parses 3MF XML mesh payloads in `#![no_std]` without external dependencies:
//! - Extracts `<vertex x="..." y="..." z="..." />` into a compact vertex table.
//! - Extracts `<triangle v1="..." v2="..." v3="..." />` into `QuantizedTriangleMicron` ($4\ \mu\text{m}$ resolution).
//! - Feeds triangles directly into `IngestVault::pass1_tally_triangle` for out-of-core radix bucket sorting.
//! - Handles XML chunks straddling tag boundaries seamlessly via a streaming tag buffer.

extern crate alloc;
use alloc::vec::Vec;
use crate::ingest_vault::{IngestVault, QuantizedTriangleMicron};

/// Errors emitted during 3MF XML parsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreeMfParseError {
    InvalidCoordinate,
    InvalidIndex,
    IndexOutOfBounds,
    Utf8Error,
}

/// Standalone `#![no_std]` ASCII float parser.
pub fn parse_f32_no_std(s: &str) -> Option<f32> {
    let bytes = s.trim().as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut i = 0;
    let mut neg = false;
    if bytes[0] == b'-' {
        neg = true;
        i += 1;
    } else if bytes[0] == b'+' {
        i += 1;
    }
    let mut int_val = 0.0f32;
    let mut has_digits = false;
    while i < bytes.len() && bytes[i] >= b'0' && bytes[i] <= b'9' {
        int_val = int_val * 10.0 + (bytes[i] - b'0') as f32;
        has_digits = true;
        i += 1;
    }
    let mut frac_val = 0.0f32;
    let mut frac_div = 1.0f32;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i] >= b'0' && bytes[i] <= b'9' {
            frac_val = frac_val * 10.0 + (bytes[i] - b'0') as f32;
            frac_div *= 10.0;
            has_digits = true;
            i += 1;
        }
    }
    if !has_digits {
        return None;
    }
    let mut val = int_val + (frac_val / frac_div);
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        let mut exp_neg = false;
        if i < bytes.len() && bytes[i] == b'-' {
            exp_neg = true;
            i += 1;
        } else if i < bytes.len() && bytes[i] == b'+' {
            i += 1;
        }
        let mut exp = 0i32;
        while i < bytes.len() && bytes[i] >= b'0' && bytes[i] <= b'9' {
            exp = exp * 10 + (bytes[i] - b'0') as i32;
            i += 1;
        }
        let mut factor = 1.0f32;
        for _ in 0..exp.min(38) {
            factor *= 10.0;
        }
        if exp_neg {
            val /= factor;
        } else {
            val *= factor;
        }
    }
    if neg {
        Some(-val)
    } else {
        Some(val)
    }
}

/// Standalone `#![no_std]` ASCII integer parser.
pub fn parse_usize_no_std(s: &str) -> Option<usize> {
    let bytes = s.trim().as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut val = 0usize;
    for &b in bytes {
        if b < b'0' || b > b'9' {
            return None;
        }
        val = val.checked_mul(10)?.checked_add((b - b'0') as usize)?;
    }
    Some(val)
}

/// Extracts the attribute value for `key` in an XML tag string `<tag key="value"...>`.
pub fn extract_attribute<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let key_bytes = key.as_bytes();
    let mut i = 0;
    while i + key_bytes.len() < bytes.len() {
        if &bytes[i..i + key_bytes.len()] == key_bytes {
            let mut j = i + key_bytes.len();
            while j < bytes.len()
                && (bytes[j] == b' '
                    || bytes[j] == b'\t'
                    || bytes[j] == b'\r'
                    || bytes[j] == b'\n')
            {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'=' {
                j += 1;
                while j < bytes.len()
                    && (bytes[j] == b' '
                        || bytes[j] == b'\t'
                        || bytes[j] == b'\r'
                        || bytes[j] == b'\n')
                {
                    j += 1;
                }
                if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let quote = bytes[j];
                    let val_start = j + 1;
                    let mut val_end = val_start;
                    while val_end < bytes.len() && bytes[val_end] != quote {
                        val_end += 1;
                    }
                    if val_end <= bytes.len() {
                        return core::str::from_utf8(&bytes[val_start..val_end]).ok();
                    }
                }
            }
        }
        i += 1;
    }
    None
}

/// Out-of-core streaming 3MF `/3D/3dmodel.model` XML mesh parser.
pub struct ThreeMfXmlStreamParser {
    pub vertices: Vec<[f32; 3]>,
    pub triangles_parsed: usize,
    tag_buffer: Vec<u8>,
    inside_tag: bool,
}

impl ThreeMfXmlStreamParser {
    pub const fn new() -> Self {
        Self {
            vertices: Vec::new(),
            triangles_parsed: 0,
            tag_buffer: Vec::new(),
            inside_tag: false,
        }
    }

    /// Feeds an arbitrary byte chunk into the parser, invoking `on_triangle` for each
    /// parsed triangle and returning the count of triangles parsed in this chunk.
    pub fn feed_chunk<F>(
        &mut self,
        chunk: &[u8],
        mut on_triangle: F,
    ) -> Result<usize, ThreeMfParseError>
    where
        F: FnMut(QuantizedTriangleMicron),
    {
        let mut count = 0;
        for &b in chunk {
            if b == b'<' {
                self.inside_tag = true;
                self.tag_buffer.clear();
                self.tag_buffer.push(b);
            } else if b == b'>' {
                if self.inside_tag {
                    self.tag_buffer.push(b);
                    self.inside_tag = false;

                    let tag_str = core::str::from_utf8(&self.tag_buffer)
                        .map_err(|_| ThreeMfParseError::Utf8Error)?;
                    let trimmed = tag_str.trim();

                    if trimmed.starts_with("<vertex ")
                        || trimmed.starts_with("<vertex\t")
                        || trimmed.starts_with("<mesh:vertex ")
                    {
                        let x = extract_attribute(trimmed, "x")
                            .and_then(parse_f32_no_std)
                            .ok_or(ThreeMfParseError::InvalidCoordinate)?;
                        let y = extract_attribute(trimmed, "y")
                            .and_then(parse_f32_no_std)
                            .ok_or(ThreeMfParseError::InvalidCoordinate)?;
                        let z = extract_attribute(trimmed, "z")
                            .and_then(parse_f32_no_std)
                            .ok_or(ThreeMfParseError::InvalidCoordinate)?;
                        self.vertices.push([x, y, z]);
                    } else if trimmed.starts_with("<triangle ")
                        || trimmed.starts_with("<triangle\t")
                        || trimmed.starts_with("<mesh:triangle ")
                    {
                        let v1 = extract_attribute(trimmed, "v1")
                            .and_then(parse_usize_no_std)
                            .ok_or(ThreeMfParseError::InvalidIndex)?;
                        let v2 = extract_attribute(trimmed, "v2")
                            .and_then(parse_usize_no_std)
                            .ok_or(ThreeMfParseError::InvalidIndex)?;
                        let v3 = extract_attribute(trimmed, "v3")
                            .and_then(parse_usize_no_std)
                            .ok_or(ThreeMfParseError::InvalidIndex)?;

                        if v1 >= self.vertices.len()
                            || v2 >= self.vertices.len()
                            || v3 >= self.vertices.len()
                        {
                            return Err(ThreeMfParseError::IndexOutOfBounds);
                        }

                        let p0 = self.vertices[v1];
                        let p1 = self.vertices[v2];
                        let p2 = self.vertices[v3];
                        let tri = QuantizedTriangleMicron::from_mm(p0, p1, p2, 0);

                        on_triangle(tri);
                        self.triangles_parsed += 1;
                        count += 1;
                    }
                    self.tag_buffer.clear();
                }
            } else if self.inside_tag {
                self.tag_buffer.push(b);
            }
        }
        Ok(count)
    }

    /// Feeds a chunk and tallies parsed triangles directly into `vault`.
    pub fn feed_chunk_to_vault(
        &mut self,
        chunk: &[u8],
        vault: &mut IngestVault,
    ) -> Result<usize, ThreeMfParseError> {
        self.feed_chunk(chunk, |tri| {
            vault.pass1_tally_triangle(&tri);
        })
    }

    /// Convenience method to parse an entire XML model string and tally into `vault`.
    pub fn parse_model_xml(
        &mut self,
        xml: &str,
        vault: &mut IngestVault,
    ) -> Result<usize, ThreeMfParseError> {
        self.feed_chunk_to_vault(xml.as_bytes(), vault)
    }
}

impl Default for ThreeMfXmlStreamParser {
    fn default() -> Self {
        Self::new()
    }
}
