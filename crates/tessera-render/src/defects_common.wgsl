// ============================================================================
// defects_common.wgsl
// Shared 16-byte-aligned DefectUniforms (@group(3) @binding(0)), bitflags,
// deterministic procedural noise (hash, Voronoi, ridged fBM), 2D segment SDF,
// and 3D infill field evaluators for tessera-render.
// ============================================================================

const DEFECT_STRINGING: u32        = 1u << 0u;
const DEFECT_RETRACTION: u32       = 1u << 1u;
const DEFECT_BLOBS_ZSEAM: u32      = 1u << 2u;
const DEFECT_UNDER_EXTRUSION: u32  = 1u << 3u;
const DEFECT_OVER_EXTRUSION: u32   = 1u << 4u;
const DEFECT_MOISTURE: u32         = 1u << 5u;
const DEFECT_WARPING: u32          = 1u << 6u;
const DEFECT_ELEPHANTS_FOOT: u32   = 1u << 7u;
const DEFECT_OVERHANG_DROOP: u32   = 1u << 8u;
const DEFECT_GLOSS_SHIFT: u32      = 1u << 9u;
const DEFECT_LAYER_SHIFT: u32      = 1u << 10u;
const DEFECT_RINGING: u32          = 1u << 11u;
const DEFECT_Z_WOBBLE: u32         = 1u << 12u;
const DEFECT_VFA_SALMON: u32       = 1u << 13u;
const DEFECT_INFILL_SHOW: u32      = 1u << 14u;
const DEFECT_PILLOWING: u32        = 1u << 15u;
const DEFECT_NOZZLE_DRAG: u32      = 1u << 16u;
const DEFECT_SUPPORT_SCARS: u32    = 1u << 17u;
const DEFECT_TELEMETRY_DRIVEN: u32 = 1u << 31u;

const DEFECT_TWO_PI: f32 = 6.28318530718;
const DEFECT_PI: f32     = 3.14159265359;

struct DefectUniforms {
    // [enable_mask, shift_count, drag_scar_count, infill_pattern]
    flags: vec4<u32>,
    // [layer_height_mm, nozzle_width_mm, telemetry_mix, global_seed]
    baseline: vec4<f32>,
    // [min_x, min_y, min_z, build_plate_z]
    bounds_min: vec4<f32>,
    // [max_x, max_y, max_z, base_roughness]
    bounds_max: vec4<f32>,

    // 1. Extrusion & Flow
    retraction: vec4<f32>,
    blobs_zseam: vec4<f32>,
    blobs_zseam_ext: vec4<f32>,
    under_extrusion: vec4<f32>,
    over_extrusion: vec4<f32>,

    // 2. Material & Thermal
    moisture: vec4<f32>,
    warping: vec4<f32>,
    elephants_foot: vec4<f32>,
    overhang_droop: vec4<f32>,
    gloss_shift: vec4<f32>,

    // 3. Mechanical & Motion
    ringing: vec4<f32>,
    z_wobble: vec4<f32>,
    vfa_salmon: vec4<f32>,
    infill_show: vec4<f32>,

    // 4. Surface, Top & Support
    pillowing: vec4<f32>,
    support_scars: vec4<f32>,

    // Discrete events
    shift_events: array<vec4<f32>, 4>,
    drag_scar_xy: array<vec4<f32>, 2>,
    drag_scar_cfg: array<vec4<f32>, 2>,
};

@group(3) @binding(0)
var<uniform> u_defects: DefectUniforms;

fn defect_enabled(bit: u32) -> bool {
    return (u_defects.flags.x & bit) != 0u;
}

// --- Deterministic Hashes (precision-safe at 0..220 mm bed coordinates) ---

fn defect_hash11(p_in: f32) -> f32 {
    var p = fract(p_in * 0.1031);
    p *= p + 33.33;
    p *= p + p;
    return fract(p);
}

