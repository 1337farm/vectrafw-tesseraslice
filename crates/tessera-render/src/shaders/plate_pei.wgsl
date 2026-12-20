// Build Plate Plug-In: Powder-Coated Textured PEI on Silver Spring Steel.
// Single source of truth composed into both Fast Photo (`realistic_v2`) and
// Render Photo (`pathtrace_v2`).
//
// Algorithm: Continuous-LOD, non-repeating 2D Analytic Simplex Gradient fBm
// with integer PCG-2D hashing and golden-angle octave rotation:
//   - Zero periodic sine/cosine warps & zero square-grid axes (eliminates all
//     repeating/plaid patterns when zoomed out to the full 220x220 mm bed).
//   - Continuous log2(px_mm) spectral LOD spanning 0.56 mm coarse powder clusters
//     smoothly down to 0.008 mm (8-micron) crystalline micro-grit with constant
//     O(1) cost (3 active cross-faded octaves at any zoom level -> zero pixelation
//     at extreme macro zoom and zero LOD popping while pinching).
//   - Unified Toksvig normal-variance roughness widening for unresolved sub-pixel
//     octaves so hero/overview angles stay silky champagne-gold without aliasing.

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

// 2D Analytic Simplex Gradient Noise: returns vec3(val in [-1,1], dval/dx, dval/dy).
// Equilateral triangular lattice (3 corners, C^3 radial kernel) — isotropic with
// zero horizontal/vertical grid axes and silky smooth under extreme macro zoom.
fn pei_simplex_grad(p: vec2<f32>) -> vec3<f32> {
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

    // 70.0 normalizes 2D simplex peak amplitude to ~[-1, 1].
    let val = 70.0 * (t0_4 * d0 + t1_4 * d1 + t2_4 * d2);
    let grad = 70.0 * (
        (t0_4 * g0 - 8.0 * t0_3 * d0 * a) +
        (t1_4 * g1 - 8.0 * t1_3 * d1 * b) +
        (t2_4 * g2 - 8.0 * t2_3 * d2 * c)
    );
    return vec3<f32>(val, grad.x, grad.y);
}

// Smoothly shapes a raw [-1,1] simplex height into a fused sintered powder grain
// dome (slightly broader crowns, gently pinched valleys) with exact chain-rule slope.
fn pei_shape_simplex(sg: vec3<f32>, pinch: f32) -> vec3<f32> {
    let t = clamp(sg.x, -1.0, 1.0);
    let s = 1.0 - t * t;
    let h = clamp(0.5 + 0.5 * (t + pinch * t * s * 0.55), 0.0, 1.0);
    let dh_dt = 0.5 * (1.0 + pinch * (1.0 - 3.0 * t * t) * 0.55);
    return vec3<f32>(h, sg.y * dh_dt, sg.z * dh_dt);
}

// Evaluates one octave `oct` (0 = 0.56 mm coarsest powder cluster, each +1 halves scale
// down to 0.00875 mm = 8.75 microns at oct=6), rotated by an irrational golden-angle
// multiple so octaves never align or form repeating patterns across the 220 mm bed.
fn pei_eval_octave(xy_mm: vec2<f32>, oct: f32) -> vec3<f32> {
    let scale = 0.56 * exp2(-oct);
    let ang = oct * 2.39996323 + 0.41; // golden angle (137.508 deg) per octave
    let ca = cos(ang);
    let sa = sin(ang);
    // Large irrational decorrelation offset per octave
    let ofs = vec2<f32>(oct * 37.13 + 11.7, oct * 53.71 + 29.3);
    let p_rot = vec2<f32>(xy_mm.x * ca - xy_mm.y * sa, xy_mm.x * sa + xy_mm.y * ca) / scale + ofs;
    let sg = pei_shape_simplex(pei_simplex_grad(p_rot), 0.42);
    // Rotate gradient back to world XY (inverse rotation)
    let gx = sg.y * ca + sg.z * sa;
    let gy = -sg.y * sa + sg.z * ca;
    return vec3<f32>(sg.x, gx, gy);
}

