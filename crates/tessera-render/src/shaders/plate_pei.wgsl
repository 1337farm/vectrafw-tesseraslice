// Build Plate Plug-In: Powder-Coated Textured PEI on Silver Spring Steel.
// Single source of truth composed into both Fast Photo (`realistic_v2`) and
// Render Photo (`pathtrace_v2`).
//
// Algorithm: 3-octave isotropic 2D Analytic Simplex Gradient Noise with 2D
// integer PCG hashing (same warm sintered-grain shaping, slopes, AO, and
// champagne-gold dual-layer feel as the original v2 PEI sheet, without the
// square-lattice axes, float-hash repeating streaks, periodic sin/cos warp,
// or value-noise zoom pixelation).

// True 2D integer hash (PCG-style) -> unit gradient vector in [-1, 1]^2.
// Immune to mobile-GPU f32 fract() correlation streaks across 220 mm beds.
fn pei_grad2(p: vec2<f32>) -> vec2<f32> {
    let ip = vec2<i32>(p);
    var x = bitcast<u32>(ip.x) * 1664525u + 1013904223u;
    var y = bitcast<u32>(ip.y) * 22695477u + 1u;
    x ^= y >> 16u;
    y ^= x * 2246822519u;
    x = (x ^ (x >> 13u)) * 3266489917u;
    let h = x ^ (x >> 16u) ^ y;
    let ang = f32(h & 0xFFFFu) * (6.28318530718 / 65536.0);
    return vec2<f32>(cos(ang), sin(ang));
}

// 2D Analytic Simplex Gradient Noise mapped to [0, 1] with exact derivatives:
// returns vec3(val in [0,1], dval/dx, dval/dy).
// Equilateral triangular lattice (C^3 radial kernel) — isotropic, zero grid
// axes, and silky smooth at any zoom level with zero pixelation.
fn pei_simplex01(p: vec2<f32>) -> vec3<f32> {
    const K1: f32 = 0.366025404; // (sqrt(3) - 1) / 2
    const K2: f32 = 0.211324865; // (3 - sqrt(3)) / 6

    let i = floor(p + (p.x + p.y) * K1);
    let a = p - i + (i.x + i.y) * K2;
    let o = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), a.x > a.y);
    let b = a - o + K2;
    let c = a - 1.0 + 2.0 * K2;

    let g0 = pei_grad2(i);
    let g1 = pei_grad2(i + o);
    let g2 = pei_grad2(i + vec2<f32>(1.0, 1.0));

    let t0 = max(0.5 - dot(a, a), 0.0);
    let t1 = max(0.5 - dot(b, b), 0.0);
    let t2 = max(0.5 - dot(c, c), 0.0);

    let t0_2 = t0 * t0;
    let t1_2 = t1 * t1;
    let t2_2 = t2 * t2;
    let t0_3 = t0_2 * t0;
    let t1_3 = t1_2 * t1;
    let t2_3 = t2_2 * t2;
    let t0_4 = t0_2 * t0_2;
    let t1_4 = t1_2 * t1_2;
    let t2_4 = t2_2 * t2_2;

    let d0 = dot(g0, a);
    let d1 = dot(g1, b);
    let d2 = dot(g2, c);

    // 70.0 normalizes 2D simplex to ~[-1, 1]; scale by 0.5 -> [0, 1].
    let val = clamp(0.5 + 35.0 * (t0_4 * d0 + t1_4 * d1 + t2_4 * d2), 0.0, 1.0);
    let grad = 35.0 * (
        (t0_4 * g0 - 8.0 * t0_3 * d0 * a) +
        (t1_4 * g1 - 8.0 * t1_3 * d1 * b) +
        (t2_4 * g2 - 8.0 * t2_3 * d2 * c)
    );
    return vec3<f32>(val, grad.x, grad.y);
}

// Broad isotropic powder-coat sheen variance (zero periodic sin/cos or float hash).
fn pei_chunk_variance(xy_mm: vec2<f32>) -> vec2<f32> {
    let rot = vec2<f32>(xy_mm.x * 0.8192 - xy_mm.y * 0.5736, xy_mm.x * 0.5736 + xy_mm.y * 0.8192);
    let n1 = pei_simplex01(xy_mm / 7.5 + vec2<f32>(3.1, 8.7)).x;
    let n2 = pei_simplex01(rot / 16.0 + vec2<f32>(17.4, 2.9)).x;
    return vec2<f32>(n1 * 0.62 + n2 * 0.38 - 0.5, n2 - 0.5);
}

