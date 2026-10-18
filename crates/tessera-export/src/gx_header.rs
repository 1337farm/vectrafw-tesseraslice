//! Flashforge `.gx` (XGCODE) File Builder & Parser (`gx_header.rs`).
//!
//! # Format Specifications & Assumptions for Flashforge Adventurer 5M (AD5M)
//!
//! Flashforge touchscreen 3D printers (including the Adventurer series and Dreamer/Finder)
//! expect `.gx` container files rather than bare `.gcode` scripts. The format combines:
//! 1. ASCII `xgcode 1.0` signature and metadata comment lines:
//!    - `; total layer: <u32>`
//!    - `; filament_diameter: <f32>`
//!    - `; nozzle_temperature: <u16>`
//!    - `; bed_temperature: <u16>`
//!    - `; print time: <u32>` (in seconds)
//!    - `; filament used: <f32>` (in millimeters)
//! 2. A 32-bit little-endian binary offset block indicating:
//!    - `bmp_offset`: byte offset where the 80x60 thumbnail bitmap begins.
//!    - `gcode_offset`: byte offset where the printable G-code text begins.
//!    - Print statistics: print time (s), filament length (mm), nozzle temp (°C), bed temp (°C).
//! 3. 80x60 16-bit RGB565 bitmap thumbnail slot ($80 \times 60 \times 2 = 9600\text{ bytes}$).
//! 4. Plaintext G-code instructions commencing at `gcode_offset`.

extern crate alloc;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// Width of standard Flashforge touchscreen thumbnail in pixels.
pub const GX_THUMBNAIL_WIDTH: usize = 80;
/// Height of standard Flashforge touchscreen thumbnail in pixels.
pub const GX_THUMBNAIL_HEIGHT: usize = 60;
/// Total byte size of uncompressed 80x60 16-bit RGB565 bitmap.
pub const GX_RGB565_THUMBNAIL_SIZE: usize = GX_THUMBNAIL_WIDTH * GX_THUMBNAIL_HEIGHT * 2; // 9600 bytes
/// Magic signature string identifying a Flashforge xgcode file.
pub const GX_MAGIC_SIGNATURE: &str = "xgcode 1.0";

/// Errors encountered while parsing a `.gx` file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GxError {
    InvalidMagic,
    Truncated,
    InvalidOffsets,
    MissingField(&'static str),
    MalformedNumber,
}

/// Metadata and embedded thumbnail header for a Flashforge `.gx` container.
#[derive(Clone, Debug, PartialEq)]
pub struct GxHeader {
    pub total_layers: u32,
    pub filament_diameter_mm: f32,
    pub nozzle_temperature_c: u16,
    pub bed_temperature_c: u16,
    pub print_time_s: u32,
    pub filament_used_mm: f32,
    pub bmp_offset: u32,
    pub gcode_offset: u32,
    pub thumbnail_rgb565: Vec<u8>,
}

impl Default for GxHeader {
    fn default() -> Self {
        Self {
            total_layers: 1,
            filament_diameter_mm: 1.75,
            nozzle_temperature_c: 215,
            bed_temperature_c: 60,
            print_time_s: 0,
            filament_used_mm: 0.0,
            bmp_offset: 0,
            gcode_offset: 0,
            thumbnail_rgb565: vec![0u8; GX_RGB565_THUMBNAIL_SIZE],
        }
    }
}

impl GxHeader {
    /// Constructs a new `GxHeader` with the specified print metadata.
    pub fn new(
        total_layers: u32,
        filament_diameter_mm: f32,
        nozzle_temp_c: u16,
        bed_temp_c: u16,
        print_time_s: u32,
        filament_used_mm: f32,
    ) -> Self {
        Self {
            total_layers,
            filament_diameter_mm,
            nozzle_temperature_c: nozzle_temp_c,
            bed_temperature_c: bed_temp_c,
            print_time_s,
            filament_used_mm,
            bmp_offset: 0,
            gcode_offset: 0,
            thumbnail_rgb565: vec![0u8; GX_RGB565_THUMBNAIL_SIZE],
        }
    }

