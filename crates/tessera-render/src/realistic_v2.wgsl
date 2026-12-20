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
};

@group(1) @binding(0) var<uniform> u_shadow: ShadowUniforms;
@group(1) @binding(1) var shadow_map: texture_depth_2d;
@group(1) @binding(2) var shadow_sampler: sampler_comparison;
@group(1) @binding(3) var<uniform> u_rim_shadow: ShadowUniforms;
@group(1) @binding(4) var rim_shadow_map: texture_depth_2d;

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

fn ign(pixel: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(0.06711056 * pixel.x + 0.00583715 * pixel.y));
}

// Smooth dark charcoal-midnight studio cyclorama backdrop with subtle
// Tron-like cyan-teal horizon glow (shared by CAD, Tier 2A, and Tier 2B).
fn eval_studio_backdrop(uv: vec2<f32>) -> vec3<f32> {
    let top_col = vec3<f32>(0.008, 0.014, 0.030);
    let mid_col = vec3<f32>(0.013, 0.028, 0.058);
    let bot_col = vec3<f32>(0.004, 0.008, 0.017);
    let t_hi = smoothstep(0.0, 0.56, uv.y);
    let t_lo = smoothstep(0.56, 1.0, uv.y);
    var col = mix(top_col, mid_col, t_hi);
    col = mix(col, bot_col, t_lo);
    // Subtle overhead/side studio softbox spill on the dark seamless cyclorama.
    let d = (uv - vec2<f32>(0.42, 0.40)) * vec2<f32>(1.1, 1.45);
    col += vec3<f32>(0.018, 0.024, 0.034) * exp(-dot(d, d) * 3.0);
    // Soft atmospheric Tron cyan horizon glow behind the build plate.
    let hy = (uv.y - 0.54) * 3.6;
    let hx = (uv.x - 0.50) * 1.35;
    col += vec3<f32>(0.006, 0.072, 0.130) * exp(-(hy * hy + hx * hx));
    return col;
}

// Procedural workshop/studio environment reflection (matches `pathtrace_v2.wgsl`).
// Uses Chebyshev triple-angle `cos(3*az + 0.6)` (zero `atan2`) and squaring.
fn eval_studio_env(dir: vec3<f32>) -> vec3<f32> {
    let d = normalize(dir);
    let up = clamp(d.z * 0.5 + 0.5, 0.0, 1.0);
    let zenith = vec3<f32>(0.46, 0.56, 0.72);
    let horizon = vec3<f32>(0.15, 0.25, 0.38);
    let nadir = vec3<f32>(0.04, 0.05, 0.07);
    var col = select(
        mix(nadir, horizon, smoothstep(0.0, 0.5, up)),
        mix(horizon, zenith, smoothstep(0.5, 1.0, up)),
        up >= 0.5,
    );
    let xy2 = d.x * d.x + d.y * d.y;
    var cos3p = 0.8253356; // cos(0.6) at zenith/nadir
    if (xy2 > 1e-12) {
        let inv_xy = inverseSqrt(xy2);
        let c = d.x * inv_xy;
        let s = d.y * inv_xy;
        let c3 = c * (4.0 * c * c - 3.0);
        let s3 = s * (3.0 - 4.0 * s * s);
        cos3p = c3 * 0.8253356 - s3 * 0.5646425;
    }
    col *= 0.72 + 0.28 * cos3p * cos(d.z * 4.5);
    return col * u_real.params.z;
}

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
    let r0 = basis * (to_light - du - dv);
    let r1 = basis * (to_light + du - dv);
    let r2 = basis * (to_light + du + dv);
    let r3 = basis * (to_light - du + dv);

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
    let n_bias = u_shadow.params.z * (1.0 + (0.45 + 4.4 * slope_t) * print_w);
    let ray_bias = (1.10 + 2.80 * slope_t * slope_t + 1.20 * slope_t * slope_t * slope_t + 0.90 * slope_t) * print_w;
    let biased = world_pos + bias_n * n_bias + light_dir * ray_bias;
    let clip = u_shadow.light_view_proj * vec4<f32>(biased, 1.0);
    let ndc = clip.xyz / max(clip.w, 1e-6);
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z <= 0.0 || ndc.z >= 1.0) {
        return vec2<f32>(1.0, 100.0);
    }
    let cmp_z = ndc.z - u_shadow.params.y * (1.0 + 2.4 * slope_t * print_w);
    let dims = vec2<f32>(textureDimensions(shadow_map));
    let max_px = vec2<i32>(dims) - vec2<i32>(1);
    let half_ext = max(u_real.params.w, 15.0);
    let depth_range = max(half_ext * 5.28 - 1.0, 1.0);
    if (depth_only) {
        let spx = clamp(vec2<i32>(uv * dims), vec2<i32>(0), max_px);
        let sd = textureLoad(shadow_map, spx, 0);
        let dist_mm = select(100.0, max((cmp_z - sd) * depth_range, 0.0), sd < cmp_z);
        return vec2<f32>(select(1.0, 0.0, sd < cmp_z), dist_mm);
    }
    if (soft_scale < 0.5) {
        // Print self-shadowing: noise-free 2-ring 13-tap deterministic softbox PCF
        // (softens 0.2mm hawsehole/overhang staircase steps without IGN stipple).
        let r1 = u_shadow.params.x * 2.4;
        let d1 = r1 * 0.7071;
        let r2 = u_shadow.params.x * 5.2;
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
        let pen_mm = mix(1.6, 7.2, soft_scale);
        let r_out = clamp(pen_mm / (2.0 * half_ext), u_shadow.params.x * 3.5, u_shadow.params.x * 32.0);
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
    let phi0 = ign(screen_px) * (2.0 * PI);
    let dir0 = vec2<f32>(cos(phi0), sin(phi0));
    const CG: f32 = -0.73736888; // cos(golden_angle)
    const SG: f32 =  0.67549029; // sin(golden_angle)

    // 1. Blocker search (8 taps over softbox angular footprint).
    let search_mm = mix(1.4, 12.0, soft_scale);
    let search_uv = clamp(search_mm / (2.0 * half_ext), u_shadow.params.x * 2.5, u_shadow.params.x * 48.0);
    var blocker_sum = 0.0;
    var blockers = 0.0;
    var d_b = dir0;
    for (var i = 0u; i < 8u; i++) {
        let r = sqrt((f32(i) + 0.5) * 0.125) * search_uv;
        let suv = uv + d_b * r;
        let spx = clamp(vec2<i32>(suv * dims), vec2<i32>(0), max_px);
        let sd = textureLoad(shadow_map, spx, 0);
        if (sd < cmp_z) {
            blocker_sum += sd;
            blockers += 1.0;
        }
        d_b = vec2<f32>(d_b.x * CG - d_b.y * SG, d_b.x * SG + d_b.y * CG);
    }
    if (blockers < 0.5) {
        return vec2<f32>(1.0, 100.0);
    }
    let avg_blocker = blocker_sum / blockers;
    let receiver_dist_mm = max((cmp_z - avg_blocker) * depth_range, 0.0);
    let pen_slope = mix(0.14, 0.42, soft_scale);
    let pen_max = mix(2.2, 9.5, soft_scale);
    let penumbra_mm = clamp(receiver_dist_mm * pen_slope + 0.25, 0.25, pen_max);
    let filter_uv = clamp(penumbra_mm / (2.0 * half_ext), u_shadow.params.x * 1.4, u_shadow.params.x * 46.0);

    // 2. 16-tap rotated Vogel-disk hardware PCF.
    var vis = 0.0;
    var d_p = dir0;
    for (var i = 0u; i < 16u; i++) {
        let r = sqrt((f32(i) + 0.5) * 0.0625) * filter_uv;
        let suv = uv + d_p * r;
        vis += textureSampleCompareLevel(shadow_map, shadow_sampler, suv, cmp_z);
        d_p = vec2<f32>(d_p.x * CG - d_p.y * SG, d_p.x * SG + d_p.y * CG);
    }
    return vec2<f32>(vis * 0.0625, receiver_dist_mm);
}

