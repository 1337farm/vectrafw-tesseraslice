// 1x G-Buffer pre-pass for Editor Mode dual-scale GTAO.
//
// Writes Reversed-Z depth32float (near = 1, far = 0, compare Greater) and
// rgba16float filtered world-space normal (.xyz) + material ID (.w: 0 = plate,
// 1 = extruded filament). Uses the same uniform-flow Nyquist normal filter as
// `swept_v2.wgsl` so GTAO never samples aliased ±62° sub-pixel bead normals.

struct Globals {
    view_proj: mat4x4<f32>,
    camera_pos: vec3<f32>,
    _pad0: f32,
    base_color: vec3<f32>,
    subsurface_strength: f32,
    role_color: array<vec4<f32>, 15>,
    // .y = feature-visibility bitmask, .z = render flags
    color_mode: vec4<u32>,
};

@group(0) @binding(0)
var<uniform> u_globals: Globals;

struct PlateOut {
    @builtin(position) clip_position: vec4<f32>,
};

@vertex
fn vs_plate(@location(0) pos: vec3<f32>) -> PlateOut {
    var out: PlateOut;
    out.clip_position = u_globals.view_proj * vec4<f32>(pos, 1.0);
    return out;
}

@fragment
fn fs_plate(_in: PlateOut) -> @location(0) vec4<f32> {
    return vec4<f32>(0.0, 0.0, 1.0, 0.0);
}

struct SweptVertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) heat: vec3<f32>,
    @location(3) line_type: u32,
};

struct SweptOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) world_pos: vec3<f32>,
    @location(2) @interpolate(flat) line_type: u32,
};

@vertex
fn vs_swept(v: SweptVertexInput) -> SweptOut {
    var out: SweptOut;
    out.clip_position = u_globals.view_proj * vec4<f32>(v.pos, 1.0);
    out.normal = v.normal;
    out.world_pos = v.pos;
    out.line_type = v.line_type;
    return out;
}

@fragment
fn fs_swept(in: SweptOut) -> @location(0) vec4<f32> {
    // Derivatives in uniform control flow before discard (Tint uniformity).
    let dpdx_w = dpdx(in.world_pos);
    let dpdy_w = dpdy(in.world_pos);
    let dndx = dpdx(in.normal);
    let dndy = dpdy(in.normal);
    let n_rate = sqrt(max(dot(dndx, dndx) + dot(dndy, dndy), 0.0));
    let face_cross = cross(dpdx_w, dpdy_w);
    let face_len = length(face_cross);

    // Only extruded filament roles (1..=12) write AO occluders; skip travels
    // (0), nozzle furniture (13/14), and UI chrome (15..=21).
    if (in.line_type == 0u || in.line_type >= 13u) {
        discard;
    }
    if (((u_globals.color_mode.y >> in.line_type) & 1u) == 0u) {
        discard;
    }

    let nl = length(in.normal);
    let n_raw = select(vec3<f32>(0.0, 0.0, 1.0), in.normal / max(nl, 1e-6), nl > 1e-6);
    let geo_raw = select(n_raw, face_cross / max(face_len, 1e-12), face_len > 1e-12);
    let geo_n = select(-geo_raw, geo_raw, dot(geo_raw, n_raw) >= 0.0);
    let hxy_len = length(in.normal.xy);
    let horiz_n = select(
        geo_n,
        vec3<f32>(in.normal.x, in.normal.y, 0.0) / max(hxy_len, 1e-6),
        hxy_len > 1e-5,
    );
    let is_flat_cap = smoothstep(0.86, 0.96, abs(geo_n.z));
    let macro_mix = mix(horiz_n, geo_n, is_flat_cap);
    let macro_n = macro_mix / max(length(macro_mix), 1e-6);
    let relief = smoothstep(0.45, 0.16, n_rate);
    let n_blend = mix(macro_n, n_raw, relief);
    let n = n_blend / max(length(n_blend), 1e-6);

    // .w encodes 0.0 = build plate, 1.0 + relief = filament (1.0 sub-pixel, 2.0 resolved).
    return vec4<f32>(n, 1.0 + relief);
}
