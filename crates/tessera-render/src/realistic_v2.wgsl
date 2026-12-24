// Tier 2A: Interactive 60 FPS photorealistic raster shader (outputs linear HDR
// into `rgba16float`, consumed by `post_v2.wgsl` for Bokeh DoF + AgX + sRGB).
//
// Features:
// - Seamless dark-charcoal studio cyclorama backdrop (`vs_bg` / `fs_bg`).
// - Distance-filtered procedural Voronoi powder-coated PEI build plate at
//   `u_real.params.y` (`bed_z_mm`), zero grid lines (`vs_plate` / `fs_plate`).
// - Printed-only extruded filament (`line_type` 1..=12; travels 0, orifice 13,
//   reticle 14, bed chrome 15..=20, and nozzle 21 are always discarded), all
//   shaded with a single uniform Deep Satin Crimson PLA material (`vs_swept` / `fs_swept`).
// - Two exact rectangular studio softboxes evaluated via Linearly Transformed
//   Cosines (LTC, 32x32 self-contained rgba16float LUTs, exact surface + LTC
//   horizon polygon clipping).
// - 16-tap rotated Vogel-disk PCSS soft shadow from the key-aligned shadow map
//   plus dual-scale GTAO from the Phase 1 G-Buffer/compute pass.
// - Backside warm wrap subsurface scattering (SSS) driven by the 4600K rim strip.

const PI: f32 = 3.14159265359;
const LUT_SIZE: f32 = 32.0;
const LUT_SCALE: f32 = (32.0 - 1.0) / 32.0;
const LUT_BIAS: f32 = 0.5 / 32.0;

struct Globals {
    view_proj: mat4x4<f32>,
    camera_pos: vec3<f32>,
    _pad0: f32,
    base_color: vec3<f32>,
    bed_z_mm: f32,
    role_color: array<vec4<f32>, 15>,
    color_mode: vec4<u32>,
};

@group(0) @binding(0) var<uniform> u_globals: Globals;

struct ShadowUniforms {
    light_view_proj: mat4x4<f32>,
    // .x = texel_size (1/2048), .y = depth_bias, .z = normal_bias_mm, .w = enabled
    params: vec4<f32>,
    flags: vec4<u32>,
    rim_light_view_proj: mat4x4<f32>,
};

@group(1) @binding(0) var<uniform> u_shadow: ShadowUniforms;
@group(1) @binding(1) var shadow_map: texture_depth_2d;
@group(1) @binding(2) var shadow_sampler: sampler_comparison;
@group(1) @binding(3) var rim_shadow_map: texture_depth_2d;

struct AreaQuadLight {
    pos_hw: vec4<f32>,    // xyz = center mm, w = half_width
    u_hh: vec4<f32>,      // xyz = u_axis, w = half_height
    v_area: vec4<f32>,    // xyz = v_axis, w = area_mm2
    n_pad: vec4<f32>,     // xyz = outward emission normal (unit), w = two_sided (0/1)
    emission: vec4<f32>,  // xyz = linear radiance (or diffuse albedo for bounce cards)
};

struct RealisticUniforms {
    lights: array<AreaQuadLight, 2>,   // 0 = Grazing Key Softbox, 1 = Rim Backlight Strip
    bounce: array<AreaQuadLight, 2>,   // 0 = Passive Fill Card, 1 = Top Ceiling Card
    filament_color_rough: vec4<f32>,   // xyz = linear crimson albedo, w = roughness
    filament_sss_ior: vec4<f32>,       // xyz = sss_radius_mm, w = ior
    params: vec4<f32>,                 // x = anisotropy, y = bed_z_mm, z = env_scale, w = shadow_half_extent_mm
    scene_center_rad: vec4<f32>,       // xyz = model center mm, w = model_radius_mm
    flags: vec4<u32>,
    defect_a: vec4<f32>,               // [stringing, moisture, seam_zits, ringing]
    defect_b: vec4<f32>,               // [layer_shift, under_extrusion, retract_deficit, temp_excess]
};

@group(2) @binding(0) var<uniform> u_real: RealisticUniforms;
@group(2) @binding(1) var gtao_tex: texture_2d<f32>;
@group(2) @binding(2) var ltc1_tex: texture_2d<f32>;
@group(2) @binding(3) var ltc2_tex: texture_2d<f32>;
@group(2) @binding(4) var lin_sampler: sampler;
@group(2) @binding(5) var pei_grain_tex: texture_2d<f32>;
@group(2) @binding(6) var pei_sampler: sampler;

// ign() shared via shaders/color_display.wgsl.

// Smooth dark charcoal-midnight studio cyclorama backdrop with subtle
// Tron-like cyan-teal horizon glow (shared by CAD, Tier 2A, and Tier 2B).

// Procedural workshop/studio environment reflection (matches `pathtrace_v2.wgsl`).
// Uses Chebyshev triple-angle `cos(3*az + 0.6)` (zero `atan2`) and squaring.

// Heitz 2016 scalar Z component of spherical polygon edge irradiance (only `v_sum.z` is used).
fn integrate_edge_z(v1: vec3<f32>, v2: vec3<f32>) -> f32 {
    let x = dot(v1, v2);
    let y = abs(x);
    let a = 0.8543985 + (0.4965155 + 0.0145206 * y) * y;
    let b = 3.4175940 + (4.1616724 + y) * y;
    let v = a / b;
    let theta_sintheta = select(0.5 * inverseSqrt(max(1.0 - x * x, 1e-7)) - v, v, x > 0.0);
    return (v1.x * v2.y - v1.y * v2.x) * theta_sintheta;
}

fn norm_safe(v: vec3<f32>) -> vec3<f32> {
    return v * inverseSqrt(max(dot(v, v), 1e-14));
}

fn ltc_basis(n: vec3<f32>, v: vec3<f32>) -> mat3x3<f32> {
    let vp = v - n * dot(n, v);
    let vp2 = dot(vp, vp);
    let fb = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.x) > 0.9);
    let t1 = select(norm_safe(cross(n, fb)), vp * inverseSqrt(vp2), vp2 > 1e-10);
    let t2 = cross(n, t1);
    return transpose(mat3x3<f32>(t1, t2, n));
}

struct Poly5 {
    c0: vec3<f32>,
    c1: vec3<f32>,
    c2: vec3<f32>,
    c3: vec3<f32>,
    c4: vec3<f32>,
    n: u32,
};

fn clip_edge_z(a: vec3<f32>, b: vec3<f32>) -> vec3<f32> {
    return a + (b - a) * (a.z / (a.z - b.z));
}

// Register-only 4->5 convex quad clip against z >= 0 (no dynamic stack-array indexing).
fn clip_quad_z(c0: vec3<f32>, c1: vec3<f32>, c2: vec3<f32>, c3: vec3<f32>) -> Poly5 {
    let z0 = c0.z >= 0.0;
    let z1 = c1.z >= 0.0;
    let z2 = c2.z >= 0.0;
    let z3 = c3.z >= 0.0;
    let cfg = u32(z0) | (u32(z1) << 1u) | (u32(z2) << 2u) | (u32(z3) << 3u);
    var p = Poly5(vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), 0u);
    switch (cfg) {
        case 1u:  { p.c0 = c0; p.c1 = clip_edge_z(c0, c1); p.c2 = clip_edge_z(c3, c0); p.n = 3u; }
        case 2u:  { p.c0 = clip_edge_z(c0, c1); p.c1 = c1; p.c2 = clip_edge_z(c1, c2); p.n = 3u; }
        case 3u:  { p.c0 = c0; p.c1 = c1; p.c2 = clip_edge_z(c1, c2); p.c3 = clip_edge_z(c3, c0); p.n = 4u; }
        case 4u:  { p.c0 = clip_edge_z(c1, c2); p.c1 = c2; p.c2 = clip_edge_z(c2, c3); p.n = 3u; }
        case 6u:  { p.c0 = clip_edge_z(c0, c1); p.c1 = c1; p.c2 = c2; p.c3 = clip_edge_z(c2, c3); p.n = 4u; }
        case 7u:  { p.c0 = c0; p.c1 = c1; p.c2 = c2; p.c3 = clip_edge_z(c2, c3); p.c4 = clip_edge_z(c3, c0); p.n = 5u; }
        case 8u:  { p.c0 = clip_edge_z(c2, c3); p.c1 = c3; p.c2 = clip_edge_z(c3, c0); p.n = 3u; }
        case 9u:  { p.c0 = c0; p.c1 = clip_edge_z(c0, c1); p.c2 = clip_edge_z(c2, c3); p.c3 = c3; p.n = 4u; }
        case 11u: { p.c0 = c0; p.c1 = c1; p.c2 = clip_edge_z(c1, c2); p.c3 = clip_edge_z(c2, c3); p.c4 = c3; p.n = 5u; }
        case 12u: { p.c0 = clip_edge_z(c1, c2); p.c1 = c2; p.c2 = c3; p.c3 = clip_edge_z(c3, c0); p.n = 4u; }
        case 13u: { p.c0 = c0; p.c1 = clip_edge_z(c0, c1); p.c2 = clip_edge_z(c1, c2); p.c3 = c2; p.c4 = c3; p.n = 5u; }
        case 14u: { p.c0 = clip_edge_z(c0, c1); p.c1 = c1; p.c2 = c2; p.c3 = c3; p.c4 = clip_edge_z(c3, c0); p.n = 5u; }
        case 15u: { p.c0 = c0; p.c1 = c1; p.c2 = c2; p.c3 = c3; p.n = 4u; }
        default: {}
    }
    return p;
}

fn integrate_poly5(p: Poly5) -> f32 {
    if (p.n < 3u) {
        return 0.0;
    }
    let u0 = norm_safe(p.c0);
    let u1 = norm_safe(p.c1);
    let u2 = norm_safe(p.c2);
    var s = integrate_edge_z(u0, u1) + integrate_edge_z(u1, u2);
    if (p.n == 3u) {
        return abs(s + integrate_edge_z(u2, u0));
    }
    let u3 = norm_safe(p.c3);
    s += integrate_edge_z(u2, u3);
    if (p.n == 4u) {
        return abs(s + integrate_edge_z(u3, u0));
    }
    let u4 = norm_safe(p.c4);
    return abs(s + integrate_edge_z(u3, u4) + integrate_edge_z(u4, u0));
}

fn apply_minv(t1: vec4<f32>, p: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(t1.x * p.x + t1.z * p.z, p.y, t1.y * p.x + t1.w * p.z);
}

// Slow-path secondary clip when M^{-1} pushes a surface-clipped vertex below z = 0.
fn clip_and_integrate_poly5(in_p: Poly5) -> f32 {
    let in_v = array<vec3<f32>, 5>(in_p.c0, in_p.c1, in_p.c2, in_p.c3, in_p.c4);
    var out_v: array<vec3<f32>, 6>;
    var cnt = 0u;
    for (var i = 0u; i < in_p.n; i++) {
        let a = in_v[i];
        let b = in_v[select(i + 1u, 0u, i + 1u == in_p.n)];
        let a_in = a.z >= 0.0;
        let b_in = b.z >= 0.0;
        if (a_in && cnt < 6u) {
            out_v[cnt] = norm_safe(a);
            cnt += 1u;
        }
        if (a_in != b_in && cnt < 6u) {
            out_v[cnt] = norm_safe(clip_edge_z(a, b));
            cnt += 1u;
        }
    }
    if (cnt < 3u) {
        return 0.0;
    }
    var s = 0.0;
    for (var i = 0u; i < cnt; i++) {
        s += integrate_edge_z(out_v[i], out_v[select(i + 1u, 0u, i + 1u == cnt)]);
    }
    return abs(s);
}

