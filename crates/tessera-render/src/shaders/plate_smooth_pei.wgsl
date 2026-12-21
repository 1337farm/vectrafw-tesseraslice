// Build Plate Plug-In: Smooth Satin PEI Sheet.
// Implements the exact same WGSL plug-in interface as `plate_pei.wgsl`
// (`pei_chunk_variance`, `pei_plate_surface_with_chunk`, `pei_plate_surface`,
// `eval_pei_edge_glow`) so any render mode can swap build plates with zero
// transport-shader changes.

fn pei_chunk_variance(xy_mm: vec2<f32>) -> vec2<f32> {
    let n1 = sin(xy_mm.x * 0.14 + xy_mm.y * 0.09) * 0.15;
    let n2 = cos(xy_mm.x * 0.08 - xy_mm.y * 0.12) * 0.15;
    return vec2<f32>(n1, n2);
}

fn pei_plate_surface_with_chunk(
    xy_mm: vec2<f32>,
    px_mm: f32,
    chunk: vec2<f32>,
    out_rough: ptr<function, f32>,
    out_ao: ptr<function, f32>,
    out_ior: ptr<function, f32>,
) -> vec3<f32> {
    let fade = smoothstep(1.6, 0.15, px_mm);
    let micro = (hash22(floor(xy_mm * 3.0)) - vec2<f32>(0.5)) * (0.018 * fade);
    *out_ao = 1.0;
    *out_rough = clamp(0.085 + chunk.x * 0.02, 0.05, 0.14);
    *out_ior = 1.66;
    return normalize(vec3<f32>(micro.x, micro.y, 1.0));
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
