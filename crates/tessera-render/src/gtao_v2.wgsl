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

// Reconstruct right-handed view-space position in mm (-Z forward) from panel-local UV.
fn reconstruct_view_pos_mm(uv: vec2<f32>, rev_z: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, (1.0 - uv.y) * 2.0 - 1.0, rev_z, 1.0);
    let vh = gtao.inv_proj * ndc;
    let inv_w = 1.0 / select(vh.w, 1e-7, abs(vh.w) < 1e-7);
    return vh.xyz * inv_w;
}

// Analytic cosine-weighted GTAO inner integral (Jimenez et al. 2016).
fn integrate_arc(h1: f32, h2: f32, n: f32) -> f32 {
    let cos_n = cos(n);
    let sin_n = sin(n);
    let t1 = -cos(2.0 * h1 - n) + cos_n + 2.0 * h1 * sin_n;
    let t2 = -cos(2.0 * h2 - n) + cos_n + 2.0 * h2 * sin_n;
    return 0.25 * (t1 + t2);
}

fn trace_horizon_scale(
    origin_vs: vec3<f32>,
    view_dir_vs: vec3<f32>,
    normal_vs: vec3<f32>,
    px_center_f: vec2<f32>,
    vp_min: vec2<i32>,
    vp_max: vec2<i32>,
    slice_dir_2d: vec2<f32>,
    world_radius_mm: f32,
    radial_jitter: f32,
    steps_per_side: u32,
) -> f32 {
    let dist_z = max(-origin_vs.z, gtao.depth_params.x);
    let proj_scale_y = abs(gtao.proj[1][1]) * 0.5;
    let screen_radius_px = clamp(
        (world_radius_mm * proj_scale_y * gtao.vp_rect.w) / dist_z,
        1.5,
        160.0,
    );
    if (screen_radius_px < 1.6) {
        return 1.0;
    }

    let slice_dir_vs = vec3<f32>(slice_dir_2d.x, -slice_dir_2d.y, 0.0);
    let ortho_dir_vs = slice_dir_vs - dot(slice_dir_vs, view_dir_vs) * view_dir_vs;
    let axis_raw = cross(ortho_dir_vs, view_dir_vs);
    let axis_len = length(axis_raw);
    if (axis_len < 1e-6) {
        return 1.0;
    }
    let axis_vec = axis_raw / axis_len;
    let proj_normal = normal_vs - axis_vec * dot(normal_vs, axis_vec);
    let proj_normal_len = max(length(proj_normal), 1e-5);
    let sign_n = select(-1.0, 1.0, dot(ortho_dir_vs, proj_normal) >= 0.0);
    let cos_norm = clamp(dot(proj_normal, view_dir_vs) / proj_normal_len, -1.0, 1.0);
    let n = sign_n * acos(cos_norm);

    let falloff_start = gtao.depth_params.z;
    let falloff_inv = 1.0 / max(world_radius_mm * (1.15 - falloff_start), 1e-4);
    let max_len = world_radius_mm * 1.25;
    let vp_origin = gtao.vp_rect.xy;
    let inv_vp = gtao.radii.xy;

    var h_pos = -1.0;
    var h_neg = -1.0;
    for (var step = 0u; step < steps_per_side; step++) {
        let t = (f32(step) + radial_jitter) / f32(steps_per_side);
        let step_px = max(t * t * screen_radius_px, 1.0 + f32(step));
        let px_off = slice_dir_2d * step_px;

        let px1 = clamp(vec2<i32>(floor(px_center_f + px_off)), vp_min, vp_max);
        let d1 = textureLoad(depth_tex, px1, 0);
        if (d1 > 0.0) {
            let uv1 = (vec2<f32>(px1) + vec2<f32>(0.5) - vp_origin) * inv_vp;
            let delta1 = reconstruct_view_pos_mm(uv1, d1) - origin_vs;
            let len1 = length(delta1);
            if (len1 > 1e-4 && len1 < max_len) {
                let fall1 = clamp((world_radius_mm * 1.15 - len1) * falloff_inv, 0.0, 1.0);
                let cos_h1 = dot(delta1 / len1, view_dir_vs);
                h_pos = max(h_pos, mix(-1.0, cos_h1, fall1));
            }
        }

        let px2 = clamp(vec2<i32>(floor(px_center_f - px_off)), vp_min, vp_max);
        let d2 = textureLoad(depth_tex, px2, 0);
        if (d2 > 0.0) {
            let uv2 = (vec2<f32>(px2) + vec2<f32>(0.5) - vp_origin) * inv_vp;
            let delta2 = reconstruct_view_pos_mm(uv2, d2) - origin_vs;
            let len2 = length(delta2);
            if (len2 > 1e-4 && len2 < max_len) {
                let fall2 = clamp((world_radius_mm * 1.15 - len2) * falloff_inv, 0.0, 1.0);
                let cos_h2 = dot(delta2 / len2, view_dir_vs);
                h_neg = max(h_neg, mix(-1.0, cos_h2, fall2));
            }
        }
    }

    let h1 = n + clamp(acos(clamp(h_pos, -1.0, 1.0)) - n, -HALF_PI, HALF_PI);
    let h2 = n + clamp(-acos(clamp(h_neg, -1.0, 1.0)) - n, -HALF_PI, HALF_PI);
    return max(proj_normal_len * integrate_arc(h1, h2, n), 0.0);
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
        textureStore(out_raw_ao, px, vec4<f32>(1.0, 1.0, 0.0, 1.0));
        return;
    }

    let px_center_f = vec2<f32>(px) + vec2<f32>(0.5);
    let uv = (px_center_f - gtao.vp_rect.xy) * gtao.radii.xy;
    let origin_vs = reconstruct_view_pos_mm(uv, rev_z);
    let view_len = length(origin_vs);
    if (view_len < 1e-5) {
        textureStore(out_raw_ao, px, vec4<f32>(1.0, 1.0, 0.0, 1.0));
        return;
    }
    let view_dir_vs = -origin_vs / view_len;

    let n_sample = textureLoad(world_normal_tex, px, 0);
    let mat_w = n_sample.w;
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
            let pu = reconstruct_view_pos_mm((vec2<f32>(px_u) + vec2<f32>(0.5) - gtao.vp_rect.xy) * gtao.radii.xy, du);
            let pd = reconstruct_view_pos_mm((vec2<f32>(px_d) + vec2<f32>(0.5) - gtao.vp_rect.xy) * gtao.radii.xy, dd);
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
                let pl = reconstruct_view_pos_mm((vec2<f32>(px_l) + vec2<f32>(0.5) - gtao.vp_rect.xy) * gtao.radii.xy, dl);
                let pr = reconstruct_view_pos_mm((vec2<f32>(px_r) + vec2<f32>(0.5) - gtao.vp_rect.xy) * gtao.radii.xy, dr);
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

    let noise = ign_noise(vec2<u32>(px - vp_min), gtao.flags.x);
    let slice_count = 3u;
    var vis_micro = 0.0;
    var vis_macro = 0.0;
    for (var s = 0u; s < slice_count; s++) {
        let phi = (PI / f32(slice_count)) * (f32(s) + noise.x);
        let slice_dir = vec2<f32>(cos(phi), sin(phi));
        vis_micro += trace_horizon_scale(
            biased_origin, view_dir_vs, normal_vs, px_center_f, vp_min, vp_max,
            slice_dir, gtao.radii.z, noise.y, 4u,
        );
        vis_macro += trace_horizon_scale(
            biased_origin, view_dir_vs, normal_vs, px_center_f, vp_min, vp_max,
            slice_dir, gtao.radii.w, noise.y, 5u,
        );
    }
    let inv_slices = 1.0 / f32(slice_count);
    let micro_ao = clamp(vis_micro * inv_slices, 0.0, 1.0);
    let macro_ao = clamp(vis_macro * inv_slices, 0.0, 1.0);
    textureStore(out_raw_ao, px, vec4<f32>(micro_ao, macro_ao, 0.0, 1.0));
}