// Evaluate (specular, diffuse, back_diffuse) LTC form factors for one quad in a
// single shared pass (one corner transform, one surface horizon clip, sparse M^{-1}).
fn ltc_eval_quad_triple(
    p: vec3<f32>,
    basis: mat3x3<f32>,
    t1: vec4<f32>,
    quad: AreaQuadLight,
    want_back: bool,
) -> vec3<f32> {
    let to_light = quad.pos_hw.xyz - p;
    if (quad.n_pad.w < 0.5 && dot(to_light, quad.n_pad.xyz) >= 0.0) {
        return vec3<f32>(0.0);
    }
    let du = quad.u_hh.xyz * quad.pos_hw.w;
    let dv = quad.v_area.xyz * quad.u_hh.w;
    let c_tl = basis * to_light;
    let c_du = basis * du;
    let c_dv = basis * dv;
    let r0 = c_tl - c_du - c_dv;
    let r1 = c_tl + c_du - c_dv;
    let r2 = c_tl + c_du + c_dv;
    let r3 = c_tl - c_du + c_dv;

    var spec = 0.0;
    var diff = 0.0;
    let any_front = r0.z >= 0.0 || r1.z >= 0.0 || r2.z >= 0.0 || r3.z >= 0.0;
    if (any_front) {
        let surf = clip_quad_z(r0, r1, r2, r3);
        if (surf.n >= 3u) {
            diff = integrate_poly5(surf);
            let mp = Poly5(
                apply_minv(t1, surf.c0),
                apply_minv(t1, surf.c1),
                apply_minv(t1, surf.c2),
                select(vec3<f32>(0.0, 0.0, 1.0), apply_minv(t1, surf.c3), surf.n >= 4u),
                select(vec3<f32>(0.0, 0.0, 1.0), apply_minv(t1, surf.c4), surf.n >= 5u),
                surf.n,
            );
            if (mp.c0.z >= 0.0 && mp.c1.z >= 0.0 && mp.c2.z >= 0.0 && mp.c3.z >= 0.0 && mp.c4.z >= 0.0) {
                spec = integrate_poly5(mp);
            } else if (mp.n <= 4u) {
                spec = integrate_poly5(clip_quad_z(mp.c0, mp.c1, mp.c2, select(mp.c2, mp.c3, mp.n == 4u)));
            } else {
                spec = clip_and_integrate_poly5(mp);
            }
        }
    }
    var back = 0.0;
    if (want_back && (r0.z < 0.0 || r1.z < 0.0 || r2.z < 0.0 || r3.z < 0.0)) {
        back = integrate_poly5(clip_quad_z(-r0, -r1, -r2, -r3));
    }
    return vec3<f32>(spec, diff, back);
}

// Dual-lobe LTC evaluator: computes (spec1, diff, back_diff, spec2) for one quad
// in a single pass, sharing corner transforms and surface horizon clip.
fn ltc_eval_quad_dual(
    p: vec3<f32>,
    basis: mat3x3<f32>,
    t1: vec4<f32>,
    t1_b: vec4<f32>,
    quad: AreaQuadLight,
    want_back: bool,
) -> vec4<f32> {
    let to_light = quad.pos_hw.xyz - p;
    if (quad.n_pad.w < 0.5 && dot(to_light, quad.n_pad.xyz) >= 0.0) {
        return vec4<f32>(0.0);
    }
    let du = quad.u_hh.xyz * quad.pos_hw.w;
    let dv = quad.v_area.xyz * quad.u_hh.w;
    let c_tl = basis * to_light;
    let c_du = basis * du;
    let c_dv = basis * dv;
    let r0 = c_tl - c_du - c_dv;
    let r1 = c_tl + c_du - c_dv;
    let r2 = c_tl + c_du + c_dv;
    let r3 = c_tl - c_du + c_dv;

    var spec1 = 0.0;
    var spec2 = 0.0;
    var diff = 0.0;
    let any_front = r0.z >= 0.0 || r1.z >= 0.0 || r2.z >= 0.0 || r3.z >= 0.0;
    if (any_front) {
        let surf = clip_quad_z(r0, r1, r2, r3);
        if (surf.n >= 3u) {
            diff = integrate_poly5(surf);
            let mp1 = Poly5(
                apply_minv(t1, surf.c0),
                apply_minv(t1, surf.c1),
                apply_minv(t1, surf.c2),
                select(vec3<f32>(0.0, 0.0, 1.0), apply_minv(t1, surf.c3), surf.n >= 4u),
                select(vec3<f32>(0.0, 0.0, 1.0), apply_minv(t1, surf.c4), surf.n >= 5u),
                surf.n,
            );
            if (mp1.c0.z >= 0.0 && mp1.c1.z >= 0.0 && mp1.c2.z >= 0.0 && mp1.c3.z >= 0.0 && mp1.c4.z >= 0.0) {
                spec1 = integrate_poly5(mp1);
            } else if (mp1.n <= 4u) {
                spec1 = integrate_poly5(clip_quad_z(mp1.c0, mp1.c1, mp1.c2, select(mp1.c2, mp1.c3, mp1.n == 4u)));
            } else {
                spec1 = clip_and_integrate_poly5(mp1);
            }
            let mp2 = Poly5(
                apply_minv(t1_b, surf.c0),
                apply_minv(t1_b, surf.c1),
                apply_minv(t1_b, surf.c2),
                select(vec3<f32>(0.0, 0.0, 1.0), apply_minv(t1_b, surf.c3), surf.n >= 4u),
                select(vec3<f32>(0.0, 0.0, 1.0), apply_minv(t1_b, surf.c4), surf.n >= 5u),
                surf.n,
            );
            if (mp2.c0.z >= 0.0 && mp2.c1.z >= 0.0 && mp2.c2.z >= 0.0 && mp2.c3.z >= 0.0 && mp2.c4.z >= 0.0) {
                spec2 = integrate_poly5(mp2);
            } else if (mp2.n <= 4u) {
                spec2 = integrate_poly5(clip_quad_z(mp2.c0, mp2.c1, mp2.c2, select(mp2.c2, mp2.c3, mp2.n == 4u)));
            } else {
                spec2 = clip_and_integrate_poly5(mp2);
            }
        }
    }
    var back = 0.0;
    if (want_back && (r0.z < 0.0 || r1.z < 0.0 || r2.z < 0.0 || r3.z < 0.0)) {
        back = integrate_poly5(clip_quad_z(-r0, -r1, -r2, -r3));
    }
    return vec4<f32>(spec1, diff, back, spec2);
}

// Specular-only LTC form factor for secondary lobes (e.g. PEI spring-steel undercoat)
// that discard diffuse and back-face integrals, saving a full 5-edge polygon integration.
fn ltc_eval_quad_spec(
    p: vec3<f32>,
    basis: mat3x3<f32>,
    t1: vec4<f32>,
    quad: AreaQuadLight,
) -> f32 {
    let to_light = quad.pos_hw.xyz - p;
    if (quad.n_pad.w < 0.5 && dot(to_light, quad.n_pad.xyz) >= 0.0) {
        return 0.0;
    }
    let du = quad.u_hh.xyz * quad.pos_hw.w;
    let dv = quad.v_area.xyz * quad.u_hh.w;
    let c_tl = basis * to_light;
    let c_du = basis * du;
    let c_dv = basis * dv;
    let r0 = c_tl - c_du - c_dv;
    let r1 = c_tl + c_du - c_dv;
    let r2 = c_tl + c_du + c_dv;
    let r3 = c_tl - c_du + c_dv;
    if (!(r0.z >= 0.0 || r1.z >= 0.0 || r2.z >= 0.0 || r3.z >= 0.0)) {
        return 0.0;
    }
    let surf = clip_quad_z(r0, r1, r2, r3);
    if (surf.n < 3u) {
        return 0.0;
    }
    let mp = Poly5(
        apply_minv(t1, surf.c0),
        apply_minv(t1, surf.c1),
        apply_minv(t1, surf.c2),
        select(vec3<f32>(0.0, 0.0, 1.0), apply_minv(t1, surf.c3), surf.n >= 4u),
        select(vec3<f32>(0.0, 0.0, 1.0), apply_minv(t1, surf.c4), surf.n >= 5u),
        surf.n,
    );
    if (mp.c0.z >= 0.0 && mp.c1.z >= 0.0 && mp.c2.z >= 0.0 && mp.c3.z >= 0.0 && mp.c4.z >= 0.0) {
        return integrate_poly5(mp);
    } else if (mp.n <= 4u) {
        return integrate_poly5(clip_quad_z(mp.c0, mp.c1, mp.c2, select(mp.c2, mp.c3, mp.n == 4u)));
    }
    return clip_and_integrate_poly5(mp);
}

fn ltc_lookup(roughness: f32, ndotv: f32, out_t1: ptr<function, vec4<f32>>, out_t2: ptr<function, vec2<f32>>) {
    let r = clamp(roughness, 0.04, 1.0);
    let nv = clamp(ndotv, 0.0, 1.0);
    let uv = vec2<f32>(r, sqrt(1.0 - nv)) * LUT_SCALE + vec2<f32>(LUT_BIAS);
    *out_t1 = textureSampleLevel(ltc1_tex, lin_sampler, uv, 0.0);
    *out_t2 = textureSampleLevel(ltc2_tex, lin_sampler, uv, 0.0).xy;
}

