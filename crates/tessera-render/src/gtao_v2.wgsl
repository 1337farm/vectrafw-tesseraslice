// Dual-scale horizon-based GTAO compute pass (Jimenez et al. 2016) for Editor Mode.
//
// Reads 1x Reversed-Z depth32float and rgba16float filtered world-space normals,
// integrates micro (0.55 mm layer grooves) and macro (18.0 mm plate contact &
// cavities) horizons simultaneously, and writes core-WebGPU rgba8unorm
// (R = microAO, G = macroAO). Viewport-clamped so 2-panel compare mode never
// bleeds across the split boundary, and reconstructs sample positions from
// exact texel centers `(px + 0.5)` to avoid half-texel bias.

const PI: f32 = 3.14159265359;
const HALF_PI: f32 = 1.57079632679;

struct GtaoUniforms {
    proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    view: mat4x4<f32>,
    // [x0, y0, width, height] in pixels of the active panel viewport.
    vp_rect: vec4<f32>,
    // [1/width, 1/height, radius_micro_mm, radius_macro_mm]
    radii: vec4<f32>,
    // [near_mm, far_mm, falloff_start, pad]
    depth_params: vec4<f32>,
    // [frame_index, 0, 0, 0]
    flags: vec4<u32>,
};

@group(0) @binding(0) var<uniform> gtao: GtaoUniforms;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var world_normal_tex: texture_2d<f32>;
@group(0) @binding(3) var out_raw_ao: texture_storage_2d<rgba8unorm, write>;

// Interleaved Gradient Noise (Jimenez) for low-discrepancy slice rotation.
fn ign_noise(pixel: vec2<u32>, frame: u32) -> vec2<f32> {
    let p = vec2<f32>(pixel) + 5.588238 * f32(frame & 63u);
    let phi = fract(52.9829189 * fract(0.06711056 * p.x + 0.00583715 * p.y));
    let jitter = fract(52.9829189 * fract(0.06711056 * (p.x + 17.0) + 0.00583715 * (p.y + 31.0)));
    return vec2<f32>(phi, jitter);
}

// Closed-form right-handed view-space reconstruction in mm (-Z forward) using
// per-thread hoisted projection factors (1 reciprocal + 2 FMAs per horizon tap).
fn reconstruct_vs_fast(
    px_rel: vec2<f32>,
    rev_z: f32,
    near: f32,
    far: f32,
    near_far: f32,
    far_minus_near: f32,
    xy_scale: vec2<f32>,
    xy_base: vec2<f32>,
    is_ortho: bool,
) -> vec3<f32> {
    let z_mm = select(
        near_far / max(rev_z * far_minus_near + near, 1e-6),
        far - rev_z * far_minus_near,
        is_ortho,
    );
    let xy = (px_rel * xy_scale + xy_base) * select(z_mm, 1.0, is_ortho);
    return vec3<f32>(xy.x, xy.y, -z_mm);
}

// Analytic cosine-weighted GTAO inner integral (Jimenez et al. 2016).
fn integrate_arc(h1: f32, h2: f32, n: f32, cos_n: f32, sin_n: f32) -> f32 {
    let t1 = -cos(2.0 * h1 - n) + cos_n + 2.0 * h1 * sin_n;
    let t2 = -cos(2.0 * h2 - n) + cos_n + 2.0 * h2 * sin_n;
    return 0.25 * (t1 + t2);
}