// Broad isotropic powder-coat sheen variance (zero periodic sin/cos).
fn pei_chunk_variance(xy_mm: vec2<f32>) -> vec2<f32> {
    let n1 = pei_simplex_grad(xy_mm / 9.5 + vec2<f32>(3.1, 8.7)).x;
    let n2 = pei_simplex_grad(
        vec2<f32>(xy_mm.x * 0.8192 - xy_mm.y * 0.5736, xy_mm.x * 0.5736 + xy_mm.y * 0.8192) / 23.0
        + vec2<f32>(17.4, 2.9)
    ).x;
    return vec2<f32>((n1 * 0.62 + n2 * 0.38) * 0.5, n2 * 0.5);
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

    // Continuous spectral LOD:
    //   oct 0 -> 0.56 mm (coarse fused PEI powder clusters)
    //   oct 1 -> 0.28 mm (medium sintered grains)
    //   oct 2 -> 0.14 mm (fine granular facets)
    //   oct 3 -> 0.07 mm (macro grit)
    //   oct 4 -> 0.035 mm (micro-crystalline texture)
    //   oct 5 -> 0.0175 mm (ultra-macro sparkle)
    //   oct 6 -> 0.00875 mm (8.75 um micro-surface)
    // Nyquist target: finest resolved octave has wavelength ~2.6 * px_mm.
    let finest_oct = clamp(log2(0.56 / max(px_mm * 2.6, 0.00875)), -1.0, 6.0);

    // Overview fade when entire plate is far away (px_mm > ~0.45 mm).
    let macro_fade = smoothstep(-0.9, 0.35, finest_oct);
    let macro_r = clamp(0.35 + chunk.x * 0.03, 0.29, 0.41);

    // Unresolved sub-pixel octave energy (Toksvig / LEADR roughness widening):
    // smoothly increases as fine octaves drop below Nyquist when zooming out.
    let unresolved = clamp((5.5 - finest_oct) / 6.5, 0.0, 1.0);
    let sub_var = unresolved * unresolved * 0.085;

    if (macro_fade < 0.005) {
        *out_rough = clamp(sqrt(macro_r * macro_r + sub_var), 0.31, 0.48);
        *out_ao = 0.90;
        *out_ior = 1.54;
        return vec3<f32>(0.0, 0.0, 1.0);
    }

    // Continuous 3-octave sliding window centered on the current zoom scale:
    // `oct_hi` fades in smoothly with `frac`, `oct_mid` is at full weight,
    // `oct_lo` fades out smoothly as we zoom deeper, plus anchor `oct 0` at low zoom.
    let hi_f = max(finest_oct, 0.0);
    let oct_hi = floor(hi_f);
    let frac = fract(hi_f);

    let o_a = max(oct_hi - 2.0, 0.0);
    let o_b = max(oct_hi - 1.0, 0.0);
    let o_c = oct_hi;

    // Smooth Hann-like octave weights so zooming never pops.
    let w_a = select(0.55 * (1.0 - frac * 0.55), 0.0, oct_hi < 2.0);
    let w_b = select(0.72, 0.0, oct_hi < 1.0);
    let w_c = 0.52 * smoothstep(0.0, 1.0, frac) + select(0.48, 0.0, oct_hi >= 1.0);

    // Gentle amplitude attenuation at ultra-fine microscopic octaves so close-ups
    // look silky crystalline rather than noisy.
    let amp_a = exp2(-o_a * 0.14);
    let amp_b = exp2(-o_b * 0.14);
    let amp_c = exp2(-o_c * 0.14);

    let g_c = pei_eval_octave(xy_mm, o_c);
    var slope = g_c.yz * (w_c * amp_c);
    var h_sum = g_c.x * (w_c * amp_c);
    var w_sum = w_c * amp_c;

    if (w_b > 0.001) {
        let g_b = pei_eval_octave(xy_mm, o_b);
        slope += g_b.yz * (w_b * amp_b);
        h_sum += g_b.x * (w_b * amp_b);
        w_sum += w_b * amp_b;
    }
    if (w_a > 0.001) {
        let g_a = pei_eval_octave(xy_mm, o_a);
        slope += g_a.yz * (w_a * amp_a);
        h_sum += g_a.x * (w_a * amp_a);
        w_sum += w_a * amp_a;
    }

    let inv_w = 1.0 / max(w_sum, 1e-4);
    let h_comb = h_sum * inv_w;
    // Normalized slope scaled by macro_fade and broad coating thickness variance.
    let final_slope = -slope * (inv_w * 0.92 * macro_fade * (1.0 + chunk.x * 0.08));

    // Sintered micro-cavity AO: rich fused grain shading (0.58..1.0) without harsh cracks.
    let cavity = smoothstep(0.16, 0.78, h_comb);
    *out_ao = mix(0.90, 0.58 + 0.42 * cavity, macro_fade);

    // Warm satin-metallic powder-coat roughness with continuous Toksvig widening.
    let crest = smoothstep(0.46, 0.90, h_comb);
    let micro_r = mix(0.38, 0.24, crest) + chunk.x * 0.025;
    let base_r = mix(macro_r, micro_r, macro_fade);
    *out_rough = clamp(sqrt(base_r * base_r + sub_var), 0.24, 0.48);

    // Soft dielectric Fresnel (1.48..1.60) keeps white glare low so warm gold dominates.
    *out_ior = mix(1.54, mix(1.48, 1.60, crest), macro_fade);

    return normalize(vec3<f32>(final_slope.x, final_slope.y, 1.0));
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
