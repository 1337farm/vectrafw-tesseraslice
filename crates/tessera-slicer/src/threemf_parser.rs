//! Streaming 3MF `/3D/3dmodel.model` XML Mesh Parser (`threemf_parser.rs`).
//!
//! Parses 3MF XML mesh payloads in `#![no_std]` without external dependencies:
//! - Extracts `<vertex x="..." y="..." z="..." />` into a compact vertex table.
//! - Extracts `<triangle v1="..." v2="..." v3="..." />` into `QuantizedTriangleMicron` ($4\ \mu\text{m}$ resolution).
//! - Feeds triangles directly into `IngestVault::pass1_tally_triangle` for out-of-core radix bucket sorting.
//! - Handles XML chunks straddling tag boundaries seamlessly via a streaming tag buffer.

extern crate alloc;
use crate::ingest_vault::{IngestVault, QuantizedTriangleMicron};
use alloc::vec::Vec;

/// Errors emitted during 3MF XML parsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreeMfParseError {
    InvalidCoordinate,
    InvalidIndex,
    IndexOutOfBounds,
    Utf8Error,
    /// A translated vertex fell outside the $0 \dots 220\text{ mm}$ build envelope.
    CoordinateOutOfBounds,
    /// An unterminated tag grew past the 4 KiB cap (SLC-02).
    TagTooLong,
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
            // SECURITY (SLC-01): untrusted exponent digits overflow i32
            // (panic in debug/wasm, silent wrap in release). Clamp instead.
            exp = exp
                .saturating_mul(10)
                .saturating_add((bytes[i] - b'0') as i32);
            if exp > 1000 {
                exp = 1000;
                break;
            }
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
        if !b.is_ascii_digit() {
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
                && (bytes[j] == b' ' || bytes[j] == b'\t' || bytes[j] == b'\r' || bytes[j] == b'\n')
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
    /// Translation offset applied to vertices before quantization (auto-centering).
    pub translation_offset: [f32; 3],
    /// Raw (pre-translation) observed vertex bounds for Pass-1 AABB scanning.
    pub min_coords: [f32; 3],
    pub max_coords: [f32; 3],
    tag_buffer: Vec<u8>,
    inside_tag: bool,
}

impl ThreeMfXmlStreamParser {
    pub const fn new() -> Self {
        Self {
            vertices: Vec::new(),
            triangles_parsed: 0,
            translation_offset: [0.0, 0.0, 0.0],
            min_coords: [f32::INFINITY, f32::INFINITY, f32::INFINITY],
            max_coords: [f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY],
            tag_buffer: Vec::new(),
            inside_tag: false,
        }
    }

    /// Sets the 3D translation offset applied to vertices before quantization.
    #[inline(always)]
    pub fn set_translation_offset(&mut self, offset: [f32; 3]) {
        self.translation_offset = offset;
    }

    /// Computes the auto-centering bed translation offset `(x0, y0, z0)` from the raw
    /// observed vertex bounds, mirroring `BinaryStlStreamParser::auto_centering_offset`.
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
                        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                            return Err(ThreeMfParseError::InvalidCoordinate);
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

                        // If a non-zero translation offset is set (auto-centering pass 2),
                        // enforce the physical build envelope before quantization.
                        if self.translation_offset != [0.0, 0.0, 0.0] {
                            for p in [p0, p1, p2] {
                                let tx = p[0] + self.translation_offset[0];
                                let ty = p[1] + self.translation_offset[1];
                                let tz = p[2] + self.translation_offset[2];
                                if tx < -0.5
                                    || tx > 220.5
                                    || ty < -0.5
                                    || ty > 220.5
                                    || tz < -0.5
                                    || tz > 220.5
                                {
                                    return Err(ThreeMfParseError::CoordinateOutOfBounds);
                                }
                            }
                        }