// 16-tap rotated Vogel-disk PCSS soft shadow aligned with the Studio Rim Backlight Strip.
fn sample_pcss_rim_shadow(world_pos: vec3<f32>, bias_n: vec3<f32>, screen_px: vec2<f32>, depth_only: bool, soft_scale: f32, slope_t: f32, light_dir: vec3<f32>) -> vec2<f32> {
    if (u_rim_shadow.params.w < 0.5) {
        return vec2<f32>(1.0, 100.0);
    }
    let print_w = 1.0 - soft_scale;
    let n_bias = u_rim_shadow.params.z * (1.0 + (0.45 + 2.8 * slope_t) * print_w);
    let ray_bias = (0.65 + 1.25 * slope_t) * print_w;
    let biased = world_pos + bias_n * n_bias + light_dir * ray_bias;
    let clip = u_rim_shadow.light_view_proj * vec4<f32>(biased, 1.0);
    let ndc = clip.xyz / max(clip.w, 1e-6);
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z <= 0.0 || ndc.z >= 1.0) {
        return vec2<f32>(1.0, 100.0);
    }
    let cmp_z = ndc.z - u_rim_shadow.params.y * (1.0 + 2.4 * slope_t * print_w);
    let dims = vec2<f32>(textureDimensions(rim_shadow_map));
    let max_px = vec2<i32>(dims) - vec2<i32>(1);
    let half_ext = max(u_real.params.w, 15.0);
    let depth_range = max(half_ext * 5.28 - 1.0, 1.0);
    if (depth_only) {
        let spx = clamp(vec2<i32>(uv * dims), vec2<i32>(0), max_px);
        let sd = textureLoad(rim_shadow_map, spx, 0);
        let dist_mm = select(100.0, max((cmp_z - sd) * depth_range, 0.0), sd < cmp_z);
        return vec2<f32>(select(1.0, 0.0, sd < cmp_z), dist_mm);
    }
    if (soft_scale < 0.5) {
        // Print self-shadowing: noise-free 2-ring 13-tap deterministic softbox PCF
        // (softens 0.2mm hawsehole/overhang staircase steps without IGN stipple).
        let r1 = u_rim_shadow.params.x * 2.6;
        let d1 = r1 * 0.7071;
        let r2 = u_rim_shadow.params.x * 5.6;
        let a2 = r2 * 0.9239;
        let b2 = r2 * 0.3827;
        var sum = textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv, cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( r1,  0.0), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>(-r1,  0.0), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( 0.0,  r1), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( 0.0, -r1), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( d1,  d1), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>(-d1,  d1), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( d1, -d1), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>(-d1, -d1), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( a2,  b2), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>(-b2,  a2), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>(-a2, -b2), cmp_z);
        sum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, uv + vec2<f32>( b2, -a2), cmp_z);
        let spx = clamp(vec2<i32>(uv * dims), vec2<i32>(0), max_px);
        let sd = textureLoad(rim_shadow_map, spx, 0);
        let dist_mm = select(100.0, max((cmp_z - sd) * depth_range, 0.0), sd < cmp_z);
        return vec2<f32>(sum / 13.0, dist_mm);
    }
    if ((u_real.flags.x & 1u) != 0u) {
        let pen_mm = mix(1.6, 7.2, soft_scale);
        let r_out = clamp(pen_mm / (2.0 * half_ext), u_rim_shadow.params.x * 3.5, u_rim_shadow.params.x * 32.0);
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
        return vec2<f32>(sum / 9.0, 2.0);
    }
    let phi0 = ign(screen_px + vec2<f32>(17.3, 9.7)) * (2.0 * PI);
    let dir0 = vec2<f32>(cos(phi0), sin(phi0));
    const CG: f32 = -0.73736888;
    const SG: f32 =  0.67549029;

    // 1. Blocker search (8 taps over large 150x160mm rim softbox angular footprint).
    let search_mm = mix(1.8, 20.0, soft_scale);
    let search_uv = clamp(search_mm / (2.0 * half_ext), u_rim_shadow.params.x * 3.0, u_rim_shadow.params.x * 76.0);
    var blocker_sum = 0.0;
    var blockers = 0.0;
    var d_b = dir0;
    for (var i = 0u; i < 8u; i++) {
        let r = sqrt((f32(i) + 0.5) * 0.125) * search_uv;
        let suv = uv + d_b * r;
        let spx = clamp(vec2<i32>(suv * dims), vec2<i32>(0), max_px);
        let sd = textureLoad(rim_shadow_map, spx, 0);
        if (sd < cmp_z) {
            blocker_sum += sd;
            blockers += 1.0;
        }
        d_b = vec2<f32>(d_b.x * CG - d_b.y * SG, d_b.x * SG + d_b.y * CG);
    }
    if (blockers < 0.5) {
        return vec2<f32>(1.0, 100.0);
    }
    let avg_blocker = blocker_sum / blockers;
    let receiver_dist_mm = max((cmp_z - avg_blocker) * depth_range, 0.0);
    let pen_slope = mix(0.20, 0.72, soft_scale);
    let pen_max = mix(3.4, 16.5, soft_scale);
    let penumbra_mm = clamp(receiver_dist_mm * pen_slope + 0.35, 0.35, pen_max);
    let filter_uv = clamp(penumbra_mm / (2.0 * half_ext), u_rim_shadow.params.x * 1.6, u_rim_shadow.params.x * 72.0);

    var vis = 0.0;
    var d_p = dir0;
    for (var i = 0u; i < 16u; i++) {
        let r = sqrt((f32(i) + 0.5) * 0.0625) * filter_uv;
        let suv = uv + d_p * r;
        vis += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, suv, cmp_z);
        d_p = vec2<f32>(d_p.x * CG - d_p.y * SG, d_p.x * SG + d_p.y * CG);
    }
    return vec2<f32>(vis * 0.0625, receiver_dist_mm);
}

