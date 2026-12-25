//! Compile-time font atlas generator for vectra-ui.
//!
//! Rasterizes the printable ASCII range (0x20..=0x7E) of Intel One Mono into a
//! fixed 8x14 pixel cell grid and emits it as a 4-bit alpha atlas: two pixels
//! per byte, 56 bytes per glyph, 95 glyphs => 5320 bytes total.

use rusttype::{Font, Scale};
use std::env;
use std::fs::File;
use std::io::Write;
use std::path::Path;

/// Pixel width of a single glyph cell.
const CELL_W: u32 = 8;
/// Pixel height of a single glyph cell.
const CELL_H: u32 = 14;
/// Baseline position within the cell: ascenders occupy rows 0..=11,
/// descenders extend into rows 11..14.
const BASELINE_Y: f32 = 11.0;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=fonts/IntelOneMono-Regular.ttf");
    println!("cargo:rerun-if-changed=build.rs");

    let out_dir = env::var("OUT_DIR")?;
    let dest_path = Path::new(&out_dir).join("intel_one_mono_atlas.rs");
    let mut f = File::create(&dest_path)?;

    let font_data = include_bytes!("fonts/IntelOneMono-Regular.ttf");
    let font = Font::try_from_bytes(font_data as &[u8]).ok_or("Error constructing Font")?;

    // Uniform scale for the 14px cell height.
    let scale = Scale { x: 14.0, y: 14.0 };

    // 95 printable chars x 8x14 pixels / 2 pixels per byte = 5320 bytes.
    let mut atlas = Vec::with_capacity(95 * 56);

    for ch_code in 0x20..=0x7E {
        let ch = ch_code as u8 as char;
        let glyph = font.glyph(ch).scaled(scale).positioned(rusttype::Point {
            x: 0.0,
            y: BASELINE_Y,
        });

        let mut bitmap = vec![0u8; (CELL_W * CELL_H) as usize];

        if let Some(bb) = glyph.pixel_bounding_box() {
            glyph.draw(|x, y, v| {
                // `draw` yields coordinates relative to the bounding box; shift
                // by bb.min to get coordinates relative to the cell origin.
                let x = x as i32 + bb.min.x;
                let y = y as i32 + bb.min.y;
                if x >= 0 && (x as u32) < CELL_W && y >= 0 && (y as u32) < CELL_H {
                    // Map rusttype's 0.0..=1.0 coverage to 4-bit alpha (0..=15).
                    let val = (v * 15.0).round() as u8;
                    bitmap[(y * CELL_W as i32 + x) as usize] = val.min(15);
                }
            });
        }

        // Pack 2 4-bit alpha values per byte.
        for chunk in bitmap.as_chunks::<2>().0 {
            let p0 = chunk[0] & 0x0F;
            let p1 = chunk[1] & 0x0F;
            let packed = (p0 << 4) | p1;
            atlas.push(packed);
        }
    }

    assert_eq!(atlas.len(), 95 * 56);

    writeln!(f, "pub const INTEL_ONE_MONO_ATLAS: [u8; {}] = [", 95 * 56)?;
    for byte in atlas {
        writeln!(f, "    0x{:02X},", byte)?;
    }
    writeln!(f, "];")?;
    Ok(())
}
