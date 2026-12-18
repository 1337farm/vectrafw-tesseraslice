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
    // Soft passive fill reflection lobe (+X, -Y) & overhead ceiling bounce card (matches Tier 2B).
    let fd = max(dot(d, vec3<f32>(0.8178763, -0.3191712, 0.4787568)), 0.0);
    let fd2 = fd * fd;
    col += vec3<f32>(0.95, 0.98, 1.05) * (fd2 * fd2);
    let uz = max(d.z, 0.0);
    let uz2 = uz * uz;
    col += vec3<f32>(0.85, 0.87, 0.92) * (uz2 * uz2 * uz2);
    return col * (u_real.params.z * 1.35);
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
fn sample_pcss_shadow(world_pos: vec3<f32>, bias_n: vec3<f32>, screen_px: vec2<f32>, depth_only: bool) -> vec2<f32> {
    if (u_shadow.params.w < 0.5) {
        return vec2<f32>(1.0, 100.0);
    }
    let biased = world_pos + bias_n * u_shadow.params.z;
    let clip = u_shadow.light_view_proj * vec4<f32>(biased, 1.0);
    let ndc = clip.xyz / max(clip.w, 1e-6);
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z <= 0.0 || ndc.z >= 1.0) {
        return vec2<f32>(1.0, 100.0);
    }
    let cmp_z = ndc.z - u_shadow.params.y;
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
    if ((u_real.flags.x & 1u) != 0u) {
        // Dynamic performance tier >= 1: fast 5-tap hardware PCF during high-FPS motion.
        let r = u_shadow.params.x * 2.0;
        var sum = textureSampleCompareLevel(shadow_map, shadow_sampler, uv, cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( r,  0.0), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-r,  0.0), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( 0.0,  r), cmp_z);
        sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( 0.0, -r), cmp_z);
        return vec2<f32>(sum * 0.2, 2.0);
    }
    let phi0 = ign(screen_px) * (2.0 * PI);
    let dir0 = vec2<f32>(cos(phi0), sin(phi0));
    const CG: f32 = -0.73736888; // cos(golden_angle)
    const SG: f32 =  0.67549029; // sin(golden_angle)

    // 1. Blocker search (8 taps over softbox angular footprint).
    let search_uv = clamp(6.0 / (2.0 * half_ext), u_shadow.params.x * 4.0, u_shadow.params.x * 28.0);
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
    let penumbra_mm = clamp(receiver_dist_mm * 0.24 + 0.14, 0.14, 3.6);
    let filter_uv = clamp(penumbra_mm / (2.0 * half_ext), u_shadow.params.x * 1.25, u_shadow.params.x * 24.0);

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

// Distance-filtered procedural Voronoi for powder-coated textured PEI plate (0.32 mm grain).
fn hash22(p: vec2<f32>) -> vec2<f32> {
    let p3 = fract(vec3<f32>(p.xyx) * vec3<f32>(0.1031, 0.1030, 0.0973));
    let q = p3 + dot(p3, p3.yzx + vec3<f32>(33.33));
    return fract((q.xx + q.yz) * q.zy);
}

fn pei_plate_surface(xy_mm: vec2<f32>, cell_fw: f32, out_rough: ptr<function, f32>) -> vec3<f32> {
    let fade = smoothstep(2.4, 0.28, cell_fw);
    let coarse = hash22(floor(xy_mm / 1.1)).x - 0.5;
    if (fade < 0.005) {
        *out_rough = clamp(0.42 + coarse * 0.08, 0.34, 0.52);
        return vec3<f32>(0.0, 0.0, 1.0);
    }
    let scaled = xy_mm / 0.32;
    let ip = floor(scaled);
    let fp = fract(scaled);
    var min_d = 8.0;
    var min_v = vec2<f32>(0.0);
    var min_id = vec2<f32>(0.0);
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let nb = vec2<f32>(f32(i), f32(j));
            let cell = ip + nb;
            let jit = hash22(cell);
            let diff = nb + jit - fp;
            let d = dot(diff, diff);
            if (d < min_d) {
                min_d = d;
                min_v = diff;
                min_id = jit;
            }
        }
    }
    let flake_r = clamp(0.28 + sqrt(min_d) * 0.20 + (min_id.x - 0.5) * 0.12, 0.24, 0.56);
    *out_rough = mix(0.42 + coarse * 0.08, flake_r, fade);
    let slope = (-min_v * 0.32 + (min_id - vec2<f32>(0.5)) * 0.12) * fade;
    return normalize(vec3<f32>(slope.x, slope.y, 1.0));
}

