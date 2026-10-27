use std::env;
use std::fs;
use std::path::Path;
use fontdue::{Font, FontSettings};
use std::io::Write;

fn main() {
    println!("cargo:rerun-if-changed=fonts/IntelOneMono-Regular.ttf");
    println!("cargo:rerun-if-changed=fonts/IntelOneMono-Bold.ttf");

    let out_dir = env::var("OUT_DIR").unwrap();
    let dest_path = Path::new(&out_dir).join("intel_one_mono_atlas.rs");

    let mut file = fs::File::create(&dest_path).unwrap();

    let font_bytes = fs::read("fonts/IntelOneMono-Regular.ttf").unwrap();
    let font = Font::from_bytes(font_bytes.as_slice(), FontSettings::default()).unwrap();

    file.write_all(b"pub const INTEL_ONE_MONO_ATLAS: &[u8] = &[\n").unwrap();

    // Generate an 8x14 pixel 4-bit alpha-blended monospace bitmap atlas
    let width = 8;
    let height = 14;

    for c in 0..128u8 {
        let (_metrics, bitmap) = font.rasterize(c as char, height as f32);

        let mut pixels = vec![0u8; width * height];

        // Fontdue rasterization may not fill the exact 8x14 box, we center/align it.
        // For simplicity, just copy the pixels up to the bounds.
        let mut idx = 0;
        for y in 0.._metrics.height {
            for x in 0.._metrics.width {
                if x < width && y < height {
                    pixels[y * width + x] = bitmap[idx];
                }
                idx += 1;
            }
        }

        // Pack 2 pixels (4 bits each) per byte
        for i in 0..(width * height / 2) {
            let p1 = pixels[i * 2] >> 4;     // Top 4 bits
            let p2 = pixels[i * 2 + 1] >> 4; // Top 4 bits
            let packed = (p1 << 4) | p2;
            file.write_all(format!("    0x{:02x},\n", packed).as_bytes()).unwrap();
        }
    }

    file.write_all(b"];\n").unwrap();
}
