// Single-pass 2D 17-tap depth + macro-normal cross-bilateral denoiser for dual-scale
// GTAO and macroscopic world-space normals, tiled through on-chip workgroup shared memory.
//
// Each 8x8 workgroup cooperatively loads its 12x12 footprint (radius 2) once into LDS,
// cutting global texture bandwidth by ~7.5x and linearizing depth once per texel instead
// of 17x. Sky and build-plate texels (flag == 0) skip in_ao loads and early-out cleanly.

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

var<workgroup> tile_ao: array<vec4<f32>, 144>;
var<workgroup> tile_z: array<f32, 144>;
// 0 = sky or build plate (skip), 1 = filament wall, 2 = filament top/bottom cap.
var<workgroup> tile_flag: array<u32, 144>;

@compute @workgroup_size(8, 8, 1)
fn cs_bilateral_ao(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(workgroup_id) wid: vec3<u32>,
) {
    let vp_min = blur.vp_bounds.xy;
    let vp_max = blur.vp_bounds.zw;
    let near = blur.near_mm;
    let near_far = near * blur.far_mm;
    let far_minus_near = blur.far_mm - near;

    let tile_origin = vp_min + vec2<i32>(wid.xy) * 8 - vec2<i32>(2, 2);
    let local_idx = lid.y * 8u + lid.x;

    // Cooperative 12x12 tile preload in uniform control flow (2-3 texels/thread).
    for (var idx = local_idx; idx < 144u; idx += 64u) {
        let tx = i32(idx % 12u);
        let ty = i32(idx / 12u);
        let spx = clamp(tile_origin + vec2<i32>(tx, ty), vp_min, vp_max);
        let rev_z = textureLoad(depth_tex, spx, 0);
        if (rev_z > 0.0) {
            let ns = textureLoad(normal_tex, spx, 0);
            if (ns.w >= 0.5) {
                tile_z[idx] = near_far / max(rev_z * far_minus_near + near, 1e-6);
                tile_flag[idx] = select(1u, 2u, ns.z > 0.65);
                tile_ao[idx] = textureLoad(in_ao, spx, 0);
            } else {
                tile_z[idx] = 0.0;
                tile_flag[idx] = 0u;
                tile_ao[idx] = vec4<f32>(1.0, 0.5, 0.5, 0.5);
            }
        } else {
            tile_z[idx] = 0.0;
            tile_flag[idx] = 0u;
            tile_ao[idx] = vec4<f32>(1.0, 0.5, 0.5, 0.5);
        }
    }
    workgroupBarrier();

    let px = vp_min + vec2<i32>(gid.xy);
    if (px.x > vp_max.x || px.y > vp_max.y) {
        return;
    }

    let cx = i32(lid.x) + 2;
    let cy = i32(lid.y) + 2;
    let c_idx = u32(cy * 12 + cx);
    let c_flag = tile_flag[c_idx];
    if (c_flag == 0u) {
        textureStore(out_ao, px, vec4<f32>(1.0, 0.5, 0.5, 0.5));
        return;
    }

    let center_z = tile_z[c_idx];
    var sum_ao = tile_ao[c_idx];
    let center_mn_raw = sum_ao.gba * 2.0 - vec3<f32>(1.0);
    let center_mn_len = length(center_mn_raw);
    let center_mn = select(
        vec3<f32>(0.0, 0.0, 1.0),
        center_mn_raw / max(center_mn_len, 1e-6),
        center_mn_len > 0.15,
    );

    let inv_sigma_z = 1.0 / max(center_z * 0.012, 0.75);
    var sum_w = 1.0;

    // 16 symmetric 2D offsets (radius 1..2) read directly from shared memory.
    const offsets = array<vec2<i32>, 16>(
        vec2<i32>( 1,  0), vec2<i32>(-1,  0), vec2<i32>( 0,  1), vec2<i32>( 0, -1),
        vec2<i32>( 1,  1), vec2<i32>(-1,  1), vec2<i32>( 1, -1), vec2<i32>(-1, -1),
        vec2<i32>( 2,  0), vec2<i32>(-2,  0), vec2<i32>( 0,  2), vec2<i32>( 0, -2),
        vec2<i32>( 2,  2), vec2<i32>(-2,  2), vec2<i32>( 2, -2), vec2<i32>(-2, -2),
    );
    const weights = array<f32, 16>(
        0.92, 0.92, 0.92, 0.92,
        0.82, 0.82, 0.82, 0.82,
        0.64, 0.64, 0.64, 0.64,
        0.42, 0.42, 0.42, 0.42,
    );

    for (var i = 0; i < 16; i++) {
        let s_idx = u32((cy + offsets[i].y) * 12 + (cx + offsets[i].x));
        if (tile_flag[s_idx] != c_flag) {
            continue;
        }
        let dz = (tile_z[s_idx] - center_z) * inv_sigma_z;
        let w_depth = exp(-dz * dz);
        if (w_depth < 0.004) {
            continue;
        }
        let sample_ao_pack = tile_ao[s_idx];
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
