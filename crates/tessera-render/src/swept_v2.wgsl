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

struct ShadowUniforms {
    light_view_proj: mat4x4<f32>,
    // .x = texel_size (1/2048), .y = depth_bias, .z = normal_bias_mm, .w = enabled
    params: vec4<f32>,
    flags: vec4<u32>,
};

@group(1) @binding(0)
var<uniform> u_shadow: ShadowUniforms;
@group(1) @binding(1)
var shadow_map: texture_depth_2d;
@group(1) @binding(2)
var shadow_sampler: sampler_comparison;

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
    @location(3) world_pos: vec3<f32>,
};

@vertex
fn vs_main(v: SweptVertexInput) -> SweptOut {
    var out: SweptOut;
    out.clip_position = u_globals.view_proj * vec4<f32>(v.pos, 1.0);
    out.normal = v.normal;
    out.heat = v.heat;
    out.line_type = v.line_type;
    out.world_pos = v.pos;
    return out;
}

fn role_albedo_for(line_type: u32, heat: vec3<f32>) -> vec3<f32> {
    var role_albedo: vec3<f32>;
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
    } else if (line_type == 12u) {
        role_albedo = u_globals.role_color[12].rgb;
    } else if (line_type == 13u) {
        role_albedo = u_globals.role_color[13].rgb;
    } else if (line_type == 14u) {
        role_albedo = u_globals.role_color[14].rgb;
    } else if (line_type == 15u) {
        role_albedo = vec3<f32>(0.015, 0.30, 0.56);
    } else if (line_type == 16u) {
        role_albedo = vec3<f32>(0.035, 0.62, 0.98);
    } else if (line_type == 17u) {
        role_albedo = vec3<f32>(0.0, 1.45, 0.45);
    } else if (line_type == 18u) {
        role_albedo = vec3<f32>(1.10, 0.52, 0.08);
    } else if (line_type == 19u) {
        role_albedo = vec3<f32>(1.50, 0.14, 0.10);
    } else if (line_type == 20u) {
        role_albedo = vec3<f32>(0.08, 0.10, 0.12);
    } else if (line_type == 21u) {
        role_albedo = vec3<f32>(0.90, 0.72, 0.28);
    } else {
        role_albedo = u_globals.role_color[0].rgb;
    }
    if (u_globals.color_mode.x != 0u && line_type <= 12u) {
        return heat;
    }
    return role_albedo;
}

// 9-tap hardware-PCF soft shadow lookup in the directional key-light depth map.
// Uses textureSampleCompareLevel so it is legal in non-uniform control flow
// (after feature-mask discard). Returns 1.0 when lit, 0.0 when fully shadowed.
fn sample_shadow(world_pos: vec3<f32>, n: vec3<f32>) -> f32 {
    if (u_shadow.params.w < 0.5) {
        return 1.0;
    }
    let biased_pos = world_pos + n * u_shadow.params.z;
    let clip = u_shadow.light_view_proj * vec4<f32>(biased_pos, 1.0);
    let ndc = clip.xyz / max(clip.w, 1e-6);
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z <= 0.0 || ndc.z >= 1.0) {
        return 1.0;
    }
    let cmp_z = ndc.z - u_shadow.params.y;
    let r = u_shadow.params.x * 1.65;
    var sum = 0.0;
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv, cmp_z);
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( r,  0.0), cmp_z);
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-r,  0.0), cmp_z);
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( 0.0,  r), cmp_z);
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( 0.0, -r), cmp_z);
    let d = r * 0.7071;
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( d,  d), cmp_z);
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-d,  d), cmp_z);
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( d, -d), cmp_z);
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-d, -d), cmp_z);
    return sum / 9.0;
}

