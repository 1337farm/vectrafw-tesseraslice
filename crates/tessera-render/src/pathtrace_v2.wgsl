// Tier 2B: Settled progressive compute path tracer (`@workgroup_size(8, 8, 1)`).
//
// Tiled dispatch keeps each WebGPU submission well inside mobile GPU watchdog
// budgets while ping-ponging into `rgba32float` linear HDR accumulation
// textures. Uses the exact same studio light, bounce-card, PEI plate, backdrop,
// and Deep Satin Crimson PLA constants as Tier 2A (`realistic_v2.wgsl`).
//
// Features:
// - Sub-pixel anti-aliasing + physical thin-lens macro Depth of Field (DoF).
// - Iterative front-to-back flat-BVH traversal (`array<u32, 32>` stack) over
//   printed-only 24-byte packed vertices (octahedral normal + extrusion tangent).
// - Analytic intersection of the powder-coated PEI build plate (at `bed_z_mm`),
//   2 virtual enclosure bounce cards (invisible to primary camera rays), and
//   2 area quad lights (invisible to primary rays; sampled with NEE + Power-
//   Heuristic MIS on both NEE and indirect BSDF hits).
// - Heitz 2018 GGX VNDF importance sampling (firefly-free) + cosine diffuse +
//   volumetric Random-Walk SSS inside extruded crimson filament beads.

const PI: f32 = 3.14159265359;
const INF_T: f32 = 1e20;
override USE_ANALYTIC_BEADS: bool = true;

struct PtUniforms {
    inv_view_proj: mat4x4<f32>,
    cam_pos_aperture: vec4<f32>, // xyz = camPosMM, w = apertureRadiusMM
    cam_right_focus: vec4<f32>,  // xyz = camRight, w = focusDistMM
    cam_up_pad: vec4<f32>,       // xyz = camUp, w = pxTan (2*tan(fovY/2)/vp_h)
    dims_sample: vec4<u32>,      // [vp_w, vp_h, sample_index, max_bounces]
    tile_rect: vec4<u32>,        // [tile_min_x, tile_min_y, tile_end_x, tile_end_y]
    flags: vec4<u32>,            // [has_bvh (0/1), prim_mode (0=tris, 1=analytic beads), 0, 0]
};

struct AreaQuadLight {
    pos_hw: vec4<f32>,
    u_hh: vec4<f32>,
    v_area: vec4<f32>,
    n_pad: vec4<f32>,
    emission: vec4<f32>,
};

struct RealisticUniforms {
    lights: array<AreaQuadLight, 2>,
    bounce: array<AreaQuadLight, 2>,
    filament_color_rough: vec4<f32>,
    filament_sss_ior: vec4<f32>,
    params: vec4<f32>,           // x = anisotropy, y = bed_z_mm, z = env_scale, w = shadow_half_extent_mm
    scene_center_rad: vec4<f32>,
    flags: vec4<u32>,
    defect_a: vec4<f32>,
    defect_b: vec4<f32>,
};

struct BvhNode {
    min_x: f32, min_y: f32, min_z: f32,
    left_or_first: u32,
    max_x: f32, max_y: f32, max_z: f32,
    count_and_right: u32,
};

struct PtVertex {
    px: f32, py: f32, pz: f32,
    n_oct: u32,
    t_oct: u32,
    v_mat: u32,
};

struct PtBead {
    a_rxy: vec4<f32>, // xyz = start centerline mm, w = r_xy (width * 0.5)
    b_rz: vec4<f32>,  // xyz = end centerline mm,   w = sz = r_xy / r_z (precomputed)
};

@group(0) @binding(0) var<uniform> pt: PtUniforms;
@group(0) @binding(1) var<uniform> u_real: RealisticUniforms;
@group(0) @binding(2) var<storage, read> bvh_nodes: array<BvhNode>;
@group(0) @binding(3) var<storage, read> indices: array<u32>;
@group(0) @binding(4) var<storage, read> verts: array<PtVertex>;
@group(0) @binding(5) var accum_read: texture_2d<f32>;
@group(0) @binding(6) var accum_write: texture_storage_2d<rgba32float, write>;
@group(0) @binding(7) var<storage, read> beads: array<PtBead>;

// PCG32 RNG
fn pcg_next(state: ptr<function, u32>) -> u32 {
    let old = *state;
    *state = old * 747796405u + 2891336453u;
    let word = ((old >> ((old >> 28u) + 4u)) ^ old) * 277803737u;
    return (word >> 22u) ^ word;
}

fn rand01(state: ptr<function, u32>) -> f32 {
    return f32(pcg_next(state)) * (1.0 / 4294967296.0);
}

// Per-pixel decorrelated integer hash -> [0, 1)^2 (eliminates diagonal IGN
// striping on thin-lens DoF bokeh over high-contrast bright edges like the LED).
fn hash_px2(px: vec2<u32>, salt: u32) -> vec2<f32> {
    var h1 = (px.x * 0x85EBCA6Bu) ^ (px.y * 0xC2B2AE35u) ^ (salt * 0x27D4EB2Fu);
    h1 = (h1 ^ (h1 >> 15u)) * 0x2C1B3C6Du;
    h1 = h1 ^ (h1 >> 12u);
    var h2 = (px.x * 0x27D4EB2Fu) ^ (px.y * 0x165667B1u) ^ ((salt + 17u) * 0x85EBCA6Bu);
    h2 = (h2 ^ (h2 >> 15u)) * 0x297A2D39u;
    h2 = h2 ^ (h2 >> 12u);
    return vec2<f32>(f32(h1 >> 8u), f32(h2 >> 8u)) * (1.0 / 16777216.0);
}

// Cranley-Patterson rotated R2 low-discrepancy 2D pair (faster convergence than white noise).
fn r2_sample(pixel: vec2<f32>, spp: u32, salt: f32) -> vec2<f32> {
    let shift = hash_px2(vec2<u32>(pixel), u32(salt * 13.0));
    let n = f32(spp) + 1.0;
    return fract(shift + vec2<f32>(0.75487767, 0.56984029) * n);
}

// Importance-sampled radius-1 px triangle reconstruction filter (suppresses
// box-filter sinc sidelobes that alias sub-pixel 0.2 mm layer lines into Moire).
fn tent_warp(u: f32) -> f32 {
    let t = 2.0 * u;
    return select(1.0 - sqrt(max(2.0 - t, 0.0)), sqrt(t) - 1.0, t < 1.0);
}

fn decode_oct(packed: u32) -> vec3<f32> {
    let f = unpack2x16snorm(packed);
    var n = vec3<f32>(f.x, f.y, 1.0 - abs(f.x) - abs(f.y));
    let t = max(-n.z, 0.0);
    n.x += select(t, -t, n.x >= 0.0);
    n.y += select(t, -t, n.y >= 0.0);
    return normalize(n);
}

fn sample_disk_concentric(u1: f32, u2: f32) -> vec2<f32> {
    let a = 2.0 * u1 - 1.0;
    let b = 2.0 * u2 - 1.0;
    if (a == 0.0 && b == 0.0) {
        return vec2<f32>(0.0);
    }
    var r = 0.0;
    var phi = 0.0;
    if (a * a > b * b) {
        r = a;
        phi = (PI * 0.25) * (b / a);
    } else {
        r = b;
        phi = (PI * 0.5) - (PI * 0.25) * (a / b);
    }
    return r * vec2<f32>(cos(phi), sin(phi));
}

fn make_basis(n: vec3<f32>, t_hint: vec3<f32>, out_t: ptr<function, vec3<f32>>, out_b: ptr<function, vec3<f32>>) {
    let proj = t_hint - n * dot(t_hint, n);
    let plen = length(proj);
    let fb = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.x) > 0.9);
    let t = select(normalize(cross(n, fb)), proj / plen, plen > 1e-4);
    *out_t = t;
    *out_b = cross(n, t);
}

// Identical backdrop & studio IBL to `realistic_v2.wgsl`.
fn eval_studio_backdrop(uv: vec2<f32>) -> vec3<f32> {
    let top_col = vec3<f32>(0.008, 0.014, 0.030);
    let mid_col = vec3<f32>(0.013, 0.028, 0.058);
    let bot_col = vec3<f32>(0.004, 0.008, 0.017);
    let t_hi = smoothstep(0.0, 0.56, uv.y);
    let t_lo = smoothstep(0.56, 1.0, uv.y);
    var col = mix(top_col, mid_col, t_hi);
    col = mix(col, bot_col, t_lo);
    let d = (uv - vec2<f32>(0.42, 0.40)) * vec2<f32>(1.1, 1.45);
    col += vec3<f32>(0.018, 0.024, 0.034) * exp(-dot(d, d) * 3.0);
    let hy = (uv.y - 0.54) * 3.6;
    let hx = (uv.x - 0.50) * 1.35;
    col += vec3<f32>(0.006, 0.072, 0.130) * exp(-(hy * hy + hx * hx));
    return col;
}

fn eval_studio_env(dir: vec3<f32>) -> vec3<f32> {
    let d = normalize(dir);
    let up = clamp(d.z * 0.5 + 0.5, 0.0, 1.0);
    let zenith = vec3<f32>(0.46, 0.56, 0.72);
    let horizon = vec3<f32>(0.15, 0.25, 0.38);
    let nadir = vec3<f32>(0.04, 0.05, 0.07);
    var col = select(
        mix(nadir, horizon, smoothstep(0.0, 0.5, up)),
        mix(horizon, zenith, smoothstep(0.5, 1.0, up)),
        up >= 0.5,
    );
    let xy2 = d.x * d.x + d.y * d.y;
    var cos3p = 0.8253356;
    if (xy2 > 1e-12) {
        let inv_xy = inverseSqrt(xy2);
        let c = d.x * inv_xy;
        let s = d.y * inv_xy;
        let c3 = c * (4.0 * c * c - 3.0);
        let s3 = s * (3.0 - 4.0 * s * s);
        cos3p = c3 * 0.8253356 - s3 * 0.5646425;
    }
    col *= 0.72 + 0.28 * cos3p * cos(d.z * 4.5);
    return col * u_real.params.z;
}

fn hash31(p: vec3<f32>) -> f32 {
    var q = fract(p * 0.1031);
    q += dot(q, q.yzx + vec3<f32>(33.33));
    return fract((q.x + q.y) * q.z);
}

fn noise3(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (vec3<f32>(3.0) - 2.0 * f);
    return mix(
        mix(mix(hash31(i), hash31(i + vec3<f32>(1.0, 0.0, 0.0)), u.x),
            mix(hash31(i + vec3<f32>(0.0, 1.0, 0.0)), hash31(i + vec3<f32>(1.0, 1.0, 0.0)), u.x), u.y),
        mix(mix(hash31(i + vec3<f32>(0.0, 0.0, 1.0)), hash31(i + vec3<f32>(1.0, 0.0, 1.0)), u.x),
            mix(hash31(i + vec3<f32>(0.0, 1.0, 1.0)), hash31(i + vec3<f32>(1.0, 1.0, 1.0)), u.x), u.y),
        u.z,
    );
}

fn noise1(x: f32) -> f32 {
    let i = floor(x);
    let f = fract(x);
    let u = f * f * (3.0 - 2.0 * f);
    return mix(fract(sin(i * 127.1) * 43758.5453), fract(sin((i + 1.0) * 127.1) * 43758.5453), u);
}

fn noise3d(p: vec3<f32>) -> vec4<f32> {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (vec3<f32>(3.0) - 2.0 * f);
    let du = 6.0 * f * (vec3<f32>(1.0) - f);
    let a = hash31(i);
    let b = hash31(i + vec3<f32>(1.0, 0.0, 0.0));
    let c = hash31(i + vec3<f32>(0.0, 1.0, 0.0));
    let d = hash31(i + vec3<f32>(1.0, 1.0, 0.0));
    let e = hash31(i + vec3<f32>(0.0, 0.0, 1.0));
    let g = hash31(i + vec3<f32>(1.0, 0.0, 1.0));
    let h = hash31(i + vec3<f32>(0.0, 1.0, 1.0));
    let k = hash31(i + vec3<f32>(1.0, 1.0, 1.0));
    let k1 = b - a;
    let k2 = c - a;
    let k3 = e - a;
    let k4 = a - b - c + d;
    let k5 = a - c - e + h;
    let k6 = a - b - e + g;
    let k7 = -a + b + c - d + e - g - h + k;
    let val = a + k1 * u.x + k2 * u.y + k3 * u.z
        + k4 * u.x * u.y + k5 * u.y * u.z + k6 * u.z * u.x + k7 * u.x * u.y * u.z;
    let grad = du * vec3<f32>(
        k1 + k4 * u.y + k6 * u.z + k7 * u.y * u.z,
        k2 + k5 * u.z + k4 * u.x + k7 * u.z * u.x,
        k3 + k6 * u.x + k5 * u.y + k7 * u.x * u.y,
    );
    return vec4<f32>(val, grad);
}

fn hash22(p: vec2<f32>) -> vec2<f32> {
    let p3 = fract(vec3<f32>(p.xyx) * vec3<f32>(0.1031, 0.1030, 0.0973));
    let q = p3 + dot(p3, p3.yzx + vec3<f32>(33.33));
    return fract((q.xx + q.yz) * q.zy);
}