// Smoothly shapes a raw [0,1] simplex height into a fused sintered grain dome
// (slightly broader crests, gently pinched valleys without hard cracks) and
// scales the analytic gradient by the exact chain-rule derivative.
fn pei_shape_grain(ng: vec3<f32>, pinch: f32) -> vec3<f32> {
    let t = ng.x * 2.0 - 1.0;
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

    // Gentle wide fade weights (no popping, no transition line, and Octave 1 stays
    // anchored at >= 0.55 so full-bed overview always retains tactile 3D grain).
    let fade1 = mix(0.55, 1.0, smoothstep(2.6, 0.30, px_mm / 0.64));
    let fade2 = mix(0.25, 1.0, smoothstep(2.2, 0.22, px_mm / 0.30));
    let fade3 = smoothstep(1.8, 0.18, px_mm / 0.14);

    // Unified Toksvig roughness widening for unresolved fine grit.
    let sub_var = (1.0 - fade1) * 0.040 + (1.0 - fade2) * 0.032 + (1.0 - fade3) * 0.014;
    let macro_r = clamp(0.34 + chunk.x * 0.035, 0.28, 0.40);

    // Octave 1: 0.64 mm fused sintered powder-coat clusters (rotated 23.5 deg, no periodic warp).
    let r1 = vec2<f32>(xy_mm.x * 0.9171 - xy_mm.y * 0.3987, xy_mm.x * 0.3987 + xy_mm.y * 0.9171);
    let g1 = pei_shape_grain(pei_simplex01(r1 / 0.64 + vec2<f32>(11.3, 27.9)), 0.46);
    let h1 = g1.x;
    let ug1 = vec2<f32>(g1.y * 0.9171 + g1.z * 0.3987, -g1.y * 0.3987 + g1.z * 0.9171);
    let slope1 = ug1 * (0.86 * fade1 * (1.0 + chunk.x * 0.08));

    // Octave 2: 0.30 mm sintered granular facets (golden-angle offset from Octave 1).
    let r2 = vec2<f32>(xy_mm.x * -0.9455 - xy_mm.y * 0.3256, xy_mm.x * 0.3256 - xy_mm.y * 0.9455);
    let g2 = pei_shape_grain(pei_simplex01(r2 / 0.30 + vec2<f32>(43.7, 17.1)), 0.56);
    let h2 = g2.x;
    let ug2 = vec2<f32>(g2.y * -0.9455 + g2.z * 0.3256, -g2.y * 0.3256 - g2.z * 0.9455);
    let slope2 = ug2 * (0.68 * fade2 * (1.0 + chunk.y * 0.07));

    // Octave 3: 0.14 mm fine crystalline powder grit (close-up).
    var slope3 = vec2<f32>(0.0);
    var h3 = 0.5;
    if (fade3 > 0.01) {
        let r3 = vec2<f32>(xy_mm.x * 0.4848 - xy_mm.y * -0.8746, xy_mm.x * -0.8746 + xy_mm.y * 0.4848);
        let g3 = pei_shape_grain(pei_simplex01(r3 / 0.14 + vec2<f32>(81.7, 53.9)), 0.48);
        h3 = g3.x;
        let ug3 = vec2<f32>(g3.y * 0.4848 + g3.z * -0.8746, -g3.y * -0.8746 + g3.z * 0.4848);
        slope3 = ug3 * (0.42 * fade3);
    }

    let slope = -(slope1 + slope2 + slope3);

    // Sintered micro-cavity AO: warm fused grain shading (0.54..1.0), never harsh black cracks.
    let h_comb = h1 * 0.50 + h2 * 0.34 + h3 * 0.16;
    let cavity = smoothstep(0.12, 0.72, h_comb);
    *out_ao = mix(0.90, 0.54 + 0.46 * cavity, fade1);

    // Warm satin-metallic powder-coat roughness band (0.24..0.38 micro, Toksvig-widened).
    let crest = smoothstep(0.45, 0.92, h_comb);
    let micro_r = mix(0.38, 0.24, crest) + chunk.x * 0.025;
    let base_r = mix(macro_r, micro_r, fade1);
    *out_rough = clamp(sqrt(base_r * base_r + sub_var), 0.24, 0.48);

    // Softer dielectric Fresnel (1.48..1.60) keeps warm champagne-gold dominant.
    *out_ior = mix(1.54, mix(1.48, 1.60, crest), fade1);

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
