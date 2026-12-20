// Build Plate Plug-In: Powder-Coated Textured PEI on Silver Spring Steel.
// Single source of truth composed into both Fast Photo (`realistic_v2`) and
// Render Photo (`pathtrace_v2`).
//
// Algorithm: Branchless, loop-free C^2 quintic analytic gradient-value noise
// at two rotated sintered powder-coat scales (0.34 mm fused orange-peel dimples
// + 0.14 mm fine metallic micro-grit) plus 5-10 mm macro coating variance.
// Zero Voronoi cells, zero sqrts, zero grid seams at extreme macro zoom.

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
    let n1 = pei_value_noise(xy_mm / 5.2 + vec2<f32>(3.1, 8.7));
    let n2 = pei_value_noise(rot / 11.0 + vec2<f32>(17.4, 2.9));
    return vec2<f32>(n1 * 0.62 + n2 * 0.38 - 0.5, n2 - 0.5);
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

    // Fine sintered powder-coat orange-peel scale: 0.34 mm primary dimples
    // + 0.14 mm rotated metallic micro-grit (matches real PEI next to 0.2 mm layers).
    let fade1 = smoothstep(2.6, 0.22, px_mm / 0.34);
    if (fade1 < 0.005) {
        *out_rough = clamp(0.24 + chunk.x * 0.04, 0.18, 0.32);
        *out_ao = 1.0;
        *out_ior = 1.78;
        return vec3<f32>(0.0, 0.0, 1.0);
    }

    // Octave 1: 0.34 mm fused powder-coat orange-peel bumps (organic domain warp).
    let p1 = xy_mm / 0.34;
    let warp = vec2<f32>(sin(p1.y * 0.42 + 1.3), cos(p1.x * 0.45 - 0.8)) * 0.22;
    let g1 = pei_noise_grad(p1 + warp);
    // Gently round the domes (`smoothstep` height shaping) so fused bumps look melted-on.
    let h1 = g1.x;
    let slope1 = g1.yz * (0.48 * fade1 * (1.0 + chunk.x * 0.10));

    // Octave 2: 0.14 mm rotated 37-deg fine sintered micro-grit for champagne-gold sparkle.
    let fade2 = smoothstep(2.2, 0.18, px_mm / 0.14);
    var slope2 = vec2<f32>(0.0);
    var h2 = 0.5;
    if (fade2 > 0.01) {
        let rot = vec2<f32>(xy_mm.x * 0.7986 - xy_mm.y * 0.6018, xy_mm.x * 0.6018 + xy_mm.y * 0.7986);
        let g2 = pei_noise_grad(rot / 0.14 + vec2<f32>(19.3, 7.1));
        h2 = g2.x;
        let unrot_g2 = vec2<f32>(g2.y * 0.7986 + g2.z * 0.6018, -g2.y * 0.6018 + g2.z * 0.7986);
        slope2 = unrot_g2 * (0.34 * fade2 * (1.0 + chunk.y * 0.08));
    }

    let slope = -(slope1 + slope2);

    // Subtle sintered micro-cavity AO (0.64..1.0) — natural fused valleys, no cobblestone cracks.
    let h_comb = h1 * 0.68 + h2 * 0.32;
    let cavity = smoothstep(0.14, 0.62, h_comb);
    *out_ao = mix(1.0, 0.62 + 0.38 * cavity, fade1);

    // Warm satin-metallic powder-coat roughness & subtle crest micro-glints.
    let sparkle = smoothstep(0.68, 0.96, h2) * fade2 + smoothstep(0.74, 0.96, h1) * fade1 * 0.5;
    let grain_r = clamp(mix(0.27 - cavity * 0.07, 0.075, min(sparkle, 1.0)) + chunk.x * 0.03, 0.07, 0.34);
    let macro_r = clamp(0.24 + chunk.x * 0.04, 0.18, 0.30);
    *out_rough = mix(macro_r, grain_r, fade1);
    *out_ior = mix(1.78, mix(1.74, 2.08, min(sparkle, 1.0)), fade1);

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
