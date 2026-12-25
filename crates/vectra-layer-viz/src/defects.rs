//! Procedural 3D FDM print-oddity mesh generator (Render mode only).
//!
//! Synthesizes deterministic, toolpath-driven geometry directly from parsed
//! `.vir` / `.gcode` layers (and active playback `t_frac` for live nozzle
//! trailing during travels):
//! - Tapered catenary **stringing wisps** across under-retracted / wet / hot
//!   open-air travels (with gravity sag clamped above `bed_z_mm` and fan sway).
//! - Snapped diagonal **ooze twigs** ("branching" whiskers) at travel departures
//!   and arrivals.
//! - **Ooze blobs**, **Z-seam scars**, and **wet-filament steam-pop zits**
//!   protruding slightly from outer walls.
//!
//! Emits zero geometry (and skips all allocations) when `params.has_geometry()`
//! is false. Uses dedicated `line_type`s (`22` = string, `23` = blob) and
//! `PtVertex` material IDs (`3` / `4`) so CAD mode and `feature_mask` stay
//! completely untouched.

use tessera_render::bvh::PtVertex;
use tessera_render::sweep::{SweptVertexCold, SweptVertexHot};
use tessera_render::v2::{
    layer_shift_xy, DefectParams, DEFECT_BLOB_LINE_TYPE, DEFECT_STRING_LINE_TYPE, PT_MAT_BLOB,
    PT_MAT_STRING,
};

use crate::model::{Layer, Model, Seg};

const MAX_STRINGS: usize = 2800;
const MAX_BLOBS: usize = 2000;
const MIN_TRAVEL_MM: f32 = 1.8;

const RING3: [(f32, f32); 3] = [(1.0, 0.0), (-0.5, 0.866_025_4), (-0.5, -0.866_025_4)];
const RING5: [(f32, f32); 5] = [
    (1.0, 0.0),
    (0.309_017, 0.951_056_5),
    (-0.809_017, 0.587_785_24),
    (-0.809_017, -0.587_785_24),
    (0.309_017, -0.951_056_5),
];

enum DefectSink<'a> {
    Swept {
        hot: &'a mut Vec<SweptVertexHot>,
        cold: &'a mut Vec<SweptVertexCold>,
        indices: &'a mut Vec<u32>,
    },
    Pt {
        verts: &'a mut Vec<PtVertex>,
        indices: &'a mut Vec<u32>,
    },
}

impl<'a> DefectSink<'a> {
    #[inline]
    fn vlen(&self) -> u32 {
        match self {
            Self::Swept { hot, .. } => hot.len() as u32,
            Self::Pt { verts, .. } => verts.len() as u32,
        }
    }

    #[inline]
    fn ilen(&self) -> u32 {
        match self {
            Self::Swept { indices, .. } => indices.len() as u32,
            Self::Pt { indices, .. } => indices.len() as u32,
        }
    }

    #[inline]
    fn push_v(&mut self, pos: [f32; 3], n: [f32; 3], tan: [f32; 3], line_type: u32, mat_id: u16) {
        match self {
            Self::Swept { hot, cold, .. } => {
                hot.push(SweptVertexHot { pos, line_type });
                cold.push(SweptVertexCold {
                    normal: n,
                    heat: [0.0; 3],
                });
            }
            Self::Pt { verts, .. } => verts.push(PtVertex::new(pos, n, tan, 0.0, mat_id)),
        }
    }

    #[inline]
    fn push_tri(&mut self, a: u32, b: u32, c: u32) {
        match self {
            Self::Swept { indices, .. } => indices.extend_from_slice(&[a, b, c]),
            Self::Pt { indices, .. } => indices.extend_from_slice(&[a, b, c]),
        }
    }
}

#[derive(Default)]
struct Budget {
    strings: usize,
    blobs: usize,
    per_layer_strings: usize,
    per_layer_blobs: usize,
}

#[inline]
fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

#[inline]
fn hash01(layer: usize, seg: usize, salt: u32) -> f32 {
    let h = hash_u32((layer as u32).wrapping_mul(374_761) ^ (seg as u32).wrapping_mul(668_265) ^ salt);
    (h & 0x00FF_FFFF) as f32 * (1.0 / 16_777_216.0)
}

#[inline]
fn norm3(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 1e-7 { [v[0] / l, v[1] / l, v[2] / l] } else { [1.0, 0.0, 0.0] }
}