// Two-scale powder-coated textured PEI surface:
// 1. Primary 0.92 mm organic pebble domes (F1/F2 Voronoi) giving real tactile
//    orange-peel relief, glossy curved pebble crests (catching bright silver-white
//    studio softbox highlights), and darker matte valleys.
// 2. Rotated 0.38 mm secondary micro-grit facets for fine metallic sparkle in
//    the foreground, analytically Nyquist-filtered into macro roughness at distance.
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
    // Two rotated organic chunk scales (~4.8 mm and ~10.5 mm) so larger powder-coat
    // patches vary naturally by ~2-5% in thickness, gold tint, and sheen without tiling.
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
    // Primary powder-coated PEI pebble domes: 0.88 mm organic droplets
    // (crisp tactile pebble size while keeping grazing Benchy reflections intact).
    let fw1 = px_mm / 0.88;
    let fade1 = smoothstep(2.4, 0.32, fw1);
    let coarse = hash22(floor(xy_mm / 2.4)).x - 0.5;
    if (fade1 < 0.005) {
        *out_rough = clamp(0.26 + coarse * 0.05, 0.20, 0.34);
        *out_ao = 1.0;
        *out_ior = 1.92;
        *out_chunk = pei_chunk_variance(xy_mm);
        return vec3<f32>(0.0, 0.0, 1.0);
    }
    // Organic domain warp breaks Voronoi regularity so powder-coat bumps look baked-on.
    let warp = vec2<f32>(
        sin(xy_mm.y * 1.65 + xy_mm.x * 0.65),
        cos(xy_mm.x * 1.75 - xy_mm.y * 0.70),
    ) * 0.11;
    var v1 = vec2<f32>(0.0);
    var id1 = vec2<f32>(0.0);
    var edge1 = 0.0;
    let r1 = voronoi_pei_layer((xy_mm + warp) / 0.88, &v1, &id1, &edge1);

    // Secondary sharp micro-grit: 0.34 mm rotated 37 deg for crisp sparkling facets.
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

    // Controlled ~24-32 deg dome tilt preserves glossy horizontal reflection of the
    // red Benchy hull while sharp secondary facets catch bright champagne-gold glints.
    let chunk = pei_chunk_variance(xy_mm);
    *out_chunk = chunk;
    let chunk_bump = 1.0 + chunk.x * 0.09; // +/-4.5% larger-chunk texture amplitude variance
    let dome_slope = (-v1 * 0.64 + (id1 - vec2<f32>(0.5)) * 0.24) * fade1 * chunk_bump;
    let slope = dome_slope + slope2 * (1.0 + chunk.y * 0.08);

    // Deep dark valley micro-AO between rounded powder-coat pebbles.
    let valley = smoothstep(0.02, 0.28, edge1);
    *out_ao = mix(1.0, 0.28 + 0.72 * valley, fade1);

    // Top bumped translucent PEI dielectric coat (Ultem IOR ~1.65, sharper micro-glints
    // on dome crests & 0.34mm grit facets: rough 0.048..0.16). The underneath silver
    // spring-steel sheet provides the coherent, slightly scattered Benchy reflection.
    let crest_glint = max(smoothstep(0.44, 0.88, id1.y) * smoothstep(0.52, 0.06, r1), glint2 * 0.94);
    let grain_r = clamp(mix(0.13 + (1.0 - valley) * 0.15, 0.032, crest_glint) + (id1.x - 0.5) * 0.045, 0.030, 0.34);
    let macro_r = clamp(0.19 + coarse * 0.04, 0.14, 0.27);
    *out_rough = mix(macro_r, grain_r, fade1);
    *out_ior = mix(1.94, mix(1.92, 2.48, crest_glint), fade1);

    return normalize(vec3<f32>(slope.x, slope.y, 1.0));
}

// Recessed Tron-like cyan LED perimeter edge glow: crisp narrow diffuser line
// with tight cyan halo so the dark charcoal PEI bed stays deep and high-contrast.
fn eval_pei_edge_glow(xy_mm: vec2<f32>, edge_fw: f32, rough: f32) -> vec3<f32> {
    let edge_d = min(min(xy_mm.x, 220.0 - xy_mm.x), min(xy_mm.y, 220.0 - xy_mm.y));
    let fw = max(edge_fw, 0.14);
    let core = smoothstep(1.18 + fw, 1.18 - fw, edge_d) * smoothstep(0.04, 0.30 + fw * 0.5, edge_d);
    let d_in = max(edge_d - 0.85, 0.0);
    let tight = exp(-d_in * 1.45);
    let wide = exp(-d_in * 0.28) * (0.65 + 0.30 * (1.0 - rough));
    let rim = exp(-max(edge_d, 0.0) * 2.1);
    return vec3<f32>(0.30, 1.35, 1.85) * core
        + vec3<f32>(0.018, 0.20, 0.36) * max(tight, rim * 0.45)
        + vec3<f32>(0.0015, 0.016, 0.030) * wide;
}

// ============================================================================
// Ray-Primitive & Flat-BVH Intersection
// ============================================================================
struct HitInfo {
    t: f32,
    bary: vec2<f32>,
    tri_idx: u32,
    // 0 = miss, 1 = filament mesh, 2 = PEI plate, 3 = bounce card 0, 4 = bounce card 1
    kind: u32,
};

fn safe_inv_dir(d: vec3<f32>) -> vec3<f32> {
    let sx = select(d.x, select(-1e-8, 1e-8, d.x >= 0.0), abs(d.x) < 1e-8);
    let sy = select(d.y, select(-1e-8, 1e-8, d.y >= 0.0), abs(d.y) < 1e-8);
    let sz = select(d.z, select(-1e-8, 1e-8, d.z >= 0.0), abs(d.z) < 1e-8);
    return vec3<f32>(1.0 / sx, 1.0 / sy, 1.0 / sz);
}

fn intersect_aabb(orig_inv: vec3<f32>, inv_d: vec3<f32>, bmin: vec3<f32>, bmax: vec3<f32>, t_max: f32) -> f32 {
    let t0 = bmin * inv_d - orig_inv;
    let t1 = bmax * inv_d - orig_inv;
    let ts = min(t0, t1);
    let tb = max(t0, t1);
    let t_near = max(max(ts.x, ts.y), max(ts.z, 1e-4));
    let t_far = min(min(tb.x, tb.y), min(tb.z, t_max));
    return select(INF_T, t_near, t_near <= t_far);
}

fn intersect_tri(orig: vec3<f32>, dir: vec3<f32>, tri_idx: u32, t_max: f32, out_uv: ptr<function, vec2<f32>>) -> f32 {
    let i0 = indices[tri_idx * 3u + 0u];
    let i1 = indices[tri_idx * 3u + 1u];
    let i2 = indices[tri_idx * 3u + 2u];
    let p0 = vec3<f32>(verts[i0].px, verts[i0].py, verts[i0].pz);
    let e1 = vec3<f32>(verts[i1].px, verts[i1].py, verts[i1].pz) - p0;
    let e2 = vec3<f32>(verts[i2].px, verts[i2].py, verts[i2].pz) - p0;
    let h = cross(dir, e2);
    let a = dot(e1, h);
    if (abs(a) < 1e-8) {
        return INF_T;
    }
    let f = 1.0 / a;
    let s = orig - p0;
    let u = f * dot(s, h);
    if (u < 0.0 || u > 1.0) {
        return INF_T;
    }
    let q = cross(s, e1);
    let v = f * dot(dir, q);
    if (v < 0.0 || u + v > 1.0) {
        return INF_T;
    }
    let t = f * dot(e2, q);
    if (t > 1e-4 && t < t_max) {
        *out_uv = vec2<f32>(u, v);
        return t;
    }
    return INF_T;
}

// Lightweight boolean shadow-ray triangle test (avoids barycentric writes).
fn intersect_tri_any(orig: vec3<f32>, dir: vec3<f32>, tri_idx: u32, t_max: f32) -> bool {
    let i0 = indices[tri_idx * 3u + 0u];
    let i1 = indices[tri_idx * 3u + 1u];
    let i2 = indices[tri_idx * 3u + 2u];
    let p0 = vec3<f32>(verts[i0].px, verts[i0].py, verts[i0].pz);
    let e1 = vec3<f32>(verts[i1].px, verts[i1].py, verts[i1].pz) - p0;
    let e2 = vec3<f32>(verts[i2].px, verts[i2].py, verts[i2].pz) - p0;
    let h = cross(dir, e2);
    let a = dot(e1, h);
    if (abs(a) < 1e-8) {
        return false;
    }
    let f = 1.0 / a;
    let s = orig - p0;
    let u = f * dot(s, h);
    if (u < 0.0 || u > 1.0) {
        return false;
    }
    let q = cross(s, e1);
    let v = f * dot(dir, q);
    if (v < 0.0 || u + v > 1.0) {
        return false;
    }
    let t = f * dot(e2, q);
    return t > 1e-4 && t < t_max;
}

// Exact analytical ray vs. elliptic-cross-section capsule (squished capsule)
// via anisotropic Z-scaling S = diag(1, 1, r_xy / r_z). Because S*(o + t*d) =
// (S*o) + t*(S*d), the ray parameter `t` is exact in world space.
// When `allow_inside` is false (primary, bounce, shadow rays), only front-face
// entry hits are returned, eliminating self-occlusion at overlapping layer welds.
// When `allow_inside` is true (Random-Walk SSS), exit hits from inside the bead
// are also returned.
fn intersect_bead(orig: vec3<f32>, dir: vec3<f32>, bead_idx: u32, t_max: f32, allow_inside: bool) -> f32 {
    let bd = beads[bead_idx];
    let r = bd.a_rxy.w;
    let sz = bd.b_rz.w;
    let pa = vec3<f32>(bd.a_rxy.x, bd.a_rxy.y, bd.a_rxy.z * sz);
    let pb = vec3<f32>(bd.b_rz.x, bd.b_rz.y, bd.b_rz.z * sz);
    let ro = vec3<f32>(orig.x, orig.y, orig.z * sz);
    let rd = vec3<f32>(dir.x, dir.y, dir.z * sz);

    let ba = pb - pa;
    let oa = ro - pa;
    let baba = dot(ba, ba);
    let rd2 = dot(rd, rd);
    let bard = dot(ba, rd);
    let baoa = dot(ba, oa);
    let rdoa = dot(rd, oa);
    let oaoa = dot(oa, oa);
    let r2 = r * r;

    let a = baba * rd2 - bard * bard;
    let b = baba * rdoa - baoa * bard;
    let c = baba * oaoa - baoa * baoa - r2 * baba;
    let h = b * b - a * c;
    if (h < 0.0) {
        return INF_T;
    }

    if (a > 1e-10 * baba * rd2) {
        let sh = sqrt(h);
        let t_cyl = (-b - sh) / a;
        let y = baoa + t_cyl * bard;
        if (y > 0.0 && y < baba) {
            if (t_cyl > 1e-4 && t_cyl < t_max) {
                return t_cyl;
            }
        } else {
            let oc = select(oa, oa - ba, y > 0.0);
            let bs = dot(rd, oc);
            let cs = dot(oc, oc) - r2;
            let hs = bs * bs - rd2 * cs;
            if (hs > 0.0) {
                let t_cap = (-bs - sqrt(hs)) / rd2;
                if (t_cap > 1e-4 && t_cap < t_max) {
                    return t_cap;
                }
            }
        }
        if (allow_inside) {
            let t_exit = (-b + sh) / a;
            let y_exit = baoa + t_exit * bard;
            if (y_exit > 0.0 && y_exit < baba) {
                if (t_exit > 1e-4 && t_exit < t_max) {
                    return t_exit;
                }
            } else {
                let oc = select(oa, oa - ba, y_exit > 0.0);
                let bs = dot(rd, oc);
                let cs = dot(oc, oc) - r2;
                let hs = bs * bs - rd2 * cs;
                if (hs > 0.0) {
                    let t_cap = (-bs + sqrt(hs)) / rd2;
                    if (t_cap > 1e-4 && t_cap < t_max) {
                        return t_cap;
                    }
                }
            }
        }
        return INF_T;
    }

    let oc_near = select(oa - ba, oa, bard > 0.0);
    let bs_n = dot(rd, oc_near);
    let cs_n = dot(oc_near, oc_near) - r2;
    let hs_n = bs_n * bs_n - rd2 * cs_n;
    if (hs_n > 0.0) {
        let t_cap = (-bs_n - sqrt(hs_n)) / rd2;
        if (t_cap > 1e-4 && t_cap < t_max) {
            return t_cap;
        }
    }
    if (allow_inside) {
        let oc_far = select(oa, oa - ba, bard > 0.0);
        let bs_f = dot(rd, oc_far);
        let cs_f = dot(oc_far, oc_far) - r2;
        let hs_f = bs_f * bs_f - rd2 * cs_f;
        if (hs_f > 0.0) {
            let t_cap = (-bs_f + sqrt(hs_f)) / rd2;
            if (t_cap > 1e-4 && t_cap < t_max) {
                return t_cap;
            }
        }
    }
    return INF_T;
}

