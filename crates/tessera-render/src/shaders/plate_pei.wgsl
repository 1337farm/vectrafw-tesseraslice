// Build Plate Plug-In: Powder-Coated Textured PEI on Silver Spring Steel.
// Single source of truth composed into both Fast Photo (`realistic_v2`) and
// Render Photo (`pathtrace_v2`).
//
// Algorithm: Coarse Quasicrystalline-Pair 2D Analytic Simplex Gradient Noise
// with 2D integer PCG hashing and strict Nyquist fade on fine octaves:
//   - Coarse Base (1.32 mm @ 17 deg + 1.04 mm @ 49 deg, irrational ratio):
//     Cancels the 60-degree equilateral Simplex lattice axes so rotating the
//     plate when zoomed out produces ZERO directional strips or Moire bands,
//     while staying bold, coarse, and 3D even at full-bed mobile zoom.
//   - Medium Grain (0.54 mm @ 113 deg) & Close-Up Grit (0.25 mm @ 161 deg):
//     Strictly Nyquist-gated all the way to 0.0 (no sub-Nyquist floor) so
//     higher octaves never alias into rotating strips when zoomed out, with
//     unresolved energy folded smoothly into Toksvig roughness.

// True 2D integer hash (PCG-style) -> unit gradient vector in [-1, 1]^2.
// Pure-ALU inverseSqrt (zero runtime cos/sin, zero dynamic const-array stack spill).
fn pei_grad2(p: vec2<f32>) -> vec2<f32> {
    let ip = vec2<i32>(p);
    var x = bitcast<u32>(ip.x) * 1664525u + 1013904223u;
    var y = bitcast<u32>(ip.y) * 22695477u + 1u;
    x ^= y >> 16u;
    y ^= x * 2246822519u;
    x = (x ^ (x >> 13u)) * 3266489917u;
    let h = x ^ (x >> 16u) ^ y;
    let gx = f32(i32(h & 0xFFu) - 128) + 0.5;
    let gy = f32(i32((h >> 8u) & 0xFFu) - 128) + 0.5;
    return vec2<f32>(gx, gy) * inverseSqrt(gx * gx + gy * gy);
}

// Value-only 2D Simplex Gradient Noise mapped to [0, 1] (skips t^3 & gradient math).
fn pei_simplex01_val(p: vec2<f32>) -> f32 {
    const K1: f32 = 0.366025404; // (sqrt(3) - 1) / 2
    const K2: f32 = 0.211324865; // (3 - sqrt(3)) / 6

    let i = floor(p + (p.x + p.y) * K1);
    let a = p - i + (i.x + i.y) * K2;
    let o = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), a.x > a.y);
    let b = a - o + K2;
    let c = a - 1.0 + 2.0 * K2;

    let t0 = max(0.5 - dot(a, a), 0.0);
    let t1 = max(0.5 - dot(b, b), 0.0);
    let t2 = max(0.5 - dot(c, c), 0.0);

    let t0_2 = t0 * t0;
    let t1_2 = t1 * t1;
    let t2_2 = t2 * t2;
    let t0_4 = t0_2 * t0_2;
    let t1_4 = t1_2 * t1_2;
    let t2_4 = t2_2 * t2_2;

    let d0 = dot(pei_grad2(i), a);
    let d1 = dot(pei_grad2(i + o), b);
    let d2 = dot(pei_grad2(i + vec2<f32>(1.0, 1.0)), c);

    return clamp(0.5 + 35.0 * (t0_4 * d0 + t1_4 * d1 + t2_4 * d2), 0.0, 1.0);
}

// 2D Analytic Simplex Gradient Noise mapped to [0, 1] with exact derivatives:
// returns vec3(val in [0,1], dval/dx, dval/dy).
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
    let n1 = pei_simplex01_val(xy_mm * (1.0 / 9.0) + vec2<f32>(3.1, 8.7));
    let n2 = pei_simplex01_val(rot * (1.0 / 19.0) + vec2<f32>(17.4, 2.9));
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

fn pei_eval_rotated(xy_mm: vec2<f32>, inv_scale: f32, ca: f32, sa: f32, ofs: vec2<f32>, pinch: f32) -> vec3<f32> {
    let r = vec2<f32>(xy_mm.x * ca - xy_mm.y * sa, xy_mm.x * sa + xy_mm.y * ca);
    let g = pei_shape_grain(pei_simplex01(r * inv_scale + ofs), pinch);
    let ug = vec2<f32>(g.y * ca + g.z * sa, -g.y * sa + g.z * ca);
    return vec3<f32>(g.x, ug.x, ug.y);
}