// 16-tap rotated Vogel-disk PCSS soft shadow aligned with the Grazing Key Softbox.
// Uses incremental 2x2 golden-angle rotation (zero trig inside loops) and a 1-tap
// thickness-only fast path when `depth_only` is true (surfaces backfacing the key).
fn sample_pcss_shadow(world_pos: vec3<f32>, bias_n: vec3<f32>, screen_px: vec2<f32>, depth_only: bool, soft_scale: f32, slope_t: f32, light_dir: vec3<f32>) -> vec2<f32> {
    if (u_shadow.params.w < 0.5) {
        return vec2<f32>(1.0, 100.0);
    }
    let print_w = 1.0 - soft_scale;
    let n_bias = u_shadow.params.z * (1.05 + 3.2 * slope_t) * print_w;
    let ray_bias = (0.55 + 1.85 * slope_t * slope_t + 0.80 * slope_t * slope_t * slope_t + 0.55 * slope_t) * print_w;
    let biased = world_pos + bias_n * n_bias + light_dir * ray_bias;
    let clip = u_shadow.light_view_proj * vec4<f32>(biased, 1.0);
    let ndc = clip.xyz / max(clip.w, 1e-6);
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z <= 0.0 || ndc.z >= 1.0) {
        return vec2<f32>(1.0, 100.0);
    }
    let cmp_z = ndc.z - select(u_shadow.params.y * (1.0 + 2.4 * slope_t), 0.00012, soft_scale > 0.5);
    let dims = vec2<f32>(textureDimensions(shadow_map));
    let max_px = vec2<i32>(dims) - vec2<i32>(1);
    let half_ext = max(u_real.params.w, 15.0);
    let depth_range = max(half_ext * 9.6 - 1.0, 1.0);
    if (depth_only) {
        let spx = clamp(vec2<i32>(uv * dims), vec2<i32>(0), max_px);
        let sd = textureLoad(shadow_map, spx, 0);
        let dist_mm = select(100.0, max((cmp_z - sd) * depth_range, 0.0), sd < cmp_z);
        return vec2<f32>(select(1.0, 0.0, sd < cmp_z), dist_mm);
    }
    if (soft_scale < 0.5) {
        // Print self-shadowing: world-mm 2-ring 13-tap studio softbox PCF so chimney/cabin
        // shadows on the roof and deck feather smoothly like Render Photo PT instead of
        // carving a razor-sharp 0.2mm cutout.
        let r1 = clamp(0.45 / (2.0 * half_ext), u_shadow.params.x * 4.5, 0.011);
        let d1 = r1 * 0.7071;
        let r2 = clamp(1.10 / (2.0 * half_ext), u_shadow.params.x * 10.0, 0.025);
        let a2 = r2 * 0.9239;
        let b2 = r2 * 0.3827;
        var sum = textureSampleCompareLevel(shadow_map, shadow_sampler, uv, cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( r1,  0.0), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-r1,  0.0), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( 0.0,  r1), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( 0.0, -r1), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( d1,  d1), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-d1,  d1), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( d1, -d1), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-d1, -d1), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( a2,  b2), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-b2,  a2), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-a2, -b2), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( b2, -a2), cmp_z);
        let spx = clamp(vec2<i32>(uv * dims), vec2<i32>(0), max_px);
        let sd = textureLoad(shadow_map, spx, 0);
        let dist_mm = select(100.0, max((cmp_z - sd) * depth_range, 0.0), sd < cmp_z);
        return vec2<f32>(sum / 13.0, dist_mm);
    }
    if ((u_real.flags.x & 1u) != 0u) {
        // Dynamic performance tier >= 1: fast 9-tap softbox-matched 2-ring PCF
        // (preserves Tier 0 studio penumbra softness without blocker-search cost,
        // eliminating the dark hard-edged shadow pop during touch/orbit).
        let pen_mm = mix(0.55, 1.40, soft_scale);
        let r_out = clamp(pen_mm / (2.0 * half_ext), u_shadow.params.x * 1.15, 0.025);
        let r_in = r_out * 0.45;
        let d_out = r_out * 0.7071;
        var sum = textureSampleCompareLevel(shadow_map, shadow_sampler, uv, cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( r_in,  0.0), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-r_in,  0.0), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( 0.0,  r_in), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( 0.0, -r_in), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( d_out,  d_out), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-d_out,  d_out), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( d_out, -d_out), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-d_out, -d_out), cmp_z);
        return vec2<f32>(sum / 9.0, 2.0);
    }
    const VOGEL_8: array<vec2<f32>, 8> = array<vec2<f32>, 8>(
        vec2<f32>(0.2500000, 0.0000000),
        vec2<f32>(-0.3192901, 0.2924959),
        vec2<f32>(0.0488725, -0.5568765),
        vec2<f32>(0.4024445, 0.5249176),
        vec2<f32>(-0.7385351, -0.1306365),
        vec2<f32>(0.6996049, -0.4450314),
        vec2<f32>(-0.2340042, 0.8704838),
        vec2<f32>(-0.4462713, -0.8592682),
    );
    const VOGEL_16: array<vec2<f32>, 16> = array<vec2<f32>, 16>(
        vec2<f32>(0.1767767, 0.0000000),
        vec2<f32>(-0.2257722, 0.2068258),
        vec2<f32>(0.0345581, -0.3937712),
        vec2<f32>(0.2845712, 0.3711728),
        vec2<f32>(-0.5222232, -0.0923739),
        vec2<f32>(0.4946954, -0.3146847),
        vec2<f32>(-0.1654659, 0.6155250),
        vec2<f32>(-0.3155615, -0.6075944),
        vec2<f32>(0.6846422, 0.2500302),
        vec2<f32>(-0.7122561, 0.2940090),
        vec2<f32>(0.3433545, -0.7337286),
        vec2<f32>(0.2537302, 0.8089320),
        vec2<f32>(-0.7647459, -0.4431859),
        vec2<f32>(0.8971340, -0.1972324),
        vec2<f32>(-0.5475069, 0.7787722),
        vec2<f32>(-0.1264868, -0.9760897),
    );
    let phi0 = ign(screen_px) * (2.0 * PI);
    let c0 = cos(phi0);
    let s0 = sin(phi0);
    let rot = mat2x2<f32>(vec2<f32>(c0, s0), vec2<f32>(-s0, c0));

    // 1. Blocker search (8 precomputed Vogel-disk taps, zero runtime sqrt).
    // Radius matches the physical 290 mm Studio Key Softbox at ~360 mm distance.
    let search_mm = mix(1.8, 14.5, soft_scale);
    let search_uv = clamp(search_mm / (2.0 * half_ext), u_shadow.params.x * 2.5, 0.16);
    let rot_search = rot * search_uv;
    var blocker_sum = 0.0;
    var max_blocker = 0.0;
    var blockers = 0.0;
    for (var i = 0u; i < 8u; i++) {
        let suv = uv + rot_search * VOGEL_8[i];
        let spx = clamp(vec2<i32>(suv * dims), vec2<i32>(0), max_px);
        let sd = textureLoad(shadow_map, spx, 0);
        if (sd < cmp_z) {
            blocker_sum += sd;
            max_blocker = max(max_blocker, sd);
            blockers += 1.0;
        }
    }
    if (blockers < 0.5) {
        return vec2<f32>(1.0, 100.0);
    }
    let avg_blocker = blocker_sum / blockers;
    // Blend toward closest-to-bed blocker so low hull overhangs stay tight while tall cabin
    // geometry feathers out to the full 290 mm softbox penumbra.
    let eff_blocker = mix(avg_blocker, max_blocker, 0.78);
    let receiver_dist_mm = max((cmp_z - eff_blocker) * depth_range, 0.0);
    let pen_slope = mix(0.025, 0.045, soft_scale);
    let pen_max = mix(0.75, 1.65, soft_scale);
    let penumbra_mm = clamp(receiver_dist_mm * pen_slope + 0.12, 0.12, pen_max);
    let filter_uv = clamp(penumbra_mm / (2.0 * half_ext), u_shadow.params.x * 0.90, 0.025);

    // 2. 16-tap precomputed Vogel-disk hardware PCF (zero runtime sqrt).
    let rot_filter = rot * filter_uv;
    var vis = 0.0;
    for (var i = 0u; i < 16u; i++) {
        vis += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + rot_filter * VOGEL_16[i], cmp_z);
    }
    return vec2<f32>(vis * 0.0625, receiver_dist_mm);
}

// 2-view visual hull occupancy test using the opposing Key (`shadow_map`) and Rim
// (`rim_shadow_map`, ~171 deg apart in azimuth) depth maps: a 3D point `probe` is
// inside/under the print volume iff occluded from BOTH opposing lights.
fn sample_point_in_hull(probe: vec3<f32>) -> f32 {
    let ck = u_shadow.light_view_proj * vec4<f32>(probe, 1.0);
    let nk = ck.xyz / max(ck.w, 1e-6);
    let uvk = vec2<f32>(nk.x * 0.5 + 0.5, 0.5 - nk.y * 0.5);
    if (uvk.x < 0.0 || uvk.x > 1.0 || uvk.y < 0.0 || uvk.y > 1.0 || nk.z <= 0.0 || nk.z >= 1.0) {
        return 0.0;
    }
    let cr = u_shadow.rim_light_view_proj * vec4<f32>(probe, 1.0);
    let nr = cr.xyz / max(cr.w, 1e-6);
    let uvr = vec2<f32>(nr.x * 0.5 + 0.5, 0.5 - nr.y * 0.5);
    if (uvr.x < 0.0 || uvr.x > 1.0 || uvr.y < 0.0 || uvr.y > 1.0 || nr.z <= 0.0 || nr.z >= 1.0) {
        return 0.0;
    }
    let occ_k = 1.0 - textureSampleCompareLevel(shadow_map, shadow_sampler, uvk, nk.z - u_shadow.params.y * 1.5);
    let occ_r = 1.0 - textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uvr, nr.z - u_shadow.params.y * 2.0);
    return occ_k * occ_r;
}

// World-space 3D overhang contact occlusion on the build plate: probes the 2-view
// visual hull directly above `world` (+3.5, +9.5, +18 mm). Captures tight dark
// contact directly underneath overhanging hulls/brims on ALL sides without false
// positives in the Key or Rim cast shadows.
fn sample_plate_overhang_ao(world: vec3<f32>) -> f32 {
    if (u_shadow.params.w < 0.5) {
        return 1.0;
    }
    let o0 = sample_point_in_hull(vec3<f32>(world.x, world.y, world.z + 3.5));
    let o1 = sample_point_in_hull(vec3<f32>(world.x, world.y, world.z + 9.5));
    let o2 = sample_point_in_hull(vec3<f32>(world.x, world.y, world.z + 18.0));
    return clamp(1.0 - (o0 * 0.50 + o1 * 0.32 + o2 * 0.18), 0.0, 1.0);
}

// Glossy PEI reflection occlusion: marches 6 taps along the macro bed reflection
// vector `reflect(-v, +Z)` against the 2-view visual hull so the shiny PEI plate
// reflects the dark shadowed print silhouette instead of leaking bright studio IBL
// through the boat hull.
fn sample_pei_refl_occ(world: vec3<f32>, v: vec3<f32>) -> f32 {
    if (u_shadow.params.w < 0.5) {
        return 0.0;
    }
    let r_dir = normalize(vec3<f32>(-v.x, -v.y, max(v.z, 0.18)));
    var hit = 0.0;
    hit = max(hit, sample_point_in_hull(world + r_dir * 5.0) * 1.00);
    hit = max(hit, sample_point_in_hull(world + r_dir * 11.0) * 0.98);
    hit = max(hit, sample_point_in_hull(world + r_dir * 19.0) * 0.94);
    hit = max(hit, sample_point_in_hull(world + r_dir * 29.0) * 0.86);
    hit = max(hit, sample_point_in_hull(world + r_dir * 42.0) * 0.74);
    hit = max(hit, sample_point_in_hull(world + r_dir * 58.0) * 0.60);
    return hit;
}