// Distance-filtered procedural Voronoi for powder-coated textured PEI plate (0.32 mm grain).
fn hash22(p: vec2<f32>) -> vec2<f32> {
    let p3 = fract(vec3<f32>(p.xyx) * vec3<f32>(0.1031, 0.1030, 0.0973));
    let q = p3 + dot(p3, p3.yzx + vec3<f32>(33.33));
    return fract((q.xx + q.yz) * q.zy);
}

// Fast 2x2 bounded-jitter Voronoi (4 cells instead of 9 = 2.25x faster).
// Shifting base to floor(p - 0.5) and bounding jitter to [0.12, 0.88] guarantees
// the closest and 2nd-closest pebble seeds lie inside the 2x2 neighborhood with
// zero cell-boundary seams.
fn voronoi_pei_layer(p: vec2<f32>, out_v: ptr<function, vec2<f32>>, out_id: ptr<function, vec2<f32>>, out_edge: ptr<function, f32>) -> f32 {
    let base = floor(p - vec2<f32>(0.5));
    let fp = p - base;
    var d1 = 8.0;
    var d2 = 8.0;
    var v1 = vec2<f32>(0.0);
    var id1 = vec2<f32>(0.0);
    for (var j = 0; j <= 1; j++) {
        for (var i = 0; i <= 1; i++) {
            let nb = vec2<f32>(f32(i), f32(j));
            let h = hash22(base + nb);
            let jit = vec2<f32>(0.12) + h * 0.76;
            let diff = nb + jit - fp;
            let d = dot(diff, diff);
            if (d < d1) {
                d2 = d1;
                d1 = d;
                v1 = diff;
                id1 = h;
            } else if (d < d2) {
                d2 = d;
            }
        }
    }
    let r1 = sqrt(d1);
    let r2 = sqrt(d2);
    *out_v = v1;
    *out_id = id1;
    *out_edge = max(r2 - r1, 0.0);
    return r1;
}

// F1-only 2x2 Voronoi for secondary 0.34mm micro-grit (skips d2 tracking and both sqrts).
fn voronoi_pei_layer_f1(p: vec2<f32>, out_v: ptr<function, vec2<f32>>, out_id: ptr<function, vec2<f32>>) {
    let base = floor(p - vec2<f32>(0.5));
    let fp = p - base;
    var d1 = 8.0;
    var v1 = vec2<f32>(0.0);
    var id1 = vec2<f32>(0.0);
    for (var j = 0; j <= 1; j++) {
        for (var i = 0; i <= 1; i++) {
            let nb = vec2<f32>(f32(i), f32(j));
            let h = hash22(base + nb);
            let jit = vec2<f32>(0.12) + h * 0.76;
            let diff = nb + jit - fp;
            let d = dot(diff, diff);
            if (d < d1) {
                d1 = d;
                v1 = diff;
                id1 = h;
            }
        }
    }
    *out_v = v1;
    *out_id = id1;
}

fn pei_value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash22(i).x;
    let b = hash22(i + vec2<f32>(1.0, 0.0)).x;
    let c = hash22(i + vec2<f32>(0.0, 1.0)).x;
    let d = hash22(i + vec2<f32>(1.0, 1.0)).x;
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn pei_chunk_variance(xy_mm: vec2<f32>) -> vec2<f32> {
    let rot = vec2<f32>(xy_mm.x * 0.8192 - xy_mm.y * 0.5736, xy_mm.x * 0.5736 + xy_mm.y * 0.8192);
    let n1 = pei_value_noise(xy_mm / 4.8 + vec2<f32>(3.1, 8.7));
    let n2 = pei_value_noise(rot / 10.5 + vec2<f32>(17.4, 2.9));
    return vec2<f32>(n1 * 0.62 + n2 * 0.38 - 0.5, n2 - 0.5);
}

fn pei_plate_surface(
    xy_mm: vec2<f32>,
    px_mm: f32,
    out_rough: ptr<function, f32>,
    out_ao: ptr<function, f32>,
    out_ior: ptr<function, f32>,
    out_chunk: ptr<function, vec2<f32>>,
) -> vec3<f32> {
    let fw1 = px_mm / 0.88;
    let fade1 = smoothstep(2.4, 0.32, fw1);
    let coarse = hash22(floor(xy_mm / 2.4)).x - 0.5;
    let chunk = pei_chunk_variance(xy_mm);
    *out_chunk = chunk;
    if (fade1 < 0.005) {
        *out_rough = clamp(0.26 + coarse * 0.05, 0.20, 0.34);
        *out_ao = 1.0;
        *out_ior = 1.92;
        return vec3<f32>(0.0, 0.0, 1.0);
    }
    let warp = vec2<f32>(
        sin(xy_mm.y * 1.65 + xy_mm.x * 0.65),
        cos(xy_mm.x * 1.75 - xy_mm.y * 0.70),
    ) * 0.11;
    var v1 = vec2<f32>(0.0);
    var id1 = vec2<f32>(0.0);
    var edge1 = 0.0;
    let r1 = voronoi_pei_layer((xy_mm + warp) / 0.88, &v1, &id1, &edge1);

    let fw2 = px_mm / 0.34;
    let fade2 = smoothstep(2.2, 0.28, fw2);
    var slope2 = vec2<f32>(0.0);
    var glint2 = 0.0;
    if (fade2 > 0.01) {
        let rot = vec2<f32>(xy_mm.x * 0.7986 - xy_mm.y * 0.6018, xy_mm.x * 0.6018 + xy_mm.y * 0.7986);
        var v2 = vec2<f32>(0.0);
        var id2 = vec2<f32>(0.0);
        voronoi_pei_layer_f1(rot / 0.34 + vec2<f32>(19.3, 7.1), &v2, &id2);
        let unrot_v2 = vec2<f32>(v2.x * 0.7986 + v2.y * 0.6018, -v2.x * 0.6018 + v2.y * 0.7986);
        slope2 = (-unrot_v2 * 0.52 + (id2 - vec2<f32>(0.5)) * 0.26) * fade2;
        glint2 = smoothstep(0.52, 0.92, id2.y) * fade2;
    }

    let chunk_bump = 1.0 + chunk.x * 0.09;
    let dome_slope = (-v1 * 0.64 + (id1 - vec2<f32>(0.5)) * 0.24) * fade1 * chunk_bump;
    let slope = dome_slope + slope2 * (1.0 + chunk.y * 0.08);

    let valley = smoothstep(0.02, 0.28, edge1);
    *out_ao = mix(1.0, 0.28 + 0.72 * valley, fade1);

    let crest_glint = max(smoothstep(0.44, 0.88, id1.y) * smoothstep(0.52, 0.06, r1), glint2 * 0.94);
    let grain_r = clamp(mix(0.13 + (1.0 - valley) * 0.15, 0.032, crest_glint) + (id1.x - 0.5) * 0.045, 0.030, 0.34);
    let macro_r = clamp(0.19 + coarse * 0.04, 0.14, 0.27);
    *out_rough = mix(macro_r, grain_r, fade1);
    *out_ior = mix(1.94, mix(1.92, 2.48, crest_glint), fade1);

    return normalize(vec3<f32>(slope.x, slope.y, 1.0));
}

