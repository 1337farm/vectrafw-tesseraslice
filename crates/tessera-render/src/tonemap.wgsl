// Fullscreen HDR resolve pass: samples the linear HDR layer, applies the
// same ACES filmic curve as the direct path, and outputs to the swapchain.
// Keeps one canonical tonemap definition across both paths.

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    // Fullscreen triangle from vertex_index alone: no vertex buffers.
    // 3 vertices cover the entire screen: (-1,-1), (3,-1), (-1,3).
    // Every NDC point in [-1,1]² satisfies x+y<=2 so the whole swapchain
    // is covered; UVs outside [0,1] clamp to edge via the filtering sampler.
    var out: VsOut;
    let pos = array(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    )[vi];
    out.pos = vec4<f32>(pos, 0.0, 1.0);
    out.uv = vec2<f32>((pos.x + 1.0) * 0.5, (1.0 - pos.y) * 0.5);
    return out;
}

fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

// Linear-light -> sRGB display encode (CLAIM-1006): the resolve target is
// non-sRGB, so the encode happens here, mirroring slicer_pbr.wgsl's direct
// path. Exact inverse of viz::srgb_to_linear.
fn srgb_encode(x: vec3<f32>) -> vec3<f32> {
    let lo = x * 12.92;
    let hi = vec3<f32>(1.055) * pow(x, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, x <= vec3<f32>(0.0031308));
}

// LSB dither (CLAIM-1024 tonal-banding fix): same rationale + constants as
// slicer_pbr.wgsl::dither_lsb — the HDR resolve is the OTHER 8-bit quantize
// point, so it dithers here too. Mirrors tessera_render::dither_offset.
fn dither_lsb(px: u32, py: u32) -> f32 {
    var h = (px * 0x85EBCA6Bu) ^ (py * 0xC2B2AE35u);
    h = h ^ (h >> 13u);
    h = h * 0x5BD1E995u;
    h = h ^ (h >> 15u);
    return (f32(h >> 8u) / 16777216.0 - 0.5) / 255.0;
}

@group(0) @binding(0) var hdr_tex: texture_2d<f32>;
@group(0) @binding(1) var hdr_smp: sampler;

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let linear_color = textureSample(hdr_tex, hdr_smp, in.uv).rgb;
    let dith = dither_lsb(u32(in.pos.x), u32(in.pos.y));
    return vec4<f32>(srgb_encode(aces_tonemap(linear_color)) + vec3<f32>(dith), 1.0);
}
