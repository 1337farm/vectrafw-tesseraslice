// Separable 11-tap cross-bilateral denoiser for dual-scale GTAO and
// macroscopic world-space normals.
//
// Uses analytic horizontal normal_tex.xy agreement + zero-floor macro-normal
// stopping so sharp geometric edges (like the hawsehole/port-hole rim) stay
// razor-firm while curved/grazing walls smooth completely ripple-free.

struct BlurUniforms {
    // Inclusive [min_x, min_y, max_x, max_y] bounds of the active panel viewport.
    vp_bounds: vec4<i32>,
    direction: vec2<i32>,
    near_mm: f32,
    far_mm: f32,
};

@group(0) @binding(0) var<uniform> blur: BlurUniforms;
@group(0) @binding(1) var in_ao: texture_2d<f32>;
@group(0) @binding(2) var depth_tex: texture_depth_2d;
@group(0) @binding(3) var normal_tex: texture_2d<f32>;
@group(0) @binding(4) var out_ao: texture_storage_2d<rgba8unorm, write>;

@compute @workgroup_size(8, 8, 1)
fn cs_bilateral_ao(@builtin(global_invocation_id) gid: vec3<u32>) {
    let vp_min = blur.vp_bounds.xy;
    let vp_max = blur.vp_bounds.zw;
    let px = vp_min + vec2<i32>(gid.xy);
    if (px.x > vp_max.x || px.y > vp_max.y) {
        return;
    }

    let center_rev_z = textureLoad(depth_tex, px, 0);
    if (center_rev_z <= 0.0) {
        textureStore(out_ao, px, vec4<f32>(1.0, 0.5, 0.5, 1.0));
        return;
    }

    let near = blur.near_mm;
    let near_far = near * blur.far_mm;
    let far_minus_near = blur.far_mm - near;
    let center_z = near_far / max(center_rev_z * far_minus_near + near, 1e-6);
    let cn_sample = textureLoad(normal_tex, px, 0);
    let center_is_plate = cn_sample.w < 0.5;
    let c_xy_len = length(cn_sample.xy);
    let c_has_xy = !center_is_plate && c_xy_len > 0.18;
    let c_xy = select(vec2<f32>(1.0, 0.0), cn_sample.xy / max(c_xy_len, 1e-6), c_has_xy);

    var sum_ao = textureLoad(in_ao, px, 0);
    let center_ao_pack = sum_ao;
    let center_mn_raw = center_ao_pack.gba * 2.0 - vec3<f32>(1.0);
    let center_mn_len = length(center_mn_raw);
    let center_mn = select(
        vec3<f32>(0.0, 0.0, 1.0),
        center_mn_raw / max(center_mn_len, 1e-6),
        center_mn_len > 0.15,
    );

    // Grazing-safe depth sigma (never clips smooth 75-deg bow walls, while still
    // rejecting true depth discontinuities across holes & silhouettes).
    let inv_sigma_z = 1.0 / max(center_z * 0.024, 1.6);

    var sum_w = 1.0;
    let weights = array<f32, 5>(0.92, 0.74, 0.52, 0.31, 0.15);

    var alive_p = true;
    var alive_m = true;
    for (var r = 1; r <= 5; r++) {
        let w_spatial = weights[r - 1];
        for (var s = -1; s <= 1; s += 2) {
            if ((s > 0 && !alive_p) || (s < 0 && !alive_m)) {
                continue;
            }
            let spx = clamp(px + blur.direction * (r * s), vp_min, vp_max);
            let s_rev_z = textureLoad(depth_tex, spx, 0);
            if (s_rev_z <= 0.0) {
                if (s > 0) { alive_p = false; } else { alive_m = false; }
                continue;
            }
            let sn_sample = textureLoad(normal_tex, spx, 0);
            if ((sn_sample.w < 0.5) != center_is_plate) {
                if (s > 0) { alive_p = false; } else { alive_m = false; }
                continue;
            }
            let sample_z = near_far / max(s_rev_z * far_minus_near + near, 1e-6);
            let dz = (sample_z - center_z) * inv_sigma_z;
            let w_depth = exp(-dz * dz);
            if (w_depth < 0.01) {
                if (s > 0) { alive_p = false; } else { alive_m = false; }
                continue;
            }
            // Analytic horizontal-normal edge stop: crisp 1-px stop at port-hole rims
            // and wall-to-cap creases while letting grazing curved walls smooth freely.
            var w_xy = 1.0;
            if (c_has_xy) {
                let s_xy_len = length(sn_sample.xy);
                if (s_xy_len > 0.18) {
                    let dot_xy = dot(c_xy, sn_sample.xy / s_xy_len);
                    w_xy = smoothstep(0.45, 0.80, dot_xy);
                    if (w_xy < 0.02) {
                        if (s > 0) { alive_p = false; } else { alive_m = false; }
                        continue;
                    }
                } else {
                    if (sn_sample.z > 0.88 && abs(sample_z - center_z) > 0.35) {
                        if (s > 0) { alive_p = false; } else { alive_m = false; }
                    }
                    continue;
                }
            } else if (!center_is_plate && sn_sample.z < 0.55) {
                if (s > 0) { alive_p = false; } else { alive_m = false; }
                continue;
            }

            let sample_ao_pack = textureLoad(in_ao, spx, 0);
            let sample_mn_raw = sample_ao_pack.gba * 2.0 - vec3<f32>(1.0);
            let sm2 = dot(sample_mn_raw, sample_mn_raw);
            let sample_mn = select(
                center_mn,
                sample_mn_raw * inverseSqrt(max(sm2, 1e-12)),
                sm2 > 0.0225,
            );
            let nd = max(dot(center_mn, sample_mn), 0.0);
            let n2 = nd * nd;
            let n4 = n2 * n2;
            let w_normal = select(n4 * n4, n4 * n4 * n4 * n4, center_is_plate);
            let w = w_spatial * w_depth * w_xy * w_normal;
            sum_ao += sample_ao_pack * w;
            sum_w += w;
        }
    }

    textureStore(out_ao, px, sum_ao / sum_w);
}