fn pei_plate_surface_with_chunk(
    xy_mm: vec2<f32>,
    px_mm: f32,
    chunk: vec2<f32>,
    out_rough: ptr<function, f32>,
    out_ao: ptr<function, f32>,
    out_ior: ptr<function, f32>,
) -> vec3<f32> {
    // Coarse base stays above Nyquist at full-bed phone zoom (px_mm ~ 0.45-0.55 mm)
    // so it NEVER aliases into rotating strips and stays richly textured zoomed out.
    // Medium (0.54 mm) & fine (0.25 mm) octaves fade cleanly to 0.0 before Nyquist
    // so they never create rotating Moire strips at overview distance.
    let fade1 = smoothstep(1.35, 0.50, px_mm * (1.0 / 1.18));
    let fade2 = smoothstep(0.95, 0.24, px_mm * (1.0 / 0.54));
    let fade3 = smoothstep(0.90, 0.22, px_mm * 4.0);

    // Unified Toksvig roughness widening for any sub-Nyquist fine octaves.
    let sub_var = (1.0 - fade1) * 0.040 + (1.0 - fade2) * 0.030 + (1.0 - fade3) * 0.014;
    let macro_r = clamp(0.34 + chunk.x * 0.035, 0.28, 0.40);

    // Coarse Base: incommensurate dual-Simplex pair (1.32 mm @ 17 deg + 1.04 mm @ 49 deg)
    // breaks the 60-degree Simplex lattice axes -> zero directional strips when rotating.
    var slope1 = vec2<f32>(0.0);
    var h1 = 0.5;
    if (fade1 > 0.01) {
        let g1a = pei_eval_rotated(xy_mm, 1.0 / 1.32, 0.9563, 0.2924, vec2<f32>(11.3, 27.9), 0.50);
        let g1b = pei_eval_rotated(xy_mm, 1.0 / 1.04, 0.6561, 0.7547, vec2<f32>(43.7, 17.1), 0.50);
        h1 = g1a.x * 0.56 + g1b.x * 0.44;
        slope1 = (g1a.yz * 0.58 + g1b.yz * 0.48) * (fade1 * (1.0 + chunk.x * 0.08));
    }

    // Octave 2: 0.54 mm medium sintered facets (113 deg), strictly Nyquist-faded to 0.
    var slope2 = vec2<f32>(0.0);
    var h2 = 0.5;
    if (fade2 > 0.01) {
        let g2 = pei_eval_rotated(xy_mm, 1.0 / 0.54, -0.3907, 0.9205, vec2<f32>(71.3, 39.7), 0.54);
        h2 = g2.x;
        slope2 = g2.yz * (0.64 * fade2 * (1.0 + chunk.y * 0.07));
    }

    // Octave 3: 0.25 mm close-up granular grit (161 deg), strictly Nyquist-faded to 0.
    var slope3 = vec2<f32>(0.0);
    var h3 = 0.5;
    if (fade3 > 0.01) {
        let g3 = pei_eval_rotated(xy_mm, 4.0, -0.9455, 0.3256, vec2<f32>(109.7, 63.1), 0.46);
        h3 = g3.x;
        slope3 = g3.yz * (0.38 * fade3);
    }

    let slope = -(slope1 + slope2 + slope3);

    // Sintered micro-cavity AO: warm fused grain shading (0.52..1.0), never black cracks.
    let w1 = 0.56 * fade1;
    let w2 = 0.30 * fade2;
    let w3 = 0.14 * fade3;
    let h_comb = (h1 * w1 + h2 * w2 + h3 * w3) / max(w1 + w2 + w3, 1e-4);
    let cavity = smoothstep(0.12, 0.72, h_comb);
    *out_ao = mix(0.76, 0.52 + 0.48 * cavity, fade1);

    // Warm satin-metallic powder-coat roughness band (0.24..0.38 micro, Toksvig-widened).
    let crest = smoothstep(0.45, 0.92, h_comb);
    let micro_r = mix(0.38, 0.24, crest) + chunk.x * 0.025;
    let base_r = mix(macro_r, micro_r, fade1);
    *out_rough = clamp(sqrt(base_r * base_r + sub_var), 0.24, 0.48);

    // Soft dielectric Fresnel (1.48..1.60) keeps warm champagne-gold dominant.
    *out_ior = mix(1.54, mix(1.48, 1.60, crest), fade1);

    return normalize(vec3<f32>(slope.x, slope.y, 1.0));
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
    return pei_plate_surface_with_chunk(xy_mm, px_mm, chunk, out_rough, out_ao, out_ior);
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