fn trace_horizon_scale(
    origin_vs: vec3<f32>,
    view_dir_vs: vec3<f32>,
    px_center_f: vec2<f32>,
    vp_origin: vec2<f32>,
    vp_min: vec2<i32>,
    vp_max: vec2<i32>,
    near: f32,
    far: f32,
    near_far: f32,
    far_minus_near: f32,
    xy_scale: vec2<f32>,
    xy_base: vec2<f32>,
    is_ortho: bool,
    slice_dir_2d: vec2<f32>,
    proj_normal_len: f32,
    n: f32,
    cos_n: f32,
    sin_n: f32,
    world_radius_mm: f32,
    screen_radius_px: f32,
    radial_jitter: f32,
    steps_per_side: u32,
    min_occ_mm: f32,
) -> f32 {
    let falloff_end = world_radius_mm * 1.15;
    let falloff_inv = 1.0 / max(world_radius_mm * (1.15 - gtao.depth_params.z), 1e-4);
    let max_len = world_radius_mm * 1.25;
    let max_len2 = max_len * max_len;
    let inv_steps = 1.0 / f32(steps_per_side);
    let half_minus_orig = vec2<f32>(0.5) - vp_origin;

    var h_pos = -1.0;
    var h_neg = -1.0;
    for (var step = 0u; step < steps_per_side; step++) {
        let t = (f32(step) + radial_jitter) * inv_steps;
        let step_px = max(t * t * screen_radius_px, 1.0 + f32(step));
        let px_off = slice_dir_2d * step_px;

        let px1 = clamp(vec2<i32>(floor(px_center_f + px_off)), vp_min, vp_max);
        let d1 = textureLoad(depth_tex, px1, 0);
        if (d1 > 0.0) {
            let delta1 = reconstruct_vs_fast(vec2<f32>(px1) + half_minus_orig, d1, near, far, near_far, far_minus_near, xy_scale, xy_base, is_ortho) - origin_vs;
            let len2 = dot(delta1, delta1);
            if (len2 > 1e-8 && len2 < max_len2) {
                let inv_len = inverseSqrt(len2);
                let len1 = len2 * inv_len;
                let near1 = select(1.0, smoothstep(min_occ_mm * 0.4, min_occ_mm, len1), min_occ_mm > 0.0);
                let fall1 = clamp((falloff_end - len1) * falloff_inv, 0.0, 1.0) * near1;
                let cos_h1 = dot(delta1, view_dir_vs) * inv_len;
                h_pos = max(h_pos, mix(-1.0, cos_h1, fall1));
            }
        }

        let px2 = clamp(vec2<i32>(floor(px_center_f - px_off)), vp_min, vp_max);
        let d2 = textureLoad(depth_tex, px2, 0);
        if (d2 > 0.0) {
            let delta2 = reconstruct_vs_fast(vec2<f32>(px2) + half_minus_orig, d2, near, far, near_far, far_minus_near, xy_scale, xy_base, is_ortho) - origin_vs;
            let len2 = dot(delta2, delta2);
            if (len2 > 1e-8 && len2 < max_len2) {
                let inv_len = inverseSqrt(len2);
                let len2s = len2 * inv_len;
                let near2 = select(1.0, smoothstep(min_occ_mm * 0.4, min_occ_mm, len2s), min_occ_mm > 0.0);
                let fall2 = clamp((falloff_end - len2s) * falloff_inv, 0.0, 1.0) * near2;
                let cos_h2 = dot(delta2, view_dir_vs) * inv_len;
                h_neg = max(h_neg, mix(-1.0, cos_h2, fall2));
            }
        }
    }

    let h1 = n + clamp(acos(clamp(h_pos, -1.0, 1.0)) - n, -HALF_PI, HALF_PI);
    let h2 = n + clamp(-acos(clamp(h_neg, -1.0, 1.0)) - n, -HALF_PI, HALF_PI);
    return max(proj_normal_len * integrate_arc(h1, h2, n, cos_n, sin_n), 0.0);
}

