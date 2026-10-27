use rusttype::{Font, Scale};
use std::env;
use std::fs::File;
use std::io::Write;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=IntelOneMono-Regular.ttf");
    println!("cargo:rerun-if-changed=build.rs");

    let out_dir = env::var("OUT_DIR").unwrap();
    let dest_path = Path::new(&out_dir).join("intel_one_mono_atlas.rs");
    let mut f = File::create(&dest_path).unwrap();

    let font_data = include_bytes!("IntelOneMono-Regular.ttf");
    let font = Font::try_from_bytes(font_data as &[u8]).expect("Error constructing Font");

    // Desired grid: 8x14
    let height = 14.0;
    // Scale is uniform, so set scale based on desired height. We might need to tweak this to fit 8x14.
    // IntelOneMono is a monospaced font. Let's start with scale y=14.0, x=14.0 and adjust if needed,
    // or just let rusttype lay it out.
    // Since we need exactly 8x14, we will rasterize and pack into an 8x14 box.
    let scale = Scale {
        x: 14.0,
        y: 14.0,
    };

    // We need 95 chars (0x20..=0x7E)
    // 8x14 pixels = 112 pixels per char.
    // Pack 2 pixels per byte (4-bit alpha) => 56 bytes per char.
    // 95 * 56 = 5320 bytes total.

    let mut atlas = Vec::with_capacity(95 * 56);

    for ch_code in 0x20..=0x7E {
        let ch = ch_code as u8 as char;
        let glyph = font.glyph(ch).scaled(scale).positioned(rusttype::Point { x: 0.0, y: 11.0 }); // Adjust baseline if needed

        let mut bitmap = vec![0u8; 8 * 14];

        if let Some(bb) = glyph.pixel_bounding_box() {
            glyph.draw(|x, y, v| {
                let x = x as i32 + bb.min.x;
                let y = y as i32 + bb.min.y;
                if x >= 0 && x < 8 && y >= 0 && y < 14 {
                    // Map 0.0-1.0 to 0-15
                    let val = (v * 15.0).round() as u8;
                    bitmap[(y * 8 + x) as usize] = val.min(15);
                }
            });
        }

        // Add 4-bit anti-aliased shoulder halo. Wait, the prompt says:
        // "Synthesize the 4-bit anti-aliased shoulder halo matching Intel One Mono proportions for ASCII 0x20..=0x7E."
        // That essentially means the rasterizer output *is* the anti-aliased halo (the alpha values).
        // Let's just pack the bitmap.

        for chunk in bitmap.chunks_exact(2) {
            let p0 = chunk[0] & 0x0F;
            let p1 = chunk[1] & 0x0F;
            let packed = (p0 << 4) | p1;
            atlas.push(packed);
        }
    }

    assert_eq!(atlas.len(), 95 * 56);

    writeln!(f, "pub const INTEL_ONE_MONO_ATLAS: [u8; {}] = [", 95 * 56).unwrap();
    for byte in atlas {
        writeln!(f, "    0x{:02X},", byte).unwrap();
    }
    writeln!(f, "];").unwrap();
}
