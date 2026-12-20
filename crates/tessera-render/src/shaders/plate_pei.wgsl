// Build Plate Plug-In: Powder-Coated Textured PEI on Silver Spring Steel.
// Single source of truth composed into both Fast Photo (`realistic_v2`) and
// Render Photo (`pathtrace_v2`).
//
// Algorithm: Branchless, loop-free 3-octave C^2 quintic analytic gradient noise
// modeling fused sintered PEI powder grains on steel:
//   - Octave 1 (0.26 mm): organically warped fused orange-peel clusters
//   - Octave 2 (0.12 mm, rotated 37 deg): dense granular micro-facets
//   - Octave 3 (0.055 mm, rotated 71 deg): macro-only crystalline sparkle
// Includes unified analytical Toksvig normal-variance roughness widening so
// both Fast Photo and Render Photo stay silky champagne-gold at hero distance
// with zero white firefly dots, and razor-sharp micro-grit at macro zoom.

fn pei_hash1(p: vec2<f32>) -> f32 {
    let p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    let q = p3 + dot(p3, p3.yzx + vec3<f32>(33.33));
    return fract((q.x + q.y) * q.z);
}

// Returns vec3(value in [0,1], dval/dx, dval/dy) with C^2 quintic interpolation.
fn pei_noise_grad(p: vec2<f32>) -> vec3<f32> {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let du = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    let a = pei_hash1(i);
    let b = pei_hash1(i + vec2<f32>(1.0, 0.0));
    let c = pei_hash1(i + vec2<f32>(0.0, 1.0));
    let d = pei_hash1(i + vec2<f32>(1.0, 1.0));
    let k1 = b - a;
    let k2 = c - a;
    let k3 = a - b - c + d;
    let val = a + k1 * u.x + k2 * u.y + k3 * u.x * u.y;
    let grad = du * vec2<f32>(k1 + k3 * u.y, k2 + k3 * u.x);
    return vec3<f32>(val, grad.x, grad.y);
}

