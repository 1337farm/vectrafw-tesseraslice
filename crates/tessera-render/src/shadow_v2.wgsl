// Directional ray-cast shadow map pass for swept toolpath tubes.
//
// Renders every visible swept bead into a 2048x2048 Depth32Float shadow map
// from the studio key light's orthographic frustum. Hidden roles (cleared bits
// in `u_shadow.feature_mask`) are discarded so hidden walls/infill never cast
// ghost shadows onto visible geometry.

struct ShadowUniforms {
    light_view_proj: mat4x4<f32>,
    // .x = texel_size (1/2048), .y = depth_bias, .z = normal_bias_mm, .w = enabled (1.0/0.0)
    params: vec4<f32>,
    // .x = feature_visibility bitmask (bit N = line_type N casts shadow)
    flags: vec4<u32>,
};

@group(0) @binding(0)
var<uniform> u_shadow: ShadowUniforms;

struct ShadowVertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) heat: vec3<f32>,
    @location(3) line_type: u32,
};

struct ShadowOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) line_type: u32,
};

@vertex
fn vs_shadow(v: ShadowVertexInput) -> ShadowOut {
    var out: ShadowOut;
    out.clip_position = u_shadow.light_view_proj * vec4<f32>(v.pos, 1.0);
    out.line_type = v.line_type;
    return out;
}

@fragment
fn fs_shadow(in: ShadowOut) {
    // Only extruded print beads (roles 1..=12) cast shadows; skip travels (0),
    // nozzle furniture (13 orifice, 14 reticle), and UI chrome (15..=21), and
    // respect the user's feature visibility toggles.
    if (in.line_type == 0u || in.line_type >= 13u) {
        discard;
    }
    if (((u_shadow.flags.x >> in.line_type) & 1u) == 0u) {
        discard;
    }
}