fn eval_bead_surface(
    p: vec3<f32>,
    bead_idx: u32,
    out_n: ptr<function, vec3<f32>>,
    out_macro_n: ptr<function, vec3<f32>>,
    out_t: ptr<function, vec3<f32>>,
    out_pv: ptr<function, f32>,
    out_rz: ptr<function, f32>,
) {
    let bd = beads[bead_idx];
    let a = bd.a_rxy.xyz;
    let b = bd.b_rz.xyz;
    let r = bd.a_rxy.w;
    let sz = max(bd.b_rz.w, 1e-4);
    let rz = r / sz;
    let pa = vec3<f32>(a.x, a.y, a.z * sz);
    let pb = vec3<f32>(b.x, b.y, b.z * sz);
    let ps = vec3<f32>(p.x, p.y, p.z * sz);
    let ba = pb - pa;
    let baba = max(dot(ba, ba), 1e-10);
    let u = clamp(dot(ps - pa, ba) / baba, 0.0, 1.0);
    let ns = ps - (pa + ba * u);
    let wn = vec3<f32>(ns.x, ns.y, ns.z * sz);
    *out_n = wn * inverseSqrt(max(dot(wn, wn), 1e-12));
    let mn = vec3<f32>(ns.x, ns.y, ns.z * 0.25);
    *out_macro_n = mn * inverseSqrt(max(dot(mn, mn), 1e-12));
    let seg = b - a;
    let seg_len = length(seg);
    *out_t = select(vec3<f32>(1.0, 0.0, 0.0), seg / seg_len, seg_len > 1e-5);
    *out_pv = clamp(abs(ns.z) / max(r, 1e-4), 0.0, 1.0);
    *out_rz = rz;
}

fn intersect_quad(orig: vec3<f32>, dir: vec3<f32>, q: AreaQuadLight, t_max: f32) -> f32 {
    let denom = dot(dir, q.n_pad.xyz);
    if (q.n_pad.w < 0.5) {
        if (denom >= -1e-6) {
            return INF_T;
        }
    } else if (abs(denom) < 1e-6) {
        return INF_T;
    }
    let t = dot(q.pos_hw.xyz - orig, q.n_pad.xyz) / denom;
    if (t <= 1e-4 || t >= t_max) {
        return INF_T;
    }
    let rel = orig + dir * t - q.pos_hw.xyz;
    let lu = abs(dot(rel, q.u_hh.xyz));
    let lv = abs(dot(rel, q.v_area.xyz));
    if (lu <= q.pos_hw.w && lv <= q.u_hh.w) {
        return t;
    }
    return INF_T;
}

fn trace_mesh(orig: vec3<f32>, dir: vec3<f32>, t_max_in: f32, any_hit: bool, allow_inside: bool) -> HitInfo {
    var best: HitInfo;
    best.t = t_max_in;
    best.kind = 0u;
    if (pt.flags.x == 0u) {
        return best;
    }
    let inv_d = safe_inv_dir(dir);
    let orig_inv = orig * inv_d;
    var stack: array<u32, 32>;
    var stack_t: array<f32, 32>;
    var sp = 0u;
    var node_idx = 0u;
    let root = bvh_nodes[0u];
    if (intersect_aabb(orig_inv, inv_d, vec3<f32>(root.min_x, root.min_y, root.min_z), vec3<f32>(root.max_x, root.max_y, root.max_z), best.t) >= best.t) {
        return best;
    }
    loop {
        let node = bvh_nodes[node_idx];
        let cnt = node.count_and_right & 0xFFu;
        var need_pop = false;
        if (cnt > 0u) {
            let first = node.left_or_first;
            if (USE_ANALYTIC_BEADS) {
                for (var i = 0u; i < cnt; i++) {
                    let bi = first + i;
                    let t = intersect_bead(orig, dir, bi, best.t, allow_inside);
                    if (t < best.t) {
                        best.t = t;
                        best.tri_idx = bi;
                        best.kind = 1u;
                        if (any_hit) {
                            return best;
                        }
                    }
                }
            } else {
                for (var i = 0u; i < cnt; i++) {
                    var uv = vec2<f32>(0.0);
                    let ti = first + i;
                    let t = intersect_tri(orig, dir, ti, best.t, &uv);
                    if (t < best.t) {
                        best.t = t;
                        best.bary = uv;
                        best.tri_idx = ti;
                        best.kind = 1u;
                        if (any_hit) {
                            return best;
                        }
                    }
                }
            }
            need_pop = true;
        } else {
            let li = node.left_or_first;
            let ri = node.count_and_right >> 8u;
            let nl = bvh_nodes[li];
            let nr = bvh_nodes[ri];
            let tl = intersect_aabb(orig_inv, inv_d, vec3<f32>(nl.min_x, nl.min_y, nl.min_z), vec3<f32>(nl.max_x, nl.max_y, nl.max_z), best.t);
            let tr = intersect_aabb(orig_inv, inv_d, vec3<f32>(nr.min_x, nr.min_y, nr.min_z), vec3<f32>(nr.max_x, nr.max_y, nr.max_z), best.t);
            let hl = tl < best.t;
            let hr = tr < best.t;
            if (hl && hr) {
                let near_i = select(ri, li, tl <= tr);
                let far_i = select(li, ri, tl <= tr);
                let far_t = max(tl, tr);
                if (sp < 32u) {
                    stack[sp] = far_i;
                    stack_t[sp] = far_t;
                    sp += 1u;
                }
                node_idx = near_i;
            } else if (hl || hr) {
                node_idx = select(ri, li, hl);
            } else {
                need_pop = true;
            }
        }
        if (need_pop) {
            var found = false;
            while (sp > 0u) {
                sp -= 1u;
                if (stack_t[sp] < best.t) {
                    node_idx = stack[sp];
                    found = true;
                    break;
                }
            }
            if (!found) {
                break;
            }
        }
    }
    return best;
}

fn trace_scene(orig: vec3<f32>, dir: vec3<f32>, t_max: f32, is_primary: bool, any_hit: bool) -> HitInfo {
    var best: HitInfo;
    best.t = t_max;
    best.kind = 0u;
    // Test analytic PEI build plate first to tighten `best.t` before BVH traversal.
    if (abs(dir.z) > 1e-6) {
        let tp = (u_real.params.y - orig.z) / dir.z;
        if (tp > 1e-4 && tp < best.t) {
            let hp = orig.xy + dir.xy * tp;
            if (hp.x >= 0.0 && hp.x <= 220.0 && hp.y >= 0.0 && hp.y <= 220.0) {
                if (!is_primary || dir.z < 0.0) {
                    best.t = tp;
                    best.kind = 2u;
                    if (any_hit) {
                        return best;
                    }
                }
            }
        }
    }
    // Virtual enclosure bounce cards (invisible to primary camera rays).
    if (!is_primary) {
        for (var b = 0u; b < 2u; b++) {
            let tb = intersect_quad(orig, dir, u_real.bounce[b], best.t);
            if (tb < best.t) {
                best.t = tb;
                best.kind = 3u + b;
                if (any_hit) {
                    return best;
                }
            }
        }
    }
    let mh = trace_mesh(orig, dir, best.t, any_hit, false);
    if (mh.kind != 0u && mh.t < best.t) {
        return mh;
    }
    return best;
}

// Fast boolean BVH occlusion traversal for NEE shadow rays: skips near/far
// child sorting and stack_t bookkeeping, returning immediately on first hit.
fn trace_mesh_any(orig: vec3<f32>, dir: vec3<f32>, t_max: f32) -> bool {
    if (pt.flags.x == 0u) {
        return false;
    }
    let inv_d = safe_inv_dir(dir);
    let orig_inv = orig * inv_d;
    let root = bvh_nodes[0u];
    if (intersect_aabb(orig_inv, inv_d, vec3<f32>(root.min_x, root.min_y, root.min_z), vec3<f32>(root.max_x, root.max_y, root.max_z), t_max) >= t_max) {
        return false;
    }
    var stack: array<u32, 32>;
    var sp = 0u;
    var node_idx = 0u;
    loop {
        let node = bvh_nodes[node_idx];
        let cnt = node.count_and_right & 0xFFu;
        var need_pop = false;
        if (cnt > 0u) {
            let first = node.left_or_first;
            if (USE_ANALYTIC_BEADS) {
                for (var i = 0u; i < cnt; i++) {
                    if (intersect_bead(orig, dir, first + i, t_max, false) < t_max) {
                        return true;
                    }
                }
            } else {
                for (var i = 0u; i < cnt; i++) {
                    if (intersect_tri_any(orig, dir, first + i, t_max)) {
                        return true;
                    }
                }
            }
            need_pop = true;
        } else {
            let li = node.left_or_first;
            let ri = node.count_and_right >> 8u;
            let nl = bvh_nodes[li];
            let nr = bvh_nodes[ri];
            let hl = intersect_aabb(orig_inv, inv_d, vec3<f32>(nl.min_x, nl.min_y, nl.min_z), vec3<f32>(nl.max_x, nl.max_y, nl.max_z), t_max) < t_max;
            let hr = intersect_aabb(orig_inv, inv_d, vec3<f32>(nr.min_x, nr.min_y, nr.min_z), vec3<f32>(nr.max_x, nr.max_y, nr.max_z), t_max) < t_max;
            if (hl && hr) {
                if (sp < 32u) {
                    stack[sp] = ri;
                    sp += 1u;
                }
                node_idx = li;
            } else if (hl || hr) {
                node_idx = select(ri, li, hl);
            } else {
                need_pop = true;
            }
        }
        if (need_pop) {
            if (sp == 0u) {
                break;
            }
            sp -= 1u;
            node_idx = stack[sp];
        }
    }
    return false;
}

fn trace_scene_any(orig: vec3<f32>, dir: vec3<f32>, t_max: f32) -> bool {
    if (abs(dir.z) > 1e-6) {
        let tp = (u_real.params.y - orig.z) / dir.z;
        if (tp > 1e-4 && tp < t_max) {
            let hp = orig.xy + dir.xy * tp;
            if (hp.x >= 0.0 && hp.x <= 220.0 && hp.y >= 0.0 && hp.y <= 220.0) {
                return true;
            }
        }
    }
    for (var b = 0u; b < 2u; b++) {
        if (intersect_quad(orig, dir, u_real.bounce[b], t_max) < t_max) {
            return true;
        }
    }
    return trace_mesh_any(orig, dir, t_max);
}

// ============================================================================
// GGX VNDF + Cosine BSDF (Isotropic/Anisotropic-matched, Firefly-Free)
// ============================================================================
fn f_schlick(cos_t: f32, f0: f32) -> f32 {
    let x = clamp(1.0 - cos_t, 0.0, 1.0);
    let x2 = x * x;
    return f0 + (1.0 - f0) * (x2 * x2 * x);
}

fn d_ggx_aniso(h: vec3<f32>, ax: f32, ay: f32) -> f32 {
    let d = (h.x * h.x) / (ax * ax) + (h.y * h.y) / (ay * ay) + h.z * h.z;
    return 1.0 / max(PI * ax * ay * d * d, 1e-8);
}

fn lambda_ggx(w: vec3<f32>, ax: f32, ay: f32) -> f32 {
    let wz = max(w.z, 1e-5);
    let a2 = (w.x * ax) * (w.x * ax) + (w.y * ay) * (w.y * ay);
    return 0.5 * (-1.0 + sqrt(1.0 + a2 / (wz * wz)));
}

fn sample_ggx_vndf(ve: vec3<f32>, ax: f32, ay: f32, u1: f32, u2: f32) -> vec3<f32> {
    let vh = normalize(vec3<f32>(ax * ve.x, ay * ve.y, max(ve.z, 1e-5)));
    let lensq = vh.x * vh.x + vh.y * vh.y;
    let t1 = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(-vh.y, vh.x, 0.0) * inverseSqrt(lensq), lensq > 1e-10);
    let t2 = cross(vh, t1);
    let r = sqrt(clamp(u1, 0.0, 0.999999));
    let phi = 2.0 * PI * u2;
    let p1 = r * cos(phi);
    var p2 = r * sin(phi);
    let s = 0.5 * (1.0 + vh.z);
    p2 = (1.0 - s) * sqrt(max(1.0 - p1 * p1, 0.0)) + s * p2;
    let nh = p1 * t1 + p2 * t2 + sqrt(max(1.0 - p1 * p1 - p2 * p2, 0.0)) * vh;
    return normalize(vec3<f32>(ax * nh.x, ay * nh.y, max(nh.z, 1e-5)));
}

fn sample_cosine_hemi(u1: f32, u2: f32) -> vec3<f32> {
    let r = sqrt(clamp(u1, 0.0, 1.0));
    let phi = 2.0 * PI * u2;
    return vec3<f32>(r * cos(phi), r * sin(phi), sqrt(max(1.0 - u1, 0.0)));
}