// Recessed Tron-like cyan LED perimeter edge glow (mirrors locked `pathtrace_v2.wgsl`).
fn eval_pei_edge_glow(xy_mm: vec2<f32>, edge_fw: f32, rough: f32) -> vec3<f32> {
    let edge_d = min(min(xy_mm.x, 220.0 - xy_mm.x), min(xy_mm.y, 220.0 - xy_mm.y));
    let fw = max(edge_fw, 0.14);
    let core = smoothstep(1.18 + fw, 1.18 - fw, edge_d) * smoothstep(0.04, 0.30 + fw * 0.5, edge_d);
    let d_in = max(edge_d - 0.85, 0.0);
    let tight = exp(-d_in * 1.45);
    let wide = exp(-d_in * 0.28) * (0.65 + 0.30 * (1.0 - rough));
    let rim = exp(-max(edge_d, 0.0) * 2.1);
    return vec3<f32>(0.30, 1.35, 1.85) * core
        + vec3<f32>(0.018, 0.20, 0.36) * max(tight, rim * 0.45)
        + vec3<f32>(0.0015, 0.016, 0.030) * wide;
}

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

fn eval_pei_plate(world: vec3<f32>, dpdx_xy: vec2<f32>, dpdy_xy: vec2<f32>, frag_xy: vec2<f32>, px_mm: f32, edge_fw: f32, use_shadow: bool) -> vec3<f32> {
    // 2x2 Rotated-Grid Supersampling (RGSS) over the pixel footprint on the PEI bed:
    // eliminates 1x Voronoi sparkle aliasing and computes exact sub-pixel normal variance
    // Single-tap 2x2 Voronoi + analytical Toksvig AA roughness widening (9x fewer
    // Voronoi evaluations & 7x fewer hashes than 4x RGSS 3x3 Voronoi, matching
    // path-traced PEI pebble sparkle without frame-rate spikes on mobile GPUs).
    var rough = 0.22;
    var pei_ao = 1.0;
    var pei_ior = 1.92;
    var chunk_v = vec2<f32>(0.0);
    let n = pei_plate_surface(world.xy, px_mm, &rough, &pei_ao, &pei_ior, &chunk_v);
    let toksvig_var = clamp(
        0.15 * smoothstep(0.18, 1.45, px_mm / 0.88) + 0.07 * smoothstep(0.14, 1.25, px_mm / 0.34),
        0.0,
        0.22,
    );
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
    let macro_var = (0.96 + 0.04 * sin(world.x * 0.07) * cos(world.y * 0.06)) * chunk_scale;
    let base_col = vec3<f32>(0.0155, 0.0134, 0.0092) * pei_ao * macro_var * mix(0.40, 1.0, edge_fade);

    let f0_coat = pow((pei_ior - 1.0) / (pei_ior + 1.0), 2.0);
    let f0_c = vec3<f32>(f0_coat);
    let coat_tint = vec3<f32>(1.02, 1.01, 0.94);

    let cos_path = max(abs(v.z), 0.25);
    let coat_thick = 1.0 + chunk_v.y * 0.09;
    let pei_amber_trans = exp(-vec3<f32>(0.31, 0.48, 1.00) * ((0.38 + 0.28 / cos_path) * coat_thick));
    let silver_steel = vec3<f32>(0.88, 0.90, 0.93);
    let steel_tint = silver_steel * pei_amber_trans * (0.22 * pei_ao * macro_var * mix(0.45, 1.0, edge_fade));

    let ao_dims = max(vec2<f32>(textureDimensions(gtao_tex)), vec2<f32>(1.0));
    let ao_s = textureSampleLevel(gtao_tex, lin_sampler, frag_xy / ao_dims, 0.0);
    let ao = clamp(ao_s.r, 0.14, 1.0);
    var sh = 1.0;
    var sh_rim = 1.0;
    if (use_shadow) {
        sh = sample_pcss_shadow(world, vec3<f32>(0.0, 0.0, 1.0), frag_xy, false, 1.0, 0.0, vec3<f32>(0.0, 0.0, 1.0)).x;
        sh_rim = sample_pcss_rim_shadow(world, vec3<f32>(0.0, 0.0, 1.0), frag_xy, false, 1.0, 0.0, vec3<f32>(0.0, 0.0, 1.0)).x;
    }

    // Exact 2x2 RGSS Toksvig AA + mild footprint floor for PEI coat roughness.
    let rough_rt = clamp(sqrt(rough * rough + toksvig_var * 0.28 + min(px_mm * px_mm * 0.05, 0.038)), 0.11, 0.48);

    // Lobe 1 (top bumped PEI coat) LTC lookup
    var t1_c: vec4<f32>;
    var t2_c: vec2<f32>;
    ltc_lookup(rough_rt, ndv, &t1_c, &t2_c);
    let basis_c = ltc_basis(n, v);
    let far_spec_fade = mix(1.0, 0.64, smoothstep(0.12, 0.36, px_mm));
    let spec_fc = (f0_c * t2_c.x + (vec3<f32>(1.0) - f0_c) * t2_c.y) * coat_tint * (0.86 * far_spec_fade);
    let trans_top = max(1.0 - (f0_coat + (1.0 - f0_coat) * pow(1.0 - ndv, 5.0)), 0.05);

    // Lobe 2 (underneath silver spring-steel sheet) LTC lookup
    let n_steel = normalize(vec3<f32>(n.x * 0.30, n.y * 0.30, 1.0));
    let ndv_s = max(dot(n_steel, v), 0.0);
    var t1_s: vec4<f32>;
    var t2_s: vec2<f32>;
    ltc_lookup(0.32, ndv_s, &t1_s, &t2_s);
    let basis_s = ltc_basis(n_steel, v);
    let f0_s = vec3<f32>(0.64);
    let spec_fs = (f0_s * t2_s.x + (vec3<f32>(1.0) - f0_s) * t2_s.y) * (trans_top * steel_tint) * 0.64;

    // Analytical solid-angle hemisphere occlusion of the print onto the PEI plate:
    // applied ONLY to ambient/IBL/bounce (never double-counted onto direct PCSS lights).
    let sc = u_real.scene_center_rad.xyz;
    let sr = max(u_real.scene_center_rad.w, 1.0);
    let to_m = vec3<f32>(sc.x, sc.y, u_real.params.y + sr * 0.40) - world;
    let d_m = max(length(to_m), sr * 0.55);
    let cos_m = clamp(to_m.z / d_m, 0.0, 1.0);
    let r_occ = sr * 0.59;
    let model_occ = clamp((r_occ * r_occ) / (d_m * d_m) * (0.45 + 0.55 * cos_m), 0.0, 0.72);
    let solid_ao = 1.0 - model_occ;
    let amb_ao = mix(min(ao, solid_ao), ao * solid_ao, 0.08);

    var col = vec3<f32>(0.0);
    // Quad 0: Studio Key Softbox (wide 16-tap PCSS shadow map; lit PEI keeps 0.76 AO floor under overhangs)
    let kc = ltc_eval_quad_triple(world, basis_c, t1_c, u_real.lights[0], false);
    let ks = ltc_eval_quad_triple(world, basis_s, t1_s, u_real.lights[0], false);
    col += u_real.lights[0].emission.xyz * (trans_top * base_col * kc.y + spec_fc * kc.x + spec_fs * ks.x) * sh * mix(0.72, 1.0, ao) * 1.33;

    // Quad 1: Warm Backlight Rim Strip (wide 16-tap PCSS rim shadow map with softbox wrap)
    let rc = ltc_eval_quad_triple(world, basis_c, t1_c, u_real.lights[1], false);
    let rs = ltc_eval_quad_triple(world, basis_s, t1_s, u_real.lights[1], false);
    let sh_rim_soft = mix(0.03, 1.0, sh_rim);
    col += u_real.lights[1].emission.xyz * (trans_top * base_col * rc.y + spec_fc * rc.x + spec_fs * rs.x) * sh_rim_soft * mix(0.42, 1.0, ao) * 0.64;

    // Legacy front contact-collar lift removed: Screen-Space Contact Shadows +
    // physical print-to-PEI crimson bounce below handle keel contact accurately.

    // Passive Bounce Cards (occluded by print hemisphere solid_ao)
    for (var b = 0u; b < 2u; b++) {
        let bc = ltc_eval_quad_triple(world, basis_c, t1_c, u_real.bounce[b], false);
        let bs = ltc_eval_quad_triple(world, basis_s, t1_s, u_real.bounce[b], false);
        col += u_real.bounce[b].emission.xyz * (0.09 * mix(0.28, 1.0, amb_ao)) * (trans_top * base_col * bc.y + spec_fc * bc.x + spec_fs * bs.x);
    }

    // Studio environment IBL (occluded by print hemisphere solid_ao so sky doesn't wash out soft shadows)
    let refl_c = reflect(-v, n);
    let refl_s = reflect(-v, n_steel);
    let env_c = mix(eval_studio_env(refl_c), eval_studio_env(n), rough_rt * rough_rt * 0.85);
    let env_s = mix(eval_studio_env(refl_s), eval_studio_env(n_steel), 0.12);
    let env_diff = eval_studio_env(n);
    let spec_occ = clamp(pow(ndv + amb_ao, exp2(-16.0 * rough_rt - 1.0)) - 1.0 + amb_ao, 0.10, 1.0);
    col += trans_top * base_col * env_diff * amb_ao + (spec_fc * env_c + spec_fs * env_s) * spec_occ;

    // Physical print-to-PEI color bounce: the studio-lit filament hull radiates
    // warm secondary diffuse & glossy reflection onto the adjacent PEI surface
    // (especially visible in the cast shadow beside the hull, matching PT v30).
    let raw_fil = u_real.filament_color_rough.xyz;
    let fil_red = vec3<f32>(raw_fil.r * 1.25, raw_fil.g * 1.25, raw_fil.b * 1.25);
    // Real printed hull reflects subtle crimson diffuse and neutral-white satin sheen onto adjacent PEI.
    let fil_bounce = mix(fil_red, vec3<f32>(0.62, 0.58, 0.55), 0.32);
    let shadow_boost = mix(0.12, 0.78, 1.0 - sh);
    let print_bounce_w = model_occ * shadow_boost * pei_ao * mix(0.10, 1.0, smoothstep(0.26, 0.88, ao)) * mix(0.45, 1.0, edge_fade);
    col += fil_bounce * (spec_fc * 0.36 + spec_fs * 0.48 + base_col * 3.0) * print_bounce_w;

    // Recessed Tron-like cyan LED perimeter edge glow
    col += eval_pei_edge_glow(world.xy, edge_fw, rough) * mix(0.45, 1.0, ao);
    return max(col, vec3<f32>(0.0));
}

