pub const VOID_BG: u32 = 0xFF090514;
pub const PANEL_SURFACE: u32 = 0xFF130B24;
pub const NEON_PURPLE: u32 = 0xFFB026FF;
pub const ELECTRIC_VIOLET: u32 = 0xFFD946EF;
pub const CYBER_CYAN: u32 = 0xFF00F0FF;
pub const STATUS_MINT: u32 = 0xFF00FF9D;
pub const NEON_CRIMSON: u32 = 0xFFFF1E56;

/// Branchless subpixel blending of 4-bit alpha (0-15).
/// `bg` and `fg` are in ARGB format.
pub fn blend_argb_4bit(bg: u32, fg: u32, alpha4: u8) -> u32 {
    let a = (alpha4 as u32) & 0x0F;

    // Multiply by 17 to map 0-15 to 0-255 roughly (15*17 = 255)
    let a255 = a * 17;
    let inv_a255 = 255 - a255;

    // Unpack RGB components
    let r_bg = (bg >> 16) & 0xFF;
    let g_bg = (bg >> 8) & 0xFF;
    let b_bg = bg & 0xFF;

    let r_fg = (fg >> 16) & 0xFF;
    let g_fg = (fg >> 8) & 0xFF;
    let b_fg = fg & 0xFF;

    // Blend
    let r = ((r_fg * a255) + (r_bg * inv_a255)) / 255;
    let g = ((g_fg * a255) + (g_bg * inv_a255)) / 255;
    let b = ((b_fg * a255) + (b_bg * inv_a255)) / 255;

    0xFF000000 | (r << 16) | (g << 8) | b
}