    /// Sets the 80x60 RGB565 thumbnail payload.
    pub fn set_thumbnail(&mut self, rgb565_bytes: &[u8]) {
        if rgb565_bytes.len() == GX_RGB565_THUMBNAIL_SIZE {
            self.thumbnail_rgb565 = rgb565_bytes.to_vec();
        } else {
            let mut buf = vec![0u8; GX_RGB565_THUMBNAIL_SIZE];
            let copy_len = rgb565_bytes.len().min(GX_RGB565_THUMBNAIL_SIZE);
            buf[..copy_len].copy_from_slice(&rgb565_bytes[..copy_len]);
            self.thumbnail_rgb565 = buf;
        }
    }

    /// Generates a test 80x60 RGB565 thumbnail filled with an RGB color.
    pub fn make_solid_test_thumbnail(r: u8, g: u8, b: u8) -> Vec<u8> {
        let r5 = (r >> 3) as u16;
        let g6 = (g >> 2) as u16;
        let b5 = (b >> 3) as u16;
        let rgb565 = (r5 << 11) | (g6 << 5) | b5;
        let lo = (rgb565 & 0xFF) as u8;
        let hi = ((rgb565 >> 8) & 0xFF) as u8;

        let mut buf = vec![0u8; GX_RGB565_THUMBNAIL_SIZE];
        for chunk in buf.chunks_exact_mut(2) {
            chunk[0] = lo;
            chunk[1] = hi;
        }
        buf
    }

    /// Builds the complete binary `.gx` file containing header, metadata, thumbnail, and G-code text.
    pub fn build_gx(&mut self, gcode: &str) -> Vec<u8> {
        let mut out = Vec::new();

        // 1. Text header lines
        let text_header = format!(
            "{}\n; total layer: {}\n; filament_diameter: {:.2}\n; nozzle_temperature: {}\n; bed_temperature: {}\n; print time: {}\n; filament used: {:.1}\n",
            GX_MAGIC_SIGNATURE,
            self.total_layers,
            self.filament_diameter_mm,
            self.nozzle_temperature_c,
            self.bed_temperature_c,
            self.print_time_s,
            self.filament_used_mm,
        );
        out.extend_from_slice(text_header.as_bytes());

        // 2. Binary offset & metadata table (32 bytes)
        // Ensure table aligns to 4 bytes
        let pad = (4 - (out.len() % 4)) % 4;
        for _ in 0..pad {
            out.push(0x00);
        }

        let table_start = out.len();
        let bmp_offset = table_start + 32;
        let gcode_offset = bmp_offset + GX_RGB565_THUMBNAIL_SIZE;

        self.bmp_offset = bmp_offset as u32;
        self.gcode_offset = gcode_offset as u32;

        // Binary fields (32 bytes):
        // [0..4]   magic marker 0x58473031 ('10GX')
        out.extend_from_slice(&0x58473031u32.to_le_bytes());
        // [4..8]   bmp_offset
        out.extend_from_slice(&self.bmp_offset.to_le_bytes());
        // [8..12]  gcode_offset
        out.extend_from_slice(&self.gcode_offset.to_le_bytes());
        // [12..16] print_time_s
        out.extend_from_slice(&self.print_time_s.to_le_bytes());
        // [16..20] filament_used_mm as u32
        let fil_mm_u32 = self.filament_used_mm as u32;
        out.extend_from_slice(&fil_mm_u32.to_le_bytes());
        // [20..22] total_layers as u16
        out.extend_from_slice(&(self.total_layers as u16).to_le_bytes());
        // [22..24] nozzle_temp as u16
        out.extend_from_slice(&self.nozzle_temperature_c.to_le_bytes());
        // [24..26] bed_temp as u16
        out.extend_from_slice(&self.bed_temperature_c.to_le_bytes());
        // [26..28] reserved
        out.extend_from_slice(&0u16.to_le_bytes());
        // [28..32] gcode length
        let gcode_len = gcode.len() as u32;
        out.extend_from_slice(&gcode_len.to_le_bytes());

        // 3. 80x60 RGB565 Thumbnail slot (9600 bytes)
        assert_eq!(out.len(), self.bmp_offset as usize);
        if self.thumbnail_rgb565.len() == GX_RGB565_THUMBNAIL_SIZE {
            out.extend_from_slice(&self.thumbnail_rgb565);
        } else {
            out.resize(out.len() + GX_RGB565_THUMBNAIL_SIZE, 0);
        }

        // 4. Raw printable G-code text
        assert_eq!(out.len(), self.gcode_offset as usize);
        out.extend_from_slice(gcode.as_bytes());

        out
    }

