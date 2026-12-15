// Swept-tube v2 bead shader: renders continuous parallel-transport swept
// hulls (`sweep::SweptVertex`) with smooth normals, feature-mask discard,
// and role/heat albedo matching `bead_v2.wgsl`.
//
// IMPORTANT: `Globals` MUST match `tessera_render::Globals` (352 bytes) and
// `bead_v2.wgsl` field-for-field so `role_color` (offset 96) and `color_mode`
// (offset 336) align with the uniform buffer uploaded by `make_globals`.

struct Globals {
    view_proj: mat4x4<f32>,
    camera_pos: vec3<f32>,
    _pad0: f32,
    base_color: vec3<f32>,
    subsurface_strength: f32,
    role_color: array<vec4<f32>, 15>,
    // .x = heat mode (0 = role colors, 1..7 = heat),
    // .y = feature-visibility bitmask (bit N = line_type N drawn),
    // .z = render-effect flags (bit 0 = smooth lambert),
    // .w = unused.
    color_mode: vec4<u32>,
};

@group(0) @binding(0)
var<uniform> u_globals: Globals;

struct SweptVertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) heat: vec3<f32>,
    @location(3) line_type: u32,
};

struct SweptOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) heat: vec3<f32>,
    @location(2) @interpolate(flat) line_type: u32,
};

@vertex
fn vs_main(v: SweptVertexInput) -> SweptOut {
    var out: SweptOut;
    out.clip_position = u_globals.view_proj * vec4<f32>(v.pos, 1.0);
    out.normal = v.normal;
    out.heat = v.heat;
    out.line_type = v.line_type;
    return out;
}

fn role_albedo_for(line_type: u32, heat: vec3<f32>) -> vec3<f32> {
    var role_albedo: vec3<f32>;
    var flat_chrome = false;
    if (line_type == 0u) {
        role_albedo = u_globals.role_color[0].rgb;
    } else if (line_type == 1u) {
        role_albedo = u_globals.role_color[1].rgb;
    } else if (line_type == 2u) {
        role_albedo = u_globals.role_color[2].rgb;
    } else if (line_type == 3u) {
        role_albedo = u_globals.role_color[3].rgb;
    } else if (line_type == 4u) {
        role_albedo = u_globals.role_color[4].rgb;
    } else if (line_type == 5u) {
        role_albedo = u_globals.role_color[5].rgb;
    } else if (line_type == 6u) {
        role_albedo = u_globals.role_color[6].rgb;
    } else if (line_type == 7u) {
        role_albedo = u_globals.role_color[7].rgb;
    } else if (line_type == 8u) {
        role_albedo = u_globals.role_color[8].rgb;
    } else if (line_type == 9u) {
        role_albedo = u_globals.role_color[9].rgb;
    } else if (line_type == 10u) {
        role_albedo = u_globals.role_color[10].rgb;
    } else if (line_type == 11u) {
        role_albedo = u_globals.role_color[11].rgb;
    } else if (line_type == 13u) {
        role_albedo = u_globals.role_color[13].rgb;
    } else if (line_type == 14u) {
        role_albedo = u_globals.role_color[14].rgb;
    } else if (line_type == 15u) {
        role_albedo = vec3<f32>(0.015, 0.30, 0.56);
        flat_chrome = true;
    } else if (line_type == 16u) {
        role_albedo = vec3<f32>(0.035, 0.62, 0.98);
        flat_chrome = true;
    } else if (line_type == 17u) {
        role_albedo = vec3<f32>(0.0, 1.45, 0.45);
        flat_chrome = true;
    } else if (line_type == 18u) {
        role_albedo = vec3<f32>(1.10, 0.52, 0.08);
        flat_chrome = true;
    } else if (line_type == 19u) {
        role_albedo = vec3<f32>(1.50, 0.14, 0.10);
        flat_chrome = true;
    } else if (line_type == 20u) {
        role_albedo = vec3<f32>(0.08, 0.10, 0.12);
        flat_chrome = true;
    } else if (line_type == 21u) {
        role_albedo = vec3<f32>(0.90, 0.72, 0.28);
        flat_chrome = true;
    } else {
        role_albedo = u_globals.role_color[0].rgb;
    }
    if (u_globals.color_mode.x != 0u && line_type <= 12u) {
        return heat;
    }
    return role_albedo;
}

@fragment
fn fs_main(in: SweptOut) -> @location(0) vec4<f32> {
    if (in.line_type <= 21u && ((u_globals.color_mode.y >> in.line_type) & 1u) == 0u) {
        discard;
    }
    var albedo = role_albedo_for(in.line_type, in.heat);
    if ((u_globals.color_mode.z & 1u) != 0u) {
        let nl = length(in.normal);
        let n = select(vec3<f32>(0.0, 0.0, 1.0), in.normal / max(nl, 1e-6), nl > 1e-6);
        let dif = max(dot(n, normalize(vec3<f32>(0.4, -0.5, 0.75))), 0.0) * 0.45 + 0.55;
        albedo *= dif;
    }
    return vec4<f32>(albedo, 1.0);
}