@compute @workgroup_size(8, 8, 1)
fn cs_dual_gtao(@builtin(global_invocation_id) gid: vec3<u32>) {
    let tex_dims = vec2<i32>(textureDimensions(out_raw_ao));
    let vp_min = clamp(
        vec2<i32>(ceil(gtao.vp_rect.xy - vec2<f32>(0.5))),
        vec2<i32>(0),
        tex_dims - vec2<i32>(1),
    );
    let vp_end = clamp(
        vec2<i32>(ceil(gtao.vp_rect.xy + gtao.vp_rect.zw - vec2<f32>(0.5))),
        vp_min,
        tex_dims,
    );
    let px = vp_min + vec2<i32>(gid.xy);
    if (px.x >= vp_end.x || px.y >= vp_end.y) {
        return;
    }
    let vp_max = vp_end - vec2<i32>(1);

    let rev_z = textureLoad(depth_tex, px, 0);
    if (rev_z <= 0.0) {
        textureStore(out_raw_ao, px, vec4<f32>(1.0, 0.5, 0.5, 0.5));
        return;
    }

    let near = gtao.depth_params.x;
    let far = gtao.depth_params.y;
    let near_far = near * far;
    let far_minus_near = far - near;
    let is_ortho = abs(gtao.proj[3][3]) > 0.5;
    let inv_fx = 1.0 / select(1e-6, gtao.proj[0][0], abs(gtao.proj[0][0]) > 1e-6);
    let inv_fy = 1.0 / select(1e-6, gtao.proj[1][1], abs(gtao.proj[1][1]) > 1e-6);
    let vp_origin = gtao.vp_rect.xy;
    let inv_vp = gtao.radii.xy;
    let xy_scale = vec2<f32>(2.0 * inv_fx * inv_vp.x, -2.0 * inv_fy * inv_vp.y);
    let xy_base = vec2<f32>(-inv_fx, inv_fy);

    let px_center_f = vec2<f32>(px) + vec2<f32>(0.5);
    let origin_vs = reconstruct_vs_fast(px_center_f - vp_origin, rev_z, near, far, near_far, far_minus_near, xy_scale, xy_base, is_ortho);
    let view_len = length(origin_vs);
    if (view_len < 1e-5) {
        textureStore(out_raw_ao, px, vec4<f32>(1.0, 0.5, 0.5, 0.5));
        return;
    }
    let view_dir_vs = select(-origin_vs / view_len, vec3<f32>(0.0, 0.0, 1.0), is_ortho);

    let n_sample = textureLoad(world_normal_tex, px, 0);
    let mat_w = n_sample.w;
    // Build plate pixels do not sample gtao_tex (PEI shading uses world-space
    // shadow map only), so skip horizon tracing on plate pixels (~60-80% of frame).
    if (mat_w < 0.5) {
        textureStore(out_raw_ao, px, vec4<f32>(1.0, 0.5, 0.5, 0.5));
        return;
    }
    let world_n_len = length(n_sample.xyz);
    var world_n = select(
        vec3<f32>(0.0, 0.0, 1.0),
        n_sample.xyz / max(world_n_len, 1e-6),
        world_n_len > 1e-6,
    );
    var base_origin_vs = origin_vs;

    // Sub-pixel filament layers (mat_w in [0.5, 1.5), i.e. relief < 0.5): a 1x
    // pixel center can land on a tiny horizontal bead top/bottom bevel between
    // two stacked layers, returning a vertical normal that sees the adjacent
    // wall as 100% occluded. Bridge 1-pixel-thick outliers whose opposite
    // depth-continuous filament neighbors agree in normal; true 90-deg corners
    // (neighbors disagree) and silhouettes (depth jump) stay untouched.
    if (mat_w >= 0.5 && mat_w < 1.5) {
        let max_dz = max(-origin_vs.z * 0.01, 0.45);
        let px_u = clamp(px + vec2<i32>(0, -1), vp_min, vp_max);
        let px_d = clamp(px + vec2<i32>(0, 1), vp_min, vp_max);
        let du = textureLoad(depth_tex, px_u, 0);
        let dd = textureLoad(depth_tex, px_d, 0);
        let su = textureLoad(world_normal_tex, px_u, 0);
        let sd = textureLoad(world_normal_tex, px_d, 0);
        var bridged = false;
        if (du > 0.0 && dd > 0.0 && su.w >= 0.5 && sd.w >= 0.5) {
            let pu = reconstruct_vs_fast(vec2<f32>(px_u) + vec2<f32>(0.5) - vp_origin, du, near, far, near_far, far_minus_near, xy_scale, xy_base, is_ortho);
            let pd = reconstruct_vs_fast(vec2<f32>(px_d) + vec2<f32>(0.5) - vp_origin, dd, near, far, near_far, far_minus_near, xy_scale, xy_base, is_ortho);
            if (abs(pu.z - origin_vs.z) < max_dz && abs(pd.z - origin_vs.z) < max_dz) {
                let nu = su.xyz / max(length(su.xyz), 1e-6);
                let nd = sd.xyz / max(length(sd.xyz), 1e-6);
                if (dot(nu, nd) > 0.7 && dot(world_n, nu) < 0.7 && dot(world_n, nd) < 0.7) {
                    let avg = nu + nd;
                    world_n = avg / max(length(avg), 1e-6);
                    base_origin_vs = 0.5 * (pu + pd);
                    bridged = true;
                }
            }
        }
        if (!bridged) {
            let px_l = clamp(px + vec2<i32>(-1, 0), vp_min, vp_max);
            let px_r = clamp(px + vec2<i32>(1, 0), vp_min, vp_max);
            let dl = textureLoad(depth_tex, px_l, 0);
            let dr = textureLoad(depth_tex, px_r, 0);
            let sl = textureLoad(world_normal_tex, px_l, 0);
            let sr = textureLoad(world_normal_tex, px_r, 0);
            if (dl > 0.0 && dr > 0.0 && sl.w >= 0.5 && sr.w >= 0.5) {
                let pl = reconstruct_vs_fast(vec2<f32>(px_l) + vec2<f32>(0.5) - vp_origin, dl, near, far, near_far, far_minus_near, xy_scale, xy_base, is_ortho);
                let pr = reconstruct_vs_fast(vec2<f32>(px_r) + vec2<f32>(0.5) - vp_origin, dr, near, far, near_far, far_minus_near, xy_scale, xy_base, is_ortho);
                if (abs(pl.z - origin_vs.z) < max_dz && abs(pr.z - origin_vs.z) < max_dz) {
                    let nl = sl.xyz / max(length(sl.xyz), 1e-6);
                    let nr = sr.xyz / max(length(sr.xyz), 1e-6);
                    if (dot(nl, nr) > 0.7 && dot(world_n, nl) < 0.7 && dot(world_n, nr) < 0.7) {
                        let avg = nl + nr;
                        world_n = avg / max(length(avg), 1e-6);
                        base_origin_vs = 0.5 * (pl + pr);
                    }
                }
            }
        }
    }

    var normal_vs = (gtao.view * vec4<f32>(world_n, 0.0)).xyz;
    normal_vs = normal_vs / max(length(normal_vs), 1e-6);
    // Double-sided bead faces: flip normal toward camera so inner walls stay clean.
    if (dot(normal_vs, view_dir_vs) < 0.0) {
        normal_vs = -normal_vs;
    }
    let biased_origin = base_origin_vs + normal_vs * max(-base_origin_vs.z * 0.0005, 0.01);
    let dist_z = max(-biased_origin.z, near);
    let px_per_mm = (abs(gtao.proj[1][1]) * 0.5 * gtao.vp_rect.w) / select(dist_z, 1.0, is_ortho);
    let micro_sr = clamp(gtao.radii.z * px_per_mm, 1.5, 160.0);
    let macro_sr = clamp(gtao.radii.w * px_per_mm, 1.5, 160.0);
    let do_micro = micro_sr >= 1.6 && mat_w > 1.02;
    let do_macro = macro_sr >= 1.6;
    if (!do_micro && !do_macro) {
        textureStore(out_raw_ao, px, vec4<f32>(1.0, 0.5, 0.5, 0.5));
        return;
    }

    let noise = ign_noise(vec2<u32>(px - vp_min), gtao.flags.x);
    let fast_mode = gtao.flags.y != 0u;
    let slice_count = select(3u, 2u, fast_mode);
    let micro_steps = select(4u, 3u, fast_mode);
    let macro_steps = select(5u, 3u, fast_mode);
    let slice_f = f32(slice_count);
    var vis_micro = select(slice_f, 0.0, do_micro);
    var vis_macro = select(slice_f, 0.0, do_macro);
    for (var s = 0u; s < slice_count; s++) {
        let phi = (PI / slice_f) * (f32(s) + noise.x);
        let slice_dir = vec2<f32>(cos(phi), sin(phi));
        let slice_dir_vs = vec3<f32>(slice_dir.x, -slice_dir.y, 0.0);
        let ortho_dir_vs = slice_dir_vs - dot(slice_dir_vs, view_dir_vs) * view_dir_vs;
        let axis_raw = cross(ortho_dir_vs, view_dir_vs);
        let axis_len = length(axis_raw);
        if (axis_len < 1e-6) {
            if (do_micro) { vis_micro += 1.0; }
            if (do_macro) { vis_macro += 1.0; }
            continue;
        }
        let axis_vec = axis_raw / axis_len;
        let proj_normal = normal_vs - axis_vec * dot(normal_vs, axis_vec);
        let proj_normal_len = max(length(proj_normal), 1e-5);
        let sign_n = select(-1.0, 1.0, dot(ortho_dir_vs, proj_normal) >= 0.0);
        let cos_norm = clamp(dot(proj_normal, view_dir_vs) / proj_normal_len, -1.0, 1.0);
        let n_ang = sign_n * acos(cos_norm);
        let cos_n = cos_norm;
        let sin_n = sign_n * sqrt(max(1.0 - cos_norm * cos_norm, 0.0));
        let macro_min_occ = 0.65;
        if (do_micro) {
            vis_micro += trace_horizon_scale(
                biased_origin, view_dir_vs, px_center_f, vp_origin, vp_min, vp_max,
                near, far, near_far, far_minus_near, xy_scale, xy_base, is_ortho,
                slice_dir, proj_normal_len, n_ang, cos_n, sin_n,
                gtao.radii.z, micro_sr, noise.y, micro_steps, 0.0,
            );
        }
        if (do_macro) {
            vis_macro += trace_horizon_scale(
                biased_origin, view_dir_vs, px_center_f, vp_origin, vp_min, vp_max,
                near, far, near_far, far_minus_near, xy_scale, xy_base, is_ortho,
                slice_dir, proj_normal_len, n_ang, cos_n, sin_n,
                gtao.radii.w, macro_sr, noise.y, macro_steps, macro_min_occ,
            );
        }
    }
    let inv_slices = 1.0 / slice_f;
    let raw_micro_ao = clamp(vis_micro * inv_slices, 0.0, 1.0);
    // Fade sub-pixel 0.55 mm microAO on filament when layers are below Nyquist (mat_w ~ 1.0)
    // so 1x depth stair-stepping on curved overhanging bows never creates black Moire rings.
    let micro_fade = smoothstep(1.02, 1.45, mat_w);
    let micro_ao = mix(1.0, raw_micro_ao, micro_fade);
    let macro_ao = clamp(vis_macro * inv_slices, 0.0, 1.0);

    // Reconstruct macroscopic world-space normal via compact 2D Gaussian-weighted
    // least-squares tangent plane fit (4 cardinal k=1..3 + 4 diagonal k=1..2 = 20 taps,
    // or 16 taps in fast_mode; denoised across 5x5 in gtao_blur_v2.wgsl).
    var macro_world_n = world_n;
    {
        let half_minus_orig = vec2<f32>(0.5) - vp_origin;
        let dz_max = max(-origin_vs.z * 0.032, 2.4);
        let step_lim = max(-origin_vs.z * 0.015, 1.00);
        let center_is_cap = n_sample.z > 0.65;

        var sxx = 0.0;
        var sxy = 0.0;
        var syy = 0.0;
        var sxz = 0.0;
        var syz = 0.0;
        // March 4 opposite-direction axis pairs so extended taps (k > 3) only
        // accumulate when both sides stay on a continuous surface. This spans a
        // full curved-bow bead period without creating one-sided normal cliffs
        // at silhouette/port-hole rims.
        let axes = array<vec2<i32>, 4>(
            vec2<i32>(1, 0),
            vec2<i32>(0, 1),
            vec2<i32>(1, 1),
            vec2<i32>(1, -1),
        );
        let w_rad = array<f32, 7>(0.98, 0.92, 0.83, 0.72, 0.60, 0.46, 0.32);
        let card_max = select(7, 3, fast_mode);
        let diag_max = select(5, 2, fast_mode);

        for (var a_i = 0; a_i < 4; a_i++) {
            let axis = axes[a_i];
            let is_diag = (axis.x != 0) && (axis.y != 0);
            let k_max = select(card_max, diag_max, is_diag);
            let base_lim = select(3, 2, is_diag);
            var pos_alive = true;
            var neg_alive = true;
            var pos_prev_z = origin_vs.z;
            var neg_prev_z = origin_vs.z;
            for (var k = 1; k <= 7; k++) {
                if (k > k_max) {
                    break;
                }
                if (k > base_lim && (!pos_alive || !neg_alive)) {
                    break;
                }
                let w = w_rad[k - 1] * select(1.0, 0.72, is_diag);
                if (pos_alive) {
                    let spx = clamp(px + axis * k, vp_min, vp_max);
                    let sd = textureLoad(depth_tex, spx, 0);
                    if (sd <= 0.0) {
                        pos_alive = false;
                    } else {
                        let sn = textureLoad(world_normal_tex, spx, 0);
                        if (sn.w < 0.5 || (sn.z > 0.65) != center_is_cap) {
                            pos_alive = false;
                        } else {
                            let sp_vs = reconstruct_vs_fast(
                                vec2<f32>(spx) + half_minus_orig,
                                max(sd, 1e-6),
                                near,
                                far,
                                near_far,
                                far_minus_near,
                                xy_scale,
                                xy_base,
                                is_ortho,
                            );
                            let step_z = abs(sp_vs.z - pos_prev_z);
                            if (step_z > step_lim || abs(sp_vs.z - origin_vs.z) > dz_max) {
                                pos_alive = false;
                            } else {
                                pos_prev_z = sp_vs.z;
                                let dv = sp_vs - origin_vs;
                                sxx += w * dv.x * dv.x;
                                sxy += w * dv.x * dv.y;
                                syy += w * dv.y * dv.y;
                                sxz += w * dv.x * dv.z;
                                syz += w * dv.y * dv.z;
                            }
                        }
                    }
                }
                if (neg_alive) {
                    let spx = clamp(px - axis * k, vp_min, vp_max);
                    let sd = textureLoad(depth_tex, spx, 0);
                    if (sd <= 0.0) {
                        neg_alive = false;
                    } else {
                        let sn = textureLoad(world_normal_tex, spx, 0);
                        if (sn.w < 0.5 || (sn.z > 0.65) != center_is_cap) {
                            neg_alive = false;
                        } else {
                            let sp_vs = reconstruct_vs_fast(
                                vec2<f32>(spx) + half_minus_orig,
                                max(sd, 1e-6),
                                near,
                                far,
                                near_far,
                                far_minus_near,
                                xy_scale,
                                xy_base,
                                is_ortho,
                            );
                            let step_z = abs(sp_vs.z - neg_prev_z);
                            if (step_z > step_lim || abs(sp_vs.z - origin_vs.z) > dz_max) {
                                neg_alive = false;
                            } else {
                                neg_prev_z = sp_vs.z;
                                let dv = sp_vs - origin_vs;
                                sxx += w * dv.x * dv.x;
                                sxy += w * dv.x * dv.y;
                                syy += w * dv.y * dv.y;
                                sxz += w * dv.x * dv.z;
                                syz += w * dv.y * dv.z;
                            }
                        }
                    }
                }
            }
        }

        let det = sxx * syy - sxy * sxy;
        if (det > 1e-6) {
            let inv_det = 1.0 / det;
            let a = (syy * sxz - sxy * syz) * inv_det;
            let b = (sxx * syz - sxy * sxz) * inv_det;
            var mn_vs = normalize(vec3<f32>(-a, -b, 1.0));
            if (dot(mn_vs, view_dir_vs) < 0.0) {
                mn_vs = -mn_vs;
            }
            let mn_ws = vec3<f32>(
                dot(mn_vs, gtao.view[0].xyz),
                dot(mn_vs, gtao.view[1].xyz),
                dot(mn_vs, gtao.view[2].xyz),
            );
            let mwl = length(mn_ws);
            if (mwl > 1e-6) {
                macro_world_n = mn_ws / mwl;
            }
        }
    }
    // Short-range Screen-Space Contact Shadow (6-step depth ray march toward the
    // studio Key Softbox direction): grounds the print keel-to-PEI contact seam
    // and deepens tight cabin/deck recesses where 2048px PCSS shadow bias leaks,
    // while using a >2.5-layer bias on filament so curved bow beads never self-shadow.
    const key_dir_ws: vec3<f32> = vec3<f32>(-0.3108378, -0.5550675, 0.7715438);
    var key_dir_vs = (gtao.view * vec4<f32>(key_dir_ws, 0.0)).xyz;
    key_dir_vs = key_dir_vs / max(length(key_dir_vs), 1e-6);
    var contact_vis = 1.0;
    let ndl_key = dot(normal_vs, key_dir_vs);
    if (ndl_key > 0.05) {
        let cs_max_mm = 7.5;
        let cs_bias_mm = 0.58;
        let cs_thick_mm = 5.0;
        let cs_strength = 0.28;
        let cs_steps = 6u;
        let inv_cs = 1.0 / f32(cs_steps);
        let half_minus_orig_cs = vec2<f32>(0.5) - vp_origin;
        let clip_o = gtao.proj * vec4<f32>(biased_origin, 1.0);
        let clip_d = gtao.proj * vec4<f32>(key_dir_vs * cs_max_mm, 0.0);
        var hit_occ = 0.0;
        for (var c = 0u; c < cs_steps; c++) {
            let frac = (f32(c) + 0.35 + noise.y * 0.55) * inv_cs;
            let ray_vs = biased_origin + key_dir_vs * (frac * cs_max_mm);
            if (ray_vs.z >= -near) {
                break;
            }
            let clip_p = clip_o + clip_d * frac;
            if (clip_p.w <= 1e-5) {
                break;
            }
            let ndc_p = clip_p.xy / clip_p.w;
            let px_f = vp_origin + vec2<f32>(ndc_p.x * 0.5 + 0.5, 0.5 - ndc_p.y * 0.5) * gtao.vp_rect.zw;
            let spx = vec2<i32>(floor(px_f));
            if (spx.x < vp_min.x || spx.x > vp_max.x || spx.y < vp_min.y || spx.y > vp_max.y) {
                break;
            }
            if (spx.x == px.x && spx.y == px.y) {
                continue;
            }
            let sd = textureLoad(depth_tex, spx, 0);
            if (sd <= 0.0) {
                continue;
            }
            let sp_vs = reconstruct_vs_fast(
                vec2<f32>(spx) + half_minus_orig_cs,
                sd, near, far, near_far, far_minus_near, xy_scale, xy_base, is_ortho,
            );
            // In right-handed view space (-Z forward), closer occluder has larger sp_vs.z.
            let dz = sp_vs.z - ray_vs.z;
            if (dz > cs_bias_mm && dz < cs_thick_mm) {
                let w_step = (1.0 - frac * 0.65) * smoothstep(cs_bias_mm, cs_bias_mm + 0.45, dz)
                    * (1.0 - smoothstep(cs_thick_mm * 0.65, cs_thick_mm, dz));
                hit_occ = max(hit_occ, w_step);
            }
        }
        contact_vis = 1.0 - hit_occ * cs_strength;
    }

    let combined_ao = clamp(micro_ao * macro_ao * contact_vis, 0.0, 1.0);
    let mn_enc = clamp(macro_world_n * 0.5 + vec3<f32>(0.5), vec3<f32>(0.0), vec3<f32>(1.0));
    textureStore(out_raw_ao, px, vec4<f32>(combined_ao, mn_enc.x, mn_enc.y, mn_enc.z));
}