    /// Parses a Flashforge `.gx` file buffer, extracting metadata, thumbnail slot, and validating offsets.
    pub fn parse(bytes: &[u8]) -> Result<(Self, String), GxError> {
        if bytes.len() < 32 {
            return Err(GxError::Truncated);
        }

        let magic_bytes = GX_MAGIC_SIGNATURE.as_bytes();
        if bytes.len() < magic_bytes.len() || &bytes[..magic_bytes.len()] != magic_bytes {
            return Err(GxError::InvalidMagic);
        }

        // Find end of text header by looking for binary table marker 0x58473031
        let mut marker_idx = None;
        for i in 0..bytes.len().saturating_sub(4) {
            if bytes[i..i + 4] == 0x58473031u32.to_le_bytes() {
                marker_idx = Some(i);
                break;
            }
        }

        let marker_pos = marker_idx.ok_or(GxError::Truncated)?;
        let text_part = core::str::from_utf8(&bytes[..marker_pos]).map_err(|_| GxError::InvalidMagic)?;

        // Parse key-value metadata comments
        let total_layers = Self::parse_comment_u32(text_part, "total layer")?;
        let filament_diameter = Self::parse_comment_f32(text_part, "filament_diameter")?;
        let nozzle_temp = Self::parse_comment_u16(text_part, "nozzle_temperature")?;
        let bed_temp = Self::parse_comment_u16(text_part, "bed_temperature")?;
        let print_time = Self::parse_comment_u32(text_part, "print time")?;
        let filament_used = Self::parse_comment_f32(text_part, "filament used")?;

        // Read binary section
        if bytes.len() < marker_pos + 32 {
            return Err(GxError::Truncated);
        }
        let b = &bytes[marker_pos..marker_pos + 32];
        let bmp_offset = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
        let gcode_offset = u32::from_le_bytes([b[8], b[9], b[10], b[11]]) as usize;

        if bmp_offset > bytes.len() || gcode_offset > bytes.len() || gcode_offset < bmp_offset {
            return Err(GxError::InvalidOffsets);
        }

        if bytes.len() < bmp_offset + GX_RGB565_THUMBNAIL_SIZE {
            return Err(GxError::Truncated);
        }

        let thumbnail_rgb565 = bytes[bmp_offset..bmp_offset + GX_RGB565_THUMBNAIL_SIZE].to_vec();
        let gcode_str = core::str::from_utf8(&bytes[gcode_offset..])
            .map_err(|_| GxError::MalformedNumber)?
            .to_string();

        let header = Self {
            total_layers,
            filament_diameter_mm: filament_diameter,
            nozzle_temperature_c: nozzle_temp,
            bed_temperature_c: bed_temp,
            print_time_s: print_time,
            filament_used_mm: filament_used,
            bmp_offset: bmp_offset as u32,
            gcode_offset: gcode_offset as u32,
            thumbnail_rgb565,
        };

        Ok((header, gcode_str))
    }

    fn parse_comment_u32(text: &str, key: &'static str) -> Result<u32, GxError> {
        for line in text.lines() {
            let line_trimmed = line.trim();
            if let Some(rest) = line_trimmed.strip_prefix(';') {
                if let Some(val_str) = rest.trim().strip_prefix(key) {
                    if let Some(val) = val_str.trim().strip_prefix(':') {
                        return val.trim().parse::<u32>().map_err(|_| GxError::MalformedNumber);
                    }
                }
            }
        }
        Err(GxError::MissingField(key))
    }

    fn parse_comment_u16(text: &str, key: &'static str) -> Result<u16, GxError> {
        Self::parse_comment_u32(text, key).map(|v| v as u16)
    }

    fn parse_comment_f32(text: &str, key: &'static str) -> Result<f32, GxError> {
        for line in text.lines() {
            let line_trimmed = line.trim();
            if let Some(rest) = line_trimmed.strip_prefix(';') {
                if let Some(val_str) = rest.trim().strip_prefix(key) {
                    if let Some(val) = val_str.trim().strip_prefix(':') {
                        return val.trim().parse::<f32>().map_err(|_| GxError::MalformedNumber);
                    }
                }
            }
        }
        Err(GxError::MissingField(key))
    }
}