fn eval_bsdf_pdf(
    vl: vec3<f32>,
    ll: vec3<f32>,
    albedo: vec3<f32>,
    spec_tint: vec3<f32>,
    ax: f32,
    ay: f32,
    f0: f32,
    spec_prob: f32,
    out_pdf: ptr<function, f32>,
) -> vec3<f32> {
    if (ll.z <= 1e-5 || vl.z <= 1e-5) {
        *out_pdf = 0.0;
        return vec3<f32>(0.0);
    }
    let h = normalize(vl + ll);
    let vdh = max(dot(vl, h), 1e-5);
    let d = d_ggx_aniso(h, ax, ay);
    let lam_v = lambda_ggx(vl, ax, ay);
    let lam_l = lambda_ggx(ll, ax, ay);
    let g1_v = 1.0 / (1.0 + lam_v);
    let g2 = 1.0 / (1.0 + lam_v + lam_l);
    let f = f_schlick(vdh, f0);
    let spec = ((d * g2 * f) / max(4.0 * vl.z * ll.z, 1e-6)) * spec_tint;
    let diff = (1.0 - f) * albedo / PI;
    let pdf_spec = (g1_v * vdh * d) / max(vl.z * 4.0 * vdh, 1e-6);
    let pdf_diff = ll.z / PI;
    *out_pdf = mix(pdf_diff, pdf_spec, spec_prob);
    return (diff + spec) * ll.z;
}

fn power_mis(pdf_a: f32, pdf_b: f32) -> f32 {
    let a2 = pdf_a * pdf_a;
    return a2 / max(a2 + pdf_b * pdf_b, 1e-12);
}

fn sample_direct_lights(
    p: vec3<f32>,
    n: vec3<f32>,
    bias_n: vec3<f32>,
    t: vec3<f32>,
    b: vec3<f32>,
    vl: vec3<f32>,
    albedo: vec3<f32>,
    spec_tint: vec3<f32>,
    ax: f32,
    ay: f32,
    f0: f32,
    spec_prob: f32,
    single_light: bool,
    use_qmc: bool,
    px_f: vec2<f32>,
    spp: u32,
    firefly_cap: f32,
    rng: ptr<function, u32>,
) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    let pick = pcg_next(rng) & 1u;
    let l_start = select(0u, pick, single_light);
    let l_end = select(2u, pick + 1u, single_light);
    let l_weight = select(1.0, 2.0, single_light);
    for (var li = l_start; li < l_end; li++) {
        let q = u_real.lights[li];
        var uv_l = vec2<f32>(rand01(rng), rand01(rng));
        if (use_qmc) {
            uv_l = r2_sample(px_f, spp, 23.7 + f32(li) * 17.6);
        }
        let rx = uv_l.x * 2.0 - 1.0;
        let ry = uv_l.y * 2.0 - 1.0;
        let lpt = q.pos_hw.xyz + q.u_hh.xyz * (rx * q.pos_hw.w) + q.v_area.xyz * (ry * q.u_hh.w);
        let to_l = lpt - p;
        let dist2 = dot(to_l, to_l);
        let dist = sqrt(dist2);
        let l = to_l / max(dist, 1e-6);
        let cos_s = dot(n, l);
        let cos_l = dot(q.n_pad.xyz, -l);
        if (cos_s <= 1e-4 || cos_l <= 1e-4) {
            continue;
        }
        let sh_bias = select(
            0.085 + 0.075 * (1.0 - max(abs(dot(bias_n, l)), 0.0)),
            0.018 + 0.018 * (1.0 - max(abs(dot(bias_n, l)), 0.0)),
            USE_ANALYTIC_BEADS,
        );
        if (trace_scene_any(p + bias_n * sh_bias, l, max(dist - sh_bias - 0.02, 0.01))) {
            continue;
        }
        let ll = vec3<f32>(dot(l, t), dot(l, b), cos_s);
        var pdf_bsdf = 0.0;
        let brdf_cos = eval_bsdf_pdf(vl, ll, albedo, spec_tint, ax, ay, f0, spec_prob, &pdf_bsdf);
        let pdf_light = dist2 / max(cos_l * q.v_area.w, 1e-5);
        let w = power_mis(pdf_light, pdf_bsdf);
        sum += min((q.emission.xyz * brdf_cos * (w * l_weight)) / pdf_light, vec3<f32>(firefly_cap));
    }
    return sum;
}

// Two-layer physical BSDF for textured powder-coated PEI on silver spring steel:
//   Lobe 1: Bumped translucent PEI dielectric coat (sharp white-gold pinpoint glints).
//   Lobe 2: Flat-ish silver spring-steel substrate seen through the barely translucent
//           yellowish-amber PEI coat (coherent, slightly scattered Benchy reflection).
//   Lobe 3: Deep warm-amber internal PEI scatter.
fn eval_pei_dual_bsdf_pdf(
    v: vec3<f32>,
    l: vec3<f32>,
    n_coat: vec3<f32>,
    t_coat: vec3<f32>,
    b_coat: vec3<f32>,
    n_steel: vec3<f32>,
    t_steel: vec3<f32>,
    b_steel: vec3<f32>,
    albedo: vec3<f32>,
    a_coat: f32,
    f0_coat: f32,
    a_steel: f32,
    steel_tint: vec3<f32>,
    p_coat: f32,
    p_steel: f32,
    out_pdf: ptr<function, f32>,
) -> vec3<f32> {
    let p_diff = max(1.0 - p_coat - p_steel, 0.02);
    var brdf_cos = vec3<f32>(0.0);
    var pdf_coat = 0.0;
    var pdf_steel = 0.0;
    var pdf_diff = 0.0;

    let vl_c = vec3<f32>(dot(v, t_coat), dot(v, b_coat), dot(v, n_coat));
    let ll_c = vec3<f32>(dot(l, t_coat), dot(l, b_coat), dot(l, n_coat));
    let f_coat_v = f_schlick(max(vl_c.z, 1e-4), f0_coat);
    let trans_top = 1.0 - f_coat_v;

    if (vl_c.z > 1e-5 && ll_c.z > 1e-5) {
        let hc = normalize(vl_c + ll_c);
        let vdh_c = max(dot(vl_c, hc), 1e-5);
        let dc = d_ggx_aniso(hc, a_coat, a_coat);
        let lam_vc = lambda_ggx(vl_c, a_coat, a_coat);
        let lam_lc = lambda_ggx(ll_c, a_coat, a_coat);
        let g1_vc = 1.0 / (1.0 + lam_vc);
        let g2_c = 1.0 / (1.0 + lam_vc + lam_lc);
        let fc = f_schlick(vdh_c, f0_coat);
        let spec_c = ((dc * g2_c * fc) / max(4.0 * vl_c.z * ll_c.z, 1e-6)) * vec3<f32>(1.05, 1.01, 0.89);
        let diff_c = trans_top * albedo / PI;
        brdf_cos += (spec_c + diff_c) * ll_c.z;
        pdf_coat = (g1_vc * dc) / max(4.0 * vl_c.z, 1e-6);
        pdf_diff = ll_c.z / PI;
    }

    let vl_s = vec3<f32>(dot(v, t_steel), dot(v, b_steel), dot(v, n_steel));
    let ll_s = vec3<f32>(dot(l, t_steel), dot(l, b_steel), dot(l, n_steel));
    if (vl_s.z > 1e-5 && ll_s.z > 1e-5) {
        let hs = normalize(vl_s + ll_s);
        let vdh_s = max(dot(vl_s, hs), 1e-5);
        let ds = d_ggx_aniso(hs, a_steel, a_steel);
        let lam_vs = lambda_ggx(vl_s, a_steel, a_steel);
        let lam_ls = lambda_ggx(ll_s, a_steel, a_steel);
        let g1_vs = 1.0 / (1.0 + lam_vs);
        let g2_s = 1.0 / (1.0 + lam_vs + lam_ls);
        // Silver spring-steel Fresnel (F0 ~0.64) attenuated by double pass through
        // barely translucent yellowish-amber PEI coating.
        let fs = f_schlick(vdh_s, 0.64);
        let spec_s = ((ds * g2_s * fs) / max(4.0 * vl_s.z * ll_s.z, 1e-6)) * (trans_top * steel_tint);
        brdf_cos += spec_s * ll_s.z;
        pdf_steel = (g1_vs * ds) / max(4.0 * vl_s.z, 1e-6);
    }

    *out_pdf = p_coat * pdf_coat + p_steel * pdf_steel + p_diff * pdf_diff;
    return brdf_cos;
}

fn eval_pei_dual_pdf_only(
    v: vec3<f32>,
    l: vec3<f32>,
    n_coat: vec3<f32>,
    t_coat: vec3<f32>,
    b_coat: vec3<f32>,
    n_steel: vec3<f32>,
    t_steel: vec3<f32>,
    b_steel: vec3<f32>,
    a_coat: f32,
    a_steel: f32,
    p_coat: f32,
    p_steel: f32,
) -> f32 {
    let p_diff = max(1.0 - p_coat - p_steel, 0.02);
    var pdf_coat = 0.0;
    var pdf_steel = 0.0;
    var pdf_diff = 0.0;

    let vl_c = vec3<f32>(dot(v, t_coat), dot(v, b_coat), dot(v, n_coat));
    let ll_c = vec3<f32>(dot(l, t_coat), dot(l, b_coat), dot(l, n_coat));
    if (vl_c.z > 1e-5 && ll_c.z > 1e-5) {
        let hc = normalize(vl_c + ll_c);
        let dc = d_ggx_aniso(hc, a_coat, a_coat);
        let g1_vc = 1.0 / (1.0 + lambda_ggx(vl_c, a_coat, a_coat));
        pdf_coat = (g1_vc * dc) / max(4.0 * vl_c.z, 1e-6);
        pdf_diff = ll_c.z / PI;
    }

    let vl_s = vec3<f32>(dot(v, t_steel), dot(v, b_steel), dot(v, n_steel));
    let ll_s = vec3<f32>(dot(l, t_steel), dot(l, b_steel), dot(l, n_steel));
    if (vl_s.z > 1e-5 && ll_s.z > 1e-5) {
        let hs = normalize(vl_s + ll_s);
        let ds = d_ggx_aniso(hs, a_steel, a_steel);
        let g1_vs = 1.0 / (1.0 + lambda_ggx(vl_s, a_steel, a_steel));
        pdf_steel = (g1_vs * ds) / max(4.0 * vl_s.z, 1e-6);
    }

    return p_coat * pdf_coat + p_steel * pdf_steel + p_diff * pdf_diff;
}

fn sample_direct_lights_pei(
    p: vec3<f32>,
    v: vec3<f32>,
    n_coat: vec3<f32>,
    t_coat: vec3<f32>,
    b_coat: vec3<f32>,
    n_steel: vec3<f32>,
    t_steel: vec3<f32>,
    b_steel: vec3<f32>,
    bias_n: vec3<f32>,
    albedo: vec3<f32>,
    a_coat: f32,
    f0_coat: f32,
    a_steel: f32,
    steel_tint: vec3<f32>,
    p_coat: f32,
    p_steel: f32,
    single_light: bool,
    use_qmc: bool,
    px_f: vec2<f32>,
    spp: u32,
    firefly_cap: f32,
    rng: ptr<function, u32>,
) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    let pick = pcg_next(rng) & 1u;
    let l_start = select(0u, pick, single_light);
    let l_end = select(2u, pick + 1u, single_light);
    let l_weight = select(1.0, 2.0, single_light);
    for (var li = l_start; li < l_end; li++) {
        let q = u_real.lights[li];
        var uv_l = vec2<f32>(rand01(rng), rand01(rng));
        if (use_qmc) {
            uv_l = r2_sample(px_f, spp, 23.7 + f32(li) * 17.6);
        }
        let rx = uv_l.x * 2.0 - 1.0;
        let ry = uv_l.y * 2.0 - 1.0;
        let lpt = q.pos_hw.xyz + q.u_hh.xyz * (rx * q.pos_hw.w) + q.v_area.xyz * (ry * q.u_hh.w);
        let to_l = lpt - p;
        let dist2 = dot(to_l, to_l);
        let dist = sqrt(dist2);
        let l = to_l / max(dist, 1e-6);
        let cos_g = dot(bias_n, l);
        let cos_l = dot(q.n_pad.xyz, -l);
        if (cos_g <= 1e-4 || cos_l <= 1e-4) {
            continue;
        }
        let sh_bias = select(
            0.085 + 0.075 * (1.0 - max(abs(cos_g), 0.0)),
            0.018 + 0.018 * (1.0 - max(abs(cos_g), 0.0)),
            USE_ANALYTIC_BEADS,
        );
        if (trace_scene_any(p + bias_n * sh_bias, l, max(dist - sh_bias - 0.02, 0.01))) {
            continue;
        }
        var pdf_bsdf = 0.0;
        let brdf_cos = eval_pei_dual_bsdf_pdf(
            v, l, n_coat, t_coat, b_coat, n_steel, t_steel, b_steel,
            albedo, a_coat, f0_coat, a_steel, steel_tint, p_coat, p_steel, &pdf_bsdf,
        );
        if (pdf_bsdf <= 1e-6) {
            continue;
        }
        let pdf_light = dist2 / max(cos_l * q.v_area.w, 1e-5);
        let w = power_mis(pdf_light, pdf_bsdf);
        sum += min((q.emission.xyz * brdf_cos * (w * l_weight)) / pdf_light, vec3<f32>(firefly_cap));
    }
    return sum;
}