@fragment
fn fs_plate(in: PlateOut) -> @location(0) vec4<f32> {
    let dpdx_xy = dpdx(in.world.xy);
    let dpdy_xy = dpdy(in.world.xy);
    let px_mm = max(length(dpdx_xy), length(dpdy_xy));
    let edge_d = min(min(in.world.x, 220.0 - in.world.x), min(in.world.y, 220.0 - in.world.y));
    let edge_fw = max(fwidth(edge_d), 0.14);
    return vec4<f32>(eval_pei_plate(in.world, dpdx_xy, dpdy_xy, in.clip_position.xy, px_mm, edge_fw, true), 1.0);
}

@fragment
fn fs_plate_display(in: PlateOut) -> @location(0) vec4<f32> {
    let dpdx_xy = dpdx(in.world.xy);
    let dpdy_xy = dpdy(in.world.xy);
    let px_mm = max(length(dpdx_xy), length(dpdy_xy));
    let edge_d = min(min(in.world.x, 220.0 - in.world.x), min(in.world.y, 220.0 - in.world.y));
    let edge_fw = max(fwidth(edge_d), 0.14);
    let ndc = in.clip_xyw.xy / max(abs(in.clip_xyw.z), 1e-6);
    let puv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let hdr = eval_pei_plate(in.world, dpdx_xy, dpdy_xy, in.clip_position.xy, px_mm, edge_fw, true) * 1.21;
    return encode_display(hdr, puv, in.clip_position.xy);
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

// Deterministic Z-wobble + micro-jitter + subtle belt-skip layer shifts (mm).
// Matches `v2::layer_shift_xy`, `gbuffer_v2.wgsl`, and `shadow_v2.wgsl`.
fn layer_shift_xy(z_mm: f32, bed_z_mm: f32, amount: f32) -> vec2<f32> {
    if (amount <= 1e-4) {
        return vec2<f32>(0.0);
    }
    let h = max(z_mm - bed_z_mm, 0.0);
    if (h < 0.30) {
        return vec2<f32>(0.0);
    }
    let lid = floor(h * 5.0);
    let wob = 0.032 * amount;
    var dx = wob * sin(h * 0.7853982);
    var dy = wob * cos(h * 0.7853982 + 1.4);
    dx += (fract(sin(lid * 12.9898) * 43758.547) * 2.0 - 1.0) * 0.028 * amount;
    dy += (fract(sin(lid * 78.233 + 1.7) * 43758.547) * 2.0 - 1.0) * 0.028 * amount;
    let step_amp = max((amount - 0.30) / 0.70, 0.0);
    if (h > 11.4) {
        dx += 0.30 * step_amp;
        dy -= 0.14 * step_amp;
    }
    if (h > 27.6) {
        dx -= 0.18 * step_amp;
        dy += 0.24 * step_amp;
    }
    return vec2<f32>(dx, dy);
}

fn hash31(p: vec3<f32>) -> f32 {
    var q = fract(p * 0.1031);
    q += dot(q, q.yzx + vec3<f32>(33.33));
    return fract((q.x + q.y) * q.z);
}

fn noise3(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (vec3<f32>(3.0) - 2.0 * f);
    return mix(
        mix(mix(hash31(i), hash31(i + vec3<f32>(1.0, 0.0, 0.0)), u.x),
            mix(hash31(i + vec3<f32>(0.0, 1.0, 0.0)), hash31(i + vec3<f32>(1.0, 1.0, 0.0)), u.x), u.y),
        mix(mix(hash31(i + vec3<f32>(0.0, 0.0, 1.0)), hash31(i + vec3<f32>(1.0, 0.0, 1.0)), u.x),
            mix(hash31(i + vec3<f32>(0.0, 1.0, 1.0)), hash31(i + vec3<f32>(1.0, 1.0, 1.0)), u.x), u.y),
        u.z,
    );
}

fn noise1(x: f32) -> f32 {
    let i = floor(x);
    let f = fract(x);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(fract(sin(i * 127.1) * 43758.5453), fract(sin((i + 1.0) * 127.1) * 43758.5453), u);
}

// 3D value noise with analytic gradient `vec4(val, ddx, ddy, ddz)` in 8 hashes.
fn noise3d(p: vec3<f32>) -> vec4<f32> {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (vec3<f32>(3.0) - 2.0 * f);
    let du = 6.0 * f * (vec3<f32>(1.0) - f);
    let a = hash31(i);
    let b = hash31(i + vec3<f32>(1.0, 0.0, 0.0));
    let c = hash31(i + vec3<f32>(0.0, 1.0, 0.0));
    let d = hash31(i + vec3<f32>(1.0, 1.0, 0.0));
    let e = hash31(i + vec3<f32>(0.0, 0.0, 1.0));
    let g = hash31(i + vec3<f32>(1.0, 0.0, 1.0));
    let h = hash31(i + vec3<f32>(0.0, 1.0, 1.0));
    let k = hash31(i + vec3<f32>(1.0, 1.0, 1.0));
    let k1 = b - a;
    let k2 = c - a;
    let k3 = e - a;
    let k4 = a - b - c + d;
    let k5 = a - c - e + h;
    let k6 = a - b - e + g;
    let k7 = -a + b + c - d + e - g - h + k;
    let val = a + k1 * u.x + k2 * u.y + k3 * u.z
        + k4 * u.x * u.y + k5 * u.y * u.z + k6 * u.z * u.x + k7 * u.x * u.y * u.z;
    let grad = du * vec3<f32>(
        k1 + k4 * u.y + k6 * u.z + k7 * u.y * u.z,
        k2 + k5 * u.z + k4 * u.x + k7 * u.z * u.x,
        k3 + k6 * u.x + k5 * u.y + k7 * u.x * u.y,
    );
    return vec4<f32>(val, grad);
}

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
    let ja = fract(sin(lid_a * 127.1 + 31.7) * 43758.5453) - 0.5;
    let jb = fract(sin((lid_a + 1.0) * 127.1 + 31.7) * 43758.5453) - 0.5;
    let layer_jit = mix(ja, jb, ls);
    let ka = fract(sin(lid_a * 269.5 + 17.3) * 43758.5453) - 0.5;
    let kb = fract(sin((lid_a + 1.0) * 269.5 + 17.3) * 43758.5453) - 0.5;
    let layer_jit2 = mix(ka, kb, ls);

    // 2-layer harmonic micro-banding (0.40 mm CoreXY Z-flow variation, always >= 3 px/cycle)
    let lz2 = z_above_bed / (layer_h * 2.0);
    let lid2_a = floor(lz2);
    let lf2 = fract(lz2);
    let ls2 = lf2 * lf2 * (3.0 - 2.0 * lf2);
    let ma = fract(sin(lid2_a * 73.1 + 91.3) * 43758.5453) - 0.5;
    let mb = fract(sin((lid2_a + 1.0) * 73.1 + 91.3) * 43758.5453) - 0.5;
    let macro_strata = mix(ma, mb, ls2);

    let v_vec = u_globals.camera_pos - in.world_pos;
    let v = v_vec / max(length(v_vec), 1e-6);
    let ndv_macro = abs(dot(macro_n, v));
    let r_fine = dz_px / layer_h;
    let r_macro = dz_px / (layer_h * 2.0);
    let fine_pf = exp(-4.0 * r_fine * r_fine);
    let macro_pf = exp(-2.0 * r_macro * r_macro);
    let upright_w = smoothstep(0.32, 0.08, abs(macro_n.z)) * smoothstep(-0.14, 0.04, macro_n.z);
    // Upright planar/cylindrical walls (chimney, cabin walls, rear box above bow) have
    // strictly horizontal Z-contours (zero curved-overhang wood-grain Moire risk).
    let upright_upper = upright_w * smoothstep(22.5, 26.0, z_above_bed);

    // Scale A: Strictly Nyquist-safe periodic 0.20 mm bead profile:
    //   - On curved overhangs: gated to >= 4.5 px/layer (dz_px < 0.045 mm, close-up / HiDPI) -> zero wood-grain Moire!
    //   - On upright upper walls (chimney, cabin): Gaussian prefiltered 0.20 mm bead ridges catch crisp studio highlights.
    let nyq_closeup = smoothstep(0.038, 0.020, dz_px);
    let nyq_upright = exp(-1.7 * r_fine * r_fine) * smoothstep(0.22, 0.06, dz_px) * upright_upper * 0.92;
    let proc_periodic = max(nyq_closeup, nyq_upright) * wall_excl_cap * (1.0 - bead_resolve * 0.85);
    let phase = lz * 6.28318530718;
    let proc_groove = (0.5 + 0.5 * cos(phase)) * proc_periodic;

    // Scale B: All-height horizontal FDM strata (aperiodic C1-smooth + Gaussian pixel-footprint
    // prefilter -> zero wood-grain Moire on curved overhangs, pronounced ridges on upright walls).
    let strata_vis = wall_excl_cap * smoothstep(0.36, 0.07, dz_px);
    let upright_boost = mix(0.24, 0.82, upright_w) * mix(1.0, 2.05, smoothstep(22.5, 26.0, z_above_bed));
    let graze_nz_damp = mix(0.06, 1.0, smoothstep(0.30, 0.70, ndv_macro));
    let graze_alb_damp = mix(0.14, 1.0, smoothstep(0.26, 0.64, ndv_macro));
    let strata_nz = (layer_jit2 * 0.007 * fine_pf + macro_strata * 0.006 * macro_pf) * strata_vis * upright_boost * graze_nz_damp;
    let ridge_amp = mix(0.18, 0.28, upright_upper);
    let layer_nz = -sin(phase) * ridge_amp * proc_periodic + strata_nz;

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
    let f0_s = pow((ior - 1.0) / (ior + 1.0), 2.0);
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
            // Pre-extrusion trapped moisture flashes to steam in the nozzle:
            // matte/rough micro-foamed finish + burst steam-pop craters/pits.
            // Slight foamy pale tint appears ONLY at extreme moisture (> 0.70).
            let bub_g = noise3d(wp * 2.4);
            let bub = bub_g.x;
            let coarse = noise3(wp * 0.65 + vec3<f32>(4.1, 1.7, 9.3));
            let pit_raw = noise3(wp * 4.8 + vec3<f32>(11.3, 3.7, 5.1));
            let pit = smoothstep(0.74 - moisture * 0.14, 0.90 - moisture * 0.08, pit_raw) * moisture;
            let rim = smoothstep(0.62 - moisture * 0.10, 0.74 - moisture * 0.14, pit_raw) * (1.0 - pit) * moisture;
            base_rough = min(base_rough + moisture * (0.40 + 0.24 * bub) * (0.65 + 0.35 * coarse), 0.95);
            let foam_ext = smoothstep(0.70, 1.0, moisture);
            albedo = mix(albedo, vec3<f32>(0.54, 0.095, 0.105), foam_ext * smoothstep(0.45, 0.85, bub) * 0.22);
            albedo *= 1.0 - pit * 0.68 + rim * 0.08;
            ao_mul *= 1.0 - pit * 0.56;
            if (detail_fade > 0.01) {
                let bx = dot(bub_g.yzw, t_xy);
                let bz = bub_g.w;
                n_pert += (t_xy * bx + vec3<f32>(0.0, 0.0, bz)) * (moisture * 0.20 * detail_fade);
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

    // Quad 0: Grazing Key Softbox (skip 24-tap PCSS when strictly backfacing the key).
    let k_res = ltc_eval_quad_triple(in.world_pos, basis, t1, u_real.lights[0], true);
    let k_res_b = ltc_eval_quad_triple(in.world_pos, basis, t1_b, u_real.lights[0], false);
    let key_front = k_res.x + k_res.y > 1e-6;
    let top_up = smoothstep(0.65, 0.92, macro_v.z);
    let sh_bias_n = norm_safe(mix(macro_v, vec3<f32>(0.0, 0.0, 1.0), top_up));
    let to_key_dir = norm_safe(u_real.lights[0].pos_hw.xyz - in.world_pos);
    let to_rim_dir = norm_safe(u_real.lights[1].pos_hw.xyz - in.world_pos);
    let slope_k = 1.0 - clamp(dot(macro_v, to_key_dir), 0.0, 1.0);
    let slope_r = 1.0 - clamp(dot(macro_v, to_rim_dir), 0.0, 1.0);
    var sh = 0.0;
    var thickness_mm = 100.0;
    if (key_front || k_res.z > 1e-6) {
        let sh_info = sample_pcss_shadow(in.world_pos + vec3<f32>(0.0, 0.0, 0.24 * top_up), sh_bias_n, in.clip_position.xy, !key_front, 0.18, slope_k, to_key_dir);
        sh = sh_info.x;
        thickness_mm = sh_info.y;
    }
    // Upward-facing top-infill ridges should not self-shadow against adjacent 0.2mm beads
    // when already lit, while preserving real cast shadows (e.g. cabin onto rear deck box).
    // Quad 1 shadow lookup first so recessed_deck detects rim-shadowed cavities (e.g. rear deck box behind cabin)
    // without touching rim-lit front hull/well surfaces.
    let r_res = ltc_eval_quad_triple(in.world_pos, basis, t1, u_real.lights[1], true);
    let r_res_b = ltc_eval_quad_triple(in.world_pos, basis, t1_b, u_real.lights[1], false);
    let rim_front = r_res.x + r_res.y > 1e-6;
    var sh_rim = 0.0;
    var rim_thick = 100.0;
    if (rim_front || r_res.z > 1e-6) {
        let rsh_info = sample_pcss_rim_shadow(in.world_pos + vec3<f32>(0.0, 0.0, 0.36 * top_up), sh_bias_n, in.clip_position.xy, !rim_front, 0.18, slope_r, to_rim_dir);
        sh_rim = rsh_info.x;
        rim_thick = rsh_info.y;
    }
    let geo_top = smoothstep(0.55, 0.88, macro_v.z);
    let rim_shad = 1.0 - smoothstep(0.15, 0.58, sh_rim);
    let recessed_deck = geo_top * rim_shad * smoothstep(0.94, 0.44, ao) * (1.0 - smoothstep(20.0, 30.0, z_above_bed));
    let deck_occ = mix(1.0, 0.28, recessed_deck);
    sh = mix(sh, max(sh, 0.88), top_up * smoothstep(0.45, 0.75, sh) * smoothstep(0.60, 0.92, ao) * (1.0 - recessed_deck));
    let roof_cap = smoothstep(0.72, 0.94, macro_v.z) * (1.0 - recessed_deck);
    let high_roof = roof_cap * smoothstep(24.0, 32.0, z_above_bed);
    let roof_tone = mix(1.0, 0.81, high_roof);
    let spec_ao_w = spec_tint * (mix(0.24, 1.0, smoothstep(0.18, 0.85, ao)) * deck_occ);
    let spec_fs1 = spec_f1 * spec_ao_w * (0.95 * mix(1.0, 0.36, roof_cap));
    let spec_fs2 = spec_f2 * spec_ao_w * (2.05 * mix(1.0, 0.70, roof_cap));
    let k_sss = sss_tint * exp(-max(thickness_mm * 0.40, 0.55) / max(sss_rad, vec3<f32>(0.1))) * k_res.z * (0.068 * sss_boost);
    let softbox_ao = mix(0.16, 1.0, smoothstep(0.18, 0.84, ao));
    let sh_floor = mix(0.03, 0.22, smoothstep(0.32, 0.78, ao)) * ao;
    let key_vis = mix(sh_floor, softbox_ao, sh) * deck_occ * roof_tone;
    let k_spec = spec_fs1 * k_res.x + spec_fs2 * k_res_b.x;
    col += u_real.lights[0].emission.xyz * ((kd * albedo * (k_res.y * 1.48) + k_spec) * key_vis + k_sss * mix(0.25, 1.0, ao));

    // Quad 1: Warm 4600K Backlight Rim Strip + backlit SSS glow.
    let to_rim = norm_safe(u_real.lights[1].pos_hw.xyz - in.world_pos);
    let back_scatter = pow(clamp(dot(v, -to_rim), 0.0, 1.0), 2.8);
    let r_sss = sss_tint * exp(-max(rim_thick * 0.40, 0.65) / max(sss_rad, vec3<f32>(0.1))) * (r_res.z * 0.095 + back_scatter * 0.018) * sss_boost;
    let rim_vis = mix(sh_floor, softbox_ao, sh_rim) * mix(0.88, 1.04, roof_cap * sh_rim) * deck_occ * roof_tone;
    let r_spec = spec_fs1 * r_res.x + spec_fs2 * r_res_b.x;
    col += u_real.lights[1].emission.xyz * ((kd * albedo * (r_res.y * 1.88) + r_spec) * rim_vis + r_sss * mix(0.25, 1.0, ao));
    // Top-surface SSS wrap glow (weighted by sh * sh_rim so shadowed decks stay shadowed)
    // + 2nd-bounce warm GI inside recessed cabin/doorway cavities (excluded on downward overhangs).
    let top_sss = roof_cap * (1.0 - high_roof * 0.55) * (0.06 * kd * albedo * (u_real.lights[0].emission.xyz * (0.056 * sh) + u_real.lights[1].emission.xyz * (0.038 * sh_rim)));
    let direct_vis = max(sh, sh_rim);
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
        + (albedo * vec3<f32>(0.34, 0.34, 0.34) + vec3<f32>(0.058, 0.044, 0.038)) * cavity_gi
        + kd * albedo * (vec3<f32>(0.18, 0.14, 0.12) * hull_recess_gi + vec3<f32>(0.17, 0.15, 0.14) * pei_up_bounce);

    // Passive Studio Bounce Cards (reflected radiance ~9% of card albedo).
    let overhang_env = mix(1.0, 0.72, down_t);
    for (var b = 0u; b < 2u; b++) {
        let b_res = ltc_eval_quad_triple(in.world_pos, basis, t1, u_real.bounce[b], false);
        let b_res_b = ltc_eval_quad_triple(in.world_pos, basis, t1_b, u_real.bounce[b], false);
        let b_spec = spec_fs1 * b_res.x + spec_fs2 * b_res_b.x;
        col += u_real.bounce[b].emission.xyz * (0.09 * mix(0.30, 1.0, ao) * overhang_env) * (kd * albedo * b_res.y + b_spec);
    }

    // Virtual enclosure bounce fill & studio IBL (with warm PEI floor bounce on downward normals).
    let refl = reflect(-v, n);
    let is_cavity = (1.0 - smoothstep(0.05, 0.50, direct_vis)) * smoothstep(0.68, 0.25, ao);
    // Deep cabin window cavities (z > 18mm) crush IBL to 0.32; small hull recesses like
    // the port hole & gunwale lip (z < 18mm) retain warm 2nd-bounce red PLA inter-reflection.
    let cavity_env = mix(1.0, mix(0.76, 0.32, cabin_h), is_cavity);
    let env_n = mix(eval_studio_env(n), max(eval_studio_env(n), vec3<f32>(0.11, 0.10, 0.10) * u_real.params.z), down_face * (1.0 - cabin_h));
    let env_diff = env_n * (overhang_env * cavity_env * 1.42);
    let env_spec1 = mix(eval_studio_env(refl), env_diff, r_skin * r_skin * 0.72) * (overhang_env * cavity_env);
    let env_spec2 = mix(eval_studio_env(refl), env_diff, r_body * r_body * 0.85) * (overhang_env * cavity_env);
    let multi_bounce_ao = ao / (vec3<f32>(1.0) - clamp(albedo, vec3<f32>(0.0), vec3<f32>(0.92)) * 0.55 * (1.0 - ao));
    let spec_occ1 = clamp(pow(ndv + ao, exp2(-16.0 * r_skin - 1.0)) - 1.0 + ao, 0.12, 1.0) * deck_occ;
    let spec_occ2 = clamp(pow(ndv + ao, exp2(-16.0 * r_body - 1.0)) - 1.0 + ao, 0.16, 1.0) * deck_occ;
    col += kd * albedo * env_diff * multi_bounce_ao * mix(1.0, 0.55, recessed_deck)
        + spec_fs1 * env_spec1 * spec_occ1
        + spec_fs2 * env_spec2 * (spec_occ2 * 1.45);

    return vec4<f32>(max(col, vec3<f32>(0.0)), 1.0);
}

// Display-output tone mapping (matches `post_v2.wgsl` identically so CAD Mode's
// backdrop and PEI plate render directly to `Rgba8Unorm` with zero visual pop
// when toggling between CAD and Render).
fn agx_punchy_tonemap(linear_in: vec3<f32>) -> vec3<f32> {
    let agx_mat = mat3x3<f32>(
        vec3<f32>(0.9606198, 0.0105820, 0.0105939),
        vec3<f32>(0.0196084, 0.9696172, 0.0196084),
        vec3<f32>(0.0198060, 0.0197915, 0.9697857),
    );
    let agx_inv = mat3x3<f32>(
        vec3<f32>( 1.0414519, -0.0111384, -0.0111516),
        vec3<f32>(-0.0206395,  1.0319814, -0.0206405),
        vec3<f32>(-0.0208484, -0.0208334,  1.0318046),
    );
    let min_ev = -12.47393;
    let max_ev = 2.95;
    var val = agx_mat * max(linear_in, vec3<f32>(1e-6));
    val = clamp((log2(val) - min_ev) / (max_ev - min_ev), vec3<f32>(0.0), vec3<f32>(1.0));
    let x2 = val * val;
    let x4 = x2 * x2;
    val = 15.5 * x4 * x2 - 40.14 * x4 * val + 31.96 * x4 - 6.868 * x2 * val + 0.4298 * x2 + 0.1191 * val - 0.00232;
    val = clamp(val, vec3<f32>(0.0), vec3<f32>(1.0));
    val = pow(max(val, vec3<f32>(1e-6)), vec3<f32>(1.23));
    let luma = dot(val, vec3<f32>(0.2126, 0.7152, 0.0722));
    val = clamp(vec3<f32>(luma) + 1.10 * (val - vec3<f32>(luma)), vec3<f32>(0.0), vec3<f32>(1.0));
    return clamp(agx_inv * pow(max(val, vec3<f32>(1e-6)), vec3<f32>(2.2)), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn srgb_encode(x_in: vec3<f32>) -> vec3<f32> {
    let x = max(x_in, vec3<f32>(0.0));
    let lo = x * 12.92;
    let hi = vec3<f32>(1.055) * pow(max(x, vec3<f32>(0.0031308)), vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, x <= vec3<f32>(0.0031308));
}

fn dither_lsb(px: u32, py: u32) -> f32 {
    var h = (px * 0x85EBCA6Bu) ^ (py * 0xC2B2AE35u);
    h = h ^ (h >> 13u);
    h = h * 0x5BD1E995u;
    h = h ^ (h >> 15u);
    return (f32(h >> 8u) / 16777216.0 - 0.5) / 255.0;
}

fn encode_display(hdr: vec3<f32>, puv: vec2<f32>, frag_xy: vec2<f32>) -> vec4<f32> {
    let vd = (puv - vec2<f32>(0.5)) * 1.414;
    let vig = 1.0 - dot(vd, vd) * 0.14;
    let mapped = srgb_encode(agx_punchy_tonemap(max(hdr * vig, vec3<f32>(0.0))));
    let px = vec2<u32>(max(floor(frag_xy), vec2<f32>(0.0)));
    let dith = dither_lsb(px.x, px.y);
    return vec4<f32>(clamp(mapped + vec3<f32>(dith), vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