// Recessed Tron-like cyan LED perimeter edge glow (no interior grid lines;
// mirrors `pathtrace_v2.wgsl` so CAD, Tier 2A, and Tier 2B share one plate).
fn eval_pei_edge_glow(xy_mm: vec2<f32>, edge_fw: f32, rough: f32) -> vec3<f32> {
    let edge_d = min(min(xy_mm.x, 220.0 - xy_mm.x), min(xy_mm.y, 220.0 - xy_mm.y));
    let d_in = max(edge_d - 1.2, 0.0);
    let wide = exp(-d_in * 0.09) * (0.82 + 0.36 * (1.0 - rough));
    if (edge_d > 30.0) {
        return vec3<f32>(0.005, 0.068, 0.125) * wide;
    }
    let fw = max(edge_fw, 0.14);
    let core = smoothstep(2.0 + fw, 2.0 - fw, edge_d) * smoothstep(0.05, 0.45 + fw * 0.5, edge_d);
    let tight = exp(-d_in * 0.52);
    let rim = exp(-max(edge_d, 0.0) * 1.4);
    return vec3<f32>(0.18, 1.35, 1.95) * core
        + vec3<f32>(0.022, 0.28, 0.46) * max(tight, rim * 0.6)
        + vec3<f32>(0.005, 0.068, 0.125) * wide;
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

fn eval_pei_plate(world: vec3<f32>, frag_xy: vec2<f32>, cell_fw: f32, edge_fw: f32, use_shadow: bool) -> vec3<f32> {
    var rough = 0.44;
    let n = pei_plate_surface(world.xy, cell_fw, &rough);
    let v_vec = u_globals.camera_pos - world;
    let v = v_vec / max(length(v_vec), 1e-6);
    let ndv = max(dot(n, v), 0.0);

    // Dark charcoal-graphite powder-coated PEI sheet with faint chamfer edge (no grid).
    let edge_d = min(min(world.x, 220.0 - world.x), min(world.y, 220.0 - world.y));
    let edge_fade = smoothstep(0.0, 2.2, edge_d);
    let macro_var = 0.94 + 0.06 * sin(world.x * 0.07) * cos(world.y * 0.06);
    let base_col = vec3<f32>(0.022, 0.023, 0.026) * macro_var * mix(0.45, 1.0, edge_fade);
    let f0 = vec3<f32>(0.062); // PEI clearcoat IOR 1.66

    let ao_dims = max(vec2<f32>(textureDimensions(gtao_tex)), vec2<f32>(1.0));
    let ao_s = textureSampleLevel(gtao_tex, lin_sampler, frag_xy / ao_dims, 0.0).rg;
    let ao = clamp(ao_s.r * ao_s.g, 0.14, 1.0);
    var sh = 1.0;
    if (use_shadow) {
        sh = sample_pcss_shadow(world, vec3<f32>(0.0, 0.0, 1.0), frag_xy, false).x;
    }

    var t1: vec4<f32>;
    var t2: vec2<f32>;
    ltc_lookup(rough, ndv, &t1, &t2);
    let basis = ltc_basis(n, v);
    let spec_f = f0 * t2.x + (vec3<f32>(1.0) - f0) * t2.y;
    let kd = vec3<f32>(1.0) - spec_f;

    var col = vec3<f32>(0.0);
    // Quad 0: Grazing Key Softbox (shadowed by PCSS in Render mode; symmetric GTAO in CAD).
    let k_res = ltc_eval_quad_triple(world, basis, t1, u_real.lights[0], false);
    col += u_real.lights[0].emission.xyz * (kd * base_col * k_res.y + spec_f * k_res.x) * sh * mix(0.35, 1.0, ao);

    // Quad 1: Backlight Rim Strip (softly occluded by macro AO near the print).
    let r_res = ltc_eval_quad_triple(world, basis, t1, u_real.lights[1], false);
    col += u_real.lights[1].emission.xyz * (kd * base_col * r_res.y + spec_f * r_res.x) * mix(0.20, 1.0, ao);

    // Ambient studio enclosure IBL (`eval_studio_env(vec3(0, 0, 1))` precomputed).
    let refl = reflect(-v, n);
    let env_spec = mix(eval_studio_env(refl), eval_studio_env(n), rough * rough * 0.85);
    let env_diff = vec3<f32>(1.208702, 1.297406, 1.458490) * (u_real.params.z * 1.35);
    let spec_occ = clamp(pow(ndv + ao, exp2(-16.0 * rough - 1.0)) - 1.0 + ao, 0.15, 1.0);
    col += kd * base_col * env_diff * ao + spec_f * env_spec * spec_occ;

    // Recessed Tron-like cyan LED perimeter edge glow (slightly softened by contact AO).
    col += eval_pei_edge_glow(world.xy, edge_fw, rough) * mix(0.45, 1.0, ao);
    return max(col, vec3<f32>(0.0));
}

@fragment
fn fs_plate(in: PlateOut) -> @location(0) vec4<f32> {
    let fw_xy = fwidth(in.world.xy / 0.32);
    let cell_fw = max(fw_xy.x, fw_xy.y);
    let edge_d = min(min(in.world.x, 220.0 - in.world.x), min(in.world.y, 220.0 - in.world.y));
    let edge_fw = fwidth(edge_d);
    return vec4<f32>(eval_pei_plate(in.world, in.clip_position.xy, cell_fw, edge_fw, true), 1.0);
}

@fragment
fn fs_plate_display(in: PlateOut) -> @location(0) vec4<f32> {
    let fw_xy = fwidth(in.world.xy / 0.32);
    let cell_fw = max(fw_xy.x, fw_xy.y);
    let edge_d = min(min(in.world.x, 220.0 - in.world.x), min(in.world.y, 220.0 - in.world.y));
    let edge_fw = fwidth(edge_d);
    let ndc = in.clip_xyw.xy / max(abs(in.clip_xyw.z), 1e-6);
    let puv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let hdr = eval_pei_plate(in.world, in.clip_position.xy, cell_fw, edge_fw, false);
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
    var n = n_blend / max(length(n_blend), 1e-6);

    let v_vec = u_globals.camera_pos - in.world_pos;
    let v = v_vec / max(length(v_vec), 1e-6);
    var macro_v = macro_n;
    if (dot(n, v) < 0.0) {
        n = -n;
        macro_v = -macro_v;
    }
    let ndv = max(dot(n, v), 0.0);

    // Exact uniform single-spool Deep Satin Crimson PLA across all printed roles.
    var albedo = u_real.filament_color_rough.xyz;
    var base_rough = u_real.filament_color_rough.w;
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
    let rough = clamp(sqrt(base_rough * base_rough + min(n_var * 0.22, 0.35)), 0.12, 0.92);
    // Subtle vertical extrusion-streak anisotropy (slightly tighter vertically along bead layers).
    let rough_aniso = clamp(rough * (1.0 - 0.18 * u_real.params.x * relief), 0.10, 0.92);

    let ao_dims = max(vec2<f32>(textureDimensions(gtao_tex)), vec2<f32>(1.0));
    let ao_s = textureSampleLevel(gtao_tex, lin_sampler, in.clip_position.xy / ao_dims, 0.0).rg;
    var ao = clamp(ao_s.r * ao_s.g * ao_mul, 0.14, 1.0);
    if (is_string) {
        ao = max(ao, 0.72);
    }
    var t1: vec4<f32>;
    var t2: vec2<f32>;
    ltc_lookup(rough_aniso, ndv, &t1, &t2);
    let basis = ltc_basis(n, v);
    let spec_f = f0 * t2.x + (vec3<f32>(1.0) - f0) * t2.y;
    let kd = vec3<f32>(1.0) - spec_f;
    let sss_tint = normalize(sss_rad) * vec3<f32>(0.95, 0.30, 0.22);

    var col = vec3<f32>(0.0);

    // Quad 0: Grazing Key Softbox (skip 24-tap PCSS when strictly backfacing the key).
    let k_res = ltc_eval_quad_triple(in.world_pos, basis, t1, u_real.lights[0], true);
    let key_front = k_res.x + k_res.y > 1e-6;
    var sh = 0.0;
    var thickness_mm = 100.0;
    if (key_front || k_res.z > 1e-6) {
        let sh_info = sample_pcss_shadow(in.world_pos, macro_v, in.clip_position.xy, !key_front);
        sh = sh_info.x;
        thickness_mm = sh_info.y;
    }
    let k_sss = sss_tint * exp(-max(thickness_mm * 0.40, 0.55) / max(sss_rad, vec3<f32>(0.1))) * k_res.z * (0.075 * sss_boost);
    let key_vis = mix(0.06 * ao, 1.0, sh);
    col += u_real.lights[0].emission.xyz * ((kd * albedo * k_res.y + spec_f * k_res.x) * key_vis + k_sss * mix(0.25, 1.0, ao));

    // Quad 1: Warm 4600K Backlight Rim Strip + backlit thin-wall ruby SSS glow.
    let r_res = ltc_eval_quad_triple(in.world_pos, basis, t1, u_real.lights[1], true);
    let to_rim = norm_safe(u_real.lights[1].pos_hw.xyz - in.world_pos);
    let back_scatter = pow(clamp(dot(v, -to_rim), 0.0, 1.0), 2.8);
    let r_sss = sss_tint * exp(-0.90 / max(sss_rad, vec3<f32>(0.1))) * (r_res.z * 0.11 + back_scatter * 0.02) * sss_boost;
    let rim_vis = mix(0.20, 1.0, ao);
    col += u_real.lights[1].emission.xyz * (kd * albedo * r_res.y + spec_f * r_res.x + r_sss) * rim_vis;

    // Virtual enclosure bounce fill & studio IBL (reuse `env_diff`, matches Tier 2B).
    let refl = reflect(-v, n);
    let env_diff = eval_studio_env(n);
    let env_spec = mix(eval_studio_env(refl), env_diff, rough * rough * 0.78);
    let multi_bounce_ao = ao / (vec3<f32>(1.0) - albedo * 0.55 * (1.0 - ao));
    let spec_occ = clamp(pow(ndv + ao, exp2(-16.0 * rough - 1.0)) - 1.0 + ao, 0.12, 1.0);
    col += kd * albedo * env_diff * multi_bounce_ao + spec_f * env_spec * spec_occ;

    return vec4<f32>(max(col, vec3<f32>(0.0)), 1.0);
}

// Display-output tone mapping (matches `post_v2.wgsl` identically so CAD Mode's
// backdrop and PEI plate render directly to `Rgba8Unorm` with zero visual pop
// when toggling between CAD and Render).
fn agx_punchy_tonemap(linear_in: vec3<f32>) -> vec3<f32> {
    let agx_mat = mat3x3<f32>(
        vec3<f32>(0.842479062253094,  0.0423282422610123, 0.0423756549057051),
        vec3<f32>(0.0784335999999992, 0.878468636469772,  0.0784336),
        vec3<f32>(0.0792237451477643, 0.0791661274605434, 0.879142973793104),
    );
    let agx_inv = mat3x3<f32>(
        vec3<f32>( 1.19687900512017,  -0.0528968517574562, -0.0529716355144438),
        vec3<f32>(-0.0980208811401368, 1.15190312990417,   -0.0980434501171241),
        vec3<f32>(-0.0990297440797205,-0.0989611768448433,  1.15107367264116),
    );
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    var val = agx_mat * max(linear_in, vec3<f32>(1e-6));
    val = clamp((log2(val) - min_ev) / (max_ev - min_ev), vec3<f32>(0.0), vec3<f32>(1.0));
    let x2 = val * val;
    let x4 = x2 * x2;
    val = 15.5 * x4 * x2 - 40.14 * x4 * val + 31.96 * x4 - 6.868 * x2 * val + 0.4298 * x2 + 0.1191 * val - 0.00232;
    val = clamp(val, vec3<f32>(0.0), vec3<f32>(1.0));
    val = pow(max(val, vec3<f32>(1e-6)), vec3<f32>(1.06));
    let luma = dot(val, vec3<f32>(0.2126, 0.7152, 0.0722));
    val = clamp(vec3<f32>(luma) + 1.05 * (val - vec3<f32>(luma)), vec3<f32>(0.0), vec3<f32>(1.0));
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