@fragment
fn fs_main(in: SweptOut) -> @location(0) vec4<f32> {
    // Compute all screen-space derivatives in uniform control flow (before any
    // non-uniform discard/return) so WebGPU/Tint uniformity validation passes.
    // Raw (unnormalized) `in.normal` varies linearly across each bead quad, so
    // its screen-space gradient `n_rate` is constant across the whole bead
    // height (e.g. ~1.77 / layer_px for 4-sided 0.42x0.233 mm beads) instead of
    // peaking at the midpoint where `normalize()` is steepest.
    let dpdx_w = dpdx(in.world_pos);
    let dpdy_w = dpdy(in.world_pos);
    let dndx = dpdx(in.normal);
    let dndy = dpdy(in.normal);
    let n_var = dot(dndx, dndx) + dot(dndy, dndy);
    let n_rate = sqrt(max(n_var, 0.0));
    let face_cross = cross(dpdx_w, dpdy_w);
    let face_len = length(face_cross);

    if (in.line_type <= 21u && ((u_globals.color_mode.y >> in.line_type) & 1u) == 0u) {
        discard;
    }
    let albedo = role_albedo_for(in.line_type, in.heat);

    // Keep UI chrome (15..=21: bed chrome, nozzle reticle, brass tip) and
    // flat-shaded mode (Smooth toggle off) crisp and unlit.
    if (in.line_type >= 15u || (u_globals.color_mode.z & 1u) == 0u) {
        return vec4<f32>(albedo, 1.0);
    }

    let nl = length(in.normal);
    let n_raw = select(vec3<f32>(0.0, 0.0, 1.0), in.normal / max(nl, 1e-6), nl > 1e-6);

    // Nyquist normal AA (same principle as CLAIM-1068 in slicer_pbr.wgsl):
    // Stacked swept beads swing normals by ~±62 deg across one ~0.23 mm layer.
    // Below ~4 px/layer that sharp sawtooth aliases into wood-grain Moire rings
    // because MSAA 4x shades once per pixel per triangle, not per subsample.
    // Fade `n_raw` smoothly toward `macro_n`:
    //   - Side/bevel faces (|geo_n.z| < 0.86): drop Z oscillation while keeping
    //     the smooth interpolated XY normal so curved bows stay smooth.
    //   - Flat top/bottom faces (|geo_n.z| >= 0.96): collapse to the oriented
    //     geometric face normal (0, 0, ±1) so decks/roofs stay properly lit.
    // For sides=4 (Δn_z ≈ 1.77), n_rate = 0.45 is ~3.9 px/layer (fully smooth)
    // and n_rate = 0.16 is ~11 px/layer (full rounded-bead relief).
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

    let v_vec = u_globals.camera_pos - in.world_pos;
    let vl = length(v_vec);
    let v = select(vec3<f32>(0.0, 0.0, 1.0), v_vec / max(vl, 1e-6), vl > 1e-6);

    // 1. Real ray-cast directional soft shadow from 2048x2048 light depth map.
    //    Bias along `macro_n` (not raw ±62 deg corner normals) so bead tops on
    //    overhangs are pushed outward instead of upward into the layer above.
    let shadow = sample_shadow(in.world_pos, macro_n);

    // 2. Clean 3-point studio lighting (balanced ambient so undersides never
    //    crush to black; real cast shadows provide natural depth & occlusion).
    let l_key = normalize(vec3<f32>(0.42, -0.52, 0.74));
    let ndl_key = max(dot(n, l_key), 0.0);
    let key_light = vec3<f32>(1.04, 1.00, 0.95) * (ndl_key * shadow * 0.64);

    //    - Soft sky-to-bed hemisphere ambient (undersides get warm-neutral bed
    //      bounce instead of turning black).
    let hemi_t = clamp(n.z * 0.5 + 0.5, 0.0, 1.0);
    let hemi_light = mix(vec3<f32>(0.34, 0.36, 0.40), vec3<f32>(0.50, 0.53, 0.58), hemi_t);

    //    - Subtle cool back-rim fill to keep silhouettes & gyroid waves crisp
    let l_rim = normalize(vec3<f32>(-0.62, 0.58, 0.42));
    let ndl_rim = max(dot(n, l_rim), 0.0);
    let rim_light = vec3<f32>(0.18, 0.22, 0.28) * (ndl_rim * 0.28);

    // 3. Satin PLA/PETG specular highlight with Toksvig-style variance AA
    //    (widens and softens the lobe as per-pixel normal variance rises, and
    //    stays masked by real shadow so occluded areas never glint).
    let h_key = normalize(l_key + v);
    let ndh = max(dot(n, h_key), 0.0);
    let ndv = max(dot(n, v), 0.0);
    let fresnel = 0.04 + 0.20 * pow(1.0 - ndv, 4.0);
    let aa_rough = clamp(n_var * 0.9 + (1.0 - relief) * 0.65, 0.0, 1.0);
    let spec_exp = mix(42.0, 10.0, aa_rough);
    let spec_gain = mix(1.0, 0.30, aa_rough);
    let specular = vec3<f32>(1.0, 0.99, 0.96) * (pow(ndh, spec_exp) * shadow * spec_gain * (0.20 + fresnel * 0.6));

    var lit = albedo * (key_light + hemi_light + rim_light) + specular;
    lit = lit / (vec3<f32>(1.0) + max(lit - vec3<f32>(0.88), vec3<f32>(0.0)) * 0.5);
    return vec4<f32>(clamp(lit, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
