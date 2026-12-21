// Shared linear -> sRGB display encoding, AgX Punchy tone mapping, and 8-bit LSB dither.
// Composed into Slicer (`swept_v2`), Fast Photo (`realistic_v2`), and Post (`post_v2`)
// so every display output path shares one identical tone curve and dither kernel.

fn srgb_encode(x_in: vec3<f32>) -> vec3<f32> {
    let x = max(x_in, vec3<f32>(0.0));
    let lo = x * 12.92;
    let hi = vec3<f32>(1.055) * pow(max(x, vec3<f32>(0.0031308)), vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, x <= vec3<f32>(0.0031308));
}

// AgX tone mapping with subtle Punchy look (smooth specular highlight roll-off).
fn agx_punchy_tonemap(linear_in: vec3<f32>) -> vec3<f32> {
    const AGX_MAT: mat3x3<f32> = mat3x3<f32>(
        vec3<f32>(0.9606198, 0.0105820, 0.0105939),
        vec3<f32>(0.0196084, 0.9696172, 0.0196084),
        vec3<f32>(0.0198060, 0.0197915, 0.9697857),
    );
    const AGX_INV: mat3x3<f32> = mat3x3<f32>(
        vec3<f32>( 1.0414519, -0.0111384, -0.0111516),
        vec3<f32>(-0.0206395,  1.0319814, -0.0206405),
        vec3<f32>(-0.0208484, -0.0208334,  1.0318046),
    );
    const MIN_EV: f32 = -12.47393;
    const INV_EV_RANGE: f32 = 1.0 / (2.95 - (-12.47393));
    var val = AGX_MAT * max(linear_in, vec3<f32>(1e-6));
    val = clamp((log2(val) - MIN_EV) * INV_EV_RANGE, vec3<f32>(0.0), vec3<f32>(1.0));
    // Horner evaluation of the 6th-order AgX sigmoid polynomial (6 FMAs).
    val = (((((15.5 * val - 40.14) * val + 31.96) * val - 6.868) * val + 0.4298) * val + 0.1191) * val - 0.00232;
    val = pow(clamp(val, vec3<f32>(1e-6), vec3<f32>(1.0)), vec3<f32>(1.23));
    let luma = dot(val, vec3<f32>(0.2126, 0.7152, 0.0722));
    val = clamp(vec3<f32>(luma) + 1.10 * (val - vec3<f32>(luma)), vec3<f32>(0.0), vec3<f32>(1.0));
    return clamp(AGX_INV * pow(max(val, vec3<f32>(1e-6)), vec3<f32>(2.2)), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn dither_lsb(px: u32, py: u32) -> f32 {
    var h = (px * 0x85EBCA6Bu) ^ (py * 0xC2B2AE35u);
    h = h ^ (h >> 13u);
    h = h * 0x5BD1E995u;
    h = h ^ (h >> 15u);
    return (f32(h >> 8u) * (1.0 / 16777216.0) - 0.5) * (1.0 / 255.0);
}

// Khronos PBR Neutral tone mapping (preserves crisp CAD/slicer colors).
fn pbr_neutral_tonemap(color_in: vec3<f32>) -> vec3<f32> {
    let start_compression = 0.8 - 0.04;
    let desaturation = 0.15;
    var color = max(color_in, vec3<f32>(0.0));
    let x = min(color.r, min(color.g, color.b));
    let offset = select(0.04, x - 6.25 * x * x, x < 0.08);
    color -= vec3<f32>(offset);
    let peak = max(color.r, max(color.g, color.b));
    if (peak < start_compression) {
        return color;
    }
    let d = 1.0 - start_compression;
    let new_peak = 1.0 - d * d / (peak + d - start_compression);
    color *= new_peak / peak;
    let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
    return mix(color, vec3<f32>(new_peak), g);
}

// Interleaved Gradient Noise (Jimenez 2014) for jittered sampling & dithering.
fn ign(pixel: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(0.06711056 * pixel.x + 0.00583715 * pixel.y));
}

// ACES Filmic Tone Mapping (Narkowicz 2015 fit).
fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}
