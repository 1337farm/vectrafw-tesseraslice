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
    // `subsurface_strength` carries `bed_z_mm` in v2 Realistic Mode (0.0 otherwise).
    var out: PlateOut;
    out.clip_position = u_globals.view_proj * vec4<f32>(pos.x, pos.y, pos.z + u_globals.subsurface_strength, 1.0);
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
fn vs_swept(v: SweptVertexInput) -> SweptOut {
    var out: SweptOut;
    // Only extruded filament roles (1..=12) and defect blobs (23) write AO
    // occluders; clip travels (0), nozzle/chrome (13..=21), wisps (22), and
    // masked roles in the vertex stage so Early-Z stays enabled (no discard).
    if (v.line_type == 0u || (v.line_type >= 13u && v.line_type != 23u)
        || (v.line_type <= 12u && ((u_globals.color_mode.y >> v.line_type) & 1u) == 0u)) {
        out.clip_position = vec4<f32>(0.0, 0.0, 2.0, 1.0);
        out.normal = vec3<f32>(0.0, 0.0, 1.0);
        out.world_pos = vec3<f32>(0.0);
        out.line_type = 0u;
        return out;
    }
    var wp = v.pos;
    if (v.line_type != 23u && u_globals.color_mode.w != 0u) {
        let sh = layer_shift_xy(wp.z, u_globals.subsurface_strength, f32(u_globals.color_mode.w) / 65535.0);
        wp.x += sh.x;
        wp.y += sh.y;
    }
    out.clip_position = u_globals.view_proj * vec4<f32>(wp, 1.0);
    out.normal = v.normal;
    out.world_pos = wp;
    out.line_type = v.line_type;
    return out;
}

@fragment
fn fs_swept(in: SweptOut) -> @location(0) vec4<f32> {
    let dpdx_w = dpdx(in.world_pos);
    let dpdy_w = dpdy(in.world_pos);
    let dndx = dpdx(in.normal);
    let dndy = dpdy(in.normal);
    let n_rate = sqrt(max(dot(dndx, dndx) + dot(dndy, dndy), 0.0));
    let face_cross = cross(dpdx_w, dpdy_w);
    let face_len = length(face_cross);

    let px_mm = max(length(dpdx_w), length(dpdy_w));
    let nl = length(in.normal);
    let n_raw = select(vec3<f32>(0.0, 0.0, 1.0), in.normal / max(nl, 1e-6), nl > 1e-6);
    let geo_raw = select(n_raw, face_cross / max(face_len, 1e-12), face_len > 1e-12);
    let geo_n = select(-geo_raw, geo_raw, dot(geo_raw, n_raw) >= 0.0);
    // Pixel-scale Nyquist bead AA: when a 0.20 mm layer is sub-pixel/near-Nyquist,
    // eliminate ±62° vertical Z-sawtooth on curved walls/overhangs while preserving
    // true horizontal top/bottom caps and close-up layer relief.
    // Distance-based Nyquist bead resolve: strictly smooth across every bevel angle
    // (never oscillates per-bevel like screen-space dpdx/dpdy foreshortening), so
    // curved bows & gunwales stay 100% ring-free at normal distance while close-up
    // zoom (< 75 mm) smoothly restores full 3D bead relief.
    let v_cam = u_globals.camera_pos - in.world_pos;
    let bead_resolve = smoothstep(75.0, 32.0, length(v_cam));
    let z_damp = mix(0.0, 0.25, bead_resolve);
    let damp_n_raw = vec3<f32>(in.normal.x, in.normal.y, in.normal.z * z_damp);
    let dn_len = length(damp_n_raw);
    let v_xy_raw = vec3<f32>(v_cam.x, v_cam.y, 0.0);
    let v_xy_len = length(v_xy_raw);
    let v_xy = select(vec3<f32>(1.0, 0.0, 0.0), v_xy_raw / max(v_xy_len, 1e-6), v_xy_len > 1e-4);
    let wall_xy = select(v_xy, damp_n_raw / max(dn_len, 1e-6), dn_len > 1e-4);
    var wall_n = select(wall_xy, -wall_xy, dot(wall_xy, v_cam) < 0.0);
    let is_horiz_role = in.line_type == 3u || in.line_type == 4u || in.line_type == 5u || in.line_type == 8u || in.line_type == 9u;
    // Smoothly blend across the flat-cap zero-crossing where in.normal.xy -> (0,0),
    // eliminating the hard dn_len <= 0.08 snap to geo_n = (0,0,+1) on perimeter walls.
    let cap_zero = smoothstep(0.22, 0.04, dn_len);
    let fallback_n = select(v_xy, geo_n, is_horiz_role);
    let wall_n_mix = mix(wall_n, fallback_n, cap_zero);
    wall_n = wall_n_mix / max(length(wall_n_mix), 1e-6);
    let is_flat_cap = select(
        smoothstep(0.92, 0.98, geo_n.z) * bead_resolve,
        smoothstep(0.55, 0.85, geo_n.z),
        is_horiz_role,
    );
    let macro_mix = mix(wall_n, geo_n, is_flat_cap);
    let macro_n = macro_mix / max(length(macro_mix), 1e-6);
    let relief = min(smoothstep(0.45, 0.14, n_rate), mix(bead_resolve, 1.0, is_flat_cap));
    let n_blend = mix(macro_n, n_raw, relief);
    let n = n_blend / max(length(n_blend), 1e-6);

    // .w encodes 0.0 = build plate, 1.0 + relief = filament (1.0 sub-pixel, 2.0 resolved).
    return vec4<f32>(n, 1.0 + relief);
}