fn defect_hash21(p_in: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p_in.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn defect_hash31(p_in: vec3<f32>) -> f32 {
    var p3 = fract(p_in * 0.1031);
    p3 += dot(p3, p3.zyx + 31.32);
    return fract((p3.x + p3.y) * p3.z);
}

fn defect_hash33(p_in: vec3<f32>) -> vec3<f32> {
    var p3 = fract(p_in * vec3<f32>(0.1031, 0.1030, 0.0973));
    p3 += dot(p3, p3.yxz + 33.33);
    return fract((p3.xxy + p3.yxx) * p3.zyx);
}

// Smooth 3D value noise in [0, 1]
fn defect_value_noise3(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);

    let n000 = defect_hash31(i + vec3<f32>(0.0, 0.0, 0.0));
    let n100 = defect_hash31(i + vec3<f32>(1.0, 0.0, 0.0));
    let n010 = defect_hash31(i + vec3<f32>(0.0, 1.0, 0.0));
    let n110 = defect_hash31(i + vec3<f32>(1.0, 1.0, 0.0));
    let n001 = defect_hash31(i + vec3<f32>(0.0, 0.0, 1.0));
    let n101 = defect_hash31(i + vec3<f32>(1.0, 0.0, 1.0));
    let n011 = defect_hash31(i + vec3<f32>(0.0, 1.0, 1.0));
    let n111 = defect_hash31(i + vec3<f32>(1.0, 1.0, 1.0));

    let nx00 = mix(n000, n100, u.x);
    let nx10 = mix(n010, n110, u.x);
    let nx01 = mix(n001, n101, u.x);
    let nx11 = mix(n011, n111, u.x);
    let nxy0 = mix(nx00, nx10, u.y);
    let nxy1 = mix(nx01, nx11, u.y);
    return mix(nxy0, nxy1, u.z);
}

struct VoronoiHit {
    dist: f32,
    cell_id: f32,
    offset: vec3<f32>,
};

fn defect_voronoi3(p: vec3<f32>) -> VoronoiHit {
    let n = floor(p);
    let f = fract(p);
    var min_d2 = 8.0;
    var best_id = 0.0;
    var best_off = vec3<f32>(0.0);

    for (var z = -1; z <= 1; z += 1) {
        for (var y = -1; y <= 1; y += 1) {
            for (var x = -1; x <= 1; x += 1) {
                let g = vec3<f32>(f32(x), f32(y), f32(z));
                let cell = n + g;
                let rnd = defect_hash33(cell);
                let r = g + rnd - f;
                let d2 = dot(r, r);
                if (d2 < min_d2) {
                    min_d2 = d2;
                    best_id = rnd.x;
                    best_off = r;
                }
            }
        }
    }
    return VoronoiHit(sqrt(min_d2), best_id, best_off);
}

fn defect_ridged_fbm3(p_in: vec3<f32>) -> f32 {
    var p = p_in;
    var sum = 0.0;
    var amp = 0.5;
    for (var i = 0; i < 3; i += 1) {
        let n = defect_value_noise3(p);
        let r = 1.0 - abs(n * 2.0 - 1.0);
        sum += r * r * amp;
        p = p * 2.07 + vec3<f32>(13.1, 7.7, 5.3);
        amp *= 0.5;
    }
    return sum;
}

fn defect_sd_segment_2d(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    let diff = pa - ba * h;
    return vec2<f32>(length(diff), h);
}

fn defect_eval_infill_field(world_pos: vec3<f32>, spacing_mm: f32, pattern: u32) -> f32 {
    let k = DEFECT_TWO_PI / max(spacing_mm, 1.0);
    if (pattern == 0u) {
        let q = world_pos * k;
        let g = sin(q.x) * cos(q.y) + sin(q.y) * cos(q.z) + sin(q.z) * cos(q.x);
        return exp(-abs(g) * 6.0);
    } else {
        let c = 0.70710678;
        let u = (world_pos.x * c - world_pos.y * c) / max(spacing_mm, 1.0);
        let v = (world_pos.x * c + world_pos.y * c) / max(spacing_mm, 1.0);
        let du = abs(fract(u) - 0.5);
        let dv = abs(fract(v) - 0.5);
        let d = min(du, dv);
        return smoothstep(0.14, 0.0, d);
    }
}

fn defect_dist_to_bbox_corner_xy(xy: vec2<f32>) -> f32 {
    let bmin = u_defects.bounds_min.xy;
    let bmax = u_defects.bounds_max.xy;
    let d00 = length(xy - vec2<f32>(bmin.x, bmin.y));
    let d10 = length(xy - vec2<f32>(bmax.x, bmin.y));
    let d01 = length(xy - vec2<f32>(bmin.x, bmax.y));
    let d11 = length(xy - vec2<f32>(bmax.x, bmax.y));
    return min(min(d00, d10), min(d01, d11));
}