// 16-tap rotated Vogel-disk PCSS soft shadow aligned with the Studio Rim Backlight Strip
// (`lights[1]`, 220x150 mm strip at [+135, +175, +248] mm). Captures the cast shadow
// thrown off the back/stern side of the print toward -X/-Y in both Fast Photo and Slicer.
fn sample_rim_pcss_shadow(world_pos: vec3<f32>, screen_px: vec2<f32>) -> f32 {
    if (u_shadow.params.w < 0.5) {
        return 1.0;
    }
    let clip = u_shadow.rim_light_view_proj * vec4<f32>(world_pos, 1.0);
    let ndc = clip.xyz / max(clip.w, 1e-6);
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z <= 0.0 || ndc.z >= 1.0) {
        return 1.0;
    }
    let dims = vec2<f32>(textureDimensions(rim_shadow_map));
    let rim_texel = 1.0 / max(dims.x, 1.0);
    let cmp_z = ndc.z - 0.00018;
    let half_ext = max(u_real.params.w, 15.0);
    let depth_range = max(half_ext * 9.6 - 1.0, 1.0);

    if ((u_real.flags.x & 1u) != 0u) {
        let r_out = clamp(6.5 / (2.0 * half_ext), rim_texel * 2.5, 0.08);
        let r_in = r_out * 0.45;
        let d_out = r_out * 0.7071;
        var sum = textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv, cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( r_in,  0.0), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>(-r_in,  0.0), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( 0.0,  r_in), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( 0.0, -r_in), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( d_out,  d_out), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>(-d_out,  d_out), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( d_out, -d_out), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>(-d_out, -d_out), cmp_z);
        return sum / 9.0;
    }

    const RIM_VOGEL_8: array<vec2<f32>, 8> = array<vec2<f32>, 8>(
        vec2<f32>(0.2500000, 0.0000000),
        vec2<f32>(-0.3192901, 0.2924959),
        vec2<f32>(0.0488725, -0.5568765),
        vec2<f32>(0.4024445, 0.5249176),
        vec2<f32>(-0.7385351, -0.1306365),
        vec2<f32>(0.6996049, -0.4450314),
        vec2<f32>(-0.2340042, 0.8704838),
        vec2<f32>(-0.4462713, -0.8592682),
    );
    const RIM_VOGEL_16: array<vec2<f32>, 16> = array<vec2<f32>, 16>(
        vec2<f32>(0.1767767, 0.0000000),
        vec2<f32>(-0.2257722, 0.2068258),
        vec2<f32>(0.0345581, -0.3937712),
        vec2<f32>(0.2845712, 0.3711728),
        vec2<f32>(-0.5222232, -0.0923739),
        vec2<f32>(0.4946954, -0.3146847),
        vec2<f32>(-0.1654659, 0.6155250),
        vec2<f32>(-0.3155615, -0.6075944),
        vec2<f32>(0.6846422, 0.2500302),
        vec2<f32>(-0.7122561, 0.2940090),
        vec2<f32>(0.3433545, -0.7337286),
        vec2<f32>(0.2537302, 0.8089320),
        vec2<f32>(-0.7647459, -0.4431859),
        vec2<f32>(0.8971340, -0.1972324),
        vec2<f32>(-0.5475069, 0.7787722),
        vec2<f32>(-0.1264868, -0.9760897),
    );
    let max_px = vec2<i32>(dims) - vec2<i32>(1);
    let phi0 = ign(screen_px + vec2<f32>(17.0, 31.0)) * (2.0 * PI);
    let c0 = cos(phi0);
    let s0 = sin(phi0);
    let rot = mat2x2<f32>(vec2<f32>(c0, s0), vec2<f32>(-s0, c0));

    let search_uv = clamp(11.0 / (2.0 * half_ext), rim_texel * 2.0, 0.13);
    let rot_search = rot * search_uv;
    var blocker_sum = 0.0;
    var max_blocker = 0.0;
    var blockers = 0.0;
    for (var i = 0u; i < 8u; i++) {
        let suv = uv + rot_search * RIM_VOGEL_8[i];
        let spx = clamp(vec2<i32>(suv * dims), vec2<i32>(0), max_px);
        let sd = textureLoad(rim_shadow_map, spx, 0);
        if (sd < cmp_z) {
            blocker_sum += sd;
            max_blocker = max(max_blocker, sd);
            blockers += 1.0;
        }
    }
    if (blockers < 0.5) {
        return 1.0;
    }
    let avg_blocker = blocker_sum / blockers;
    let eff_blocker = mix(avg_blocker, max_blocker, 0.78);
    let receiver_dist_mm = max((cmp_z - eff_blocker) * depth_range, 0.0);
    let penumbra_mm = clamp(receiver_dist_mm * 0.040 + 0.12, 0.12, 1.45);
    let filter_uv = clamp(penumbra_mm / (2.0 * half_ext), rim_texel * 0.90, 0.022);

    let rot_filter = rot * filter_uv;
    var vis = 0.0;
    for (var i = 0u; i < 16u; i++) {
        vis += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + rot_filter * RIM_VOGEL_16[i], cmp_z);
    }
    return vis * 0.0625;
}

// Fast 5-tap soft PCF self-shadow on printed filament against `rim_shadow_map`
// so cabin/box/chimney cast proper Rim-light self-shadows onto the front deck.
fn sample_rim_print_shadow(world_pos: vec3<f32>, bias_n: vec3<f32>, light_dir: vec3<f32>, slope_t: f32) -> f32 {
    if (u_shadow.params.w < 0.5) {
        return 1.0;
    }
    let biased = world_pos + bias_n * (u_shadow.params.z * (1.2 + 2.6 * slope_t)) + light_dir * (0.45 + 1.2 * slope_t);
    let clip = u_shadow.rim_light_view_proj * vec4<f32>(biased, 1.0);
    let ndc = clip.xyz / max(clip.w, 1e-6);
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z <= 0.0 || ndc.z >= 1.0) {
        return 1.0;
    }
    let cmp_z = ndc.z - (u_shadow.params.y * (1.4 + 2.2 * slope_t));
    let r = clamp(0.85 / max(2.0 * u_real.params.w, 30.0), 0.0020, 0.012);
    var sum = textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv, cmp_z);
    sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( r,  r), cmp_z);
    sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>(-r,  r), cmp_z);
    sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( r, -r), cmp_z);
    sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>(-r, -r), cmp_z);
    return sum * 0.20;
}

// Distance-filtered procedural Voronoi for powder-coated textured PEI plate (0.32 mm grain).

// Fast 2x2 bounded-jitter Voronoi (4 cells instead of 9 = 2.25x faster).
// Shifting base to floor(p - 0.5) and bounding jitter to [0.12, 0.88] guarantees
// the closest and 2nd-closest pebble seeds lie inside the 2x2 neighborhood with
// zero cell-boundary seams.

// F1-only 2x2 Voronoi for secondary 0.34mm micro-grit (skips d2 tracking and both sqrts).




// Recessed Tron-like cyan LED perimeter edge glow (mirrors locked `pathtrace_v2.wgsl`).

// ============================================================================
// 1. Studio Cyclorama Background
// ============================================================================
struct BgOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_bg(@builtin(vertex_index) vi: u32) -> BgOut {
    let p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    )[vi];
    var out: BgOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}

@fragment
fn fs_bg(in: BgOut) -> @location(0) vec4<f32> {
    return vec4<f32>(eval_studio_backdrop(in.uv), 1.0);
}

@fragment
fn fs_bg_display(in: BgOut) -> @location(0) vec4<f32> {
    return encode_display(eval_studio_backdrop(in.uv), in.uv, in.pos.xy);
}

// ============================================================================
// 2. Powder-Coated Textured PEI Build Plate
// ============================================================================
struct PlateOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) clip_xyw: vec3<f32>,
};

@vertex
fn vs_plate(@location(0) pos: vec3<f32>) -> PlateOut {
    let wp = vec3<f32>(pos.x, pos.y, pos.z + u_real.params.y);
    let clip = u_globals.view_proj * vec4<f32>(wp, 1.0);
    var out: PlateOut;
    out.world = wp;
    out.clip_position = clip;
    out.clip_xyw = clip.xyw;
    return out;
}

