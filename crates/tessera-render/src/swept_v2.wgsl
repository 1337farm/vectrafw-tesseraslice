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
@group(1) @binding(3)
var<uniform> u_rim_shadow: ShadowUniforms;
@group(1) @binding(4)
var rim_shadow_map: texture_depth_2d;

struct EditorParams {
    sky_color: vec3<f32>,
    ao_floor: f32,
    ground_color: vec3<f32>,
    cavity_strength: f32,
    // .x bit 0 = Editor Inspection Mode enabled (0 = Studio/Shadow, 1 = Editor)
    flags: vec4<u32>,
};

@group(2) @binding(0)
var<uniform> u_editor: EditorParams;
@group(2) @binding(1)
var gtao_tex: texture_2d<f32>;
@group(2) @binding(2)
var gtao_sampler: sampler;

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
    @location(4) defect_meta: vec2<f32>,
};

@vertex
fn vs_main(v: SweptVertexInput) -> SweptOut {
    var out: SweptOut;
    // Clip Render-only defects (22/23), masked roles, and redundant v1 bed-chrome
    // tubes (15..=17) in Editor/Shared-stage mode (`RENDER_EDITOR | RENDER_REALISTIC`)
    // in the vertex stage so Early-Z stays enabled (zero fragment `discard`).
    let editor_stage = (u_globals.color_mode.z & 48u) != 0u;
    if (v.line_type == 22u || v.line_type == 23u
        || (v.line_type <= 21u && ((u_globals.color_mode.y >> v.line_type) & 1u) == 0u)
        || (editor_stage && v.line_type >= 15u && v.line_type <= 17u)) {
        out.clip_position = vec4<f32>(0.0, 0.0, 2.0, 1.0);
        out.normal = vec3<f32>(0.0, 0.0, 1.0);
        out.heat = vec3<f32>(0.0);
        out.line_type = v.line_type;
        out.world_pos = vec3<f32>(0.0);
        out.defect_meta = vec2<f32>(1.0, 0.0);
        return out;
    }
    var world_pos = v.pos;
    var world_n = v.normal;
    var def_meta = vec2<f32>(1.0, 0.0);
    if (v.line_type >= 1u && v.line_type <= 12u && u_defects.flags.x != 0u) {
        let def_v = apply_defect_vertex_displacement(
            world_pos,
            world_n,
            v.line_type,
            vec4<f32>(1.0, 0.5, 0.5, 0.0),
        );
        world_pos = def_v.world_pos;
        world_n = def_v.world_normal;
        def_meta = vec2<f32>(def_v.squish_factor, def_v.blob_mask);
    }
    out.clip_position = u_globals.view_proj * vec4<f32>(world_pos, 1.0);
    out.normal = world_n;
    out.heat = v.heat;
    out.line_type = v.line_type;
    out.world_pos = world_pos;
    out.defect_meta = def_meta;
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
fn sample_shadow(world_pos: vec3<f32>, n: vec3<f32>, slope_t: f32, light_dir: vec3<f32>) -> f32 {
    if (u_shadow.params.w < 0.5) {
        return 1.0;
    }
    let n_bias = u_shadow.params.z * (1.35 + 3.2 * slope_t);
    let ray_bias = 0.85 + 1.65 * slope_t;
    let biased_pos = world_pos + n * n_bias + light_dir * ray_bias;
    let clip = u_shadow.light_view_proj * vec4<f32>(biased_pos, 1.0);
    let ndc = clip.xyz / max(clip.w, 1e-6);
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z <= 0.0 || ndc.z >= 1.0) {
        return 1.0;
    }
    let cmp_z = ndc.z - u_shadow.params.y * (1.0 + 2.4 * slope_t);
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

// Khronos PBR Neutral tone mapper: preserves CAD/filament swatch hue.
fn pbr_neutral_tonemap(color_in: vec3<f32>) -> vec3<f32> {
    let start_compression = 0.8 - 0.04;
    let desaturation = 0.15;
    var color = max(color_in, vec3<f32>(0.0));
    let x = min(color.r, min(color.g, color.b));
    let offset = select(0.04, x - 6.25 * x * x, x < 0.08);
    color -= vec3<f32>(offset);
    let peak = max(color.r, max(color.g, color.b));
    if (peak < start_compression) {
        return color;
    }
    let d = 1.0 - start_compression;
    let new_peak = 1.0 - d * d / (peak + d - start_compression);
    color *= new_peak / peak;
    let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
    return mix(color, vec3<f32>(new_peak), g);
}

// Piecewise linear -> sRGB display encode (matches tonemap.wgsl; guards pow
// against zero/negative inputs for non-sRGB Rgba8Unorm swapchains).
fn srgb_encode(x_in: vec3<f32>) -> vec3<f32> {
    let x = max(x_in, vec3<f32>(0.0));
    let lo = x * 12.92;
    let hi = vec3<f32>(1.055) * pow(max(x, vec3<f32>(0.0031308)), vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, x <= vec3<f32>(0.0031308));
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
    let px_mm = max(length(dpdx_w), length(dpdy_w));
    let dndx = dpdx(in.normal);
    let dndy = dpdy(in.normal);
    let n_var = dot(dndx, dndx) + dot(dndy, dndy);
    let n_rate = sqrt(max(n_var, 0.0));
    let face_cross = cross(dpdx_w, dpdy_w);
    let face_len = length(face_cross);
    let raw_curvature = (dot(dndx, dpdx_w) + dot(dndy, dpdy_w))
        / max(dot(dpdx_w, dpdx_w) + dot(dpdy_w, dpdy_w), 1e-5);

    let albedo = role_albedo_for(in.line_type, in.heat);

    // Keep UI chrome (15..=21: bed chrome, nozzle reticle, brass tip) already
    // authored in display space; flat-shaded print roles (Smooth toggle off)
    // come from linearized tint_palette / heat_albedo so they need sRGB encode.
    if (in.line_type >= 15u) {
        return vec4<f32>(albedo, 1.0);
    }
    if ((u_globals.color_mode.z & 1u) == 0u) {
        return vec4<f32>(srgb_encode(clamp(albedo, vec3<f32>(0.0), vec3<f32>(1.0))), 1.0);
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
    var ao_rgb_n = vec3<f32>(1.0, 1.0, 0.5);
    var wall_macro_n = wall_n;
    if ((u_editor.flags.x & 1u) != 0u) {
        let ao_dims_n = max(vec2<f32>(textureDimensions(gtao_tex)), vec2<f32>(1.0));
        ao_rgb_n = textureSampleLevel(gtao_tex, gtao_sampler, in.clip_position.xy / ao_dims_n, 0.0).rgb;
        let macro_depth_z = clamp(ao_rgb_n.b * 2.0 - 1.0, -0.96, 0.96);
        let wall_xy_s = sqrt(max(1.0 - macro_depth_z * macro_depth_z, 0.0));
        let wall_horiz_len = length(wall_n.xy);
        let wall_horiz = select(v_xy.xy, wall_n.xy / max(wall_horiz_len, 1e-6), wall_horiz_len > 1e-4);
        let wall_macro_raw = vec3<f32>(wall_horiz.x * wall_xy_s, wall_horiz.y * wall_xy_s, macro_depth_z);
        wall_macro_n = mix(wall_macro_raw, wall_n, bead_resolve);
    }
    let is_flat_cap = select(
        smoothstep(0.92, 0.98, geo_n.z) * bead_resolve,
        smoothstep(0.55, 0.85, geo_n.z),
        is_horiz_role,
    );
    let macro_mix = mix(wall_macro_n, geo_n, is_flat_cap);
    let macro_n = macro_mix / max(length(macro_mix), 1e-6);
    let relief = min(smoothstep(0.45, 0.14, n_rate), mix(bead_resolve, 1.0, is_flat_cap));
    let n_blend = mix(macro_n, n_raw, relief);
    let n = n_blend / max(length(n_blend), 1e-6);

    let v_vec = u_globals.camera_pos - in.world_pos;
    let vl = length(v_vec);
    let v = select(vec3<f32>(0.0, 0.0, 1.0), v_vec / max(vl, 1e-6), vl > 1e-6);

    var n_eff = n;
    var def_albedo = albedo;
    var def_rough = u_defects.bounds_max.w;
    var def_ao = 1.0;
    if (in.line_type >= 1u && in.line_type <= 12u && u_defects.flags.x != 0u) {
        let up_ref = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.z) > 0.92);
        let tangent = normalize(cross(up_ref, n));
        let def_s = apply_defect_fragment_shading(
            in.world_pos,
            n,
            tangent,
            albedo,
            u_defects.bounds_max.w,
            1.0,
            px_mm,
            in.defect_meta.x,
            in.defect_meta.y,
            in.line_type,
            vec4<f32>(1.0, 0.5, 0.5, 0.0),
            vec4<f32>(0.0),
        );
        n_eff = def_s.normal;
        def_albedo = def_s.albedo;
        def_rough = def_s.roughness;
        def_ao = def_s.ao;
    }

    let ndv = max(dot(n_eff, v), 0.0);

    // Slicer View (formerly CAD/Editor): photorealistic studio key/rim lighting,
    // dual-scale GTAO, soft cast shadow, satin PLA specular, and 25% AgX Punchy
    // tone mapping matching Photo view identically — differing only in layer role
    // colors, travel lines, and nozzle.
    if ((u_editor.flags.x & 1u) != 0u) {
        let combined_ao = clamp(ao_rgb_n.r * ao_rgb_n.g * def_ao, 0.14, 1.0);
        // Studio Key & Rim directions hoisted for slope-scaled overhang shadow bias.
        let lk = normalize(vec3<f32>(-112.0, -200.0, 278.0));
        let lr = normalize(vec3<f32>(135.0, 175.0, 248.0));
        let lf = normalize(vec3<f32>(220.0, -120.0, 145.0));
        let slope_k_ed = 1.0 - clamp(dot(macro_n, lk), 0.0, 1.0);
        let slope_r_ed = 1.0 - clamp(dot(macro_n, lr), 0.0, 1.0);
        let sh_ed = sample_shadow(in.world_pos, macro_n, slope_k_ed, lk);

        // Inter-layer weld seam micro-AO + smooth macro-slope underside occlusion (uses damped
        // macro_n.z, never raw per-bead n_eff.z, eliminating concentric black bow rings).
        let top_face = smoothstep(0.35, 0.78, macro_n.z);
        let wall_f = clamp(1.0 - abs(macro_n.z) * 0.9, 0.0, 1.0) * (1.0 - top_face * 0.85);
        let pv_e = clamp(abs(n_raw.z), 0.0, 1.0);
        let seam_ao = 1.0 - clamp(pv_e * pv_e * pv_e * select(0.75, 1.22, n_raw.z < 0.0) * 0.32 * wall_f * relief, 0.0, 0.40);
        let z_above = max(in.world_pos.z, 0.0);
        let down_t = smoothstep(-0.04, -0.26, macro_n.z) * (1.0 - smoothstep(2.5, 15.0, z_above));
        let under_ao = mix(1.0, 0.30, down_t);
        let overhang_env = mix(1.0, 0.34, down_t);
        let micro_fade = relief * exp(-max(vl - 80.0, 0.0) * 0.006);
        let cavity = 1.0 + clamp(raw_curvature * 0.28, -0.5, 0.5) * micro_fade * u_editor.cavity_strength;

        let albedo_s = clamp(def_albedo, vec3<f32>(0.02), vec3<f32>(0.95)) * seam_ao * under_ao;

        // Studio Key/Rim/Fill directions hoisted above for slope-scaled shadow bias
        let ndl_k = max(dot(n_eff, lk), 0.0);
        let ndl_r = max(dot(n_eff, lr), 0.0);
        let ndl_f = max(dot(n_eff, lf), 0.0);

        var sh_rim_ed = 1.0;
        if (u_rim_shadow.params.w > 0.5) {
            let rn_bias = u_rim_shadow.params.z * (1.35 + 3.2 * slope_r_ed);
            let rray_bias = 0.90 + 1.75 * slope_r_ed;
            let rclip = u_rim_shadow.light_view_proj * vec4<f32>(in.world_pos + macro_n * rn_bias + lr * rray_bias, 1.0);
            let rndc = rclip.xyz / max(rclip.w, 1e-6);
            let ruv = vec2<f32>(rndc.x * 0.5 + 0.5, 0.5 - rndc.y * 0.5);
            if (ruv.x >= 0.0 && ruv.x <= 1.0 && ruv.y >= 0.0 && ruv.y <= 1.0 && rndc.z > 0.0 && rndc.z < 1.0) {
                let rz = rndc.z - u_rim_shadow.params.y * (1.0 + 2.4 * slope_r_ed);
                let rt = u_rim_shadow.params.x * 2.2;
                let rd = rt * 0.7071;
                var rsum = textureSampleCompareLevel(rim_shadow_map, shadow_sampler, ruv, rz);
                rsum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, ruv + vec2<f32>( rt, 0.0), rz);
                rsum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, ruv + vec2<f32>(-rt, 0.0), rz);
                rsum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, ruv + vec2<f32>(0.0,  rt), rz);
                rsum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, ruv + vec2<f32>(0.0, -rt), rz);
                rsum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, ruv + vec2<f32>( rd,  rd), rz);
                rsum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, ruv + vec2<f32>(-rd,  rd), rz);
                rsum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, ruv + vec2<f32>( rd, -rd), rz);
                rsum += textureSampleCompareLevel(rim_shadow_map, shadow_sampler, ruv + vec2<f32>(-rd, -rd), rz);
                sh_rim_ed = rsum / 9.0;
            }
        }
        let geo_top_ed = smoothstep(0.55, 0.88, macro_n.z);
        let rim_shad_ed = 1.0 - smoothstep(0.15, 0.58, sh_rim_ed);
        let recessed_deck_ed = geo_top_ed * rim_shad_ed * smoothstep(0.94, 0.44, combined_ao) * (1.0 - smoothstep(20.0, 30.0, z_above));
        let deck_occ_ed = mix(1.0, 0.38, recessed_deck_ed);
        let softbox_ao_ed = mix(0.20, 1.0, smoothstep(0.18, 0.84, combined_ao));
        let key_irr = vec3<f32>(1.00, 0.97, 0.94) * (ndl_k * mix(0.04 * combined_ao, softbox_ao_ed, sh_ed) * 1.44 * deck_occ_ed);
        let rim_irr = vec3<f32>(1.00, 0.95, 0.88) * (ndl_r * mix(0.04 * combined_ao, softbox_ao_ed, sh_rim_ed) * 1.06 * deck_occ_ed);
        let fill_irr = vec3<f32>(0.55, 0.57, 0.62) * (ndl_f * 0.28 * combined_ao * overhang_env);
        let hemi = clamp(n_eff.z * 0.5 + 0.5, 0.0, 1.0);
        let amb_irr = mix(vec3<f32>(0.07, 0.09, 0.12), vec3<f32>(0.26, 0.30, 0.36), hemi) * combined_ao * overhang_env;

        // Satin PLA dielectric specular (IOR 1.49 -> F0=0.039) with Toksvig AA
        let hk = normalize(lk + v);
        let hr = normalize(lr + v);
        let f0_ed = 0.039 + 0.22 * pow(1.0 - ndv, 4.5);
        let aa_r = clamp(max(n_var * 0.85 + (1.0 - relief) * 0.55, (def_rough - 0.16) * 1.1), 0.0, 1.0);
        let s_exp = mix(48.0, 12.0, aa_r);
        let s_gain = mix(0.95, 0.28, aa_r) * mix(1.0, seam_ao, 0.58) * mix(1.0, under_ao, 0.50) * mix(0.32, 1.0, combined_ao);
        let spec_k = vec3<f32>(1.00, 0.97, 0.94) * (pow(max(dot(n_eff, hk), 0.0), s_exp) * sh_ed * s_gain * f0_ed * 2.2);
        let spec_r = vec3<f32>(1.00, 0.95, 0.88) * (pow(max(dot(n_eff, hr), 0.0), s_exp * 0.8) * sh_rim_ed * s_gain * f0_ed * 1.3);

        let linear_col = albedo_s * (key_irr + rim_irr + fill_irr + amb_irr) * cavity + spec_k + spec_r;
        // 25% AgX Punchy tone mapping (matches Photo view identically)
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
        var val = agx_mat * max(linear_col, vec3<f32>(1e-6));
        val = clamp((log2(val) - (-12.47393)) / (2.95 - (-12.47393)), vec3<f32>(0.0), vec3<f32>(1.0));
        let x2 = val * val;
        let x4 = x2 * x2;
        val = 15.5 * x4 * x2 - 40.14 * x4 * val + 31.96 * x4 - 6.868 * x2 * val + 0.4298 * x2 + 0.1191 * val - 0.00232;
        val = pow(clamp(val, vec3<f32>(1e-6), vec3<f32>(1.0)), vec3<f32>(1.23));
        let luma = dot(val, vec3<f32>(0.2126, 0.7152, 0.0722));
        val = clamp(vec3<f32>(luma) + 1.10 * (val - vec3<f32>(luma)), vec3<f32>(0.0), vec3<f32>(1.0));
        let mapped = clamp(agx_inv * pow(max(val, vec3<f32>(1e-6)), vec3<f32>(2.2)), vec3<f32>(0.0), vec3<f32>(1.0));
        return vec4<f32>(srgb_encode(mapped), 1.0);
    }

    // 1. Real ray-cast directional soft shadow from 2048x2048 light depth map.
    //    Bias along `macro_n` (not raw ±62 deg corner normals) so bead tops on
    //    overhangs are pushed outward instead of upward into the layer above.
    let l_key = normalize(vec3<f32>(0.42, -0.52, 0.74));
    let shadow = sample_shadow(in.world_pos, macro_n, 1.0 - clamp(dot(macro_n, l_key), 0.0, 1.0), l_key);

    // 2. Clean 3-point studio lighting (balanced linear ambient for explicit
    //    sRGB output so undersides stay legible without washing out shadows).
    let ndl_key = max(dot(n_eff, l_key), 0.0);
    let key_light = vec3<f32>(1.04, 1.00, 0.95) * (ndl_key * shadow * 0.72);

    //    - Soft sky-to-bed hemisphere ambient (undersides get warm-neutral bed
    //      bounce instead of turning black).
    let hemi_t = clamp(n_eff.z * 0.5 + 0.5, 0.0, 1.0);
    let hemi_light = mix(vec3<f32>(0.14, 0.16, 0.20), vec3<f32>(0.28, 0.31, 0.36), hemi_t);

    //    - Subtle cool back-rim fill to keep silhouettes & gyroid waves crisp
    let l_rim = normalize(vec3<f32>(-0.62, 0.58, 0.42));
    let ndl_rim = max(dot(n_eff, l_rim), 0.0);
    let rim_light = vec3<f32>(0.18, 0.22, 0.28) * (ndl_rim * 0.28);

    // 3. Satin PLA/PETG specular highlight with Toksvig-style variance AA
    //    (widens and softens the lobe as per-pixel normal variance rises, and
    //    stays masked by real shadow so occluded areas never glint).
    let h_key = normalize(l_key + v);
    let ndh = max(dot(n_eff, h_key), 0.0);
    let fresnel = 0.04 + 0.20 * pow(1.0 - ndv, 4.0);
    let aa_rough = clamp(max(n_var * 0.9 + (1.0 - relief) * 0.65, (def_rough - 0.20) * 1.15), 0.0, 1.0);
    let spec_exp = mix(42.0, 10.0, aa_rough);
    let spec_gain = mix(1.0, 0.30, aa_rough);
    let specular = vec3<f32>(1.0, 0.99, 0.96) * (pow(ndh, spec_exp) * shadow * spec_gain * (0.20 + fresnel * 0.6));

    var lit = def_albedo * (key_light + hemi_light + rim_light) * def_ao + specular * mix(0.35, 1.0, def_ao);
    lit = lit / (vec3<f32>(1.0) + max(lit - vec3<f32>(0.88), vec3<f32>(0.0)) * 0.5);
    return vec4<f32>(srgb_encode(clamp(lit, vec3<f32>(0.0), vec3<f32>(1.0))), 1.0);
}
