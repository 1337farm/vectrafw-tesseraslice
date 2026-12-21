// Single-pass 2D 17-tap depth + macro-normal cross-bilateral denoiser for dual-scale
// GTAO and macroscopic world-space normals.
//
// Replaces the legacy 2-pass separable H+V blur (saving 1 full-screen compute pass
// and 1 full-screen rgba8unorm intermediate texture) and skips sky + build-plate
// pixels (cn_sample.w < 0.5) since PEI plate shading does not sample gtao_tex.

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
        textureStore(out_ao, px, vec4<f32>(1.0, 0.5, 0.5, 0.5));
        return;
    }
    let cn_sample = textureLoad(normal_tex, px, 0);
    if (cn_sample.w < 0.5) {
        textureStore(out_ao, px, vec4<f32>(1.0, 0.5, 0.5, 0.5));
        return;
    }

    let near = blur.near_mm;
    let near_far = near * blur.far_mm;
    let far_minus_near = blur.far_mm - near;
    let center_z = near_far / max(center_rev_z * far_minus_near + near, 1e-6);
    let center_is_cap = cn_sample.z > 0.65;

    var sum_ao = textureLoad(in_ao, px, 0);
    let center_mn_raw = sum_ao.gba * 2.0 - vec3<f32>(1.0);
    let center_mn_len = length(center_mn_raw);
    let center_mn = select(
        vec3<f32>(0.0, 0.0, 1.0),
        center_mn_raw / max(center_mn_len, 1e-6),
        center_mn_len > 0.15,
    );

    let inv_sigma_z = 1.0 / max(center_z * 0.012, 0.75);
    var sum_w = 1.0;

    // 16 symmetric 2D offsets (radius 1..4) covering both axes and diagonals in one pass.
    let offsets = array<vec2<i32>, 16>(
        vec2<i32>( 1,  0), vec2<i32>(-1,  0), vec2<i32>( 0,  1), vec2<i32>( 0, -1),
        vec2<i32>( 1,  1), vec2<i32>(-1,  1), vec2<i32>( 1, -1), vec2<i32>(-1, -1),
        vec2<i32>( 2,  0), vec2<i32>(-2,  0), vec2<i32>( 0,  2), vec2<i32>( 0, -2),
        vec2<i32>( 2,  2), vec2<i32>(-2,  2), vec2<i32>( 2, -2), vec2<i32>(-2, -2),
    );
    let weights = array<f32, 16>(
        0.92, 0.92, 0.92, 0.92,
        0.82, 0.82, 0.82, 0.82,
        0.64, 0.64, 0.64, 0.64,
        0.42, 0.42, 0.42, 0.42,
    );

    for (var i = 0; i < 16; i++) {
        let spx = clamp(px + offsets[i], vp_min, vp_max);
        let s_rev_z = textureLoad(depth_tex, spx, 0);
        if (s_rev_z <= 0.0) {
            continue;
        }
        let sn_sample = textureLoad(normal_tex, spx, 0);
        if (sn_sample.w < 0.5 || (sn_sample.z > 0.65) != center_is_cap) {
            continue;
        }
        let sample_z = near_far / max(s_rev_z * far_minus_near + near, 1e-6);
        let dz = (sample_z - center_z) * inv_sigma_z;
        let w_depth = exp(-dz * dz);
        if (w_depth < 0.004) {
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
        let w_normal = mix(0.06, 1.0, n4 * n4);
        let w = weights[i] * w_depth * w_normal;
        sum_ao += sample_ao_pack * w;
        sum_w += w;
    }

    textureStore(out_ao, px, sum_ao / sum_w);
}