fn eval_pei_plate(world: vec3<f32>, _dpdx_xy: vec2<f32>, _dpdy_xy: vec2<f32>, frag_xy: vec2<f32>, _px_mm: f32, edge_fw: f32, use_shadow: bool) -> vec3<f32> {
    // Shared baked seamless 512x512 mipmapped PEI grain with 8x hardware
    // anisotropic filtering (replaces 4x RGSS x 4 Simplex octaves per pixel).
    // Preserves crisp 3D powder-coat relief at deep grazing angles while the
    // unnormalized mip-averaged normal length drives exact Toksvig AA.
    let chunk_v = pei_chunk_variance(world.xy);
    // Dual-tap rotated + incommensurately scaled stochastic blend breaks up
    // 20 mm repeating tile patterns across the 220x220 mm plate while preserving
    // crisp 3D powder-coat relief via variance-preserving normal weighting.
    let uv_a = world.xy * (1.0 / 20.0);
    let rc = 0.809017; // cos(36 deg)
    let rs = 0.587785; // sin(36 deg)
    let uv_b = vec2<f32>(world.x * rc - world.y * rs, world.x * rs + world.y * rc) * (1.0 / 27.4) + vec2<f32>(0.371, 0.619);
    let ga = textureSample(pei_grain_tex, pei_sampler, uv_a);
    let gb = textureSample(pei_grain_tex, pei_sampler, uv_b);
    // Aperiodic Simplex macro blend mask eliminates periodic sin*cos dark bands
    // when zoomed out over the full 220x220 mm plate.
    let w_blend = smoothstep(-0.22, 0.22, chunk_v.x);
    let na_avg = vec3<f32>(ga.rg * 2.0 - 1.0, max(ga.b, 0.05));
    let nb_raw = gb.rg * 2.0 - 1.0;
    let nb_rot = vec2<f32>(nb_raw.x * rc + nb_raw.y * rs, -nb_raw.x * rs + nb_raw.y * rc);
    let nb_avg = vec3<f32>(nb_rot, max(gb.b, 0.05));
    let n_xy_blend = mix(na_avg.xy, nb_avg.xy, w_blend);
    let n_z_blend = mix(na_avg.z, nb_avg.z, w_blend);
    let n_len = mix(length(na_avg), length(nb_avg), w_blend);
    let n_damp = vec3<f32>(n_xy_blend.x * 0.88, n_xy_blend.y * 0.88, n_z_blend);
    let n = normalize(n_damp);
    let toksvig_var = clamp((1.0 - n_len) / max(n_len, 0.25) * 0.42, 0.0, 0.14);
    let h_comb = mix(ga.a, gb.a, w_blend);
    let cavity = smoothstep(0.12, 0.72, h_comb);
    let pei_ao = 0.52 + 0.48 * cavity;
    let crest = smoothstep(0.45, 0.92, h_comb);
    let rough = clamp(mix(0.38, 0.24, crest) + chunk_v.x * 0.025, 0.24, 0.48);
    let pei_ior = mix(1.48, 1.60, crest);
    let v_vec = u_globals.camera_pos - world;
    let v = v_vec / max(length(v_vec), 1e-6);
    let ndv = max(dot(n, v), 0.0);

    // Locked PEI v10 dual-layer physical BSDF:
    //   Lobe 1: Bumped translucent yellowish-amber PEI dielectric coat.
    //   Lobe 2: Flat-ish silver spring-steel sheet seen through Beer-Lambert amber coat.
    //   Lobe 3: Deep warm-amber internal PEI scatter.
    let edge_d = min(min(world.x, 220.0 - world.x), min(world.y, 220.0 - world.y));
    let edge_fade = smoothstep(0.0, 1.8, edge_d);
    let chunk_scale = 1.0 + chunk_v.x * 0.08;
    let macro_var = chunk_scale;
    let base_col = vec3<f32>(0.068, 0.046, 0.020) * pei_ao * macro_var * mix(0.40, 1.0, edge_fade);

    let r0_coat = (pei_ior - 1.0) / (pei_ior + 1.0);
    let f0_coat = r0_coat * r0_coat;
    let f0_c = vec3<f32>(f0_coat);
    let coat_tint = vec3<f32>(1.00, 0.92, 0.74);

    let cos_path = max(abs(v.z), 0.25);
    let coat_thick = 1.0 + chunk_v.y * 0.09;
    let pei_amber_trans = exp(-vec3<f32>(0.18, 0.42, 1.15) * ((0.34 + 0.24 / cos_path) * coat_thick));
    let silver_steel = vec3<f32>(0.88, 0.90, 0.93);
    let steel_tint = silver_steel * pei_amber_trans * (0.42 * pei_ao * macro_var * mix(0.45, 1.0, edge_fade));

    // Single world-space PCSS shadow from the Studio Key Softbox (no view-dependent
    // screen-space GTAO shadow on the flat PEI plate, which otherwise swings behind
    // the print as a second shadow and darkens heavily at low grazing angles).
    var sh = 1.0;
    var sh_rim = 1.0;
    if (use_shadow) {
        sh = sample_pcss_shadow(world, vec3<f32>(0.0, 0.0, 1.0), frag_xy, false, 1.0, 0.0, vec3<f32>(0.0, 0.0, 1.0)).x;
        sh_rim = sample_rim_pcss_shadow(world, frag_xy);
    }

    // Exact 2x2 RGSS Toksvig AA + mild footprint floor for PEI coat roughness.
    let rough_rt = clamp(sqrt(rough * rough + toksvig_var), 0.22, 0.44);

    // Lobe 1 (top bumped PEI coat) LTC lookup
    var t1_c: vec4<f32>;
    var t2_c: vec2<f32>;
    ltc_lookup(rough_rt, ndv, &t1_c, &t2_c);
    let basis_c = ltc_basis(n, v);
    let spec_fc = (f0_c * t2_c.x + (vec3<f32>(1.0) - f0_c) * t2_c.y) * coat_tint * 0.58;
    let om_ndv = 1.0 - ndv;
    let om_ndv2 = om_ndv * om_ndv;
    let trans_top = max(1.0 - (f0_coat + (1.0 - f0_coat) * (om_ndv2 * om_ndv2 * om_ndv)), 0.05);

    // Lobe 2 (underneath silver spring-steel sheet) LTC lookup
    let n_steel = normalize(vec3<f32>(n.x * 0.30, n.y * 0.30, 1.0));
    let ndv_s = max(dot(n_steel, v), 0.0);
    var t1_s: vec4<f32>;
    var t2_s: vec2<f32>;
    ltc_lookup(0.28, ndv_s, &t1_s, &t2_s);
    let basis_s = ltc_basis(n_steel, v);
    let f0_s = vec3<f32>(0.64);
    let spec_fs = (f0_s * t2_s.x + (vec3<f32>(1.0) - f0_s) * t2_s.y) * (trans_top * steel_tint) * 1.20;

    // Analytical broad solid-angle hemisphere occlusion + exact 3D vertical-probe
    // overhang occlusion directly under the hull/brim (100% world-space, camera-invariant).
    let sc = u_real.scene_center_rad.xyz;
    let sr = max(u_real.scene_center_rad.w, 1.0);
    let to_m = vec3<f32>(sc.x, sc.y, u_real.params.y + sr * 0.36) - world;
    let d_m = max(length(to_m), sr * 0.50);
    let cos_m = clamp(to_m.z / d_m, 0.0, 1.0);
    let r_occ = sr * 0.54;
    let model_occ = clamp((r_occ * r_occ) / (d_m * d_m) * (0.45 + 0.55 * cos_m), 0.0, 0.68);
    let solid_ao = 1.0 - model_occ;
    var hull_ao = 1.0;
    var refl_hit = 0.0;
    if (use_shadow) {
        let d_sc = world.xy - sc.xy;
        let d_sc_xy2 = dot(d_sc, d_sc);
        let sr2 = sr * sr;
        if (d_sc_xy2 < sr2 * 2.1025) {
            hull_ao = sample_plate_overhang_ao(world);
        }
        if (d_sc_xy2 < sr2 * 6.25) {
            refl_hit = sample_pei_refl_occ(world, v);
        }
    }
    // 2-view visual hull overhang occlusion has zero false positives in Key/Rim
    // cast shadows, so apply it directly under overhangs on all sides.
    let overhang_vis = hull_ao;
    let hemi_ao = solid_ao * mix(0.18, 1.0, overhang_vis);
    let amb_ao = mix(0.24, 1.0, hemi_ao) * mix(1.0, 0.42, refl_hit);

    // Effective Key & Rim visibilities: softbox PCSS shadow combined with tight hull overhang contact.
    let key_vis = sh * mix(0.30, 1.0, overhang_vis);
    let rim_vis = sh_rim * mix(0.30, 1.0, overhang_vis);

    var col = vec3<f32>(0.0);
    // Quad 0: Studio Key Softbox — 290 mm softbox PCSS shadow on the PEI plate.
    if (key_vis > 1e-4) {
        let kc = ltc_eval_quad_triple(world, basis_c, t1_c, u_real.lights[0], false);
        let ks = ltc_eval_quad_spec(world, basis_s, t1_s, u_real.lights[0]);
        col += u_real.lights[0].emission.xyz * (trans_top * base_col * kc.y + spec_fc * kc.x + spec_fs * ks * 1.16) * key_vis * 0.91;
    }

    // Quad 1: Warm Backlight Rim Strip — 220x150 mm strip PCSS shadow from `rim_shadow_map`.
    if (rim_vis > 1e-4) {
        let rc = ltc_eval_quad_triple(world, basis_c, t1_c, u_real.lights[1], false);
        let rs = ltc_eval_quad_spec(world, basis_s, t1_s, u_real.lights[1]);
        col += u_real.lights[1].emission.xyz * (trans_top * base_col * rc.y + spec_fc * rc.x + spec_fs * rs) * rim_vis * 0.96;
    }

    // Passive Bounce Cards (occluded by world-space hemisphere, overhang, & glossy reflection occlusion)
    let bounce_spec_occ = mix(1.0, 0.18, refl_hit);
    for (var b = 0u; b < 2u; b++) {
        let bc = ltc_eval_quad_triple(world, basis_c, t1_c, u_real.bounce[b], false);
        let bs = ltc_eval_quad_spec(world, basis_s, t1_s, u_real.bounce[b]);
        col += u_real.bounce[b].emission.xyz * (0.21 * amb_ao) * (trans_top * base_col * bc.y + (spec_fc * bc.x + spec_fs * bs) * bounce_spec_occ);
    }

    // Studio environment IBL: occluded by true 3D hemisphere + overhang contact AO
    // AND 2-view visual-hull specular reflection occlusion (`refl_hit`), so glossy
    // reflections facing the boat hull darken like PT instead of leaking studio sky.
    let refl_c = reflect(-v, n);
    let refl_s = reflect(-v, n_steel);
    let env_diff = eval_studio_env(n);
    let env_c = mix(eval_studio_env(refl_c), env_diff, rough_rt * rough_rt * 0.85);
    let env_s = mix(eval_studio_env(refl_s), eval_studio_env(n_steel), 0.12);
    let coat_ind_ratio = vec3<f32>(0.90, 0.848, 0.757);
    let env_sky_occ = mix(0.16, 0.62, smoothstep(0.56, 0.84, max(v.z, 0.0)));
    let spec_occ = mix(0.36, 0.94, hemi_ao) * mix(1.0, 0.10, refl_hit) * env_sky_occ;
    col += trans_top * base_col * env_diff * amb_ao * 0.85 + (spec_fc * coat_ind_ratio * env_c + spec_fs * env_s) * spec_occ;

    // Physical print-to-PEI color bounce & glossy hull reflection: when `refl_hit`
    // intercepts the boat, replace occluded studio sky with subtle dark crimson hull bounce.
    let raw_fil = u_real.filament_color_rough.xyz;
    let fil_red = vec3<f32>(raw_fil.r * 1.15, raw_fil.g * 1.15, raw_fil.b * 1.15);
    let fil_bounce = mix(fil_red, vec3<f32>(0.55, 0.50, 0.48), 0.28);
    let print_bounce_w = (model_occ * 0.10 + refl_hit * 0.08) * pei_ao * mix(0.45, 1.0, edge_fade);
    col += fil_bounce * (spec_fc * 0.30 + spec_fs * 0.40 + base_col * 2.5) * print_bounce_w;

    // Recessed Tron-like cyan LED perimeter edge glow
    col += eval_pei_edge_glow(world.xy, edge_fw, rough);
    return max(col, vec3<f32>(0.0));
}

// Reconstruct exact world-space (x, y, z_bed) directly from hardware pixel
// coordinates `@builtin(position).xy` and `u_globals.view_proj` via a 2x2
// linear solve on the `z = u_real.params.y` plane. Eliminates mobile-GPU
// perspective-interpolation seams along the shared diagonal of the 2-triangle
// 220x220 mm build plate at extreme macro zoom.
fn plate_world_exact(in_world: vec3<f32>, clip_xyw: vec3<f32>, frag_xy: vec2<f32>) -> vec3<f32> {
    let ndc_interp = clip_xyw.xy / max(abs(clip_xyw.z), 1e-6);
    let ao_dims = vec2<f32>(textureDimensions(gtao_tex));
    var ndc = ndc_interp;
    if (ao_dims.x > 2.0 && ao_dims.y > 2.0) {
        let ndc_exact = vec2<f32>(
            (frag_xy.x / ao_dims.x) * 2.0 - 1.0,
            1.0 - (frag_xy.y / ao_dims.y) * 2.0,
        );
        if (abs(ndc_exact.x - ndc_interp.x) < 0.02 && abs(ndc_exact.y - ndc_interp.y) < 0.02) {
            ndc = ndc_exact;
        }
    }
    let z = u_real.params.y;
    let m = u_globals.view_proj;
    let a00 = m[0].x - ndc.x * m[0].w;
    let a01 = m[1].x - ndc.x * m[1].w;
    let b0  = -((m[2].x - ndc.x * m[2].w) * z + (m[3].x - ndc.x * m[3].w));
    let a10 = m[0].y - ndc.y * m[0].w;
    let a11 = m[1].y - ndc.y * m[1].w;
    let b1  = -((m[2].y - ndc.y * m[2].w) * z + (m[3].y - ndc.y * m[3].w));
    let det = a00 * a11 - a01 * a10;
    if (abs(det) < 1e-10) {
        return in_world;
    }
    let inv_det = 1.0 / det;
    return vec3<f32>((b0 * a11 - a01 * b1) * inv_det, (a00 * b1 - b0 * a10) * inv_det, z);
}

