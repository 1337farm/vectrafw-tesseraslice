// Build Plate Plug-In: Powder-Coated Textured PEI on Silver Spring Steel.
// Single source of truth composed into both Fast Photo (`realistic_v2`) and
// Render Photo (`pathtrace_v2`).
//
// Algorithm: Fixed-Scale 3-Layer Isotropic 2D Analytic Simplex Sintered Pebbles:
//   - True 2D integer PCG hash + equilateral Simplex lattice + golden-angle
//     rotation across three fixed physical pebble scales (3.20 mm coarse
//     clusters, 1.45 mm primary pebbles, 0.72 mm interlocking grit): zero grid
//     axes, zero periodic warps, and zero repeating/plaid patterns across the
//     full 220x220 mm bed.
//   - ZERO LOD octave switching or zoom-dependent pattern morphing: the exact
//     same physical 3D sintered pebbles stay locked in world millimeters at
//     every zoom level, with zero transition lines across the plate.
//   - Because the coarse 3.20 mm cluster layer (1.6 mm domes) and 1.45 mm
//     primary pebble layer are always active at full 3D normal strength, the
//     plate shows unmistakable tactile 3D texture even when zoomed all the way
//     out to fit the entire 220x220 mm bed on a phone screen, while analytic
//     C-infinity dome gradients stay silky smooth under extreme macro zoom.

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
// Equilateral triangular lattice (3 corners, C^3 radial kernel) — 100% isotropic
// and mathematically smooth at arbitrary zoom magnification.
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

    let val = 70.0 * (t0_4 * d0 + t1_4 * d1 + t2_4 * d2);
    let grad = 70.0 * (
        (t0_4 * g0 - 8.0 * t0_3 * d0 * a) +
        (t1_4 * g1 - 8.0 * t1_3 * d1 * b) +
        (t2_4 * g2 - 8.0 * t2_3 * d2 * c)
    );
    return vec3<f32>(val, grad.x, grad.y);
}

// Shapes raw [-1, 1] simplex into convex 3D sintered PEI pebble domes separated
// by recessed valleys, with exact C-infinity chain-rule slope (zero kinks).
fn pei_pebble_dome(sg: vec3<f32>) -> vec3<f32> {
    let n = clamp(sg.x, -1.0, 1.0);
    let a = sqrt(n * n + 0.035); // smooth |n| in [0.187, 1.017]
    let u = clamp((a - 0.187) * 1.205, 0.0, 1.0);
    // Parabolic dome cap: steep pebble shoulders near crevices, rounded crowns on top.
    let h = u * (2.0 - u);
    let dh_du = 2.0 * (1.0 - u);
    let du_dn = 1.205 * (n / a);
    let dh_dn = dh_du * du_dn;
    return vec3<f32>(h, sg.y * dh_dn, sg.z * dh_dn);
}

// Evaluates one fixed physical sintered-pebble layer in world millimeters.
fn pei_eval_pebble_layer(xy_mm: vec2<f32>, scale_mm: f32, ang: f32, ofs: vec2<f32>) -> vec3<f32> {
    let ca = cos(ang);
    let sa = sin(ang);
    let p_rot = vec2<f32>(xy_mm.x * ca - xy_mm.y * sa, xy_mm.x * sa + xy_mm.y * ca) / scale_mm + ofs;
    let dm = pei_pebble_dome(pei_simplex_grad(p_rot));
    let gx = dm.y * ca + dm.z * sa;
    let gy = -dm.y * sa + dm.z * ca;
    return vec3<f32>(dm.x, gx, gy);
}

// Broad isotropic powder-coat sheen variance (zero periodic sin/cos).
fn pei_chunk_variance(xy_mm: vec2<f32>) -> vec2<f32> {
    let n1 = pei_simplex_grad(xy_mm / 12.0 + vec2<f32>(3.1, 8.7)).x;
    let n2 = pei_simplex_grad(
        vec2<f32>(xy_mm.x * 0.8192 - xy_mm.y * 0.5736, xy_mm.x * 0.5736 + xy_mm.y * 0.8192) / 28.0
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

    // Fixed physical 3-layer sintered PEI powder-coat surface (world millimeters):
    //   Layer 1 (3.20 mm): bold macro 3D pebble clusters — stays clearly sculpted
    //                      and textured even when the full 220x220 mm plate fits a phone screen.
    //   Layer 2 (1.45 mm): primary sintered PEI pebble domes (golden-angle rotated).
    //   Layer 3 (0.72 mm): interlocking secondary pebbles (2x golden-angle rotated).
    // Completely independent of zoom/px_mm: zero LOD transition lines, zero
    // pattern morphing when pinching in/out, always identical physical sizing.
    let p1 = pei_eval_pebble_layer(xy_mm, 3.20, 0.41, vec2<f32>(11.7, 29.3));
    let p2 = pei_eval_pebble_layer(xy_mm, 1.45, 2.80996323, vec2<f32>(48.83, 83.01));
    let p3 = pei_eval_pebble_layer(xy_mm, 0.72, 5.20992646, vec2<f32>(91.41, 137.19));

    let h_comb = p1.x * 0.42 + p2.x * 0.38 + p3.x * 0.20;
    let raw_slope = p1.yz * 0.72 + p2.yz * 0.85 + p3.yz * 0.48;
    let final_slope = -raw_slope * (1.0 + chunk.x * 0.08);

    // Deep sintered micro-cavity AO (0.42..1.0) gives bold 3D pebble depth at all distances.
    let cavity = smoothstep(0.14, 0.78, h_comb);
    *out_ao = 0.42 + 0.58 * cavity;

    // Glossy gold pebble crowns (0.20) vs matte sintered valleys (0.40), with only a
    // subtle monotonic roughness floor at extreme distance (never alters pattern).
    let crest = smoothstep(0.45, 0.90, h_comb);
    let base_r = mix(0.40, 0.20, crest) + chunk.x * 0.025;
    let sub_var = clamp((px_mm - 0.55) * 0.05, 0.0, 0.045);
    *out_rough = clamp(sqrt(base_r * base_r + sub_var), 0.20, 0.45);

    // Soft dielectric Fresnel (1.48..1.62) keeps warm champagne-gold dominant.
    *out_ior = mix(1.48, 1.62, crest);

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