// Henyey-Greenstein forward-scattering phase sampler for translucent crimson PLA SSS.
fn sample_hg_phase(dir: vec3<f32>, g: f32, u1: f32, u2: f32) -> vec3<f32> {
    var cos_t = 0.0;
    if (abs(g) < 1e-3) {
        cos_t = 1.0 - 2.0 * u1;
    } else {
        let sq = (1.0 - g * g) / max(1.0 - g + 2.0 * g * u1, 1e-4);
        cos_t = clamp((1.0 + g * g - sq * sq) / (2.0 * g), -1.0, 1.0);
    }
    let sin_t = sqrt(max(1.0 - cos_t * cos_t, 0.0));
    let phi = u2 * (2.0 * PI);
    var t_p = vec3<f32>(0.0);
    var b_p = vec3<f32>(0.0);
    make_basis(dir, vec3<f32>(0.0, 0.0, 1.0), &t_p, &b_p);
    return normalize(t_p * (sin_t * cos(phi)) + b_p * (sin_t * sin(phi)) + dir * cos_t);
}

// Dual-lobe extruded dielectric PLA BSDF:
//   Lobe 1 (skin): crisp anisotropic frozen polymer skin stretched along nozzle travel.
//   Lobe 2 (body): broad velvety satin polymer specular underneath the skin.
//   Lobe 3 (bulk): energy-conserving crimson diffuse / refracted ruby SSS.
fn eval_pla_dual_bsdf_pdf(
    vl: vec3<f32>,
    ll: vec3<f32>,
    albedo: vec3<f32>,
    spec_ao: f32,
    ax1: f32,
    ay1: f32,
    f0_1: f32,
    ax2: f32,
    ay2: f32,
    f0_2: f32,
    p_skin: f32,
    p_body: f32,
    out_pdf: ptr<function, f32>,
) -> vec3<f32> {
    if (ll.z <= 1e-5 || vl.z <= 1e-5) {
        *out_pdf = 0.0;
        return vec3<f32>(0.0);
    }
    let p_diff = max(1.0 - p_skin - p_body, 0.05);
    let h = normalize(vl + ll);
    let vdh = max(dot(vl, h), 1e-5);

    // Lobe 1: sharp anisotropic extruded polymer skin
    let d1 = d_ggx_aniso(h, ax1, ay1);
    let lv1 = lambda_ggx(vl, ax1, ay1);
    let ll1 = lambda_ggx(ll, ax1, ay1);
    let g1v1 = 1.0 / (1.0 + lv1);
    let g2_1 = 1.0 / (1.0 + lv1 + ll1);
    let f1 = f_schlick(vdh, f0_1);
    let spec1 = ((d1 * g2_1 * f1) / max(4.0 * vl.z * ll.z, 1e-6)) * (0.80 * spec_ao);
    let pdf1 = (g1v1 * d1) / max(4.0 * vl.z, 1e-6);

    // Lobe 2: broad velvety satin body sheen (attenuated by skin transmission)
    let trans1 = 1.0 - 0.80 * f1;
    let d2 = d_ggx_aniso(h, ax2, ay2);
    let lv2 = lambda_ggx(vl, ax2, ay2);
    let ll2 = lambda_ggx(ll, ax2, ay2);
    let g1v2 = 1.0 / (1.0 + lv2);
    let g2_2 = 1.0 / (1.0 + lv2 + ll2);
    let f2 = f_schlick(vdh, f0_2);
    let spec2 = ((d2 * g2_2 * f2) / max(4.0 * vl.z * ll.z, 1e-6)) * (0.60 * trans1 * spec_ao);
    let pdf2 = (g1v2 * d2) / max(4.0 * vl.z, 1e-6);

    // Lobe 3: crimson bulk diffuse (energy-conserving after both dielectric reflections)
    let trans12 = trans1 * (1.0 - 0.60 * f2);
    let diff = trans12 * albedo / PI;
    let pdf_diff = ll.z / PI;

    *out_pdf = p_skin * pdf1 + p_body * pdf2 + p_diff * pdf_diff;
    return (diff + vec3<f32>(spec1 + spec2)) * ll.z;
}

fn eval_pla_dual_pdf_only(
    vl: vec3<f32>,
    ll: vec3<f32>,
    ax1: f32,
    ay1: f32,
    ax2: f32,
    ay2: f32,
    p_skin: f32,
    p_body: f32,
) -> f32 {
    if (ll.z <= 1e-5 || vl.z <= 1e-5) {
        return 0.0;
    }
    let p_diff = max(1.0 - p_skin - p_body, 0.05);
    let h = normalize(vl + ll);
    let inv_4vz = 1.0 / max(4.0 * vl.z, 1e-6);
    let d1 = d_ggx_aniso(h, ax1, ay1);
    let g1v1 = 1.0 / (1.0 + lambda_ggx(vl, ax1, ay1));
    let pdf1 = (g1v1 * d1) * inv_4vz;
    let d2 = d_ggx_aniso(h, ax2, ay2);
    let g1v2 = 1.0 / (1.0 + lambda_ggx(vl, ax2, ay2));
    let pdf2 = (g1v2 * d2) * inv_4vz;
    return p_skin * pdf1 + p_body * pdf2 + p_diff * (ll.z / PI);
}

fn sample_direct_lights_pla(
    p: vec3<f32>,
    n: vec3<f32>,
    bias_n: vec3<f32>,
    t: vec3<f32>,
    b: vec3<f32>,
    vl: vec3<f32>,
    albedo: vec3<f32>,
    spec_ao: f32,
    ax1: f32,
    ay1: f32,
    f0_1: f32,
    ax2: f32,
    ay2: f32,
    f0_2: f32,
    p_skin: f32,
    p_body: f32,
    single_light: bool,
    use_qmc: bool,
    px_f: vec2<f32>,
    spp: u32,
    firefly_cap: f32,
    rng: ptr<function, u32>,
) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    let pick = pcg_next(rng) & 1u;
    let l_start = select(0u, pick, single_light);
    let l_end = select(2u, pick + 1u, single_light);
    let l_weight = select(1.0, 2.0, single_light);
    for (var li = l_start; li < l_end; li++) {
        let q = u_real.lights[li];
        var uv_l = vec2<f32>(rand01(rng), rand01(rng));
        if (use_qmc) {
            uv_l = r2_sample(px_f, spp, 23.7 + f32(li) * 17.6);
        }
        let rx = uv_l.x * 2.0 - 1.0;
        let ry = uv_l.y * 2.0 - 1.0;
        let lpt = q.pos_hw.xyz + q.u_hh.xyz * (rx * q.pos_hw.w) + q.v_area.xyz * (ry * q.u_hh.w);
        let to_l = lpt - p;
        let dist2 = dot(to_l, to_l);
        let dist = sqrt(dist2);
        let l = to_l / max(dist, 1e-6);
        let cos_s = dot(n, l);
        let cos_l = dot(q.n_pad.xyz, -l);
        if (cos_s <= 1e-4 || cos_l <= 1e-4) {
            continue;
        }
        let sh_bias = select(
            0.085 + 0.075 * (1.0 - max(abs(dot(bias_n, l)), 0.0)),
            0.018 + 0.018 * (1.0 - max(abs(dot(bias_n, l)), 0.0)),
            USE_ANALYTIC_BEADS,
        );
        if (trace_scene_any(p + bias_n * sh_bias, l, max(dist - sh_bias - 0.02, 0.01))) {
            continue;
        }
        let ll = vec3<f32>(dot(l, t), dot(l, b), cos_s);
        var pdf_bsdf = 0.0;
        let brdf_cos = eval_pla_dual_bsdf_pdf(
            vl, ll, albedo, spec_ao, ax1, ay1, f0_1, ax2, ay2, f0_2, p_skin, p_body, &pdf_bsdf,
        );
        if (pdf_bsdf <= 1e-6) {
            continue;
        }
        let pdf_light = dist2 / max(cos_l * q.v_area.w, 1e-5);
        let w = power_mis(pdf_light, pdf_bsdf);
        sum += min((q.emission.xyz * brdf_cos * (w * l_weight)) / pdf_light, vec3<f32>(firefly_cap));
    }
    return sum;
}