@fragment
fn fs_plate(in: PlateOut) -> @location(0) vec4<f32> {
    let world = plate_world_exact(in.world, in.clip_xyw, in.clip_position.xy);
    let dpdx_xy = dpdx(world.xy);
    let dpdy_xy = dpdy(world.xy);
    let px_mm = max(length(dpdx_xy), length(dpdy_xy));
    let edge_d = min(min(world.x, 220.0 - world.x), min(world.y, 220.0 - world.y));
    let edge_fw = max(fwidth(edge_d), 0.14);
    return vec4<f32>(eval_pei_plate(world, dpdx_xy, dpdy_xy, in.clip_position.xy, px_mm, edge_fw, true), 1.0);
}

@fragment
fn fs_plate_display(in: PlateOut) -> @location(0) vec4<f32> {
    let world = plate_world_exact(in.world, in.clip_xyw, in.clip_position.xy);
    let dpdx_xy = dpdx(world.xy);
    let dpdy_xy = dpdy(world.xy);
    let px_mm = max(length(dpdx_xy), length(dpdy_xy));
    let edge_d = min(min(world.x, 220.0 - world.x), min(world.y, 220.0 - world.y));
    let edge_fw = max(fwidth(edge_d), 0.14);
    let ndc = in.clip_xyw.xy / max(abs(in.clip_xyw.z), 1e-6);
    let puv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let hdr_raw = eval_pei_plate(world, dpdx_xy, dpdy_xy, in.clip_position.xy, px_mm, edge_fw, true);
    let lum_raw = dot(hdr_raw, vec3<f32>(0.2126, 0.7152, 0.0722));
    let msaa_comp = mix(1.0, 1.24, smoothstep(0.05, 0.42, lum_raw));
    return encode_display(hdr_raw * msaa_comp, puv, in.clip_position.xy);
}

// ============================================================================
// 3. Single-Color Printed Filament (Deep Satin Crimson PLA)
// ============================================================================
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




// 3D value noise with analytic gradient `vec4(val, ddx, ddy, ddz)` in 8 hashes.

