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
    rim_light_view_proj: mat4x4<f32>,
};

@group(0) @binding(0)
var<uniform> u_shadow: ShadowUniforms;

struct ShadowVertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(3) line_type: u32,
};

struct ShadowVertexHotInput {
    @location(0) pos: vec3<f32>,
    @location(3) line_type: u32,
};

fn shadow_clip_pos(pos: vec3<f32>, normal: vec3<f32>, line_type: u32, use_normal_defects: bool) -> vec4<f32> {
    // Only extruded print beads (1..=12) and Render-only defect meshes (22/23)
    // cast shadows; clip travels (0), nozzle furniture (13/14), chrome (15..=21),
    // and masked roles before rasterization.
    let is_realistic = u_shadow.flags.w != 0u;
    let is_defect = is_realistic && (line_type == 22u || line_type == 23u);
    if (!is_defect && (line_type == 0u || line_type >= 13u || ((u_shadow.flags.x >> line_type) & 1u) == 0u)) {
        return vec4<f32>(0.0, 0.0, 2.0, 1.0);
    }
    var wp = pos;
    if (!is_defect && u_shadow.flags.y != 0u) {
        let sh = layer_shift_xy(wp.z, bitcast<f32>(u_shadow.flags.z), f32(u_shadow.flags.y) / 65535.0);
        wp.x += sh.x;
        wp.y += sh.y;
    }
    if (use_normal_defects && !is_realistic && !is_defect && u_defects.flags.x != 0u) {
        let def_v = apply_defect_vertex_displacement(
            wp,
            normal,
            line_type,
            vec4<f32>(1.0, 0.5, 0.5, 0.0),
        );
        wp = def_v.world_pos;
    }
    return u_shadow.light_view_proj * vec4<f32>(wp, 1.0);
}

@vertex
fn vs_shadow(v: ShadowVertexInput) -> @builtin(position) vec4<f32> {
    return shadow_clip_pos(v.pos, v.normal, v.line_type, true);
}

// Hot-stream-only shadow entry point (16 B/vert, slot 0 only).
// Used unconditionally in Realistic Mode (key + rim shadow) and in CAD Mode
// whenever shader defects are off, cutting shadow-pass vertex bandwidth by 60%.
@vertex
fn vs_shadow_hot(v: ShadowVertexHotInput) -> @builtin(position) vec4<f32> {
    return shadow_clip_pos(v.pos, vec3<f32>(0.0, 0.0, 1.0), v.line_type, false);
}