@compute @workgroup_size(8, 8, 1)
fn cs_pathtrace(@builtin(global_invocation_id) gid: vec3<u32>) {
    let px_u = pt.tile_rect.xy + gid.xy;
    if (px_u.x >= pt.tile_rect.z || px_u.y >= pt.tile_rect.w) {
        return;
    }
    if (px_u.x >= pt.dims_sample.x || px_u.y >= pt.dims_sample.y) {
        return;
    }
    let spp = pt.dims_sample.z;
    let max_bounces = pt.dims_sample.w;
    let px_i = vec2<i32>(px_u);
    let aperture = pt.cam_pos_aperture.w;
    var prev_rgba = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    if (spp > 0u) {
        prev_rgba = textureLoad(accum_read, px_i, 0);
        // Lossless adaptive early-out: once 8 (or 16 with DoF) stratified R2 samples
        // all missed geometry and hit the deterministic studio backdrop (alpha == 0),
        // skip BVH traversal for this pixel so GPU cores focus on model & plate rays.
        let bg_skip_spp = select(8u, 16u, aperture > 0.0);
        if (prev_rgba.a < -0.5 || (spp >= bg_skip_spp && prev_rgba.a < 0.5)) {
            textureStore(accum_write, px_i, prev_rgba);
            return;
        }
    }
    var rng = (px_u.y * pt.dims_sample.x + px_u.x) * 1973u + spp * 9277u + 26699u;
    let _warm = pcg_next(&rng);

    // 1. Stratified R2 sub-pixel AA jitter + physical thin-lens macro Depth of Field.
    let dims_f = vec2<f32>(pt.dims_sample.xy);
    let px_f = vec2<f32>(px_u);
    let jit = r2_sample(px_f, spp, 0.0);
    let uv = (px_f + vec2<f32>(0.5 + tent_warp(jit.x), 0.5 + tent_warp(jit.y))) / dims_f;
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, (1.0 - uv.y) * 2.0 - 1.0, 1.0, 1.0); // Reversed-Z near = 1
    let wn = pt.inv_view_proj * ndc;
    var ray_orig = pt.cam_pos_aperture.xyz;
    var ray_dir = normalize(wn.xyz / wn.w - ray_orig);
    if (aperture > 0.0) {
        let focal_pt = ray_orig + ray_dir * pt.cam_right_focus.w;
        let lu = r2_sample(px_f, spp, 11.3);
        let lens = sample_disk_concentric(lu.x, lu.y) * aperture;
        ray_orig += pt.cam_right_focus.xyz * lens.x + pt.cam_up_pad.xyz * lens.y;
        ray_dir = normalize(focal_pt - ray_orig);
    }

    let pla_col = u_real.filament_color_rough.xyz;
    let pla_rough = u_real.filament_color_rough.w;
    let pla_sss = u_real.filament_sss_ior.xyz;
    let pla_ior = u_real.filament_sss_ior.w;
    let pla_aniso = u_real.params.x;

    var radiance = vec3<f32>(0.0);
    var throughput = vec3<f32>(1.0);
    var prev_pdf_bsdf = 1.0;
    var prev_was_sss = false;
    var hit_geo = 0.0;

    for (var bounce = 0u; bounce < max_bounces; bounce++) {
        let is_primary = bounce == 0u;
        let hit = trace_scene(ray_orig, ray_dir, INF_T, is_primary, false);

        // Check indirect hits against the 2 analytic area softboxes (MIS).
        if (!is_primary) {
            var best_lt = hit.t;
            var hit_light = -1;
            for (var li = 0u; li < 2u; li++) {
                let tl = intersect_quad(ray_orig, ray_dir, u_real.lights[li], best_lt);
                if (tl < best_lt) {
                    best_lt = tl;
                    hit_light = i32(li);
                }
            }
            if (hit_light >= 0) {
                let q = u_real.lights[u32(hit_light)];
                let cos_l = max(dot(q.n_pad.xyz, -ray_dir), 1e-5);
                let pdf_light = (best_lt * best_lt) / max(cos_l * q.v_area.w, 1e-5);
                let w = select(power_mis(prev_pdf_bsdf, pdf_light), 1.0, prev_was_sss);
                radiance += throughput * min(q.emission.xyz * w, vec3<f32>(12.0));
                break;
            }
        }

        if (hit.kind == 0u) {
            if (is_primary) {
                radiance = eval_studio_backdrop(uv);
                if (spp == 0u) {
                    let px_tan0 = select(0.001, pt.cam_up_pad.w, pt.cam_up_pad.w > 0.0);
                    let cam_d = length(pt.cam_pos_aperture.xyz - u_real.scene_center_rad.xyz) + u_real.scene_center_rad.w + 220.0;
                    let pad = max(px_tan0 * 3.0 * cam_d, 0.5) + aperture * 3.0;
                    var near_scene = false;
                    if (abs(ray_dir.z) > 1e-6) {
                        let tp0 = (u_real.params.y - ray_orig.z) / ray_dir.z;
                        if (tp0 > 1e-4) {
                            let hp0 = ray_orig.xy + ray_dir.xy * tp0;
                            if (hp0.x >= -pad && hp0.x <= 220.0 + pad && hp0.y >= -pad && hp0.y <= 220.0 + pad) {
                                near_scene = true;
                            }
                        }
                    }
                    if (!near_scene && pt.flags.x != 0u) {
                        let r0 = bvh_nodes[0u];
                        let inv0 = safe_inv_dir(ray_dir);
                        let oi0 = ray_orig * inv0;
                        let pv = vec3<f32>(pad);
                        if (intersect_aabb(oi0, inv0, vec3<f32>(r0.min_x, r0.min_y, r0.min_z) - pv, vec3<f32>(r0.max_x, r0.max_y, r0.max_z) + pv, INF_T) < INF_T) {
                            near_scene = true;
                        }
                    }
                    if (!near_scene) {
                        hit_geo = -1.0;
                    }
                }
            } else {
                radiance += throughput * min(eval_studio_env(ray_dir), vec3<f32>(8.0));
            }
            break;
        }
        hit_geo = 1.0;

        let p = ray_orig + ray_dir * hit.t;
        let v = -ray_dir;
        var n = vec3<f32>(0.0, 0.0, 1.0);
        var bias_n = vec3<f32>(0.0, 0.0, 1.0);
        var t_hint = vec3<f32>(1.0, 0.0, 0.0);
        var albedo = pla_col;
        var spec_tint = vec3<f32>(1.0);
        var rough = pla_rough;
        var aniso = 0.0;
        var ior = pla_ior;

        if (hit.kind == 1u && USE_ANALYTIC_BEADS) {
            var n_raw = vec3<f32>(0.0, 0.0, 1.0);
            var macro_n_b = vec3<f32>(0.0, 0.0, 1.0);
            var pv = 0.0;
            var rz = 0.102;
            eval_bead_surface(p, hit.tri_idx, &n_raw, &macro_n_b, &t_hint, &pv, &rz);
            let moisture = u_real.defect_a.y;
            if (!is_primary) {
                n = macro_n_b;
                bias_n = macro_n_b;
                rough = clamp(max(pla_rough, 0.30), 0.30, 0.92);
                aniso = 0.0;
            } else {
                // Exact analytical C^1 elliptic-capsule surface normal with
                // smooth Nyquist vertical-curvature filtering + Toksvig AA.
                let px_tan = select(0.001, pt.cam_up_pad.w, pt.cam_up_pad.w > 0.0);
                let px_mm = (hit.t * px_tan) / max(abs(dot(macro_n_b, v)), 0.30);
                let bead_h = max(rz * 2.0, 0.08);
                let n_rate_b = px_mm / bead_h;
                let relief_b = smoothstep(1.85, 0.28, n_rate_b);
                let n_filt = mix(macro_n_b, n_raw, relief_b);
                n = n_filt * inverseSqrt(max(dot(n_filt, n_filt), 1e-12));
                // Offset shadow/bounce rays outward along macro_n_b so rays
                // originating inside a layer weld groove clear the bead above.
                bias_n = macro_n_b;

                // Pronounced physical inter-layer weld-seam micro-AO: concave pinch between
                // stacked 0.2mm beads traps light (deeper on underside ns.z < 0,
                // brighter glossy crown on bead crest), faded cleanly past Nyquist.
                let wall_factor = clamp(1.0 - abs(macro_n_b.z) * 0.9, 0.0, 1.0);
                let groove_pow = pv * sqrt(max(pv, 0.0));
                let under_bias = select(0.88, 1.52, n_raw.z < 0.0);
                let seam_ao = 1.0 - clamp(groove_pow * under_bias * 0.72 * wall_factor * relief_b, 0.0, 0.78);
                // Physical downward-facing underside hull occlusion near the dark PEI bed.
                let z_above_bed = max(p.z - u_real.params.y, 0.0);
                let down_t = smoothstep(0.05, -0.50, macro_n_b.z);
                let bed_prox = mix(0.42, 1.0, smoothstep(0.0, 14.0, z_above_bed));
                let under_ao = mix(1.0, 0.18 * bed_prox, down_t);
                // Real-world per-layer extrusion micro-variation so stacked layers read
                // unmistakably like a tactile FDM CoreXY print.
                let layer_id = floor(z_above_bed / bead_h);
                let layer_jit = fract(sin(layer_id * 127.1 + 31.7) * 43758.5453) - 0.5;
                // Vivid lipstick-crimson PLA headroom (matches #D2222A printed PLA under studio key).
                albedo = vec3<f32>(albedo.r * 1.31, albedo.g * 1.21, albedo.b * 1.21)
                    * seam_ao * under_ao * (1.0 + layer_jit * 0.068 * relief_b);
                spec_tint = vec3<f32>(mix(1.0, seam_ao, 0.80) * mix(1.0, under_ao, 0.50));

                let crown_gloss = (1.0 - groove_pow) * wall_factor * relief_b * 0.042;
                let base_r = max(pla_rough - crown_gloss, 0.09) + 0.24 * groove_pow * relief_b + layer_jit * 0.034 * relief_b;
                let toksvig_var = min(n_rate_b * n_rate_b * 0.055, 0.11) * (1.0 - relief_b);
                rough = clamp(sqrt(base_r * base_r + toksvig_var), 0.12, 0.92);
                aniso = pla_aniso;
                let ringing = u_real.defect_a.w;
                let under = u_real.defect_b.y;
                if (moisture > 0.001 || ringing > 0.001 || under > 0.001) {
                    let hz = max(p.z - u_real.params.y, 0.0);
                    let detail_fade = smoothstep(1.8, 0.16, px_mm);
                    let t_xy_raw = vec3<f32>(n.y, -n.x, 0.0);
                    let t_xy_len = length(t_xy_raw);
                    let t_xy = select(vec3<f32>(1.0, 0.0, 0.0), t_xy_raw / t_xy_len, t_xy_len > 1e-4);
                    var np = n;
                    if (moisture > 0.001) {
                        let bub_g = noise3d(p * 2.4);
                        let bub = bub_g.x;
                        let coarse = noise3(p * 0.65 + vec3<f32>(4.1, 1.7, 9.3));
                        let pit_raw = noise3(p * 4.8 + vec3<f32>(11.3, 3.7, 5.1));
                        let pit = smoothstep(0.74 - moisture * 0.14, 0.90 - moisture * 0.08, pit_raw) * moisture;
                        let rim = smoothstep(0.62 - moisture * 0.10, 0.74 - moisture * 0.14, pit_raw) * (1.0 - pit) * moisture;
                        rough = min(rough + moisture * (0.40 + 0.24 * bub) * (0.65 + 0.35 * coarse), 0.95);
                        aniso *= (1.0 - moisture * 0.85);
                        let foam_ext = smoothstep(0.70, 1.0, moisture);
                        albedo = mix(albedo, vec3<f32>(0.54, 0.095, 0.105), foam_ext * smoothstep(0.45, 0.85, bub) * 0.22);
                        albedo *= 1.0 - pit * 0.68 + rim * 0.08;
                        if (detail_fade > 0.01) {
                            let bx = dot(bub_g.yzw, t_xy);
                            let bz = bub_g.w;
                            np += (t_xy * bx + vec3<f32>(0.0, 0.0, bz)) * (moisture * 0.18 * detail_fade);
                        }
                    }
                    if (ringing > 0.001) {
                        let wall_mask = clamp(1.0 - abs(n.z), 0.0, 1.0);
                        let wx = sin(p.x * 13.5) * exp(-fract(abs(p.y) * 0.11) * 2.2);
                        let wy = sin(p.y * 13.5) * exp(-fract(abs(p.x) * 0.11) * 2.2);
                        let lid = floor(hz * 5.0);
                        let zb = fract(sin(lid * 37.2) * 43758.5) - 0.5;
                        np += t_xy * ((wx + wy) * ringing * wall_mask * 0.11 * detail_fade);
                        np += vec3<f32>(0.0, 0.0, zb * ringing * 0.07);
                    }
                    if (under > 0.001) {
                        let band = smoothstep(0.52, 0.90, noise1(hz * 0.35));
                        let starve_n = noise3(vec3<f32>(p.x * 0.45, p.y * 0.45, hz * 5.2));
                        let starve = smoothstep(0.68 - under * 0.28, 0.92 - under * 0.18, starve_n * (0.65 + 0.55 * band)) * under;
                        albedo *= 1.0 - starve * 0.58;
                        rough = mix(rough, 0.88, starve);
                        np += vec3<f32>(0.0, 0.0, sin(hz * 31.4159) * starve * 0.26 * detail_fade);
                    }
                    n = normalize(np);
                }
            }
        } else if (hit.kind == 1u) {
            let v0 = verts[indices[hit.tri_idx * 3u + 0u]];
            let v1 = verts[indices[hit.tri_idx * 3u + 1u]];
            let v2 = verts[indices[hit.tri_idx * 3u + 2u]];
            let w0 = 1.0 - hit.bary.x - hit.bary.y;
            let n0 = decode_oct(v0.n_oct);
            let n1 = decode_oct(v1.n_oct);
            let n2 = decode_oct(v2.n_oct);
            let n_lin = n0 * w0 + n1 * hit.bary.x + n2 * hit.bary.y;
            let n_raw = n_lin * inverseSqrt(max(dot(n_lin, n_lin), 1e-12));
            n = n_raw;
            bias_n = n_raw;
            t_hint = normalize(decode_oct(v0.t_oct) * w0 + decode_oct(v1.t_oct) * hit.bary.x + decode_oct(v2.t_oct) * hit.bary.y);
            let pv0 = unpack2x16snorm(v0.v_mat).x;
            let pv1 = unpack2x16snorm(v1.v_mat).x;
            let pv2 = unpack2x16snorm(v2.v_mat).x;
            let pv = abs(pv0 * w0 + pv1 * hit.bary.x + pv2 * hit.bary.y);
            let mat_id = v0.v_mat >> 16u;
            let moisture = u_real.defect_a.y;
            if (mat_id == 3u) {
                // Stretched stringing wisp: glossy & brighter translucent crimson.
                albedo = mix(pla_col, vec3<f32>(0.68, 0.045, 0.055), 0.35);
                rough = 0.14;
                aniso = 0.45;
            } else if (mat_id == 4u) {
                // Ooze blob / steam-pop zit / Z-seam scar.
                rough = mix(0.24, 0.74, moisture);
                aniso = 0.0;
            } else if (!is_primary) {
                // Indirect bounce fast path: skip dual-basis triangle normal-gradient
                // math and procedural defect micro-relief (invisible past bounce 0),
                // and apply path-space roughness regularization to suppress glossy fireflies.
                n = n_raw;
                bias_n = n_raw;
                rough = clamp(max(pla_rough, 0.28), 0.28, 0.92);
                aniso = 0.0;
            } else {
                // Analytic Nyquist bead-normal AA (mirrors commit 724f97d in
                // `swept_v2.wgsl` and `realistic_v2.wgsl`): 4-sided swept beads
                // swing ±62° across one ~0.22 mm layer, which beats into wood-grain
                // Moire below ~4 px/layer even at 128 spp. Blend `n_raw` -> `macro_n`
                // using the exact dual-basis triangle normal gradient * pixel footprint,
                // widen roughness (Toksvig), and bias rays along `macro_n`.
                let p0 = vec3<f32>(v0.px, v0.py, v0.pz);
                let e1 = vec3<f32>(v1.px, v1.py, v1.pz) - p0;
                let e2 = vec3<f32>(v2.px, v2.py, v2.pz) - p0;
                let g = cross(e1, e2);
                let g2 = dot(g, g);
                var geo_n = select(n_raw, g * inverseSqrt(max(g2, 1e-12)), g2 > 1e-12);
                if (dot(geo_n, n_raw) < 0.0) {
                    geo_n = -geo_n;
                }
                // Dampen per-bead ±62° Z-swing without hard-zeroing Z on overhanging
                // curved hulls (prevents concentric wood-grain contour bands on the bow).
                let damp_n_raw = vec3<f32>(n_lin.x, n_lin.y, n_lin.z * 0.28);
                let dn2 = dot(damp_n_raw, damp_n_raw);
                let wall_n = select(geo_n, damp_n_raw * inverseSqrt(max(dn2, 1e-12)), dn2 > 1e-10);
                let is_flat_cap = smoothstep(0.82, 0.95, abs(geo_n.z));
                let macro_mix = mix(wall_n, geo_n, is_flat_cap);
                let macro_n = macro_mix * inverseSqrt(max(dot(macro_mix, macro_mix), 1e-12));
                var n_grad_sq = 1e6;
                if (g2 > 1e-12) {
                    let inv_g2 = 1.0 / g2;
                    let grad_u = cross(e2, g) * inv_g2;
                    let grad_v = cross(g, e1) * inv_g2;
                    let dn1 = n1 - n0;
                    let dn2 = n2 - n0;
                    let gnx = dn1.x * grad_u + dn2.x * grad_v;
                    let gny = dn1.y * grad_u + dn2.y * grad_v;
                    let gnz = dn1.z * grad_u + dn2.z * grad_v;
                    n_grad_sq = dot(gnx, gnx) + dot(gny, gny) + dot(gnz, gnz);
                }
                let px_tan = select(0.001, pt.cam_up_pad.w, pt.cam_up_pad.w > 0.0);
                let px_mm = (hit.t * px_tan) / max(abs(dot(geo_n, v)), 0.30);
                let n_var = n_grad_sq * px_mm * px_mm;
                let n_rate = sqrt(max(n_var, 0.0));
                let relief = smoothstep(0.55, 0.10, n_rate) * 0.65;
                let n_blend = mix(macro_n, n_raw, relief);
                n = n_blend * inverseSqrt(max(dot(n_blend, n_blend), 1e-12));
                // Combine macro_n and actual geometric normal so bounce/shadow offsets
                // always clear the hit triangle even on steep curved overhangs.
                let bn = macro_n + geo_n;
                let bn2 = dot(bn, bn);
                bias_n = select(geo_n, bn * inverseSqrt(max(bn2, 1e-12)), bn2 > 1e-8);

                // Subtle thermal weld-seam roughness (faded past Nyquist) + Toksvig AA.
                let base_r = pla_rough + 0.08 * pv * pv * pv * pv * relief;
                rough = clamp(sqrt(base_r * base_r + min(n_var * 0.12, 0.18)), 0.14, 0.92);
                aniso = pla_aniso;
                let ringing = u_real.defect_a.w;
                let under = u_real.defect_b.y;
                if (moisture > 0.001 || ringing > 0.001 || under > 0.001) {
                    let hz = max(p.z - u_real.params.y, 0.0);
                    let detail_fade = select(0.0, smoothstep(1.8, 0.16, px_mm), is_primary);
                    let t_xy_raw = vec3<f32>(n.y, -n.x, 0.0);
                    let t_xy_len = length(t_xy_raw);
                    let t_xy = select(vec3<f32>(1.0, 0.0, 0.0), t_xy_raw / t_xy_len, t_xy_len > 1e-4);
                    var np = n;
                    if (moisture > 0.001) {
                        // Pre-extrusion trapped moisture flashes to steam in the nozzle:
                        // rough/matte micro-foamed surface + burst steam-pop craters/pits.
                        // Slight foamy pale tint appears ONLY at extreme moisture (> 0.70).
                        let bub_g = noise3d(p * 2.4);
                        let bub = bub_g.x;
                        let coarse = noise3(p * 0.65 + vec3<f32>(4.1, 1.7, 9.3));
                        let pit_raw = noise3(p * 4.8 + vec3<f32>(11.3, 3.7, 5.1));
                        let pit = smoothstep(0.74 - moisture * 0.14, 0.90 - moisture * 0.08, pit_raw) * moisture;
                        let rim = smoothstep(0.62 - moisture * 0.10, 0.74 - moisture * 0.14, pit_raw) * (1.0 - pit) * moisture;
                        // Kill filament gloss/anisotropy: wet filament prints matte and sandpapery.
                        rough = min(rough + moisture * (0.40 + 0.24 * bub) * (0.65 + 0.35 * coarse), 0.95);
                        aniso *= (1.0 - moisture * 0.85);
                        // Extreme-only subtle micro-foam pallor (not wet-painted color).
                        let foam_ext = smoothstep(0.70, 1.0, moisture);
                        albedo = mix(albedo, vec3<f32>(0.54, 0.095, 0.105), foam_ext * smoothstep(0.45, 0.85, bub) * 0.22);
                        albedo *= 1.0 - pit * 0.68 + rim * 0.08;
                        if (detail_fade > 0.01) {
                            let bx = dot(bub_g.yzw, t_xy);
                            let bz = bub_g.w;
                            np += (t_xy * bx + vec3<f32>(0.0, 0.0, bz)) * (moisture * 0.18 * detail_fade);
                        }
                    }
                    if (ringing > 0.001) {
                        let wall_mask = clamp(1.0 - abs(n.z), 0.0, 1.0);
                        let wx = sin(p.x * 13.5) * exp(-fract(abs(p.y) * 0.11) * 2.2);
                        let wy = sin(p.y * 13.5) * exp(-fract(abs(p.x) * 0.11) * 2.2);
                        let lid = floor(hz * 5.0);
                        let zb = fract(sin(lid * 37.2) * 43758.5) - 0.5;
                        np += t_xy * ((wx + wy) * ringing * wall_mask * 0.11 * detail_fade);
                        np += vec3<f32>(0.0, 0.0, zb * ringing * 0.07);
                    }
                    if (under > 0.001) {
                        let band = smoothstep(0.52, 0.90, noise1(hz * 0.35));
                        let starve_n = noise3(vec3<f32>(p.x * 0.45, p.y * 0.45, hz * 5.2));
                        let starve = smoothstep(0.68 - under * 0.28, 0.92 - under * 0.18, starve_n * (0.65 + 0.55 * band)) * under;
                        albedo *= 1.0 - starve * 0.58;
                        rough = mix(rough, 0.88, starve);
                        np += vec3<f32>(0.0, 0.0, sin(hz * 31.4159) * starve * 0.26 * detail_fade);
                    }
                    n = normalize(np);
                }
            }
        } else if (hit.kind == 2u) {
            let px_tan_p = select(0.001, pt.cam_up_pad.w, pt.cam_up_pad.w > 0.0);
            let px_mm_p = (hit.t * px_tan_p) / max(abs(v.z), 0.25);
            var pei_ao = 1.0;
            var pei_ior = 1.66;
            var chunk_v = vec2<f32>(0.0);
            if (is_primary) {
                n = pei_plate_surface(p.xy, px_mm_p, &rough, &pei_ao, &pei_ior, &chunk_v);
            } else {
                // Indirect bounces skip Voronoi and use macro PEI roughness.
                n = vec3<f32>(0.0, 0.0, 1.0);
                rough = 0.34;
                chunk_v = pei_chunk_variance(p.xy);
            }
            bias_n = vec3<f32>(0.0, 0.0, 1.0);
            let edge_d = min(min(p.x, 220.0 - p.x), min(p.y, 220.0 - p.y));
            let edge_fade = smoothstep(0.0, 1.8, edge_d);
            let chunk_scale = 1.0 + chunk_v.x * 0.08; // +/-4% larger-chunk brightness/thickness variance
            let macro_var = (0.96 + 0.04 * sin(p.x * 0.07) * cos(p.y * 0.06)) * chunk_scale;
            // Deep golden-yellow Ultem PEI internal scatter inside the barely translucent coat.
            albedo = vec3<f32>(0.0155, 0.0134, 0.0092) * pei_ao * macro_var * mix(0.40, 1.0, edge_fade);
            ior = pei_ior;
            // Store barely-translucent yellow-gold PEI transmission over the silver
            // spring-steel sheet (low R+G absorption, strong B absorption -> luminous gold;
            // +/-4% optical thickness variance across 5-10mm powder-coat chunks).
            let cos_path = max(abs(v.z), 0.25);
            let coat_thick = 1.0 + chunk_v.y * 0.09;
            let pei_amber_trans = exp(-vec3<f32>(0.31, 0.48, 1.00) * ((0.38 + 0.28 / cos_path) * coat_thick));
            let silver_steel = vec3<f32>(0.88, 0.90, 0.93);
            spec_tint = silver_steel * pei_amber_trans * (0.22 * pei_ao * macro_var * mix(0.45, 1.0, edge_fade));
            let glow_fw = select(0.35, max(px_mm_p * 0.85, 0.14), is_primary);
            radiance += throughput * eval_pei_edge_glow(p.xy, glow_fw, rough) * select(0.45, 1.0, is_primary);
        } else {
            let bc = u_real.bounce[hit.kind - 3u];
            n = bc.n_pad.xyz;
            bias_n = n;
            albedo = bc.emission.xyz;
            rough = 0.96;
            ior = 1.08;
        }

        if (dot(n, v) < 0.0) {
            n = -n;
        }
        if (dot(bias_n, v) < 0.0) {
            bias_n = -bias_n;
        }
        var t_vec = vec3<f32>(0.0);
        var b_vec = vec3<f32>(0.0);
        make_basis(n, t_hint, &t_vec, &b_vec);
        let vl = vec3<f32>(dot(v, t_vec), dot(v, b_vec), max(dot(v, n), 1e-4));

        let aspect = sqrt(1.0 - 0.85 * aniso);
        let alpha = max(rough * rough, 0.004);
        let ax = alpha / aspect;
        let ay = alpha * aspect;
        let r0_ior = (ior - 1.0) / (ior + 1.0);
        let f0 = r0_ior * r0_ior;
        let spec_prob = clamp(f_schlick(vl.z, f0) * 2.0 + 0.12, 0.12, 0.90);

        // Next-Event Estimation (both lights on first 2 bounces, 1 stochastic light deeper).
        let firefly_cap = select(8.0, 12.0, is_primary);
        if (hit.kind == 2u) {
            // Underneath silver spring-steel sheet is macroscopically flat; passing through
            // the thin bumped PEI layer gently refracts/scatters the steel reflection.
            let n_steel = normalize(vec3<f32>(n.x * 0.30, n.y * 0.30, 1.0));
            var t_steel = vec3<f32>(0.0);
            var b_steel = vec3<f32>(0.0);
            make_basis(n_steel, vec3<f32>(1.0, 0.0, 0.0), &t_steel, &b_steel);
            let a_coat = alpha;
            let a_steel = 0.095; // rough_steel ~ 0.31 (subtle, softly scattered boat reflection through PEI)
            let p_coat = 0.52;
            let p_steel = 0.34;
            let p_diff = 1.0 - p_coat - p_steel;

            radiance += throughput * sample_direct_lights_pei(
                p, v, n, t_vec, b_vec, n_steel, t_steel, b_steel, bias_n,
                albedo, a_coat, f0, a_steel, spec_tint, p_coat, p_steel,
                bounce >= 1u, is_primary, px_f, spp, firefly_cap, &rng,
            );

            let choice_p = rand01(&rng);
            var u1_p = rand01(&rng);
            var u2_p = rand01(&rng);
            if (is_primary) {
                let qmc_bsdf = r2_sample(px_f, spp, 59.1);
                u1_p = qmc_bsdf.x;
                u2_p = qmc_bsdf.y;
            }
            let f_coat_v = f_schlick(vl.z, f0);
            let trans_top = 1.0 - f_coat_v;
            var out_dir = vec3<f32>(0.0, 0.0, 1.0);
            if (choice_p < p_coat) {
                let hl = sample_ggx_vndf(vl, a_coat, a_coat, u1_p, u2_p);
                let ll = reflect(-vl, hl);
                if (ll.z <= 1e-4) { break; }
                let vdh = max(dot(vl, hl), 1e-5);
                let lam_v = lambda_ggx(vl, a_coat, a_coat);
                let lam_l = lambda_ggx(ll, a_coat, a_coat);
                let g1_v = 1.0 / (1.0 + lam_v);
                let g2 = 1.0 / (1.0 + lam_v + lam_l);
                let fc = f_schlick(vdh, f0);
                throughput *= ((fc * (g2 / g1_v)) / p_coat) * vec3<f32>(1.0, 0.96, 0.85);
                out_dir = normalize(t_vec * ll.x + b_vec * ll.y + n * ll.z);
            } else if (choice_p < p_coat + p_steel) {
                let vl_s = vec3<f32>(dot(v, t_steel), dot(v, b_steel), max(dot(v, n_steel), 1e-4));
                let hl_s = sample_ggx_vndf(vl_s, a_steel, a_steel, u1_p, u2_p);
                let ll_s = reflect(-vl_s, hl_s);
                if (ll_s.z <= 1e-4) { break; }
                let vdh_s = max(dot(vl_s, hl_s), 1e-5);
                let lam_vs = lambda_ggx(vl_s, a_steel, a_steel);
                let lam_ls = lambda_ggx(ll_s, a_steel, a_steel);
                let g1_vs = 1.0 / (1.0 + lam_vs);
                let g2_s = 1.0 / (1.0 + lam_vs + lam_ls);
                let fs = f_schlick(vdh_s, 0.64);
                throughput *= ((fs * (g2_s / g1_vs)) / p_steel) * (trans_top * spec_tint);
                out_dir = normalize(t_steel * ll_s.x + b_steel * ll_s.y + n_steel * ll_s.z);
            } else {
                let ll = sample_cosine_hemi(u1_p, u2_p);
                throughput *= (trans_top / p_diff) * albedo;
                out_dir = normalize(t_vec * ll.x + b_vec * ll.y + n * ll.z);
            }
            if (dot(out_dir, bias_n) <= 1e-4) { break; }
            let mix_pdf = eval_pei_dual_pdf_only(
                v, out_dir, n, t_vec, b_vec, n_steel, t_steel, b_steel,
                a_coat, a_steel, p_coat, p_steel,
            );
            prev_pdf_bsdf = max(mix_pdf, 1e-4);
            prev_was_sss = false;
            ray_orig = p + bias_n * select(0.085, 0.045, USE_ANALYTIC_BEADS);
            ray_dir = out_dir;
            if (bounce >= 1u) {
                let rr_p = clamp(max(throughput.r, max(throughput.g, throughput.b)), 0.06, 0.95);
                if (rand01(&rng) > rr_p) { break; }
                throughput /= rr_p;
            }
            continue;
        }

        // Dual-lobe dielectric PLA path (frozen glossy anisotropic skin + broad satin bulk)
        let is_pla_dual = (hit.kind == 1u && is_primary);
        let pla_spec_ao = spec_tint.x;
        let r_skin = clamp(rough * 0.42, 0.072, 0.20);
        let a_skin = max(r_skin * r_skin, 0.006);
        let asp_skin = sqrt(1.0 - 0.85 * clamp(aniso * 1.45, 0.0, 0.72));
        let ax1 = a_skin / asp_skin;
        let ay1 = a_skin * asp_skin;
        let r_body = clamp(rough * 1.55, 0.26, 0.76);
        let a_body = max(r_body * r_body, 0.035);
        let asp_body = sqrt(1.0 - 0.85 * (aniso * 0.40));
        let ax2 = a_body / asp_body;
        let ay2 = a_body * asp_body;
        let f_skin_v = f_schlick(vl.z, f0);
        let p_skin = clamp(0.14 + f_skin_v * 1.15, 0.14, 0.42);
        let p_body = clamp(0.14 + f_skin_v * 0.90, 0.14, 0.34);

        if (is_pla_dual) {
            radiance += throughput * sample_direct_lights_pla(
                p, n, bias_n, t_vec, b_vec, vl, albedo, pla_spec_ao,
                ax1, ay1, f0, ax2, ay2, f0, p_skin, p_body,
                bounce >= 2u, is_primary, px_f, spp, firefly_cap, &rng,
            );
        } else {
            radiance += throughput * sample_direct_lights(
                p, n, bias_n, t_vec, b_vec, vl, albedo, spec_tint, ax, ay, f0, spec_prob,
                bounce >= 2u, is_primary, px_f, spp, firefly_cap, &rng,
            );
        }

        // Indirect bounce sampling: GGX VNDF specular vs diffuse / Random-Walk SSS.
        // Use Cranley-Patterson R2 QMC on bounce 0 for faster low-SPP convergence.
        let choice = rand01(&rng);
        var u1 = rand01(&rng);
        var u2 = rand01(&rng);
        if (is_primary) {
            let qmc_bsdf = r2_sample(px_f, spp, 59.1);
            u1 = qmc_bsdf.x;
            u2 = qmc_bsdf.y;
        }
        let active_spec_prob = select(spec_prob, p_skin + p_body, is_pla_dual);
        if (choice < active_spec_prob) {
            if (is_pla_dual) {
                let pick_skin = choice < p_skin;
                let cur_ax = select(ax2, ax1, pick_skin);
                let cur_ay = select(ay2, ay1, pick_skin);
                let hl = sample_ggx_vndf(vl, cur_ax, cur_ay, u1, u2);
                let ll = reflect(-vl, hl);
                if (ll.z <= 1e-4) { break; }
                let vdh = max(dot(vl, hl), 1e-5);
                let lam_v = lambda_ggx(vl, cur_ax, cur_ay);
                let lam_l = lambda_ggx(ll, cur_ax, cur_ay);
                let g1_v = 1.0 / (1.0 + lam_v);
                let g2 = 1.0 / (1.0 + lam_v + lam_l);
                let f = f_schlick(vdh, f0);
                let lobe_w = select(0.44 * (1.0 - 0.56 * f) / p_body, 0.56 / p_skin, pick_skin);
                throughput *= (f * (g2 / g1_v) * lobe_w) * pla_spec_ao;
                let mix_pdf_p = eval_pla_dual_pdf_only(
                    vl, ll, ax1, ay1, ax2, ay2, p_skin, p_body,
                );
                prev_pdf_bsdf = max(mix_pdf_p, 1e-4);
                prev_was_sss = false;
                ray_orig = p + bias_n * select(0.085, 0.025, USE_ANALYTIC_BEADS);
                ray_dir = normalize(t_vec * ll.x + b_vec * ll.y + n * ll.z);
            } else {
                let hl = sample_ggx_vndf(vl, ax, ay, u1, u2);
                let ll = reflect(-vl, hl);
                if (ll.z <= 1e-4) {
                    break;
                }
                let vdh = max(dot(vl, hl), 1e-5);
                let lam_v = lambda_ggx(vl, ax, ay);
                let lam_l = lambda_ggx(ll, ax, ay);
                let g1_v = 1.0 / (1.0 + lam_v);
                let g2 = 1.0 / (1.0 + lam_v + lam_l);
                let f = f_schlick(vdh, f0);
                throughput *= ((f * (g2 / g1_v)) / spec_prob) * spec_tint;
                let d = d_ggx_aniso(hl, ax, ay);
                let pdf_spec = (g1_v * d) / max(4.0 * vl.z, 1e-6);
                prev_pdf_bsdf = mix(ll.z / PI, pdf_spec, spec_prob);
                prev_was_sss = false;
                ray_orig = p + bias_n * select(0.085, 0.025, USE_ANALYTIC_BEADS);
                ray_dir = normalize(t_vec * ll.x + b_vec * ll.y + n * ll.z);
            }
        } else {
            let f_dielec = f_schlick(vl.z, f0);
            let trans_bulk = select(
                1.0 - f_dielec,
                (1.0 - 0.56 * f_dielec) * (1.0 - 0.44 * f_dielec),
                is_pla_dual,
            );
            let diff_weight = trans_bulk / max(1.0 - active_spec_prob, 0.05);
            // Physical Snell-Refracted Volumetric Random-Walk SSS inside printed filament beads
            // (forward-scattering HG phase + energy-conserving crimson pigment absorption).
            if (hit.kind == 1u && bounce <= 1u && rand01(&rng) < 0.24) {
                let sss_origin = p - bias_n * 0.020;
                // Snell refraction into IOR 1.51 PLA blended with micro-surface scatter.
                let refr = refract(-v, n, 1.0 / max(ior, 1.01));
                let in_l = sample_cosine_hemi(u1, u2);
                let hemi_in = normalize(t_vec * in_l.x + b_vec * in_l.y - n * in_l.z);
                var sp = sss_origin;
                var sd = select(hemi_in, normalize(mix(refr, hemi_in, 0.35)), dot(refr, refr) > 0.01);
                let sigma_t = 1.0 / max(pla_sss, vec3<f32>(0.08));
                let ch = pcg_next(&rng) % 3u;
                let st_hero = sigma_t[ch];
                let sss_alb = pow(max(pla_col, vec3<f32>(0.002)), vec3<f32>(0.85));
                // Apply crimson pigment transmittance on entry so thin-bead step-0 exits
                // conserve energy and never artificially brighten deep shadows.
                let entry_pigment = pow(max(pla_col, vec3<f32>(0.004)), vec3<f32>(0.52));
                var sss_tp = vec3<f32>(diff_weight) * entry_pigment;
                var total_dist = 0.0;
                var exited = false;
                var exit_p = p;
                var exit_n = n;
                for (var step = 0u; step < 4u; step++) {
                    let dist = -log(max(1.0 - rand01(&rng), 1e-5)) / st_hero;
                    let eh = trace_mesh(sp, sd, dist, false, true);
                    if (eh.kind == 1u) {
                        total_dist += eh.t;
                        let tr = exp(-sigma_t * eh.t);
                        let pdf_t = (tr.r + tr.g + tr.b) / 3.0;
                        sss_tp *= min(tr / max(pdf_t, 1e-4), vec3<f32>(1.15));
                        let ep = sp + sd * eh.t;
                        var en = vec3<f32>(0.0, 0.0, 1.0);
                        if (USE_ANALYTIC_BEADS) {
                            var _en_raw = vec3<f32>(0.0, 0.0, 1.0);
                            var _et = vec3<f32>(1.0, 0.0, 0.0);
                            var _epv = 0.0;
                            var _erz = 0.102;
                            eval_bead_surface(ep, eh.tri_idx, &_en_raw, &en, &_et, &_epv, &_erz);
                        } else {
                            let ev0 = verts[indices[eh.tri_idx * 3u + 0u]];
                            let ev1 = verts[indices[eh.tri_idx * 3u + 1u]];
                            let ev2 = verts[indices[eh.tri_idx * 3u + 2u]];
                            let ew0 = 1.0 - eh.bary.x - eh.bary.y;
                            let en_lin = decode_oct(ev0.n_oct) * ew0 + decode_oct(ev1.n_oct) * eh.bary.x + decode_oct(ev2.n_oct) * eh.bary.y;
                            let en_raw = en_lin * inverseSqrt(max(dot(en_lin, en_lin), 1e-12));
                            let ep0 = vec3<f32>(ev0.px, ev0.py, ev0.pz);
                            let eg = cross(vec3<f32>(ev1.px, ev1.py, ev1.pz) - ep0, vec3<f32>(ev2.px, ev2.py, ev2.pz) - ep0);
                            let eg2 = dot(eg, eg);
                            var egeo = select(en_raw, eg * inverseSqrt(max(eg2, 1e-12)), eg2 > 1e-12);
                            if (dot(egeo, en_raw) < 0.0) { egeo = -egeo; }
                            let ehxy2 = en_lin.x * en_lin.x + en_lin.y * en_lin.y;
                            let ehz = select(egeo, vec3<f32>(en_lin.x, en_lin.y, 0.0) * inverseSqrt(max(ehxy2, 1e-12)), ehxy2 > 1e-10);
                            let emix = mix(ehz, egeo, smoothstep(0.86, 0.96, abs(egeo.z)));
                            en = emix * inverseSqrt(max(dot(emix, emix), 1e-12));
                        }
                        if (dot(en, sd) < 0.0) {
                            en = -en;
                        }
                        let exit_f = f_schlick(max(dot(en, sd), 1e-4), f0);
                        sss_tp *= (1.0 - exit_f);
                        let exit_eps = select(0.065, 0.015, USE_ANALYTIC_BEADS);
                        exit_p = ep + en * exit_eps;
                        exit_n = en;
                        exited = true;
                        break;
                    }
                    total_dist += dist;
                    let tr = exp(-sigma_t * dist);
                    let pdf_s = dot(sigma_t * tr, vec3<f32>(1.0 / 3.0));
                    sss_tp *= min((sigma_t * tr) / max(pdf_s, 1e-4), vec3<f32>(2.0)) * sss_alb;
                    sp += sd * dist;
                    sd = sample_hg_phase(sd, 0.52, rand01(&rng), rand01(&rng));
                }
                if (!exited) {
                    break;
                }
                // Always apply crimson pigment absorption so thin/overlapping bead
                // exits stay lush ruby-crimson instead of flashing white noise.
                let pigment = mix(pla_col, sss_alb, smoothstep(0.08, 1.0, total_dist) * 0.55);
                throughput *= sss_tp * pigment;
                var et = vec3<f32>(0.0);
                var eb = vec3<f32>(0.0);
                make_basis(exit_n, t_vec, &et, &eb);
                let sss_vl = vec3<f32>(0.0, 0.0, 1.0);
                radiance += throughput * sample_direct_lights(
                    exit_p, exit_n, exit_n, et, eb, sss_vl, vec3<f32>(1.0), vec3<f32>(1.0), 0.5, 0.5, 0.0, 0.0,
                    true, false, px_f, spp, 6.0, &rng,
                );
                let out_l = sample_cosine_hemi(rand01(&rng), rand01(&rng));
                ray_orig = exit_p;
                ray_dir = normalize(et * out_l.x + eb * out_l.y + exit_n * out_l.z);
                prev_pdf_bsdf = out_l.z / PI;
                prev_was_sss = false;
            } else {
                let ll = sample_cosine_hemi(u1, u2);
                throughput *= albedo * diff_weight;
                let h = normalize(vl + ll);
                let g1_v = 1.0 / (1.0 + lambda_ggx(vl, ax, ay));
                let pdf_spec = (g1_v * d_ggx_aniso(h, ax, ay)) / max(4.0 * vl.z, 1e-6);
                prev_pdf_bsdf = mix(ll.z / PI, pdf_spec, spec_prob);
                prev_was_sss = false;
                ray_orig = p + bias_n * select(0.085, 0.045, USE_ANALYTIC_BEADS);
                ray_dir = normalize(t_vec * ll.x + b_vec * ll.y + n * ll.z);
            }
        }

        // Early zero-throughput cutoff + Russian Roulette from bounce 2 onward.
        let max_tp = max(throughput.r, max(throughput.g, throughput.b));
        if (max_tp < 1e-3) {
            break;
        }
        if (bounce >= 2u) {
            let p_surv = clamp(max_tp, 0.05, 0.95);
            if (rand01(&rng) > p_surv) {
                break;
            }
            throughput /= p_surv;
        }
    }

    // Clamp single-sample NaN/Inf/firefly before temporal accumulation.
    let safe_rad = clamp(select(vec3<f32>(0.0), radiance, all(radiance >= vec3<f32>(0.0)) && all(radiance < vec3<f32>(1e6))), vec3<f32>(0.0), vec3<f32>(14.0));
    var out_col = safe_rad;
    var out_hit = hit_geo;
    if (spp > 0u) {
        out_col = mix(prev_rgba.rgb, safe_rad, 1.0 / f32(spp + 1u));
        out_hit = max(prev_rgba.a, hit_geo);
    }
    textureStore(accum_write, px_i, vec4<f32>(out_col, out_hit));
}