@vertex
fn vs_swept(v: SweptVertexInput) -> SweptOut {
    var out: SweptOut;
    // Printed extruded plastic ONLY (1..=12) plus Render-only 3D defect geometry
    // (22 = stringing wisps, 23 = ooze blobs / steam-pop zits / Z-seam scars).
    // Clip in the vertex stage so hardware Early-Z stays enabled (zero `discard`).
    let is_defect = v.line_type == 22u || v.line_type == 23u;
    if (!is_defect && (v.line_type == 0u || v.line_type >= 13u || ((u_globals.color_mode.y >> v.line_type) & 1u) == 0u)) {
        out.clip_position = vec4<f32>(0.0, 0.0, 2.0, 1.0);
        out.normal = vec3<f32>(0.0, 0.0, 1.0);
        out.world_pos = vec3<f32>(0.0);
        out.line_type = v.line_type;
        return out;
    }
    var wp = v.pos;
    if (!is_defect && u_real.defect_b.x > 1e-4) {
        let sh = layer_shift_xy(wp.z, u_real.params.y, u_real.defect_b.x);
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
    let n_var = dot(dndx, dndx) + dot(dndy, dndy);
    let n_rate = sqrt(max(n_var, 0.0));
    let face_cross = cross(dpdx_w, dpdy_w);
    let face_len = length(face_cross);

    let is_string = in.line_type == 22u;
    let is_blob = in.line_type == 23u;

    let px_mm_n = max(length(dpdx_w), length(dpdy_w));
    let nl = length(in.normal);
    let n_raw = select(vec3<f32>(0.0, 0.0, 1.0), in.normal / max(nl, 1e-6), nl > 1e-6);
    let geo_raw = select(n_raw, face_cross / max(face_len, 1e-12), face_len > 1e-12);
    let geo_n = select(-geo_raw, geo_raw, dot(geo_raw, n_raw) >= 0.0);
    // Pixel-scale Nyquist bead AA: eliminates ±62° vertical Z-sawtooth & concentric
    // Moiré rings on curved overhanging bows while keeping flat caps & close-up relief.
    // Distance-based Nyquist bead resolve: strictly smooth across every bevel angle
    // (never oscillates per-bevel like screen-space dpdx/dpdy foreshortening), so
    // curved bows & gunwales stay 100% ring-free at normal distance while close-up
    // zoom (< 75 mm) smoothly restores full 3D bead relief.
    let v_cam = u_globals.camera_pos - in.world_pos;
    let vl = length(v_cam);
    let bead_resolve = smoothstep(75.0, 32.0, vl);
    let is_horiz_role = is_horizontal_bead_role(in.line_type);
    let wall_n = resolve_bead_wall_normal(in.normal, geo_n, bead_resolve);
    let ao_dims = max(vec2<f32>(textureDimensions(gtao_tex)), vec2<f32>(1.0));
    let ao_s = textureSampleLevel(gtao_tex, lin_sampler, in.clip_position.xy / ao_dims, 0.0);
    // Full 3D bilateral-filtered macroscopic world normal from ±2px depth reconstruction:
    // eliminates horizontal XY normal striations on curved bows/hawseholes AND restores
    // luminous upward-facing gunwale/chimney/roof top rims at zero extra cost.
    let depth_n_raw = ao_s.gba * 2.0 - vec3<f32>(1.0);
    // On vertical/overhanging perimeter walls (!is_horiz_role), stacked FDM beads
    // average out steep vertical depth ramps (like the 1mm port-hole collar or
    // gunwale lip) rather than acting like a smooth 45-90 deg glossy clay dome.
    // Compressing depth_n.z by 0.42 on perimeter walls eliminates the bright/dark
    // concentric bullseye halo around the port hole while keeping bow shading silky.
    // True macroscopic upward-facing perimeter top caps (gunwale top, chimney rim,
    // roof edge) have BOTH upward geo_n.z > 0.72 AND upward macro depth_n_raw.z > 0.52.
    // Exempt them from dn_z_damp = 0.16 so top rims recover full overhead studio light
    // while vertical walls & the port-hole collar (depth_n_raw.z < 0.45) stay damped.
    let is_top_cap = !is_horiz_role && geo_n.z > 0.80 && depth_n_raw.z > 0.68;
    let dn_z_damp = select(0.16, 1.0, is_horiz_role || is_top_cap);
    let depth_n_damped = vec3<f32>(depth_n_raw.x, depth_n_raw.y, depth_n_raw.z * dn_z_damp);
    let depth_n_len = length(depth_n_damped);
    let depth_n = select(wall_n, depth_n_damped / max(depth_n_len, 1e-6), depth_n_len > 0.15);
    let wall_macro_n = mix(depth_n, wall_n, bead_resolve);
    let top_cap_blend = smoothstep(0.80, 0.94, geo_n.z) * smoothstep(0.68, 0.84, depth_n_raw.z);
    let is_flat_cap = select(
        max(smoothstep(0.92, 0.98, geo_n.z) * bead_resolve, top_cap_blend * 0.62),
        smoothstep(0.55, 0.85, geo_n.z),
        is_horiz_role,
    );
    let macro_mix = mix(wall_macro_n, geo_n, is_flat_cap);
    let macro_n = macro_mix / max(length(macro_mix), 1e-6);
    // Pixel-footprint bounded 45-deg top-infill relief (recovers crisp gunwale/roof/deck hatch).
    let top_infill_relief = select(0.0, smoothstep(0.58, 0.16, px_mm_n) * 0.38, is_horiz_role && geo_n.z > 0.70);
    let relief = max(min(smoothstep(0.45, 0.14, n_rate), mix(bead_resolve, 1.0, is_flat_cap)), top_infill_relief);
    let z_above_bed = max(in.world_pos.z - u_real.params.y, 0.0);
    let layer_h = 0.20;
    let dz_px = sqrt(dpdx_w.z * dpdx_w.z + dpdy_w.z * dpdy_w.z);
    let wall_excl_cap = smoothstep(0.68, 0.22, abs(macro_n.z)) * (1.0 - is_flat_cap);

    // 2-Scale GPU-Rendered FDM Layer Lines (zero extra triangles, zero wood-grain Moire):
    //   Scale A (Periodic 0.20mm bead ridges): strictly Nyquist-gated to >= 2.0 px/layer
    //     (dz_px < 0.105 mm) so close-up / HiDPI views resolve every individual 0.20 mm bead
    //     ridge and weld groove cleanly without ever beating into diagonal wood-grain Moire.
    //   Scale B (Aperiodic horizontal per-layer FDM extrusion strata): 3-tap vertical
    //     sub-pixel box average of per-layer flow, Z-step tilt, and gloss variation across
    //     ALL printed walls from layer 1 to the top layer — gives unmistakable horizontal
    //     3D-printed texture everywhere (bow, gunwale, cabin, chimney) with zero Moire.
    // C1-smooth band-limited 1D per-layer Z noise (zero 1-pixel step-jump aliasing!):
    // Hermite-interpolated between adjacent 0.20 mm layer IDs + 0.40 mm 2-layer flow strata,
    // then attenuated analytically as pixel vertical footprint dz_px approaches layer height.
    let lz = z_above_bed / layer_h;
    let lid_a = floor(lz);
    let lf = fract(lz);
    let ls = lf * lf * (3.0 - 2.0 * lf);

    let v = v_cam / max(vl, 1e-6);
    let ndv_macro = abs(dot(macro_n, v));
    let r_fine = dz_px / layer_h;
    let r_macro = dz_px / (layer_h * 2.0);
    let upright_w = smoothstep(0.32, 0.08, abs(macro_n.z)) * smoothstep(-0.14, 0.04, macro_n.z);
    // Upright planar/cylindrical walls (chimney, cabin walls, rear box above bow) have
    // strictly horizontal Z-contours (zero curved-overhang wood-grain Moire risk).
    let upright_upper = upright_w * smoothstep(22.5, 26.0, z_above_bed);

    // Scale A: Strictly Nyquist-safe periodic 0.20 mm bead profile:
    //   - On curved overhangs: gated to >= 4.5 px/layer (dz_px < 0.045 mm, close-up / HiDPI) -> zero wood-grain Moire!
    //   - On upright upper walls (chimney, cabin): Gaussian prefiltered 0.20 mm bead ridges catch crisp studio highlights.
    let nyq_closeup = smoothstep(0.038, 0.020, dz_px);
    var nyq_upright = 0.0;
    if (upright_upper > 0.0) {
        nyq_upright = exp(-1.7 * r_fine * r_fine) * smoothstep(0.22, 0.06, dz_px) * upright_upper * 0.92;
    }
    let proc_periodic = max(nyq_closeup, nyq_upright) * wall_excl_cap * (1.0 - bead_resolve * 0.85);
    var proc_groove = 0.0;
    var periodic_nz = 0.0;
    if (proc_periodic > 0.0) {
        let phase = lz * 6.28318530718;
        proc_groove = (0.5 + 0.5 * cos(phase)) * proc_periodic;
        let ridge_amp = mix(0.18, 0.28, upright_upper);
        periodic_nz = -sin(phase) * ridge_amp * proc_periodic;
    }

    // Scale B: All-height horizontal FDM strata (aperiodic C1-smooth + Gaussian pixel-footprint
    // prefilter -> zero wood-grain Moire on curved overhangs, pronounced ridges on upright walls).
    let strata_vis = wall_excl_cap * smoothstep(0.36, 0.07, dz_px);
    let upright_boost = mix(0.24, 0.82, upright_w) * mix(1.0, 2.05, smoothstep(22.5, 26.0, z_above_bed));
    let graze_nz_damp = mix(0.06, 1.0, smoothstep(0.30, 0.70, ndv_macro));
    let graze_alb_damp = mix(0.14, 1.0, smoothstep(0.26, 0.64, ndv_macro));
    var layer_jit = 0.0;
    var macro_strata = 0.0;
    var fine_pf = 0.0;
    var macro_pf = 0.0;
    var strata_nz = 0.0;
    if (strata_vis > 0.0) {
        let ja = fract(sin(lid_a * 127.1 + 31.7) * 43758.5453) - 0.5;
        let jb = fract(sin((lid_a + 1.0) * 127.1 + 31.7) * 43758.5453) - 0.5;
        layer_jit = mix(ja, jb, ls);
        let ka = fract(sin(lid_a * 269.5 + 17.3) * 43758.5453) - 0.5;
        let kb = fract(sin((lid_a + 1.0) * 269.5 + 17.3) * 43758.5453) - 0.5;
        let layer_jit2 = mix(ka, kb, ls);
        let lz2 = z_above_bed / (layer_h * 2.0);
        let lid2_a = floor(lz2);
        let lf2 = fract(lz2);
        let ls2 = lf2 * lf2 * (3.0 - 2.0 * lf2);
        let ma = fract(sin(lid2_a * 73.1 + 91.3) * 43758.5453) - 0.5;
        let mb = fract(sin((lid2_a + 1.0) * 73.1 + 91.3) * 43758.5453) - 0.5;
        macro_strata = mix(ma, mb, ls2);
        fine_pf = exp(-4.0 * r_fine * r_fine);
        macro_pf = exp(-2.0 * r_macro * r_macro);
        strata_nz = (layer_jit2 * 0.007 * fine_pf + macro_strata * 0.006 * macro_pf) * strata_vis * upright_boost * graze_nz_damp;
    }
    let layer_nz = periodic_nz + strata_nz;

    let n_proc = macro_n + vec3<f32>(0.0, 0.0, layer_nz);
    let n_proc_u = n_proc / max(length(n_proc), 1e-6);
    let n_blend = mix(n_proc_u, n_raw, relief);
    var n = n_blend / max(length(n_blend), 1e-6);
    var macro_v = macro_n;
    if (dot(n, v) < 0.0) {
        n = -n;
        macro_v = -macro_v;
    }
    let ndv = max(dot(n, v), 0.0);

    // Exact uniform single-spool Deep Satin Crimson PLA across all printed roles (matches PT v30).
    let top_face = smoothstep(0.35, 0.78, macro_v.z);
    let wall_factor = clamp(1.0 - abs(macro_v.z) * 0.9, 0.0, 1.0) * (1.0 - top_face * 0.85);
    let pv_b = clamp(abs(n_raw.z), 0.0, 1.0);
    let groove_pow = pv_b * pv_b * pv_b;
    let under_bias = select(0.75, 1.22, n_raw.z < 0.0);
    let top_groove_ao = select(0.0, (1.0 - clamp(abs(n_raw.z), 0.0, 1.0)) * 0.30 * top_infill_relief, is_horiz_role && geo_n.z > 0.70);
    let proc_seam_ao = proc_groove * proc_groove * mix(0.18, 0.34, upright_upper) * wall_factor;
    let seam_ao = 1.0 - clamp(groove_pow * under_bias * 0.34 * wall_factor * relief + proc_seam_ao + top_groove_ao, 0.0, 0.44);
    // Smooth macro-slope underside occlusion: gentle contact darkening only right at the bed,
    // never crushing overhangs (port hole, under-gunwale lip, lower bow) to black.
    let down_t = smoothstep(-0.16, -0.56, macro_v.z) * (1.0 - smoothstep(2.0, 9.0, z_above_bed));
    let under_ao = mix(1.0, mix(0.46, 0.88, smoothstep(0.0, 7.5, z_above_bed)), down_t);
    let raw_pla = u_real.filament_color_rough.xyz;
    // Match PT v30 lipstick-crimson albedo headroom (1.31 / 1.24 / 1.24);
    // broad satin sheen now comes physically from the Dual-Lobe Dielectric PLA BSDF below.
    let strata_alb = (layer_jit * 0.014 * fine_pf + macro_strata * 0.010 * macro_pf) * strata_vis * upright_boost * graze_alb_damp;
    let strata_rgh = (layer_jit * 0.018 * fine_pf + macro_strata * 0.012 * macro_pf) * strata_vis * upright_boost * graze_alb_damp;
    var albedo = vec3<f32>(raw_pla.r * 1.25, raw_pla.g * 1.25, raw_pla.b * 1.25)
        * seam_ao * under_ao * (1.0 + strata_alb + layer_jit * 0.008 * relief);
    let spec_tint = vec3<f32>(mix(1.0, seam_ao, 0.58) * mix(1.0, under_ao, 0.50));
    var base_rough = u_real.filament_color_rough.w + 0.085 * groove_pow * relief + 0.055 * proc_groove + strata_rgh + layer_jit * 0.010 * relief;
    let sss_rad = u_real.filament_sss_ior.xyz;
    let ior = u_real.filament_sss_ior.w;
    let r0_s = (ior - 1.0) / (ior + 1.0);
    let f0_s = r0_s * r0_s;
    let f0 = vec3<f32>(f0_s);

    let moisture = u_real.defect_a.y;
    let ringing = u_real.defect_a.w;
    let under = u_real.defect_b.y;
    var sss_boost = 1.0;
    var ao_mul = 1.0;
    if (is_string) {
        // Stretched gossamer molten hair: glossier & strongly backlit translucent ruby.
        base_rough = 0.14;
        albedo = mix(albedo, vec3<f32>(0.68, 0.045, 0.055), 0.35);
        sss_boost = 2.6;
    } else if (is_blob) {
        base_rough = mix(0.24, 0.74, moisture);
        sss_boost = 1.25;
    } else if (moisture > 0.001 || ringing > 0.001 || under > 0.001) {
        let wp = in.world_pos;
        let hz = max(wp.z - u_real.params.y, 0.0);
        let px_mm = length(dpdx_w) + length(dpdy_w);
        let detail_fade = smoothstep(1.8, 0.16, px_mm);
        let t_xy_raw = vec3<f32>(n.y, -n.x, 0.0);
        let t_xy_len = length(t_xy_raw);
        let t_xy = select(vec3<f32>(1.0, 0.0, 0.0), t_xy_raw / t_xy_len, t_xy_len > 1e-4);
        var n_pert = n;
        if (moisture > 0.001) {
            // Trapped moisture flashes to steam in the nozzle:
            // matte micro-foamed plastic, raised blistered bubbles/pops, and
            // horizontal extrusion smearing/stutter — NO dark painted spots.
            let bub_g = noise3d(wp * 2.4);
            let bub = bub_g.x;
            let coarse = noise3(wp * 0.65 + vec3<f32>(4.1, 1.7, 9.3));
            let pit_g = noise3d(wp * 4.6 + vec3<f32>(11.3, 3.7, 5.1));
            let pit = smoothstep(0.72 - moisture * 0.14, 0.88 - moisture * 0.08, pit_g.x) * moisture;
            let rim = smoothstep(0.60 - moisture * 0.10, 0.72 - moisture * 0.14, pit_g.x) * (1.0 - pit) * moisture;
            // Smearing/drag streaks stretched horizontally along the bead path.
            let smear_coord = vec3<f32>(dot(wp.xy, t_xy.xy) * 0.55, wp.z * 6.5, dot(wp.xy, vec2<f32>(-t_xy.y, t_xy.x)) * 2.2);
            let smear_g = noise3d(smear_coord + vec3<f32>(2.3, 7.1, 0.9));
            let smear = smoothstep(0.55, 0.85, smear_g.x) * moisture;
            base_rough = min(base_rough + moisture * (0.40 + 0.24 * bub + 0.14 * smear) * (0.65 + 0.35 * coarse), 0.95);
            let foam_ext = smoothstep(0.55, 1.0, moisture);
            albedo = mix(albedo, vec3<f32>(0.54, 0.095, 0.105), foam_ext * smoothstep(0.42, 0.85, bub) * 0.18);
            // Gentle crevice shading only — let normal relief read as physical pops/bubbles.
            albedo *= 1.0 - pit * 0.09 + rim * 0.05;
            ao_mul *= 1.0 - pit * 0.22 - smear * 0.08;
            if (detail_fade > 0.01) {
                let bx = dot(bub_g.yzw, t_xy);
                let bz = bub_g.w;
                let px = dot(pit_g.yzw, t_xy);
                let pz = pit_g.w;
                let pit_relief = (rim * 0.85 - pit * 1.15);
                let sm_z = smear_g.w * 0.45 * smear;
                n_pert += (t_xy * (bx * 0.20 + px * pit_relief * 0.38) + vec3<f32>(0.0, 0.0, bz * 0.20 + pz * pit_relief * 0.38 + sm_z)) * (moisture * detail_fade);
            }
        }
        if (ringing > 0.001) {
            let wall_mask = clamp(1.0 - abs(n.z), 0.0, 1.0);
            let wx = sin(wp.x * 13.5) * exp(-fract(abs(wp.y) * 0.11) * 2.2);
            let wy = sin(wp.y * 13.5) * exp(-fract(abs(wp.x) * 0.11) * 2.2);
            let lid = floor(hz * 5.0);
            let zb = fract(sin(lid * 37.2) * 43758.5) - 0.5;
            n_pert += t_xy * ((wx + wy) * ringing * wall_mask * 0.13 * detail_fade);
            n_pert += vec3<f32>(0.0, 0.0, zb * ringing * 0.08);
        }
        if (under > 0.001) {
            let band = smoothstep(0.52, 0.90, noise1(hz * 0.35));
            let starve_n = noise3(vec3<f32>(wp.x * 0.45, wp.y * 0.45, hz * 5.2));
            let starve = smoothstep(0.68 - under * 0.28, 0.92 - under * 0.18, starve_n * (0.65 + 0.55 * band)) * under;
            albedo *= 1.0 - starve * 0.58;
            base_rough = mix(base_rough, 0.88, starve);
            ao_mul *= 1.0 - starve * 0.48;
            n_pert += vec3<f32>(0.0, 0.0, sin(hz * 31.4159) * starve * 0.32 * detail_fade);
        }
        n = normalize(n_pert);
    }

    // Toksvig-style roughness widening prevents distant layer-line specular aliasing.
    let rough = clamp(sqrt(base_rough * base_rough + min(n_var * 0.055, 0.11) * (1.0 - relief)), 0.12, 0.92);
    // Dual-Lobe Dielectric PLA BSDF (matches pathtrace_v2.wgsl):
    //   Lobe 1 (frozen glossy skin): crisp studio specular highlight
    //   Lobe 2 (broad satin bulk):   wide neutral-white dielectric sheen across walls/roof/chimney
    let r_skin = clamp(rough * 0.78, 0.13, 0.55);
    let r_body = clamp(rough * 1.62, 0.38, 0.86);

    var ao = clamp(ao_s.r * ao_mul, 0.14, 1.0);
    if (is_string) {
        ao = max(ao, 0.72);
    }
    var t1: vec4<f32>;
    var t2: vec2<f32>;
    ltc_lookup(r_skin, ndv, &t1, &t2);
    var t1_b: vec4<f32>;
    var t2_b: vec2<f32>;
    ltc_lookup(r_body, ndv, &t1_b, &t2_b);
    let basis = ltc_basis(n, v);
    let spec_f1 = (f0 * t2.x + (vec3<f32>(1.0) - f0) * t2.y) * 0.58;
    let spec_f2 = (f0 * t2_b.x + (vec3<f32>(1.0) - f0) * t2_b.y) * 0.58;
    let kd = max(vec3<f32>(1.0) - (spec_f1 + spec_f2), vec3<f32>(0.15));
    let sss_tint = normalize(sss_rad) * vec3<f32>(0.95, 0.30, 0.22);

    var col = vec3<f32>(0.0);

    // Quad 0: Grazing Key Softbox (single shared dual-lobe LTC pass).
    let k_dual = ltc_eval_quad_dual(in.world_pos, basis, t1, t1_b, u_real.lights[0], true);
    let k_res = k_dual.xyz;
    let key_front = k_dual.x + k_dual.y > 1e-6;
    let k_spec_b = k_dual.w;
    let top_up = smoothstep(0.65, 0.92, macro_v.z);
    let sh_bias_n = norm_safe(mix(macro_v, vec3<f32>(0.0, 0.0, 1.0), top_up));
    let to_key_dir = norm_safe(u_real.lights[0].pos_hw.xyz - in.world_pos);
    let to_rim_dir = norm_safe(u_real.lights[1].pos_hw.xyz - in.world_pos);
    let slope_k = 1.0 - clamp(dot(macro_v, to_key_dir), 0.0, 1.0);
    let slope_r = 1.0 - clamp(dot(macro_v, to_rim_dir), 0.0, 1.0);
    var sh = 0.0;
    var thickness_mm = 100.0;
    if (key_front || k_res.z > 1e-6) {
        let sh_info = sample_pcss_shadow(in.world_pos + vec3<f32>(0.0, 0.0, 0.14 * top_up), sh_bias_n, in.clip_position.xy, !key_front, 0.18, slope_k, to_key_dir);
        sh = sh_info.x;
        thickness_mm = sh_info.y;
    }
    // Quad 1: Warm 4600K Backlight Rim Strip — shadowed via cached `rim_shadow_map`
    // so the cabin, box, and chimney cast accurate self-shadows across the front deck.
    let r_dual = ltc_eval_quad_dual(in.world_pos, basis, t1, t1_b, u_real.lights[1], true);
    let r_res = r_dual.xyz;
    let rim_front = r_dual.x + r_dual.y > 1e-6;
    let r_spec_b = r_dual.w;
    var sh_rim = 1.0;
    if (rim_front) {
        sh_rim = sample_rim_print_shadow(in.world_pos + vec3<f32>(0.0, 0.0, 0.12 * top_up), sh_bias_n, to_rim_dir, slope_r);
    }
    let rim_thick = 100.0;
    sh = mix(sh, max(sh, 0.88), top_up * smoothstep(0.75, 0.94, sh) * smoothstep(0.80, 0.96, ao));
    let roof_cap = smoothstep(0.72, 0.94, macro_v.z);
    let high_roof = roof_cap * smoothstep(24.0, 32.0, z_above_bed);
    let roof_tone = mix(1.0, 0.95, high_roof);
    let spec_ao_w = spec_tint * mix(0.24, 1.0, smoothstep(0.18, 0.85, ao));
    let spec_fs1 = spec_f1 * spec_ao_w * (1.20 * mix(1.0, 0.72, roof_cap));
    let spec_fs2 = spec_f2 * spec_ao_w * (0.95 * mix(1.0, 0.72, roof_cap));
    var k_sss = vec3<f32>(0.0);
    if (k_res.z > 1e-6) {
        k_sss = sss_tint * exp(-max(thickness_mm * 0.40, 0.55) / max(sss_rad, vec3<f32>(0.1))) * k_res.z * (0.068 * sss_boost);
    }
    let softbox_ao = mix(0.76, 1.0, smoothstep(0.18, 0.84, ao));
    let sh_floor = 0.16 * mix(0.60, 1.0, ao);
    let key_vis = mix(sh_floor, softbox_ao, sh) * roof_tone;
    let k_spec = spec_fs1 * k_res.x + spec_fs2 * k_spec_b;
    col += u_real.lights[0].emission.xyz * ((kd * albedo * (k_res.y * 1.44) + k_spec) * key_vis + k_sss * mix(0.25, 1.0, ao));

    // Quad 1: Warm 4600K Backlight Rim Strip + backlit SSS glow.
    let back_scatter = pow(clamp(dot(v, -to_rim_dir), 0.0, 1.0), 2.8);
    let r_sss = sss_tint * exp(-max(rim_thick * 0.40, 0.65) / max(sss_rad, vec3<f32>(0.1))) * (r_res.z * 0.095 + back_scatter * 0.018) * sss_boost;
    let rim_vis = mix(0.06, 1.0, sh_rim) * mix(0.28, 1.0, mix(0.35, 1.0, ao)) * roof_tone;
    let r_spec = spec_fs1 * r_res.x + spec_fs2 * r_spec_b;
    col += u_real.lights[1].emission.xyz * ((kd * albedo * (r_res.y * 0.58) + r_spec * 0.50) * rim_vis + r_sss * mix(0.45, 1.0, ao));
    // Top-surface SSS wrap glow (weighted by sh and sh_rim so shadowed decks stay shadowed)
    let top_sss = roof_cap * (1.0 - high_roof * 0.55) * (0.06 * kd * albedo * (u_real.lights[0].emission.xyz * (0.0109 * sh) + u_real.lights[1].emission.xyz * (0.0086 * sh_rim)));
    let direct_vis = sh;
    let cabin_h = smoothstep(16.0, 22.0, z_above_bed);
    let cavity_gi = smoothstep(0.76, 0.22, ao) * (1.0 - top_up) * (1.0 - down_t) * smoothstep(15.0, 23.0, z_above_bed) * mix(0.18, 1.0, direct_vis);
    // Warm 2nd-bounce crimson PLA inter-reflection inside small hull openings (port hole),
    // under-gunwale lips, and downward-facing hull overhangs (z = 2..18mm) + physical
    // upward bounce from the studio-lit PEI build plate so shadowed overhangs stay warm
    // deep crimson (matching PT v30) instead of crushing to pitch black.
    let shadow_t = 1.0 - smoothstep(0.05, 0.55, direct_vis);
    let down_face = smoothstep(0.05, -0.55, macro_v.z);
    let hull_recess_gi = (shadow_t * smoothstep(0.90, 0.28, ao) + down_face * 0.45)
        * (1.0 - cabin_h) * smoothstep(2.0, 6.0, z_above_bed);
    let pei_up_bounce = down_face * smoothstep(0.8, 4.5, z_above_bed) * (1.0 - smoothstep(16.0, 28.0, z_above_bed)) * mix(0.42, 1.0, ao);
    col += top_sss
        + (albedo * vec3<f32>(0.28, 0.28, 0.28) + vec3<f32>(0.020, 0.012, 0.010)) * cavity_gi
        + kd * albedo * (vec3<f32>(0.18, 0.14, 0.12) * hull_recess_gi + vec3<f32>(0.17, 0.15, 0.14) * pei_up_bounce);

    // Passive Studio Bounce Cards (reflected radiance ~9% of card albedo).
    let overhang_env = mix(1.0, 0.72, down_t);
    for (var b = 0u; b < 2u; b++) {
        let b_dual = ltc_eval_quad_dual(in.world_pos, basis, t1, t1_b, u_real.bounce[b], false);
        let b_spec = spec_fs1 * b_dual.x + spec_fs2 * b_dual.w;
        col += u_real.bounce[b].emission.xyz * (0.25 * mix(0.52, 1.0, ao) * overhang_env) * (kd * albedo * b_dual.y + b_spec);
    }

    // Virtual enclosure bounce fill & studio IBL (with warm PEI floor bounce on downward normals).
    let refl = reflect(-v, n);
    let is_cavity = (1.0 - smoothstep(0.05, 0.50, direct_vis)) * smoothstep(0.68, 0.25, ao);
    // Deep cabin window cavities (z > 18mm) crush IBL to 0.32; small hull recesses like
    // the port hole & gunwale lip (z < 18mm) retain warm 2nd-bounce red PLA inter-reflection.
    let cavity_env = mix(1.0, mix(0.76, 0.32, cabin_h), is_cavity);
    let env_scale = overhang_env * cavity_env;
    let env_n_raw = eval_studio_env(n);
    let env_n = mix(env_n_raw, max(env_n_raw, vec3<f32>(0.11, 0.10, 0.10) * u_real.params.z), down_face * (1.0 - cabin_h));
    let env_diff = env_n * (env_scale * 1.56);
    let env_refl = eval_studio_env(refl);
    let env_spec1 = mix(env_refl, env_diff, r_skin * r_skin * 0.72) * env_scale;
    let env_spec2 = mix(env_refl, env_diff, r_body * r_body * 0.85) * env_scale;
    let multi_bounce_ao = ao / (vec3<f32>(1.0) - clamp(albedo, vec3<f32>(0.0), vec3<f32>(0.92)) * 0.55 * (1.0 - ao));
    let spec_occ1 = clamp(pow(ndv + ao, exp2(-16.0 * r_skin - 1.0)) - 1.0 + ao, 0.12, 1.0);
    let spec_occ2 = clamp(pow(ndv + ao, exp2(-16.0 * r_body - 1.0)) - 1.0 + ao, 0.16, 1.0);
    col += kd * albedo * env_diff * multi_bounce_ao
        + spec_fs1 * env_spec1 * spec_occ1
        + spec_fs2 * env_spec2 * (spec_occ2 * 1.45);

    return vec4<f32>(max(col, vec3<f32>(0.0)), 1.0);
}

// Display-output tone mapping + dither shared via shaders/color_display.wgsl.
fn encode_display(hdr: vec3<f32>, puv: vec2<f32>, frag_xy: vec2<f32>) -> vec4<f32> {
    let vd = (puv - vec2<f32>(0.5)) * 1.414;
    let vig = 1.0 - dot(vd, vd) * 0.14;
    let mapped = srgb_encode(agx_punchy_tonemap(max(hdr * vig, vec3<f32>(0.0))));
    let px = vec2<u32>(max(floor(frag_xy), vec2<f32>(0.0)));
    let dith = dither_lsb(px.x, px.y);
    return vec4<f32>(clamp(mapped + vec3<f32>(dith), vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
