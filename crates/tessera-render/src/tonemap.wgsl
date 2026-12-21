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

// aces_tonemap, srgb_encode, and dither_lsb shared via shaders/color_display.wgsl.

@group(0) @binding(0) var hdr_tex: texture_2d<f32>;
@group(0) @binding(1) var hdr_smp: sampler;

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let linear_color = textureSample(hdr_tex, hdr_smp, in.uv).rgb;
    let dith = dither_lsb(u32(in.pos.x), u32(in.pos.y));
    return vec4<f32>(srgb_encode(aces_tonemap(linear_color)) + vec3<f32>(dith), 1.0);
}
