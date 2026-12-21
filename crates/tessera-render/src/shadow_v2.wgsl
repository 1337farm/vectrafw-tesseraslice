// Depth-only directional ray-cast shadow map pass for swept toolpath tubes.
//
// Renders every visible swept bead into a 2048x2048 Depth32Float shadow map
// from the studio key light's orthographic frustum. Hidden roles (cleared bits
// in `u_shadow.flags.x`) and non-printed geometry are clipped in `vs_shadow`
// (every swept run / defect primitive shares one uniform `line_type`), so the
// pipeline runs with `fragment: None` and full hardware Hi-Z depth rate.

struct ShadowUniforms {
    light_view_proj: mat4x4<f32>,
    // .x = texel_size (1/2048), .y = depth_bias, .z = normal_bias_mm, .w = enabled (1.0/0.0)
    params: vec4<f32>,
    // .x = feature_visibility bitmask, .y = quantized layer_shift u16, .z = bed_z_mm bits, .w = realistic mode (1/0)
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

fn layer_shift_xy(z_mm: f32, bed_z_mm: f32, amount: f32) -> vec2<f32> {
    if (amount <= 1e-4) { return vec2<f32>(0.0); }
    let h = max(z_mm - bed_z_mm, 0.0);
    if (h < 0.30) { return vec2<f32>(0.0); }
    let lid = floor(h * 5.0);
    let wob = 0.032 * amount;
    var dx = wob * sin(h * 0.7853982) + (fract(sin(lid * 12.9898) * 43758.547) * 2.0 - 1.0) * 0.028 * amount;
    var dy = wob * cos(h * 0.7853982 + 1.4) + (fract(sin(lid * 78.233 + 1.7) * 43758.547) * 2.0 - 1.0) * 0.028 * amount;
    let step_amp = max((amount - 0.30) / 0.70, 0.0);
    if (h > 11.4) { dx += 0.30 * step_amp; dy -= 0.14 * step_amp; }
    if (h > 27.6) { dx -= 0.18 * step_amp; dy += 0.24 * step_amp; }
    return vec2<f32>(dx, dy);
}

@vertex
fn vs_shadow(v: ShadowVertexInput) -> @builtin(position) vec4<f32> {
    // Only extruded print beads (1..=12) and Render-only defect meshes (22/23)
    // cast shadows; clip travels (0), nozzle furniture (13/14), chrome (15..=21),
    // and masked roles before rasterization.
    let is_realistic = u_shadow.flags.w != 0u;
    let is_defect = is_realistic && (v.line_type == 22u || v.line_type == 23u);
    if (!is_defect && (v.line_type == 0u || v.line_type >= 13u || ((u_shadow.flags.x >> v.line_type) & 1u) == 0u)) {
        return vec4<f32>(0.0, 0.0, 2.0, 1.0);
    }
    var wp = v.pos;
    if (!is_defect && u_shadow.flags.y != 0u) {
        let sh = layer_shift_xy(wp.z, bitcast<f32>(u_shadow.flags.z), f32(u_shadow.flags.y) / 65535.0);
        wp.x += sh.x;
        wp.y += sh.y;
    }
    if (!is_realistic && !is_defect && u_defects.flags.x != 0u) {
        let def_v = apply_defect_vertex_displacement(
            wp,
            v.normal,
            v.line_type,
            vec4<f32>(1.0, 0.5, 0.5, 0.0),
        );
        wp = def_v.world_pos;
    }
    return u_shadow.light_view_proj * vec4<f32>(wp, 1.0);
}
