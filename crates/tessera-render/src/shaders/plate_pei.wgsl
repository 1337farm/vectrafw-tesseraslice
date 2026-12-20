// Build Plate Plug-In: Powder-Coated Textured PEI on Silver Spring Steel.
// Single source of truth composed into both Fast Photo (`realistic_v2`) and
// Render Photo (`pathtrace_v2`) — guarantees identical pebble relief, chunk
// variance, and cyan LED perimeter across all render modes.

// Fast 2x2 bounded-jitter Voronoi (4 cells instead of 9 = 2.25x faster).
// Shifting base to floor(p - 0.5) and bounding jitter to [0.12, 0.88] guarantees
// the closest and 2nd-closest pebble seeds lie inside the 2x2 neighborhood with
// zero cell-boundary seams.
fn voronoi_pei_layer(p: vec2<f32>, out_v: ptr<function, vec2<f32>>, out_id: ptr<function, vec2<f32>>, out_edge: ptr<function, f32>) -> f32 {
    let base = floor(p - vec2<f32>(0.5));
    let fp = p - base;
    var d1 = 8.0;
    var d2 = 8.0;
    var v1 = vec2<f32>(0.0);
    var id1 = vec2<f32>(0.0);
    for (var j = 0; j <= 1; j++) {
        for (var i = 0; i <= 1; i++) {
            let nb = vec2<f32>(f32(i), f32(j));
            let h = hash22(base + nb);
            let jit = vec2<f32>(0.12) + h * 0.76;
            let diff = nb + jit - fp;
            let d = dot(diff, diff);
            if (d < d1) {
                d2 = d1;
                d1 = d;
                v1 = diff;
                id1 = h;
            } else if (d < d2) {
                d2 = d;
            }
        }
    }
    let r1 = sqrt(d1);
    let r2 = sqrt(d2);
    *out_v = v1;
    *out_id = id1;
    *out_edge = max(r2 - r1, 0.0);
    return r1;
}

// F1-only 2x2 Voronoi for secondary 0.34mm micro-grit (skips d2 tracking and both sqrts).
fn voronoi_pei_layer_f1(p: vec2<f32>, out_v: ptr<function, vec2<f32>>, out_id: ptr<function, vec2<f32>>) {
    let base = floor(p - vec2<f32>(0.5));
    let fp = p - base;
    var d1 = 8.0;
    var v1 = vec2<f32>(0.0);
    var id1 = vec2<f32>(0.0);
    for (var j = 0; j <= 1; j++) {
        for (var i = 0; i <= 1; i++) {
            let nb = vec2<f32>(f32(i), f32(j));
            let h = hash22(base + nb);
            let jit = vec2<f32>(0.12) + h * 0.76;
            let diff = nb + jit - fp;
            let d = dot(diff, diff);
            if (d < d1) {
                d1 = d;
                v1 = diff;
                id1 = h;
            }
        }
    }
    *out_v = v1;
    *out_id = id1;
}

// Smooth organic 2D value noise for 2-5% macro-chunk powder-coat variance (~5-12 mm patches).
fn pei_value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash22(i).x;
    let b = hash22(i + vec2<f32>(1.0, 0.0)).x;
    let c = hash22(i + vec2<f32>(0.0, 1.0)).x;
    let d = hash22(i + vec2<f32>(1.0, 1.0)).x;
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn pei_chunk_variance(xy_mm: vec2<f32>) -> vec2<f32> {
    let rot = vec2<f32>(xy_mm.x * 0.8192 - xy_mm.y * 0.5736, xy_mm.x * 0.5736 + xy_mm.y * 0.8192);
    let n1 = pei_value_noise(xy_mm / 4.8 + vec2<f32>(3.1, 8.7));
    let n2 = pei_value_noise(rot / 10.5 + vec2<f32>(17.4, 2.9));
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
    let fw1 = px_mm / 0.88;
    let fade1 = smoothstep(2.4, 0.32, fw1);
    let coarse = hash22(floor(xy_mm / 2.4)).x - 0.5;
    let chunk = pei_chunk_variance(xy_mm);
    *out_chunk = chunk;
    if (fade1 < 0.005) {
        *out_rough = clamp(0.26 + coarse * 0.05, 0.20, 0.34);
        *out_ao = 1.0;
        *out_ior = 1.92;
        return vec3<f32>(0.0, 0.0, 1.0);
    }
    let warp = vec2<f32>(
        sin(xy_mm.y * 1.65 + xy_mm.x * 0.65),
        cos(xy_mm.x * 1.75 - xy_mm.y * 0.70),
    ) * 0.11;
    var v1 = vec2<f32>(0.0);
    var id1 = vec2<f32>(0.0);
    var edge1 = 0.0;
    let r1 = voronoi_pei_layer((xy_mm + warp) / 0.88, &v1, &id1, &edge1);

    let fw2 = px_mm / 0.34;
    let fade2 = smoothstep(2.2, 0.28, fw2);
    var slope2 = vec2<f32>(0.0);
    var glint2 = 0.0;
    if (fade2 > 0.01) {
        let rot = vec2<f32>(xy_mm.x * 0.7986 - xy_mm.y * 0.6018, xy_mm.x * 0.6018 + xy_mm.y * 0.7986);
        var v2 = vec2<f32>(0.0);
        var id2 = vec2<f32>(0.0);
        voronoi_pei_layer_f1(rot / 0.34 + vec2<f32>(19.3, 7.1), &v2, &id2);
        let unrot_v2 = vec2<f32>(v2.x * 0.7986 + v2.y * 0.6018, -v2.x * 0.6018 + v2.y * 0.7986);
        slope2 = (-unrot_v2 * 0.52 + (id2 - vec2<f32>(0.5)) * 0.26) * fade2;
        glint2 = smoothstep(0.52, 0.92, id2.y) * fade2;
    }

    let chunk_bump = 1.0 + chunk.x * 0.09;
    let dome_slope = (-v1 * 0.64 + (id1 - vec2<f32>(0.5)) * 0.24) * fade1 * chunk_bump;
    let slope = dome_slope + slope2 * (1.0 + chunk.y * 0.08);

    let valley = smoothstep(0.02, 0.28, edge1);
    *out_ao = mix(1.0, 0.28 + 0.72 * valley, fade1);

    let crest_glint = max(smoothstep(0.44, 0.88, id1.y) * smoothstep(0.52, 0.06, r1), glint2 * 0.94);
    let grain_r = clamp(mix(0.13 + (1.0 - valley) * 0.15, 0.032, crest_glint) + (id1.x - 0.5) * 0.045, 0.030, 0.34);
    let macro_r = clamp(0.19 + coarse * 0.04, 0.14, 0.27);
    *out_rough = mix(macro_r, grain_r, fade1);
    *out_ior = mix(1.94, mix(1.92, 2.48, crest_glint), fade1);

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