                        let tri = QuantizedTriangleMicron::from_mm_with_offset(
                            p0,
                            p1,
                            p2,
                            0,
                            self.translation_offset,
                        );

                        on_triangle(tri);
                        self.triangles_parsed += 1;
                        count += 1;
                    }
                    self.tag_buffer.clear();
                }
            } else if self.inside_tag {
                // SECURITY (SLC-02): cap the tag buffer — an unterminated "<"
                // must not grow it to the size of the whole input (OOM).
                if self.tag_buffer.len() >= 4096 {
                    return Err(ThreeMfParseError::TagTooLong);
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_f32_no_std() {
        assert_eq!(parse_f32_no_std(""), None);
        assert_eq!(parse_f32_no_std("abc"), None);
        assert_eq!(parse_f32_no_std("  "), None);
        assert_eq!(parse_f32_no_std("-42.5"), Some(-42.5));
        assert_eq!(parse_f32_no_std("+2.75"), Some(2.75));
        assert_eq!(parse_f32_no_std("100"), Some(100.0));
        assert_eq!(parse_f32_no_std("  1.5  "), Some(1.5));
        // exponent
        assert_eq!(parse_f32_no_std("1e3"), Some(1000.0));
        assert_eq!(parse_f32_no_std("1E-2"), Some(0.01));
        assert_eq!(parse_f32_no_std("2.5e+1"), Some(25.0));
        // fraction only
        assert_eq!(parse_f32_no_std(".5"), Some(0.5));
        // negative exponent with overflow clamp
        let v = parse_f32_no_std("1e40");
        assert!(v.is_some());
    }

    #[test]
    fn test_parse_usize_no_std() {
        assert_eq!(parse_usize_no_std(""), None);
        assert_eq!(parse_usize_no_std("abc"), None);
        assert_eq!(parse_usize_no_std("123"), Some(123));
        assert_eq!(parse_usize_no_std("  42  "), Some(42));
        // overflow
        assert!(parse_usize_no_std("999999999999999999999999").is_none());
    }

    #[test]
    fn test_extract_attribute() {
        let tag = r#"<vertex x="1.0" y='2.0' z = 3.0 />"#;
        assert_eq!(extract_attribute(tag, "x"), Some("1.0"));
        assert_eq!(extract_attribute(tag, "y"), Some("2.0"));
        // z= 3.0 without quotes -> None (requires quote)
        assert_eq!(extract_attribute(tag, "z"), None);
        assert_eq!(extract_attribute(r#"<v x="a" y="b"/>"#, "missing"), None);
    }

    #[test]
    fn test_feed_chunk_vertex_and_triangle() {
        let xml = r#"<mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/><vertex x="0" y="10" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh>"#;
        let mut parser = ThreeMfXmlStreamParser::new();
        let mut tris = Vec::new();
        let count = parser.feed_chunk(xml.as_bytes(), |t| tris.push(t)).unwrap();
        assert_eq!(count, 1);
        assert_eq!(parser.vertices.len(), 3);
        assert_eq!(parser.triangles_parsed, 1);
        assert_eq!(tris.len(), 1);
    }

    #[test]
    fn test_feed_chunk_index_out_of_bounds() {
        let xml = r#"<mesh><vertices><vertex x="0" y="0" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh>"#;
        let mut parser = ThreeMfXmlStreamParser::new();
        let res = parser.feed_chunk(xml.as_bytes(), |_| {});
        assert_eq!(res, Err(ThreeMfParseError::IndexOutOfBounds));
    }

    #[test]
    fn test_feed_chunk_invalid_coordinate() {
        let xml = r#"<mesh><vertices><vertex x="abc" y="0" z="0"/></vertices></mesh>"#;
        let mut parser = ThreeMfXmlStreamParser::new();
        let res = parser.feed_chunk(xml.as_bytes(), |_| {});
        assert_eq!(res, Err(ThreeMfParseError::InvalidCoordinate));
    }

    #[test]
    fn test_feed_chunk_invalid_index() {
        let xml = r#"<mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/></vertices><triangles><triangle v1="a" v2="1" v3="2"/></triangles></mesh>"#;
        let mut parser = ThreeMfXmlStreamParser::new();
        let res = parser.feed_chunk(xml.as_bytes(), |_| {});
        assert_eq!(res, Err(ThreeMfParseError::InvalidIndex));
    }

    #[test]
    fn test_feed_chunk_utf8_error() {
        let mut parser = ThreeMfXmlStreamParser::new();
        let bad = b"<vertex x=\"\xff\" y=\"0\" z=\"0\"/>";
        let res = parser.feed_chunk(bad, |_| {});
        assert_eq!(res, Err(ThreeMfParseError::Utf8Error));
    }

    #[test]
    fn test_feed_chunk_to_vault_and_parse_model_xml() {
        let xml = r#"<mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/><vertex x="0" y="10" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh>"#;
        let mut parser = ThreeMfXmlStreamParser::new();
        let mut vault = IngestVault::new();
        let count = parser
            .feed_chunk_to_vault(xml.as_bytes(), &mut vault)
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(vault.total_triangles, 1);

        let mut parser2 = ThreeMfXmlStreamParser::new();
        let mut vault2 = IngestVault::new();
        let count2 = parser2.parse_model_xml(xml, &mut vault2).unwrap();
        assert_eq!(count2, 1);
    }

    #[test]
    fn test_streaming_chunks_straddling_tags() {
        let xml = r#"<mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/><vertex x="0" y="10" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh>"#;
        let mut parser = ThreeMfXmlStreamParser::new();
        let mut tris = Vec::new();
        // Feed in small chunks
        for chunk in xml.as_bytes().chunks(7) {
            let _ = parser.feed_chunk(chunk, |t| tris.push(t)).unwrap();
        }
        assert_eq!(tris.len(), 1);
        assert_eq!(parser.vertices.len(), 3);
    }

    #[test]
    fn test_default() {
        let p = ThreeMfXmlStreamParser::default();
        assert!(p.vertices.is_empty());
        assert_eq!(p.triangles_parsed, 0);
    }

    #[test]
    fn test_mesh_prefix_tag() {
        let xml = r#"<mesh><mesh:vertex x="0" y="0" z="0"/><mesh:vertex x="10" y="0" z="0"/><mesh:vertex x="0" y="10" z="0"/><mesh:triangle v1="0" v2="1" v3="2"/></mesh>"#;
        let mut parser = ThreeMfXmlStreamParser::new();
        let count = parser.feed_chunk(xml.as_bytes(), |_| {}).unwrap();
        assert_eq!(count, 1);
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;
    use alloc::vec;

    /// SLC-01: a huge exponent must not overflow i32 (panic in debug/wasm).
    #[test]
    fn huge_exponent_is_clamped_not_panic() {
        let v = parse_f32_no_std("1e99999999999").unwrap();
        assert!(
            v.is_finite() && v > 1e37,
            "clamped to ~1e38, no overflow: {v}"
        );
        let v = parse_f32_no_std("1e-99999999999").unwrap();
        assert!(
            v >= 0.0 && v < 1e-37,
            "clamped toward zero, no overflow: {v}"
        );
        assert_eq!(parse_f32_no_std("1.5e3"), Some(1500.0));
    }

    /// SLC-02: an unterminated tag must hit the 4 KiB cap, not grow unbounded.
    #[test]
    fn unterminated_tag_hits_cap() {
        let mut p = ThreeMfXmlStreamParser::new();
        let mut chunk = vec![b'<'];
        chunk.extend_from_slice(&[b'a'; 8192]);
        let r = p.feed_chunk(&chunk, |_| {});
        assert!(
            matches!(r, Err(ThreeMfParseError::TagTooLong)),
            "got {:?}",
            r
        );
    }
}
