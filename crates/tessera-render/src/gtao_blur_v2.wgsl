// Separable 7-tap depth + normal cross-bilateral denoiser for dual-scale GTAO.
//
// Dispatched horizontally `(1, 0)` then vertically `(0, 1)` over core-WebGPU
// rgba8unorm textures. Uses exact finite Reversed-Z linear depth
// `z = (near * far) / (rev_z * (far - near) + near)` and tight depth/normal
// edge-stopping so 0.2 mm sliced layer crests stay crisp.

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

fn linear_depth_mm(rev_z: f32) -> f32 {
    let near = blur.near_mm;
    let far = blur.far_mm;
    return (near * far) / max(rev_z * (far - near) + near, 1e-6);
}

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
        textureStore(out_ao, px, vec4<f32>(1.0, 1.0, 0.0, 1.0));
        return;
    }

    let near = blur.near_mm;
    let near_far = near * blur.far_mm;
    let far_minus_near = blur.far_mm - near;
    let center_z = near_far / max(center_rev_z * far_minus_near + near, 1e-6);
    let cn_sample = textureLoad(normal_tex, px, 0);
    let center_is_plate = cn_sample.w < 0.5;
    let center_relief = clamp(cn_sample.w - 1.0, 0.0, 1.0);
    let center_n = select(
        vec3<f32>(0.0, 0.0, 1.0),
        cn_sample.xyz / max(length(cn_sample.xyz), 1e-6),
        length(cn_sample.xyz) > 1e-6,
    );
    let inv_sigma_z = 1.0 / max(center_z * 0.008, 0.12);

    var sum_ao = textureLoad(in_ao, px, 0).rg;
    var sum_w = 1.0;
    let weights = array<f32, 3>(0.85, 0.55, 0.25);

    for (var r = 1; r <= 3; r++) {
        let w_spatial = weights[r - 1];
        for (var s = -1; s <= 1; s += 2) {
            let spx = clamp(px + blur.direction * (r * s), vp_min, vp_max);
            let s_rev_z = textureLoad(depth_tex, spx, 0);
            if (s_rev_z <= 0.0) {
                continue;
            }
            let sample_z = near_far / max(s_rev_z * far_minus_near + near, 1e-6);
            let dz = (sample_z - center_z) * inv_sigma_z;
            let w_depth = exp(-dz * dz);
            if (w_depth < 0.004) {
                continue;
            }
            let sn_sample = textureLoad(normal_tex, spx, 0);
            if ((sn_sample.w < 0.5) != center_is_plate) {
                continue;
            }
            let sn2 = dot(sn_sample.xyz, sn_sample.xyz);
            let sample_n = select(
                vec3<f32>(0.0, 0.0, 1.0),
                sn_sample.xyz * inverseSqrt(max(sn2, 1e-12)),
                sn2 > 1e-12,
            );
            let nd = max(dot(center_n, sample_n), 0.0);
            let n2 = nd * nd;
            let n4 = n2 * n2;
            let n8 = n4 * n4;
            let w_norm_sharp = n8 * n8;
            let w_norm_soft = mix(0.35, 1.0, n8);
            let w_normal = select(mix(w_norm_soft, w_norm_sharp, center_relief), w_norm_sharp, center_is_plate);
            let w = w_spatial * w_depth * w_normal;
            sum_ao += textureLoad(in_ao, spx, 0).rg * w;
            sum_w += w;
        }
    }

    textureStore(out_ao, px, vec4<f32>(sum_ao / sum_w, 0.0, 1.0));
}
