// ============================================================================
// stringing_v2.wgsl
// Dedicated instanced catenary-ribbon & branching "ooze tree" shader pass
// for Stringing & Oozing.
// ============================================================================

struct Globals {
    view_proj: mat4x4<f32>,
    camera_pos: vec3<f32>,
    _pad0: f32,
    base_color: vec3<f32>,
    subsurface_strength: f32,
    role_color: array<vec4<f32>, 15>,
    color_mode: vec4<u32>,
};

@group(0) @binding(0)
var<uniform> u_globals: Globals;

struct StrandVertexIn {
    @location(0) uv: vec2<f32>,
};

struct StrandInstanceIn {
    @location(3) start_and_diam: vec4<f32>,
    @location(4) end_and_taper: vec4<f32>,
    @location(5) params: vec4<f32>,
};

struct StrandVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) tangent: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) alpha_fade: f32,
};

@vertex
fn vs_stringing(v: StrandVertexIn, inst: StrandInstanceIn) -> StrandVsOut {
    let a = inst.start_and_diam.xyz;
    let b = inst.end_and_taper.xyz;
    let d_anchor = inst.start_and_diam.w;
    let d_mid = inst.end_and_taper.w;
    let sag_mm = inst.params.x;
    let snap = inst.params.y;
    let is_branch = inst.params.z > 0.5;
    let seed = inst.params.w;

    let u = v.uv.x;
    var alpha_fade = 1.0;
    var p = mix(a, b, u);

    if (is_branch) {
        let jagged = sin(u * 18.0 + seed * 6.2831853) * 0.12 * u;
        p += vec3<f32>(jagged, jagged * 0.7, 0.0);
        alpha_fade = 1.0 - smoothstep(0.75, 1.0, u);
    } else if (snap > 0.01) {
        let u_eff = u * snap;
        p = mix(a, b, u_eff);
        let droop = 4.0 * u_eff * (1.0 - u_eff) * sag_mm;
        let curl = (u * u * u) * 1.8;
        p.z -= droop + curl * 0.6;
        p.x += sin(u * 12.0 + seed * 10.0) * curl * 0.35;
        alpha_fade = 1.0 - smoothstep(0.7, 1.0, u);
    } else {
        let droop = 4.0 * u * (1.0 - u) * sag_mm;
        p.z -= droop;
    }

    let u2 = min(u + 0.01, 1.0);
    let u2_c = select(u2, u2 * snap, !is_branch && snap > 0.01);
    var p2 = mix(a, b, u2_c);
    if (!is_branch) {
        p2.z -= 4.0 * u2_c * (1.0 - u2_c) * sag_mm;
    }
    let dt = p2 - p;
    let dtl = length(dt);
    let tangent = select(vec3<f32>(1.0, 0.0, 0.0), dt / max(dtl, 1e-6), dtl > 1e-6);

    let taper_w = select(sin(u * 3.14159265), u, is_branch || snap > 0.01);
    let radius = 0.5 * mix(d_anchor, d_mid, taper_w);

    let v_raw = u_globals.camera_pos - p;
    let vl = length(v_raw);
    let view_dir = select(vec3<f32>(0.0, 0.0, 1.0), v_raw / max(vl, 1e-6), vl > 1e-6);
    let s_raw = cross(tangent, view_dir);
    let sl = length(s_raw);
    let side = select(vec3<f32>(0.0, 1.0, 0.0), s_raw / max(sl, 1e-6), sl > 1e-6);
    let world_pos = p + side * (v.uv.y * radius);

    return StrandVsOut(
        u_globals.view_proj * vec4<f32>(world_pos, 1.0),
        world_pos,
        tangent,
        v.uv,
        alpha_fade,
    );
}

@fragment
fn fs_stringing(in: StrandVsOut) -> @location(0) vec4<f32> {
    let across = clamp(in.uv.y, -1.0, 1.0);
    let z_cyl = sqrt(max(1.0 - across * across, 0.0));
    let v_raw = u_globals.camera_pos - in.world_pos;
    let vl = length(v_raw);
    let V = select(vec3<f32>(0.0, 0.0, 1.0), v_raw / max(vl, 1e-6), vl > 1e-6);
    let T = normalize(in.tangent);
    let s_raw = cross(T, V);
    let sl = length(s_raw);
    let side = select(vec3<f32>(0.0, 1.0, 0.0), s_raw / max(sl, 1e-6), sl > 1e-6);
    let N = normalize(side * across + V * z_cyl);

    let L = normalize(vec3<f32>(0.42, -0.52, 0.74));
    let H = normalize(L + V);
    let tdoth = dot(T, H);
    let sin_th = sqrt(max(1.0 - tdoth * tdoth, 0.0));
    let s3 = sin_th * sin_th * sin_th;
    let s6 = s3 * s3;
    let s12 = s6 * s6;
    let s24 = s12 * s12;
    let s48 = s24 * s24;
    let spec = (s48 * s48) * 1.45;

    let fresnel = pow(1.0 - max(dot(N, V), 0.0), 2.2);
    let base_col = u_globals.base_color * u_globals.role_color[1].rgb;
    let color = base_col * (0.55 + 0.45 * max(dot(N, L), 0.0)) + vec3<f32>(spec);

    let edge_soft = smoothstep(1.0, 0.35, abs(across));
    let alpha = clamp((0.28 + 0.55 * fresnel + 0.5 * spec) * edge_soft * in.alpha_fade, 0.0, 0.92);
    return vec4<f32>(color, alpha);
}