fn pei_value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = pei_hash1(i);
    let b = pei_hash1(i + vec2<f32>(1.0, 0.0));
    let c = pei_hash1(i + vec2<f32>(0.0, 1.0));
    let d = pei_hash1(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn pei_chunk_variance(xy_mm: vec2<f32>) -> vec2<f32> {
    let rot = vec2<f32>(xy_mm.x * 0.8192 - xy_mm.y * 0.5736, xy_mm.x * 0.5736 + xy_mm.y * 0.8192);
    let n1 = pei_value_noise(xy_mm / 5.4 + vec2<f32>(3.1, 8.7));
    let n2 = pei_value_noise(rot / 11.5 + vec2<f32>(17.4, 2.9));
    return vec2<f32>(n1 * 0.62 + n2 * 0.38 - 0.5, n2 - 0.5);
}

// Smoothly shapes a raw [0,1] noise height into a fused sintered grain dome
// (slightly broader crests, gently pinched valleys without hard Voronoi cracks)
// and scales the analytic gradient by the exact chain-rule derivative.
fn pei_shape_grain(ng: vec3<f32>, pinch: f32) -> vec3<f32> {
    let t = ng.x * 2.0 - 1.0;
    // h = 0.5 + 0.5 * (t - pinch * t * (1 - t^2)) -> steeper micro-valleys & domed crowns
    let s = 1.0 - t * t;
    let h = clamp(0.5 + 0.5 * (t + pinch * t * s * 0.65), 0.0, 1.0);
    let dh_dv = 1.0 + pinch * (1.0 - 3.0 * t * t) * 0.65;
    return vec3<f32>(h, ng.y * dh_dv, ng.z * dh_dv);
}

fn pei_plate_surface(
    xy_mm: vec2<f32>,
    px_mm: f32,
    out_rough: ptr<function, f32>,
    out_ao: ptr<function, f32>,
    out_ior: ptr<function, f32>,
    out_chunk: ptr<function, vec2<f32>>,
) -> vec3<f32> {
    let chunk = pei_chunk_variance(xy_mm);
    *out_chunk = chunk;

    // Multi-scale sintered powder-coat fade weights anchored to pixel footprint.
    let fade1 = smoothstep(2.1, 0.24, px_mm / 0.26);
    let fade2 = smoothstep(1.9, 0.20, px_mm / 0.12);
    let fade3 = smoothstep(1.6, 0.18, px_mm / 0.055);

    // Sub-pixel normal variance (Toksvig / LEADR) for any octave filtered below Nyquist.
    // Prevents isolated white specular fireflies at hero distance while preserving
    // shimmering champagne-gold satin across the entire plate.
    let sub_var = (1.0 - fade1) * 0.055 + (1.0 - fade2) * 0.042 + (1.0 - fade3) * 0.018;
    let macro_r = clamp(0.30 + chunk.x * 0.035, 0.24, 0.36);

    if (fade1 < 0.005) {
        *out_rough = clamp(sqrt(macro_r * macro_r + sub_var), 0.26, 0.44);
        *out_ao = 0.90;
        *out_ior = 1.78;
        return vec3<f32>(0.0, 0.0, 1.0);
    }

    // Octave 1: 0.26 mm fused sintered powder-coat clusters with gentle organic warp.
    let p1 = xy_mm / 0.26;
    let warp = vec2<f32>(sin(p1.y * 0.38 + 1.3), cos(p1.x * 0.41 - 0.8)) * 0.20;
    let g1 = pei_shape_grain(pei_noise_grad(p1 + warp), 0.38);
    let h1 = g1.x;
    let slope1 = g1.yz * (0.62 * fade1 * (1.0 + chunk.x * 0.08));

    // Octave 2: 0.12 mm rotated 37 deg dense granular micro-facets.
    var slope2 = vec2<f32>(0.0);
    var h2 = 0.5;
    if (fade2 > 0.01) {
        let r2 = vec2<f32>(xy_mm.x * 0.7986 - xy_mm.y * 0.6018, xy_mm.x * 0.6018 + xy_mm.y * 0.7986);
        let g2 = pei_shape_grain(pei_noise_grad(r2 / 0.12 + vec2<f32>(19.3, 7.1)), 0.52);
        h2 = g2.x;
        let ug2 = vec2<f32>(g2.y * 0.7986 + g2.z * 0.6018, -g2.y * 0.6018 + g2.z * 0.7986);
        slope2 = ug2 * (0.58 * fade2 * (1.0 + chunk.y * 0.07));
    }

    // Octave 3: 0.055 mm rotated 71 deg macro-only crystalline powder grit.
    var slope3 = vec2<f32>(0.0);
    var h3 = 0.5;
    if (fade3 > 0.01) {
        let r3 = vec2<f32>(xy_mm.x * 0.3256 - xy_mm.y * 0.9455, xy_mm.x * 0.9455 + xy_mm.y * 0.3256);
        let g3 = pei_shape_grain(pei_noise_grad(r3 / 0.055 + vec2<f32>(41.7, 13.9)), 0.45);
        h3 = g3.x;
        let ug3 = vec2<f32>(g3.y * 0.3256 + g3.z * 0.9455, -g3.y * 0.9455 + g3.z * 0.3256);
        slope3 = ug3 * (0.38 * fade3);
    }

    let slope = -(slope1 + slope2 + slope3);

    // Sintered micro-cavity AO: rich fused grain shading (0.54..1.0) without black cracks.
    let h_comb = h1 * 0.50 + h2 * 0.34 + h3 * 0.16;
    let cavity = smoothstep(0.12, 0.72, h_comb);
    *out_ao = mix(0.90, 0.54 + 0.46 * cavity, fade1);

    // Uniform satin-metallic powder-coat roughness band (0.18..0.34 micro, Toksvig-widened).
    // No sparse ultra-glossy needle spikes -> dense warm champagne-gold shimmer across the whole sheet.
    let crest = smoothstep(0.45, 0.92, h_comb);
    let micro_r = mix(0.32, 0.18, crest) + chunk.x * 0.025;
    let base_r = mix(macro_r, micro_r, fade1);
    *out_rough = clamp(sqrt(base_r * base_r + sub_var), 0.18, 0.44);

    // Subtle dielectric-metallic Fresnel lift on grain crowns (1.72..1.90, no harsh 2.08 spikes).
    *out_ior = mix(1.78, mix(1.72, 1.90, crest), fade1);

    return normalize(vec3<f32>(slope.x, slope.y, 1.0));
}

// Recessed Tron-like cyan LED perimeter edge glow.
fn eval_pei_edge_glow(xy_mm: vec2<f32>, edge_fw: f32, rough: f32) -> vec3<f32> {
    let edge_d = min(min(xy_mm.x, 220.0 - xy_mm.x), min(xy_mm.y, 220.0 - xy_mm.y));
    let fw = max(edge_fw, 0.14);
    let core = smoothstep(1.18 + fw, 1.18 - fw, edge_d) * smoothstep(0.04, 0.30 + fw * 0.5, edge_d);
    let d_in = max(edge_d - 0.85, 0.0);
    let tight = exp(-d_in * 1.45);
    let wide = exp(-d_in * 0.28) * (0.65 + 0.30 * (1.0 - rough));
    let rim = exp(-max(edge_d, 0.0) * 2.1);
    let cyan_core = vec3<f32>(0.36, 0.96, 1.00);
    let cyan_halo = vec3<f32>(0.02, 0.42, 0.68);
    return cyan_core * (core * 1.40 + rim * 0.18) + cyan_halo * (tight * 0.34 + wide * 0.055);
}