#[inline]
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn is_outer_role(role: u32) -> bool {
    matches!(role, 1 | 7 | 8 | 9 | 11 | 12)
}

#[inline]
fn role_enabled(printed_mask: u32, role: u32) -> bool {
    (1..=12).contains(&role) && ((printed_mask >> role) & 1) != 0
}

#[inline]
fn seg_perp(s: &Seg) -> [f32; 2] {
    let dx = s.b[0] - s.a[0];
    let dy = s.b[1] - s.a[1];
    let l = (dx * dx + dy * dy).sqrt();
    if l > 1e-6 { [-dy / l, dx / l] } else { [1.0, 0.0] }
}

fn push_tapered_tube(sink: &mut DefectSink<'_>, pts: &[[f32; 3]], radii: &[f32]) {
    let n = pts.len();
    if n < 2 || radii.len() != n {
        return;
    }
    let sides = RING3.len();
    let base = sink.vlen();
    for k in 0..n {
        let tan = if k == 0 {
            norm3([pts[1][0] - pts[0][0], pts[1][1] - pts[0][1], pts[1][2] - pts[0][2]])
        } else if k + 1 == n {
            norm3([pts[n - 1][0] - pts[n - 2][0], pts[n - 1][1] - pts[n - 2][1], pts[n - 1][2] - pts[n - 2][2]])
        } else {
            norm3([pts[k + 1][0] - pts[k - 1][0], pts[k + 1][1] - pts[k - 1][1], pts[k + 1][2] - pts[k - 1][2]])
        };
        let up = if tan[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        let u_ax = norm3(cross3(tan, up));
        let v_ax = cross3(tan, u_ax);
        let r = radii[k].max(0.012);
        let p = pts[k];
        for &(cn, sn) in &RING3 {
            let nrm = [u_ax[0] * cn + v_ax[0] * sn, u_ax[1] * cn + v_ax[1] * sn, u_ax[2] * cn + v_ax[2] * sn];
            let vp = [p[0] + nrm[0] * r, p[1] + nrm[1] * r, p[2] + nrm[2] * r];
            sink.push_v(vp, nrm, tan, DEFECT_STRING_LINE_TYPE, PT_MAT_STRING);
        }
    }
    for k in 0..n - 1 {
        let r0 = base + (k * sides) as u32;
        let r1 = base + ((k + 1) * sides) as u32;
        for s in 0..sides {
            let j = (s + 1) % sides;
            sink.push_tri(r0 + s as u32, r0 + j as u32, r1 + j as u32);
            sink.push_tri(r0 + s as u32, r1 + j as u32, r1 + s as u32);
        }
    }
    let cs = sink.vlen();
    let t0 = norm3([pts[1][0] - pts[0][0], pts[1][1] - pts[0][1], pts[1][2] - pts[0][2]]);
    sink.push_v(pts[0], [-t0[0], -t0[1], -t0[2]], t0, DEFECT_STRING_LINE_TYPE, PT_MAT_STRING);
    let ce = sink.vlen();
    let tl = norm3([pts[n - 1][0] - pts[n - 2][0], pts[n - 1][1] - pts[n - 2][1], pts[n - 1][2] - pts[n - 2][2]]);
    sink.push_v(pts[n - 1], tl, tl, DEFECT_STRING_LINE_TYPE, PT_MAT_STRING);
    let rl = base + ((n - 1) * sides) as u32;
    for s in 0..sides {
        let j = (s + 1) % sides;
        sink.push_tri(cs, base + j as u32, base + s as u32);
        sink.push_tri(ce, rl + s as u32, rl + j as u32);
    }
}

fn push_ovoid_blob(sink: &mut DefectSink<'_>, center: [f32; 3], r_xy: f32, r_z: f32) {
    let sides = RING5.len();
    let bot = sink.vlen();
    sink.push_v([center[0], center[1], center[2] - r_z], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0], DEFECT_BLOB_LINE_TYPE, PT_MAT_BLOB);
    let top = sink.vlen();
    sink.push_v([center[0], center[1], center[2] + r_z], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], DEFECT_BLOB_LINE_TYPE, PT_MAT_BLOB);
    let base = sink.vlen();
    // 2 latitude rings (-0.42, +0.42) -> 20 triangles per droplet, compact & smooth.
    for &(zf, rf) in &[(-0.42f32, 0.91f32), (0.42f32, 0.91f32)] {
        for &(cn, sn) in &RING5 {
            let nrm = norm3([cn * rf, sn * rf, zf]);
            let p = [center[0] + cn * rf * r_xy, center[1] + sn * rf * r_xy, center[2] + zf * r_z];
            sink.push_v(p, nrm, [-sn, cn, 0.0], DEFECT_BLOB_LINE_TYPE, PT_MAT_BLOB);
        }
    }
    let r0 = base;
    let r1 = base + sides as u32;
    for s in 0..sides {
        let j = (s + 1) % sides;
        sink.push_tri(bot, r0 + j as u32, r0 + s as u32);
        sink.push_tri(r0 + s as u32, r1 + j as u32, r1 + s as u32);
        sink.push_tri(r0 + s as u32, r0 + j as u32, r1 + j as u32);
        sink.push_tri(top, r1 + s as u32, r1 + j as u32);
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_layer_defects(
    layer: &Layer,
    li: usize,
    seg_end: usize,
    active_seg: Option<(usize, f32)>,
    printed_mask: u32,
    bed_z: f32,
    params: DefectParams,
    budget: &mut Budget,
    sink: &mut DefectSink<'_>,
) {
    if layer.segs.is_empty() || !params.has_geometry() {
        return;
    }
    let z = layer.z;
    let min_z = bed_z + 0.025;
    let [sx, sy] = layer_shift_xy(z, bed_z, params.layer_shift());
    let ret_def_global = 1.0 - params.retraction;
    let mut layer_strings = 0usize;
    let mut layer_blobs = 0usize;
    let mut prev_ext: Option<(usize, &Seg)> = None;
    let mut just_traveled = false;
    let mut last_travel_drive = 0.0f32;
    let limit = seg_end.min(layer.segs.len());

    for si in 0..limit {
        let s = &layer.segs[si];
        let active_frac = active_seg.and_then(|(asi, f)| (asi == si).then_some(f.clamp(0.0, 1.0)));
        let is_active = active_frac.is_some();
        let frac = active_frac.unwrap_or(1.0);

        if !s.extrude {
            let Some((_, prev)) = prev_ext else {
                continue;
            };
            let dx = s.b[0] - s.a[0];
            let dy = s.b[1] - s.a[1];
            let len_sq = dx * dx + dy * dy;
            // Skip tiny combing hops and the initial (0, 0) homing approach before taking sqrt.
            if len_sq < MIN_TRAVEL_MM * MIN_TRAVEL_MM
                || (li == 0 && s.a[0] < 2.0 && s.a[1] < 2.0 && len_sq > 400.0)
            {
                continue;
            }
            let next_ext = layer.segs[si + 1..].iter().find(|n| n.extrude);
            let prev_vis = role_enabled(printed_mask, prev.role);
            let next_vis = next_ext.is_some_and(|n| role_enabled(printed_mask, n.role));
            if !prev_vis && !next_vis {
                continue;
            }
            let len = len_sq.sqrt();
            let (has_meta, file_ret, wiped) = s.retract_meta();
            let eff_ret = if has_meta {
                file_ret * params.retraction
            } else {
                0.85 * params.retraction
            };
            let ret_def = (1.0 - (eff_ret / 0.80).clamp(0.0, 1.0)).max(ret_def_global * 0.85);
            let temp_boost = ((params.nozzle_temp_c.max(prev.temp_c) - 195.0) / 45.0).clamp(0.0, 1.4);
            let press_boost = (prev.pressure_mpa / 12.0).clamp(0.45, 1.5);
            let wipe_mul = if wiped { 0.45 } else { 1.0 };
            let drive = (params.stringing * (0.45 + 0.55 * ret_def)
                + ret_def * 0.52
                + params.moisture * 0.42)
                * (0.65 + 0.35 * temp_boost)
                * wipe_mul
                * press_boost;
            let p_out = is_outer_role(prev.role);
            let n_out = next_ext.is_some_and(|n| is_outer_role(n.role));
            let role_w = match (p_out, n_out) {
                (true, true) => 1.0,
                (true, false) | (false, true) => 0.65,
                (false, false) => 0.14,
            };
            just_traveled = true;
            last_travel_drive = drive * role_w;

            let prob = (drive * role_w * (len / 4.5).clamp(0.35, 1.35)).clamp(0.0, 0.94);
            let r_roll = hash01(li, si, 0x11A3);
            let can_str = budget.strings < MAX_STRINGS && layer_strings < budget.per_layer_strings;
            if can_str && r_roll < prob && (!is_active || frac > 0.04) {
                let d_clamped = drive.clamp(0.1, 1.25);
                let dir = [dx / len, dy / len];
                let perp = [-dir[1], dir[0]];
                let sway_amp = (hash01(li, si, 0x22B7) * 2.0 - 1.0)
                    * (0.12 + 0.42 * prev.fan_01 + 0.20 * params.moisture)
                    * (len / 14.0).clamp(0.25, 1.35);
                let is_twig = !is_active && hash01(li, si, 0x33C9) < (0.28 + 0.18 * params.moisture);
                if is_twig {
                    // Snapped diagonal ooze whisker jutting along the travel path.
                    let twig_len = (1.1 + 3.0 * hash01(li, si, 0x44DB) * d_clamped).min(len * 0.42);
                    let curl_z = 0.08 + 0.22 * hash01(li, si, 0x55ED);
                    let r0 = 0.085 + 0.055 * d_clamped;
                    let r1 = 0.044 + 0.025 * d_clamped;
                    let r2 = 0.018;
                    let pts = [
                        [s.a[0] + sx, s.a[1] + sy, z.max(min_z + r0)],
                        [
                            s.a[0] + sx + dir[0] * twig_len * 0.5 + perp[0] * sway_amp * 0.35,
                            s.a[1] + sy + dir[1] * twig_len * 0.5 + perp[1] * sway_amp * 0.35,
                            (z + curl_z * 0.35).max(min_z + r1),
                        ],
                        [
                            s.a[0] + sx + dir[0] * twig_len + perp[0] * sway_amp * 0.7,
                            s.a[1] + sy + dir[1] * twig_len + perp[1] * sway_amp * 0.7,
                            (z + curl_z).max(min_z + r2),
                        ],
                    ];
                    push_tapered_tube(sink, &pts, &[r0, r1, r2]);
                } else {
                    // Full catenary gossamer wisp (or live nozzle-trailing strand up to `frac`).
                    let span = len * frac;
                    let sag = (0.040 * span.powf(1.22) * (0.55 + 0.85 * (params.moisture + temp_boost * 0.5).min(1.4))).min(2.4);
                    let r_root = 0.072 + 0.052 * d_clamped;
                    let r_mid = 0.032 + 0.028 * d_clamped;
                    let r_end = if is_active { 0.022 } else { 0.048 + 0.034 * d_clamped };
                    let us = [0.0f32, 0.20, 0.50, 0.80, 1.0];
                    let rs = [r_root, r_mid * 1.15, r_mid, r_mid * 1.12, r_end];
                    let mut pts = [[0.0f32; 3]; 5];
                    for (k, &u) in us.iter().enumerate() {
                        let d_along = u * span;
                        let arch = (u * core::f32::consts::PI).sin();
                        let dz = -sag * 4.0 * u * (1.0 - u);
                        pts[k] = [
                            s.a[0] + sx + dir[0] * d_along + perp[0] * sway_amp * arch,
                            s.a[1] + sy + dir[1] * d_along + perp[1] * sway_amp * arch,
                            (z + dz).max(min_z + rs[k]),
                        ];
                    }
                    push_tapered_tube(sink, &pts, &rs);
                }
                budget.strings += 1;
                layer_strings += 1;
            }

            // Departure ooze blob on outer wall when un-retracted or wet.
            let blob_p = ((params.seam_zits * 0.35 + ret_def * 0.42 + params.moisture * 0.30) * role_w).clamp(0.0, 0.85);
            if p_out
                && budget.blobs < MAX_BLOBS
                && layer_blobs < budget.per_layer_blobs
                && hash01(li, si, 0x66FF) < blob_p
            {
                let pp = seg_perp(prev);
                let side = if hash01(li, si, 0x7711) < 0.5 { 1.0 } else { -1.0 };
                let r_xy = 0.14 + 0.18 * hash01(li, si, 0x8823) * (0.5 + 0.5 * drive.min(1.2));
                let r_z = (prev.height_mm * 0.65).clamp(0.11, 0.24);
                let c = [
                    s.a[0] + sx + pp[0] * side * (prev.width_mm * 0.26),
                    s.a[1] + sy + pp[1] * side * (prev.width_mm * 0.26),
                    z.max(bed_z + r_z),
                ];
                push_ovoid_blob(sink, c, r_xy, r_z);
                budget.blobs += 1;
                layer_blobs += 1;
            }
            continue;
        }

        // Extruded segment: Z-seam / restart zits & wet-filament steam-pop zits.
        if role_enabled(printed_mask, s.role) && (!is_active || frac > 0.02) {
            if just_traveled
                && matches!(s.role, 1 | 11 | 12)
                && budget.blobs < MAX_BLOBS
                && layer_blobs < budget.per_layer_blobs
            {
                let seam_p = (params.seam_zits * 0.62 + ret_def_global * 0.28 + last_travel_drive * 0.22).clamp(0.0, 0.90);
                if hash01(li, si, 0x9935) < seam_p {
                    let pp = seg_perp(s);
                    let side = if hash01(li, si, 0xAA47) < 0.5 { 1.0 } else { -1.0 };
                    let r_xy = 0.15 + 0.17 * hash01(li, si, 0xBB59) * (0.45 + 0.55 * params.seam_zits.max(ret_def_global));
                    let r_z = (s.height_mm * 0.70).clamp(0.12, 0.25);
                    let c = [
                        s.a[0] + sx + pp[0] * side * (s.width_mm * 0.30),
                        s.a[1] + sy + pp[1] * side * (s.width_mm * 0.30),
                        z.max(bed_z + r_z),
                    ];
                    push_ovoid_blob(sink, c, r_xy, r_z);
                    budget.blobs += 1;
                    layer_blobs += 1;
                }
            }
            if params.moisture > 0.05
                && matches!(s.role, 1 | 3 | 7 | 11 | 12)
                && budget.blobs < MAX_BLOBS
                && layer_blobs < budget.per_layer_blobs
            {
                let dx = s.b[0] - s.a[0];
                let dy = s.b[1] - s.a[1];
                let slen = (dx * dx + dy * dy).sqrt() * frac;
                let wet_p = (slen * params.moisture * params.moisture * 0.022).clamp(0.0, 0.55);
                if hash01(li, si, 0xCC6B) < wet_p {
                    let u = hash01(li, si, 0xDD7D) * frac;
                    let pp = seg_perp(s);
                    let side = if hash01(li, si, 0xEE8F) < 0.5 { 1.0 } else { -1.0 };
                    let r_xy = 0.12 + 0.15 * hash01(li, si, 0xFFA1) * params.moisture;
                    let r_z = (s.height_mm * 0.68).clamp(0.11, 0.22);
                    let c = [
                        s.a[0] + sx + dx * u + pp[0] * side * (s.width_mm * 0.30),
                        s.a[1] + sy + dy * u + pp[1] * side * (s.width_mm * 0.30),
                        z.max(bed_z + r_z),
                    ];
                    push_ovoid_blob(sink, c, r_xy, r_z);
                    budget.blobs += 1;
                    layer_blobs += 1;
                }
            }
        }
        just_traveled = false;
        prev_ext = Some((si, s));
    }
}

fn make_budget(total_layers: usize) -> Budget {
    let nl = total_layers.max(1);
    Budget {
        strings: 0,
        blobs: 0,
        per_layer_strings: (MAX_STRINGS / nl).clamp(6, 48),
        per_layer_blobs: (MAX_BLOBS / nl).clamp(4, 36),
    }
}

fn active_cursor(layer: &Layer, t_frac: f32) -> (usize, Option<(usize, f32)>) {
    if layer.segs.is_empty() {
        return (0, None);
    }
    let f = if t_frac.is_finite() { t_frac.clamp(0.0, 1.0) } else { 0.0 };
    if f >= 0.999_99 {
        return (layer.segs.len(), None);
    }
    let lt = f * layer.dur();
    let mut acc = 0.0f32;
    for (i, s) in layer.segs.iter().enumerate() {
        if acc + s.dur >= lt || i + 1 == layer.segs.len() {
            let sf = if s.dur > 1e-9 { ((lt - acc) / s.dur).clamp(0.0, 1.0) } else { 1.0 };
            return (i + 1, Some((i, sf)));
        }
        acc += s.dur;
    }
    (layer.segs.len(), None)
}

/// Build the full-model prefix defect mesh (`SweptVertexHot` + `SweptVertexCold`) plus per-layer index
/// end offsets so layer scrubbing is O(1) without rebuilding GPU buffers.
pub fn build_prefix_defects_swept(
    model: &Model,
    printed_mask: u32,
    bed_z: f32,
    params: DefectParams,
) -> (Vec<SweptVertexHot>, Vec<SweptVertexCold>, Vec<u32>, Vec<u32>) {
    let params = params.clamped();
    if model.layers.is_empty() || !params.has_geometry() {
        return (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    }
    let mut hot = Vec::new();
    let mut cold = Vec::new();
    let mut indices = Vec::new();
    let mut layer_idx_end = Vec::with_capacity(model.layers.len());
    let mut budget = make_budget(model.layers.len());
    let mut sink = DefectSink::Swept { hot: &mut hot, cold: &mut cold, indices: &mut indices };
    for (li, layer) in model.layers.iter().enumerate() {
        emit_layer_defects(layer, li, layer.segs.len(), None, printed_mask, bed_z, params, &mut budget, &mut sink);
        layer_idx_end.push(sink.ilen());
    }
    (hot, cold, indices, layer_idx_end)
}

/// Build defect mesh for the single active layer `li` clipped at `t_frac` (so
/// in-progress travels trail live strings behind the moving nozzle).
pub fn build_suffix_defects_swept(
    model: &Model,
    li: usize,
    t_frac: f32,
    printed_mask: u32,
    bed_z: f32,
    params: DefectParams,
) -> (Vec<SweptVertexHot>, Vec<SweptVertexCold>, Vec<u32>) {
    let params = params.clamped();
    let Some(layer) = model.layers.get(li).filter(|_| params.has_geometry()) else {
        return (Vec::new(), Vec::new(), Vec::new());
    };
    let (seg_end, active) = active_cursor(layer, t_frac);
    let mut hot = Vec::new();
    let mut cold = Vec::new();
    let mut indices = Vec::new();
    let mut budget = make_budget(model.layers.len());
    let mut sink = DefectSink::Swept { hot: &mut hot, cold: &mut cold, indices: &mut indices };
    emit_layer_defects(layer, li, seg_end, active, printed_mask, bed_z, params, &mut budget, &mut sink);
    (hot, cold, indices)
}

/// Build the complete defect mesh up to `(layer_idx, t_frac)` for headless renders.
pub fn build_model_defects_swept(
    model: &Model,
    layer_idx: usize,
    t_frac: f32,
    printed_mask: u32,
    bed_z: f32,
    params: DefectParams,
) -> (Vec<SweptVertexHot>, Vec<SweptVertexCold>, Vec<u32>) {
    let params = params.clamped();
    if model.layers.is_empty() || !params.has_geometry() {
        return (Vec::new(), Vec::new(), Vec::new());
    }
    let li = layer_idx.min(model.layers.len() - 1);
    let mut hot = Vec::new();
    let mut cold = Vec::new();
    let mut indices = Vec::new();
    let mut budget = make_budget(model.layers.len());
    let mut sink = DefectSink::Swept { hot: &mut hot, cold: &mut cold, indices: &mut indices };
    for (i, layer) in model.layers[..li].iter().enumerate() {
        emit_layer_defects(layer, i, layer.segs.len(), None, printed_mask, bed_z, params, &mut budget, &mut sink);
    }
    let (seg_end, active) = active_cursor(&model.layers[li], t_frac);
    emit_layer_defects(&model.layers[li], li, seg_end, active, printed_mask, bed_z, params, &mut budget, &mut sink);
    (hot, cold, indices)
}

/// Append defect geometry up to `(layer_idx, t_frac)` directly into Tier 2B BVH buffers.
#[allow(clippy::too_many_arguments)]
pub fn append_model_defects_pt(
    model: &Model,
    layer_idx: usize,
    t_frac: f32,
    printed_mask: u32,
    bed_z: f32,
    params: DefectParams,
    verts: &mut Vec<PtVertex>,
    indices: &mut Vec<u32>,
) {
    append_model_defects_pt_range(model, 0, layer_idx, t_frac, printed_mask, bed_z, params, verts, indices);
}

/// Append defect geometry for layers `layer_min..=layer_idx` into Tier 2B BVH buffers.
#[allow(clippy::too_many_arguments)]
pub fn append_model_defects_pt_range(
    model: &Model,
    layer_min: usize,
    layer_idx: usize,
    t_frac: f32,
    printed_mask: u32,
    bed_z: f32,
    params: DefectParams,
    verts: &mut Vec<PtVertex>,
    indices: &mut Vec<u32>,
) {
    let params = params.clamped();
    if model.layers.is_empty() || !params.has_geometry() {
        return;
    }
    let li = layer_idx.min(model.layers.len() - 1);
    let lo = layer_min.min(li);
    let mut budget = make_budget(model.layers.len());
    let mut sink = DefectSink::Pt { verts, indices };
    for (offset, layer) in model.layers[lo..li].iter().enumerate() {
        emit_layer_defects(layer, lo + offset, layer.segs.len(), None, printed_mask, bed_z, params, &mut budget, &mut sink);
    }
    let (seg_end, active) = active_cursor(&model.layers[li], t_frac);
    emit_layer_defects(&model.layers[li], li, seg_end, active, printed_mask, bed_z, params, &mut budget, &mut sink);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{load_file, pack_retract_meta};
    use tessera_render::v2::PRINTED_ROLE_MASK;

    fn mk_seg(a: [f32; 2], b: [f32; 2], extrude: bool, role: u32, meta: usize) -> Seg {
        Seg {
            a, b, extrude, dur: 1.0, _line_reserved: meta, role,
            temp_c: 215.0, fan_01: 0.5, heal_dh: 0.8, pressure_mpa: 12.0,
            width_mm: 0.42, height_mm: 0.2,
        }
    }

    fn two_pillar_model(meta: usize) -> Model {
        let mut layers = Vec::new();
        for i in 0..8 {
            let z = 0.2 + i as f32 * 0.2;
            layers.push(Layer {
                z,
                t0: i as f32 * 3.0,
                segs: vec![
                    mk_seg([100.0, 100.0], [100.0, 106.0], true, 1, 0),
                    mk_seg([100.0, 106.0], [116.0, 106.0], false, 0, meta),
                    mk_seg([116.0, 106.0], [116.0, 100.0], true, 1, 0),
                ],
            });
        }
        Model { name: "t".into(), layers, total_dur: 24.0, bbox_min: [100.0, 100.0], bbox_max: [116.0, 106.0] }
    }

    #[test]
    fn clean_params_emit_zero_geometry() {
        let m = two_pillar_model(0);
        let (vh, vc, i, e) = build_prefix_defects_swept(&m, PRINTED_ROLE_MASK, 0.1, DefectParams::clean());
        assert!(vh.is_empty() && vc.is_empty() && i.is_empty() && e.is_empty());
    }

    #[test]
    fn defects_emit_strings_and_blobs_clamped_above_bed() {
        let m = two_pillar_model(pack_retract_meta(0.0, false, true));
        let (v, _vc, idx, _) = build_prefix_defects_swept(&m, PRINTED_ROLE_MASK, 0.1, DefectParams::no_retraction());
        assert!(!idx.is_empty());
        assert!(v.iter().any(|p| p.line_type == DEFECT_STRING_LINE_TYPE));
        assert!(v.iter().any(|p| p.line_type == DEFECT_BLOB_LINE_TYPE));
        assert!(v.iter().all(|p| p.pos[2] >= 0.1));
    }

    #[test]
    fn retracted_gcode_tracks_metadata_and_strings_less() {
        let g_ret = b"G90\nM83\n;TYPE:Outer wall\nG1 X10 Y10 Z0.2 E0.5 F1200\nG1 E-1.0 F2400\nG0 X30 Y10 F6000\nG1 E1.0 F2400\nG1 X30 Y20 E0.5\n";
        let g_raw = b"G90\nM83\n;TYPE:Outer wall\nG1 X10 Y10 Z0.2 E0.5 F1200\nG0 X30 Y10 F6000\nG1 X30 Y20 E0.5\n";
        let mr = load_file("a.gcode", g_ret).unwrap();
        let mu = load_file("b.gcode", g_raw).unwrap();
        let tr = mr.layers[0].segs.iter().find(|s| !s.extrude && (s.b[0] - s.a[0]).abs() > 5.0).unwrap();
        let tu = mu.layers[0].segs.iter().find(|s| !s.extrude && (s.b[0] - s.a[0]).abs() > 5.0).unwrap();
        assert!(tr.retract_meta().0 && tr.retract_meta().1 >= 0.99);
        assert!(tu.retract_meta().0 && tu.retract_meta().1 < 0.01);
        let p = DefectParams { stringing: 0.0, retraction: 1.0, moisture: 0.0, seam_zits: 0.0, ringing: 0.0, under_extrusion: 0.0, nozzle_temp_c: 215.0 };
        let (_, _, ir, _) = build_prefix_defects_swept(&mr, PRINTED_ROLE_MASK, 0.1, p);
        assert!(ir.is_empty(), "clean params stay empty");
        let p2 = DefectParams { stringing: 0.25, ..p };
        let (_, _, ir2, _) = build_prefix_defects_swept(&mr, PRINTED_ROLE_MASK, 0.1, p2);
        let (_, _, iu2, _) = build_prefix_defects_swept(&mu, PRINTED_ROLE_MASK, 0.1, p2);
        assert!(iu2.len() >= ir2.len());
    }

    #[test]
    fn homing_hop_is_skipped() {
        let m = Model {
            name: "h".into(),
            layers: vec![Layer {
                z: 0.2,
                t0: 0.0,
                segs: vec![
                    mk_seg([0.0, 0.0], [1.0, 0.0], true, 1, 0),
                    mk_seg([1.0, 0.0], [110.0, 110.0], false, 0, pack_retract_meta(0.0, false, true)),
                    mk_seg([110.0, 110.0], [112.0, 110.0], true, 1, 0),
                ],
            }],
            total_dur: 3.0,
            bbox_min: [0.0, 0.0],
            bbox_max: [112.0, 110.0],
        };
        let (v, _, _, _) = build_prefix_defects_swept(&m, PRINTED_ROLE_MASK, 0.1, DefectParams::no_retraction());
        assert!(!v.iter().any(|p| p.line_type == DEFECT_STRING_LINE_TYPE));
    }

    #[test]
    fn active_travel_trails_up_to_frac() {
        let m = two_pillar_model(pack_retract_meta(0.0, false, true));
        // Midpoint of the travel segment (seg 1 of 3 -> t_frac = 0.5 -> x = 108 mm).
        let (v, _, _) = build_suffix_defects_swept(&m, 0, 0.5, PRINTED_ROLE_MASK, 0.1, DefectParams::no_retraction());
        let max_x = v.iter().filter(|p| p.line_type == DEFECT_STRING_LINE_TYPE).map(|p| p.pos[0]).fold(0.0f32, f32::max);
        assert!(max_x > 107.0 && max_x < 109.0, "expected trailing tip near x=108, got {max_x}");
    }

    #[test]
    fn defect_triangles_are_outward_ccw() {
        let m = two_pillar_model(pack_retract_meta(0.0, false, true));
        let (vh, vc, idx, _) = build_prefix_defects_swept(&m, PRINTED_ROLE_MASK, 0.1, DefectParams::wet());
        assert!(!idx.is_empty());
        let mut checked = 0usize;
        for tri in idx.chunks_exact(3) {
            let a = &vh[tri[0] as usize];
            let b = &vh[tri[1] as usize];
            let c = &vh[tri[2] as usize];
            let an = &vc[tri[0] as usize];
            let bn = &vc[tri[1] as usize];
            let cn = &vc[tri[2] as usize];
            assert_eq!(a.line_type, b.line_type);
            assert_eq!(b.line_type, c.line_type);
            let e1 = [b.pos[0] - a.pos[0], b.pos[1] - a.pos[1], b.pos[2] - a.pos[2]];
            let e2 = [c.pos[0] - a.pos[0], c.pos[1] - a.pos[1], c.pos[2] - a.pos[2]];
            let g = cross3(e1, e2);
            let gl2 = g[0] * g[0] + g[1] * g[1] + g[2] * g[2];
            if gl2 < 1e-12 {
                continue;
            }
            let n = [an.normal[0] + bn.normal[0] + cn.normal[0], an.normal[1] + bn.normal[1] + cn.normal[1], an.normal[2] + bn.normal[2] + cn.normal[2]];
            let d = g[0] * n[0] + g[1] * n[1] + g[2] * n[2];
            assert!(d > 0.0, "inward triangle on line_type {}: dot={d}", a.line_type);
            checked += 1;
        }
        assert!(checked > 20);
    }
}
