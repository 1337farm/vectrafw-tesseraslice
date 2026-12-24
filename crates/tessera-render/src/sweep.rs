//! CPU-side swept tube along a quintic spline centerline (CLAIM-932).
//!
//! The viewer was rendering one flat-shaded box per extrusion move and
//! stitching boxes with corrective joint math (CLAIM-926..930: duplicated
//! rings, miter overlap, fan spikes). Every fix created the next artifact —
//! the signature of a wrong primitive. This module sweeps ONE continuous
//! elliptical tube along the true curve with parallel-transport frames:
//! consecutive rings share vertices bit-exactly (same ring object referenced
//! by both adjacent quad strips), so there are no joints to stitch, no
//! miters, no fans. The hull is watertight by construction; the TDD test
//! below asserts the property (closed manifold, chi == 2), not a mechanism.
//!
//! Sampling is curvature-adaptive with a sagitta bound (straight runs
//! collapse to 2 stations automatically); tangents are analytic
//! (`eval_derivative1`, power basis — exact, never finite differences).
//! Ring convention mirrors `tube::unit_tube_ngon`: vertex 0 exactly at the
//! layer bottom (profile -1), top (+1) exact on even counts.

use bytemuck::{Pod, Zeroable};
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;
use crate::instance::ToolpathSegmentInstance;

/// One swept station: centerline point + unit tangent + full width/height.
#[derive(Copy, Clone, Debug)]
pub struct SweepStation {
    pub pos: [f32; 3],
    pub tangent: [f32; 3],
    pub width_mm: f32,
    pub height_mm: f32,
}

/// Swept hull: positions, outward normals, triangle indices, per-ring vertex
/// index lists (ring r+1 shares no vertices with ring r — each ring owns its
/// vertices, and adjacent quad strips reference the same ring objects, so
/// every edge is shared by exactly 2 triangles by construction).
#[derive(Clone, Debug, Default)]
pub struct SweptHull {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    pub rings: Vec<Vec<u32>>,
}

/// Sample a packet centerline with curvature-adaptive bisection.
///
/// Sagitta bound `max_sagitta_mm`: no chord deviates more than this from the
/// curve. Raw endpoints (u=0, u=1) always preserved exactly. Depth-capped
/// (2^10 spans max). Width/height are per-packet constants here (the
/// per-station taper of variable-width walls is a caller-side array fill).
pub fn sample_packet_adaptive(
    pkt: &VectraIrQuinticSplinePacket,
    max_sagitta_mm: f32,
    width_mm: f32,
    height_mm: f32,
) -> Vec<SweepStation> {
    fn sagitta(pkt: &VectraIrQuinticSplinePacket, u0: f32, u1: f32) -> f32 {
        let um = 0.5 * (u0 + u1);
        let m = pkt.eval_position(um);
        let a = pkt.eval_position(u0);
        let b = pkt.eval_position(u1);
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let dz = b[2] - a[2];
        let l2 = dx * dx + dy * dy + dz * dz;
        if l2 < 1e-18 {
            let ex = m[0] - a[0];
            let ey = m[1] - a[1];
            let ez = m[2] - a[2];
            return (ex * ex + ey * ey + ez * ez).sqrt();
        }
        let mut t = ((m[0] - a[0]) * dx + (m[1] - a[1]) * dy + (m[2] - a[2]) * dz) / l2;
        t = t.clamp(0.0, 1.0);
        let ex = m[0] - a[0] - t * dx;
        let ey = m[1] - a[1] - t * dy;
        let ez = m[2] - a[2] - t * dz;
        (ex * ex + ey * ey + ez * ez).sqrt()
    }
    let mut us = vec![0.0f32, 1.0f32];
    let mut stack = vec![(0.0f32, 1.0f32)];
    let mut guard = 0u32;
    while let Some((u0, u1)) = stack.pop() {
        guard += 1;
        if guard > 4096 {
            break;
        }
        if u1 - u0 < 1.0 / 1024.0 {
            continue;
        }
        if sagitta(pkt, u0, u1) <= max_sagitta_mm {
            continue;
        }
        let um = 0.5 * (u0 + u1);
        us.push(um);
        stack.push((u0, um));
        stack.push((um, u1));
    }
    us.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
    us.dedup();
    us.into_iter()
        .map(|u| {
            let pos = pkt.eval_position(u);
            let t = pkt.eval_derivative1(u);
            let l = (t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt();
            let tangent = if l > 1e-9 {
                [t[0] / l, t[1] / l, t[2] / l]
            } else {
                [1.0, 0.0, 0.0]
            };
            SweepStation {
                pos,
                tangent,
                width_mm,
                height_mm,
            }
        })
        .collect()
}

enum UnitRing {
    Stack { data: [(f32, f32); 32], len: usize },
    Heap(Vec<(f32, f32)>),
}

impl UnitRing {
    fn new(sides: usize) -> Self {
        // Real FDM extruded beads are squished flat on top and bottom by the
        // nozzle and underlying layer. For low-poly swept LODs (sides = 4, 6),
        // an inscribed circle starting at -pi/2 produces a pointy diamond
        // `(0,-1),(1,0),(0,1),(-1,0)` that leaves massive triangular daylight
        // gaps between stacked layers on 45-deg Gyroid walls. Use a flat-top /
        // flat-bottom stadium profile for sides=4 and sides=6 (CCW winding,
        // vertex 0 at bottom -1.0, opposite vertex at top +1.0).
        if sides == 4 {
            let mut data = [(0.0f32, 0.0f32); 32];
            data[0] = (-0.95, -1.0);
            data[1] = (0.95, -1.0);
            data[2] = (0.95, 1.0);
            data[3] = (-0.95, 1.0);
            return Self::Stack { data, len: 4 };
        }
        if sides == 6 {
            let mut data = [(0.0f32, 0.0f32); 32];
            data[0] = (-0.68, -1.0);
            data[1] = (0.68, -1.0);
            data[2] = (1.0, 0.0);
            data[3] = (0.68, 1.0);
            data[4] = (-0.68, 1.0);
            data[5] = (-1.0, 0.0);
            return Self::Stack { data, len: 6 };
        }
        let angle_cs = |i: usize| -> (f32, f32) {
            let theta = -core::f32::consts::FRAC_PI_2
                + 2.0 * core::f32::consts::PI * (i as f32) / (sides as f32);
            (theta.cos(), theta.sin())
        };
        if sides <= 32 {
            let mut data = [(0.0f32, 0.0f32); 32];
            for (i, slot) in data[..sides].iter_mut().enumerate() {
                *slot = angle_cs(i);
            }
            Self::Stack { data, len: sides }
        } else {
            Self::Heap((0..sides).map(angle_cs).collect())
        }
    }

    #[inline]
    fn as_slice(&self) -> &[(f32, f32)] {
        match self {
            Self::Stack { data, len } => &data[..*len],
            Self::Heap(v) => v.as_slice(),
        }
    }
}

fn parallel_transport_frames_from_iter<I>(
    count: usize,
    first_tangent: [f32; 3],
    tangents: I,
    normals: &mut Vec<[f32; 3]>,
    binormals: &mut Vec<[f32; 3]>,
) where
    I: Iterator<Item = [f32; 3]>,
{
    #[inline]
    fn dot(a: &[f32; 3], b: &[f32; 3]) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }
    #[inline]
    fn sub(a: &[f32; 3], b: &[f32; 3]) -> [f32; 3] {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }
    #[inline]
    fn scale(a: &[f32; 3], s: f32) -> [f32; 3] {
        [a[0] * s, a[1] * s, a[2] * s]
    }
    #[inline]
    fn cross(a: &[f32; 3], b: &[f32; 3]) -> [f32; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }
    #[inline]
    fn norm(a: &[f32; 3]) -> f32 {
        (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
    }

    normals.clear();
    binormals.clear();
    if count == 0 {
        return;
    }
    normals.reserve(count);
    binormals.reserve(count);

    let reference: [f32; 3] = if first_tangent[2].abs() > 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    // `nv` is the horizontal cross-section width axis (perpendicular to both
    // `reference` (world +Z for horizontal beads) and `first_tangent`).
    // `bin = cross(tangent, nv)` then points along world +Z (layer height axis),
    // matching `UnitRing` (vertex 0 at sn = -1 => layer bottom, top at sn = +1)
    // and keeping outward CCW triangle winding (cross(bin, t) == +nv).
    let mut nv = cross(&reference, &first_tangent);
    let mut nl = norm(&nv);
    if nl < 1e-9 {
        nv = [1.0, 0.0, 0.0];
        nl = 1.0;
    }
    nv = scale(&nv, 1.0 / nl);
    for t in tangents {
        if !normals.is_empty() {
            nv = sub(&nv, &scale(&t, dot(&nv, &t)));
            let l = norm(&nv);
            if l < 1e-9 {
                let fb: [f32; 3] = if t[2].abs() > 0.9 {
                    [1.0, 0.0, 0.0]
                } else {
                    [0.0, 0.0, 1.0]
                };
                nv = cross(&fb, &t);
                let l2 = norm(&nv).max(1e-9);
                nv = scale(&nv, 1.0 / l2);
            } else {
                nv = scale(&nv, 1.0 / l);
            }
        }
        let b = cross(&t, &nv);
        let bl = norm(&b).max(1e-9);
        normals.push(nv);
        binormals.push(scale(&b, 1.0 / bl));
    }
}

/// Parallel-transport frames: each normal is the previous normal minus its
/// tangent component, renormalized. No Frenet flips on near-straight runs.
/// Returns (normals, binormals), one per station.
pub fn parallel_transport_frames(tangents: &[[f32; 3]]) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
    let n = tangents.len();
    let mut normals = Vec::with_capacity(n);
    let mut binormals = Vec::with_capacity(n);
    if n > 0 {
        parallel_transport_frames_from_iter(
            n,
            tangents[0],
            tangents.iter().copied(),
            &mut normals,
            &mut binormals,
        );
    }
    (normals, binormals)
}

/// Sweep an elliptical tube along stations. Caps only at true run ends
/// (`cap_start`/`cap_end`); interior has no joints by construction.
pub fn sweep_tube(
    stations: &[SweepStation],
    sides: usize,
    cap_start: bool,
    cap_end: bool,
) -> SweptHull {
    assert!(sides >= 3, "tube needs at least 3 sides");
    assert!(stations.len() >= 2, "need at least 2 stations");

    let n_r = stations.len();
    let mut normals = Vec::with_capacity(n_r);
    let mut binormals = Vec::with_capacity(n_r);
    parallel_transport_frames_from_iter(
        n_r,
        stations[0].tangent,
        stations.iter().map(|s| s.tangent),
        &mut normals,
        &mut binormals,
    );

    let ring_cs = UnitRing::new(sides);
    let cs = ring_cs.as_slice();
    let total_verts = n_r * sides + usize::from(cap_start) + usize::from(cap_end);
    let total_indices =
        (n_r - 1) * sides * 6 + (usize::from(cap_start) + usize::from(cap_end)) * sides * 3;
    let mut hull = SweptHull {
        positions: Vec::with_capacity(total_verts),
        normals: Vec::with_capacity(total_verts),
        indices: Vec::with_capacity(total_indices),
        rings: Vec::with_capacity(n_r),
    };

    for (r, st) in stations.iter().enumerate() {
        let mut ring = Vec::with_capacity(sides);
        let w2 = st.width_mm / 2.0;
        let h2 = st.height_mm / 2.0;
        let w2s = w2.max(1e-9);
        let h2s = h2.max(1e-9);
        let nrm = normals[r];
        let bin = binormals[r];
        for &(cn, sn) in cs {
            ring.push(hull.positions.len() as u32);
            hull.positions.push([
                st.pos[0] + nrm[0] * cn * w2 + bin[0] * sn * h2,
                st.pos[1] + nrm[1] * cn * w2 + bin[1] * sn * h2,
                st.pos[2] + nrm[2] * cn * w2 + bin[2] * sn * h2,
            ]);
            let nx = nrm[0] * cn / w2s + bin[0] * sn / h2s;
            let ny = nrm[1] * cn / w2s + bin[1] * sn / h2s;
            let nz = nrm[2] * cn / w2s + bin[2] * sn / h2s;
            let l = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-9);
            hull.normals.push([nx / l, ny / l, nz / l]);
        }
        hull.rings.push(ring);
    }
    for r in 0..n_r - 1 {
        let r0 = (r * sides) as u32;
        let r1 = ((r + 1) * sides) as u32;
        for i in 0..sides {
            let j = if i + 1 == sides { 0 } else { i + 1 };
            let a = r0 + i as u32;
            let b = r0 + j as u32;
            let c = r1 + j as u32;
            let d = r1 + i as u32;
            hull.indices.extend_from_slice(&[a, b, c, a, c, d]);
        }
    }
    if cap_start {
        let c = hull.positions.len() as u32;
        hull.positions.push(stations[0].pos);
        let t = stations[0].tangent;
        hull.normals.push([-t[0], -t[1], -t[2]]);
        for i in 0..sides {
            let j = if i + 1 == sides { 0 } else { i + 1 };
            hull.indices.extend_from_slice(&[c, j as u32, i as u32]);
        }
    }
    if cap_end {
        let c = hull.positions.len() as u32;
        let last = n_r - 1;
        let r_last = (last * sides) as u32;
        hull.positions.push(stations[last].pos);
        hull.normals.push(stations[last].tangent);
        for i in 0..sides {
            let j = if i + 1 == sides { 0 } else { i + 1 };
            hull.indices
                .extend_from_slice(&[c, r_last + i as u32, r_last + j as u32]);
        }
    }
    hull
}

/// Watertight audit: every edge shared by exactly 2 triangles (closed
/// manifold), Euler characteristic chi = V - E + F. Returns
/// (closed, chi, verts, faces, edges, boundary_edges, degenerate, nan_count).
#[allow(clippy::type_complexity)]
pub fn audit_hull(hull: &SweptHull) -> (bool, i64, usize, usize, usize, usize, usize, usize) {
    use std::collections::BTreeMap; // std host render path (tube.rs is core-compatible; sweep targets the viewer harness + native preview)
    let v = hull.positions.len();
    let f = hull.indices.len() / 3;
    let mut nan = 0usize;
    for p in &hull.positions {
        if !(p[0].is_finite() && p[1].is_finite() && p[2].is_finite()) {
            nan += 1;
        }
    }
    let mut edges: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    let mut degenerate = 0usize;
    for tri in hull.indices.chunks_exact(3) {
        let (a, b, c) = (tri[0], tri[1], tri[2]);
        let pa = hull.positions[a as usize];
        let pb = hull.positions[b as usize];
        let pc = hull.positions[c as usize];
        let ux = pb[0] - pa[0];
        let uy = pb[1] - pa[1];
        let uz = pb[2] - pa[2];
        let vx = pc[0] - pa[0];
        let vy = pc[1] - pa[1];
        let vz = pc[2] - pa[2];
        let nx = uy * vz - uz * vy;
        let ny = uz * vx - ux * vz;
        let nz = ux * vy - uy * vx;
        if (nx * nx + ny * ny + nz * nz).sqrt() < 1e-18 {
            degenerate += 1;
        }
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let key = if p < q { (p, q) } else { (q, p) };
            *edges.entry(key).or_insert(0) += 1;
        }
    }
    let mut boundary = 0usize;
    let mut nonmanifold = 0usize;
    for &n in edges.values() {
        if n == 1 {
            boundary += 1;
        } else if n != 2 {
            nonmanifold += 1;
        }
    }
    let e = edges.len();
    let chi = v as i64 - e as i64 + f as i64;
    (
        boundary == 0 && nonmanifold == 0 && nan == 0,
        chi,
        v,
        f,
        e,
        boundary,
        degenerate,
        nan,
    )
}

/// Hot vertex stream (16 B) for continuous swept-tube rendering (`swept_v2.wgsl`).
/// Holds only position + feature role (`@location(0)`, `@location(3)`) so depth/shadow
/// passes stream 16 B/vertex instead of 40 B/vertex.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct SweptVertexHot {
    pub pos: [f32; 3],
    pub line_type: u32,
}

/// Cold vertex stream (24 B) for continuous swept-tube rendering (`swept_v2.wgsl`).
/// Holds shading normal + heat color (`@location(1)`, `@location(2)`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct SweptVertexCold {
    pub normal: [f32; 3],
    pub heat: [f32; 3],
}

#[inline]
fn norm3(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 1e-12 {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        [1.0, 0.0, 0.0]
    }
}

#[inline]
fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

#[derive(Default)]
pub struct SweepScratch {
    pts: Vec<[f32; 3]>,
    widths: Vec<f32>,
    heights: Vec<f32>,
    heats: Vec<[f32; 3]>,
    tangents: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    binormals: Vec<[f32; 3]>,
}

/// Deterministic sub-micron Z micro-offset (mm) that breaks exact coplanar
/// Z-fighting between overlapping beads on the same layer (e.g., infill anchors
/// touching inner walls, perimeter seams, or saddle overlaps). Magnitudes stay
/// within 0..0.006 mm (6 um) — visually imperceptible, well above 24-bit depth
/// resolution at normal orbit distances.
#[inline]
fn role_run_z_bias(line_type: u32, run_idx: usize) -> f32 {
    let role_bias = match line_type {
        1 => 0.0040,      // outer wall wins over inner wall / infill
        7 | 11 => 0.0032, // overhang / hole walls
        2 | 12 => 0.0022, // inner wall / brick
        3 | 5 => 0.0014,  // skin / bridge
        4 => 0.0000,      // infill base
        0 => 0.0050,      // travel hairline above beads
        _ => 0.0010,
    };
    let run_jitter = ((run_idx % 5) as f32 - 2.0) * 0.00035;
    role_bias + run_jitter
}

fn sweep_run_into(
    run: &[ToolpathSegmentInstance],
    run_idx: usize,
    sides: usize,
    unit_ring: &[(f32, f32)],
    scratch: &mut SweepScratch,
    hot: &mut Vec<SweptVertexHot>,
    cold: &mut Vec<SweptVertexCold>,
    indices: &mut Vec<u32>,
) {
    // 1.02x vertical overlap seals flat-top/flat-bottom FDM beads flush without
    // deep 18% interpenetration between stacked layers (which caused Z-fighting).
    const VERTICAL_OVERLAP: f32 = 1.02;

    let n = run.len() + 1;
    let z_bias = role_run_z_bias(run[0].line_type, run_idx);
    scratch.pts.clear();
    scratch.widths.clear();
    scratch.heights.clear();
    scratch.heats.clear();
    scratch.tangents.clear();
    scratch.pts.reserve(n);
    scratch.widths.reserve(n);
    scratch.heights.reserve(n);
    scratch.heats.reserve(n);
    scratch.tangents.reserve(n);

    let mut p0 = run[0].start_pos;
    p0[2] += z_bias;
    scratch.pts.push(p0);
    scratch.widths.push(run[0].extrusion_width.max(0.05));
    scratch
        .heights
        .push((run[0].layer_height * VERTICAL_OVERLAP).max(0.02));
    scratch.heats.push(run[0].heat_rgb);
    for seg in run {
        let mut pe = seg.end_pos;
        pe[2] += z_bias;
        scratch.pts.push(pe);
        scratch.widths.push(seg.extrusion_width.max(0.05));
        scratch
            .heights
            .push((seg.layer_height * VERTICAL_OVERLAP).max(0.02));
        scratch.heats.push(seg.heat_rgb);
    }

    let pts = &scratch.pts;
    // Carry `prev_dir` across stations so each segment direction is normalized
    // once instead of twice.
    let mut prev_dir = norm3([
        pts[1][0] - pts[0][0],
        pts[1][1] - pts[0][1],
        pts[1][2] - pts[0][2],
    ]);
    scratch.tangents.push(prev_dir);
    for k in 1..(n - 1) {
        let next_dir = norm3([
            pts[k + 1][0] - pts[k][0],
            pts[k + 1][1] - pts[k][1],
            pts[k + 1][2] - pts[k][2],
        ]);
        let sum = [
            prev_dir[0] + next_dir[0],
            prev_dir[1] + next_dir[1],
            prev_dir[2] + next_dir[2],
        ];
        let t = if sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2] > 1e-6 {
            norm3(sum)
        } else {
            next_dir
        };
        scratch.tangents.push(t);
        prev_dir = next_dir;
    }
    scratch.tangents.push(prev_dir);

    parallel_transport_frames_from_iter(
        n,
        scratch.tangents[0],
        scratch.tangents.iter().copied(),
        &mut scratch.normals,
        &mut scratch.binormals,
    );

    let line_type = run[0].line_type;
    let base_v = hot.len() as u32;
    hot.reserve(n * sides + 2);
    cold.reserve(n * sides + 2);
    indices.reserve((n - 1) * sides * 6 + 6 * sides);

    for r in 0..n {
        let pos_r = scratch.pts[r];
        let w2 = scratch.widths[r] * 0.5;
        let h2 = scratch.heights[r] * 0.5;
        let w2s = w2.max(1e-9);
        let h2s = h2.max(1e-9);
        let nrm = scratch.normals[r];
        let bin = scratch.binormals[r];
        let heat = scratch.heats[r];
        for &(cn, sn) in unit_ring {
            let pos = [
                pos_r[0] + nrm[0] * cn * w2 + bin[0] * sn * h2,
                pos_r[1] + nrm[1] * cn * w2 + bin[1] * sn * h2,
                pos_r[2] + nrm[2] * cn * w2 + bin[2] * sn * h2,
            ];
            let nx = nrm[0] * cn / w2s + bin[0] * sn / h2s;
            let ny = nrm[1] * cn / w2s + bin[1] * sn / h2s;
            let nz = nrm[2] * cn / w2s + bin[2] * sn / h2s;
            let l = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-9);
            hot.push(SweptVertexHot { pos, line_type });
            cold.push(SweptVertexCold {
                normal: [nx / l, ny / l, nz / l],
                heat,
            });
        }
    }

    // Preserve exact cap-center heat assignment from `(vi / sides).min(n - 1)`:
    // both start cap center (`vi = n * sides`) and end cap center (`vi = n * sides + 1`)
    // receive `heats[n - 1]`.
    let cap_heat = scratch.heats[n - 1];
    let c_start = hot.len() as u32;
    let t0 = scratch.tangents[0];
    hot.push(SweptVertexHot {
        pos: scratch.pts[0],
        line_type,
    });
    cold.push(SweptVertexCold {
        normal: [-t0[0], -t0[1], -t0[2]],
        heat: cap_heat,
    });
    let c_end = hot.len() as u32;
    let t_last = scratch.tangents[n - 1];
    hot.push(SweptVertexHot {
        pos: scratch.pts[n - 1],
        line_type,
    });
    cold.push(SweptVertexCold {
        normal: t_last,
        heat: cap_heat,
    });

    for r in 0..n - 1 {
        let r0 = base_v + (r * sides) as u32;
        let r1 = base_v + ((r + 1) * sides) as u32;
        for i in 0..sides {
            let j = if i + 1 == sides { 0 } else { i + 1 };
            let a = r0 + i as u32;
            let b = r0 + j as u32;
            let c = r1 + j as u32;
            let d = r1 + i as u32;
            indices.extend_from_slice(&[a, b, c, a, c, d]);
        }
    }
    for i in 0..sides {
        let j = if i + 1 == sides { 0 } else { i + 1 };
        indices.extend_from_slice(&[c_start, base_v + j as u32, base_v + i as u32]);
    }
    let r_last = base_v + ((n - 1) * sides) as u32;
    for i in 0..sides {
        let j = if i + 1 == sides { 0 } else { i + 1 };
        indices.extend_from_slice(&[c_end, r_last + i as u32, r_last + j as u32]);
    }
}

/// Group contiguous extrusion segments (`line_type != 14`) into continuous
/// polylines and sweep each with parallel-transport frames (`sweep_tube`).
pub fn sweep_segments_to_mesh(
    segments: &[ToolpathSegmentInstance],
    sides: usize,
) -> (Vec<SweptVertexHot>, Vec<SweptVertexCold>, Vec<u32>) {
    if segments.is_empty() {
        assert!(sides >= 3, "tube needs at least 3 sides");
        return (Vec::new(), Vec::new(), Vec::new());
    }
    let mut scratch = SweepScratch::default();
    let mut hot = Vec::with_capacity(segments.len() * sides + 2);
    let mut cold = Vec::with_capacity(segments.len() * sides + 2);
    let mut indices = Vec::with_capacity(segments.len() * sides * 6);
    sweep_segments_into(segments, sides, &mut scratch, &mut hot, &mut cold, &mut indices);
    (hot, cold, indices)
}

/// Appends swept tube geometry directly into caller-owned `hot`, `cold`, and `indices`
/// using a reusable `SweepScratch`, avoiding intermediate per-layer allocations.
pub fn sweep_segments_into(
    segments: &[ToolpathSegmentInstance],
    sides: usize,
    scratch: &mut SweepScratch,
    hot: &mut Vec<SweptVertexHot>,
    cold: &mut Vec<SweptVertexCold>,
    indices: &mut Vec<u32>,
) {
    assert!(sides >= 3, "tube needs at least 3 sides");
    const CONTIGUOUS_EPS2: f32 = 1e-4; // (0.01 mm)^2 — absorbs f32 spline endpoint ULP noise

    if segments.is_empty() {
        return;
    }

    let unit_ring = UnitRing::new(sides);
    let ring_cs = unit_ring.as_slice();
    let mut i = 0;
    let mut run_idx = 0usize;
    while i < segments.len() {
        let first = &segments[i];
        // Skip travel moves (14) and zero-length degenerates.
        if first.line_type == 14 || dist2(first.start_pos, first.end_pos) < 1e-12 {
            i += 1;
            continue;
        }
        let mut end = i + 1;
        while end < segments.len() {
            let prev = &segments[end - 1];
            let next = &segments[end];
            if next.line_type == first.line_type
                && dist2(prev.end_pos, next.start_pos) <= CONTIGUOUS_EPS2
                && dist2(next.start_pos, next.end_pos) >= 1e-12
            {
                end += 1;
            } else {
                break;
            }
        }

        sweep_run_into(
            &segments[i..end],
            run_idx,
            sides,
            ring_cs,
            scratch,
            hot,
            cold,
            indices,
        );
        run_idx += 1;

        i = end;
    }
}

/// Collect extruded printed segments (`line_type` in `1..=12` and enabled in
/// `feature_mask`) directly into analytical 32-byte [`crate::bvh::PtBead`]
/// elliptic-capsule primitives (zero polygonization, exact C^1 capsule surface).
pub fn collect_pt_beads(
    segments: &[ToolpathSegmentInstance],
    feature_mask: u32,
    out: &mut Vec<crate::bvh::PtBead>,
) {
    const VERTICAL_OVERLAP: f32 = 1.02;
    for seg in segments {
        let lt = seg.line_type;
        if lt == 0
            || lt >= 13
            || ((feature_mask >> lt) & 1) == 0
            || dist2(seg.start_pos, seg.end_pos) < 1e-12
        {
            continue;
        }
        let r_xy = seg.extrusion_width.max(0.05) * 0.5;
        let r_z = (seg.layer_height * VERTICAL_OVERLAP).max(0.02) * 0.5;
        out.push(crate::bvh::PtBead::new(seg.start_pos, seg.end_pos, r_xy, r_z));
    }
}

/// Sweep only extruded printed segments (`line_type` in `1..=12` and enabled in
/// `feature_mask`) directly into compact 24-byte [`crate::bvh::PtVertex`]
/// buffers carrying octahedral surface normals, analytic nozzle extrusion
/// tangents, and cross-section `profile_v` in `[-1, 1]`. Appends into `verts`
/// and `indices` so callers can stream per-layer without an intermediate 40-byte
/// `SweptVertex` allocation.
pub fn sweep_segments_into_pt_mesh(
    segments: &[ToolpathSegmentInstance],
    sides: usize,
    feature_mask: u32,
    verts: &mut Vec<crate::bvh::PtVertex>,
    indices: &mut Vec<u32>,
) {
    assert!(sides >= 3, "tube needs at least 3 sides");
    const CONTIGUOUS_EPS2: f32 = 1e-4;
    const VERTICAL_OVERLAP: f32 = 1.02;
    if segments.is_empty() {
        return;
    }
    let unit_ring = UnitRing::new(sides);
    let ring_cs = unit_ring.as_slice();
    let mut scratch = SweepScratch::default();
    let mut i = 0;
    let mut run_idx = 0usize;
    while i < segments.len() {
        let first = &segments[i];
        let lt = first.line_type;
        if lt == 0
            || lt >= 13
            || ((feature_mask >> lt) & 1) == 0
            || dist2(first.start_pos, first.end_pos) < 1e-12
        {
            i += 1;
            continue;
        }
        let mut end = i + 1;
        while end < segments.len() {
            let prev = &segments[end - 1];
            let next = &segments[end];
            if next.line_type == lt
                && dist2(prev.end_pos, next.start_pos) <= CONTIGUOUS_EPS2
                && dist2(next.start_pos, next.end_pos) >= 1e-12
            {
                end += 1;
            } else {
                break;
            }
        }
        let run = &segments[i..end];
        let n = run.len() + 1;
        let z_bias = role_run_z_bias(lt, run_idx);
        scratch.pts.clear();
        scratch.widths.clear();
        scratch.heights.clear();
        scratch.tangents.clear();
        let mut p0 = run[0].start_pos;
        p0[2] += z_bias;
        scratch.pts.push(p0);
        scratch.widths.push(run[0].extrusion_width.max(0.05));
        scratch.heights.push((run[0].layer_height * VERTICAL_OVERLAP).max(0.02));
        for seg in run {
            let mut pe = seg.end_pos;
            pe[2] += z_bias;
            scratch.pts.push(pe);
            scratch.widths.push(seg.extrusion_width.max(0.05));
            scratch.heights.push((seg.layer_height * VERTICAL_OVERLAP).max(0.02));
        }
        let pts = &scratch.pts;
        for k in 0..n {
            let t = if k == 0 {
                norm3([pts[1][0] - pts[0][0], pts[1][1] - pts[0][1], pts[1][2] - pts[0][2]])
            } else if k + 1 == n {
                norm3([pts[n - 1][0] - pts[n - 2][0], pts[n - 1][1] - pts[n - 2][1], pts[n - 1][2] - pts[n - 2][2]])
            } else {
                let d0 = norm3([pts[k][0] - pts[k - 1][0], pts[k][1] - pts[k - 1][1], pts[k][2] - pts[k - 1][2]]);
                let d1 = norm3([pts[k + 1][0] - pts[k][0], pts[k + 1][1] - pts[k][1], pts[k + 1][2] - pts[k][2]]);
                let sum = [d0[0] + d1[0], d0[1] + d1[1], d0[2] + d1[2]];
                if sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2] > 1e-6 {
                    norm3(sum)
                } else {
                    d1
                }
            };
            scratch.tangents.push(t);
        }
        parallel_transport_frames_from_iter(
            n,
            scratch.tangents[0],
            scratch.tangents.iter().copied(),
            &mut scratch.normals,
            &mut scratch.binormals,
        );
        let base_v = verts.len() as u32;
        for r in 0..n {
            let pos_r = scratch.pts[r];
            let w2 = scratch.widths[r] * 0.5;
            let h2 = scratch.heights[r] * 0.5;
            let w2s = w2.max(1e-9);
            let h2s = h2.max(1e-9);
            let nrm = scratch.normals[r];
            let bin = scratch.binormals[r];
            let tan = scratch.tangents[r];
            for &(cn, sn) in ring_cs {
                let pos = [
                    pos_r[0] + nrm[0] * cn * w2 + bin[0] * sn * h2,
                    pos_r[1] + nrm[1] * cn * w2 + bin[1] * sn * h2,
                    pos_r[2] + nrm[2] * cn * w2 + bin[2] * sn * h2,
                ];
                let nvec = norm3([
                    nrm[0] * cn / w2s + bin[0] * sn / h2s,
                    nrm[1] * cn / w2s + bin[1] * sn / h2s,
                    nrm[2] * cn / w2s + bin[2] * sn / h2s,
                ]);
                verts.push(crate::bvh::PtVertex::new(pos, nvec, tan, sn, 1));
            }
        }
        let c_start = verts.len() as u32;
        let t0 = scratch.tangents[0];
        verts.push(crate::bvh::PtVertex::new(
            scratch.pts[0],
            [-t0[0], -t0[1], -t0[2]],
            t0,
            0.0,
            1,
        ));
        let c_end = verts.len() as u32;
        let tl = scratch.tangents[n - 1];
        verts.push(crate::bvh::PtVertex::new(scratch.pts[n - 1], tl, tl, 0.0, 1));
        for r in 0..n - 1 {
            let r0 = base_v + (r * sides) as u32;
            let r1 = base_v + ((r + 1) * sides) as u32;
            for k in 0..sides {
                let j = if k + 1 == sides { 0 } else { k + 1 };
                let (a, b, c, d) = (r0 + k as u32, r0 + j as u32, r1 + j as u32, r1 + k as u32);
                indices.extend_from_slice(&[a, b, c, a, c, d]);
            }
        }
        for k in 0..sides {
            let j = if k + 1 == sides { 0 } else { k + 1 };
            indices.extend_from_slice(&[c_start, base_v + j as u32, base_v + k as u32]);
        }
        let r_last = base_v + ((n - 1) * sides) as u32;
        for k in 0..sides {
            let j = if k + 1 == sides { 0 } else { k + 1 };
            indices.extend_from_slice(&[c_end, r_last + k as u32, r_last + j as u32]);
        }
        run_idx += 1;
        i = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

    /// Real benchy gyroid packet (captured 2026-11-26, packet 44776, role 4):
    /// 1.28 mm chord, 0.256 mm sagitta — the squiggly infill case.
    fn squiggle_packet() -> VectraIrQuinticSplinePacket {
        let mut pkt = VectraIrQuinticSplinePacket {
            poly_x: [130.33394, 0.0, 0.0, 6.2001114, -8.929237, 3.5338907],
            poly_y: [108.15231, 0.0, 0.0, 7.900985, -11.200575, 4.299591],
            poly_z: [15.732, 0.0, 0.0, 0.0, 0.0, 0.0],
            area_poly: [0.09576, 0.0, 0.0, 0.0],
            duration_ticks: 100,
            target_extruder_mm: 0.0,
            target_hotend_temp_c: 215.0,
            part_fan_pwm: 0,
            reserved_pad: 4,
            feedforward_flags: FeedforwardEventFlags::NONE,
            crc32c: 0,
        };
        pkt.crc32c = pkt.compute_crc32c();
        pkt
    }

    #[test]
    fn squiggle_sweeps_watertight_at_every_lod() {
        let pkt = squiggle_packet();
        let stations = sample_packet_adaptive(&pkt, 0.002, 0.42, 0.228);
        // Adaptive sampling resolves the curve but stays bounded.
        assert!(
            stations.len() >= 4 && stations.len() <= 64,
            "stations={}",
            stations.len()
        );
        // Endpoints preserved exactly.
        assert_eq!(stations[0].pos, pkt.eval_position(0.0));
        assert_eq!(stations[stations.len() - 1].pos, pkt.eval_position(1.0));
        for sides in [3usize, 6, 8, 16] {
            let hull = sweep_tube(&stations, sides, true, true);
            let (closed, chi, _, _, _, boundary, degenerate, nan) = audit_hull(&hull);
            assert_eq!(nan, 0, "sides={sides}");
            assert_eq!(degenerate, 0, "sides={sides}");
            assert_eq!(boundary, 0, "sides={sides}");
            assert!(closed, "sides={sides}");
            assert_eq!(chi, 2, "sides={sides}: Euler characteristic of a closed hull");
        }
    }

    #[test]
    fn straight_run_collapses_to_two_stations_and_stays_closed() {
        let mut pkt = squiggle_packet();
        pkt.poly_x = [0.0, 5.0, 0.0, 0.0, 0.0, 0.0];
        pkt.poly_y = [0.0; 6];
        pkt.poly_z = [0.2, 0.0, 0.0, 0.0, 0.0, 0.0];
        let stations = sample_packet_adaptive(&pkt, 0.002, 0.42, 0.2);
        assert_eq!(stations.len(), 2, "straight needs exactly 2 stations");
        let hull = sweep_tube(&stations, 8, true, true);
        let (closed, chi, _, _, _, _, _, _) = audit_hull(&hull);
        assert!(closed);
        assert_eq!(chi, 2);
    }

    #[test]
    fn open_tube_without_caps_has_boundary_but_no_nonmanifold() {
        let pkt = squiggle_packet();
        let stations = sample_packet_adaptive(&pkt, 0.002, 0.42, 0.228);
        let hull = sweep_tube(&stations, 8, false, false);
        let (closed, _, _, _, _, boundary, _, _) = audit_hull(&hull);
        assert!(!closed, "uncapped tube is open by design");
        assert_eq!(boundary, 16, "two open rings of 8 edges each");
    }

    #[test]
    fn frames_have_unit_normals_and_perpendicular_tangents() {
        let pkt = squiggle_packet();
        let stations = sample_packet_adaptive(&pkt, 0.002, 0.42, 0.228);
        let tangents: Vec<[f32; 3]> = stations.iter().map(|s| s.tangent).collect();
        let (normals, binormals) = parallel_transport_frames(&tangents);
        for ((n, b), t) in normals.iter().zip(binormals.iter()).zip(tangents.iter()) {
            let ln = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            let lb = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
            assert!((ln - 1.0).abs() < 1e-5, "unit normal");
            assert!((lb - 1.0).abs() < 1e-5, "unit binormal");
            let d = (n[0] * t[0] + n[1] * t[1] + n[2] * t[2]).abs();
            assert!(d < 1e-5, "normal perpendicular to tangent");
        }
    }

    #[test]
    fn sweep_segments_joins_contiguous_curve_into_single_mesh() {
        let mk = |s: [f32; 3], e: [f32; 3], lt: u32| ToolpathSegmentInstance {
            start_pos: s,
            extrusion_width: 0.42,
            end_pos: e,
            layer_height: 0.2,
            heat_rgb: [0.5, 0.5, 0.5],
            line_type: lt,
        };
        let segs = vec![
            mk([0.0, 0.0, 0.2], [1.0, 0.0, 0.25], 1),
            mk([1.0, 0.0, 0.25], [1.8, 0.6, 0.35], 1),
            mk([1.8, 0.6, 0.35], [2.0, 1.5, 0.5], 1),
            mk([2.0, 1.5, 0.5], [10.0, 10.0, 0.5], 14), // travel skipped
        ];
        let (hot, cold, indices) = sweep_segments_to_mesh(&segs, 8);
        // 4 stations * 8 sides + 2 cap centers = 34 vertices
        assert_eq!(hot.len(), 34);
        assert_eq!(cold.len(), 34);
        assert!(!indices.is_empty());
        assert!(hot.iter().all(|v| v.line_type == 1));
    }

    fn ref_sweep_segments_to_mesh(
        segments: &[ToolpathSegmentInstance],
        sides: usize,
    ) -> (Vec<SweptVertexHot>, Vec<SweptVertexCold>, Vec<u32>) {
        const VERTICAL_OVERLAP: f32 = 1.02;
        const CONTIGUOUS_EPS2: f32 = 1e-4;

        let mut hot = Vec::with_capacity(segments.len() * sides + 2);
        let mut cold = Vec::with_capacity(segments.len() * sides + 2);
        let mut indices = Vec::with_capacity(segments.len() * sides * 6);
        let mut i = 0;
        let mut run_idx = 0usize;
        while i < segments.len() {
            let first = &segments[i];
            if first.line_type == 14 || dist2(first.start_pos, first.end_pos) < 1e-12 {
                i += 1;
                continue;
            }
            let mut end = i + 1;
            while end < segments.len() {
                let prev = &segments[end - 1];
                let next = &segments[end];
                if next.line_type == first.line_type
                    && dist2(prev.end_pos, next.start_pos) <= CONTIGUOUS_EPS2
                    && dist2(next.start_pos, next.end_pos) >= 1e-12
                {
                    end += 1;
                } else {
                    break;
                }
            }

            let run = &segments[i..end];
            let z_bias = role_run_z_bias(run[0].line_type, run_idx);
            run_idx += 1;
            let mut pts = Vec::with_capacity(run.len() + 1);
            let mut widths = Vec::with_capacity(run.len() + 1);
            let mut heights = Vec::with_capacity(run.len() + 1);
            let mut heats = Vec::with_capacity(run.len() + 1);

            let mut p0 = run[0].start_pos;
            p0[2] += z_bias;
            pts.push(p0);
            widths.push(run[0].extrusion_width.max(0.05));
            heights.push((run[0].layer_height * VERTICAL_OVERLAP).max(0.02));
            heats.push(run[0].heat_rgb);
            for seg in run {
                let mut pe = seg.end_pos;
                pe[2] += z_bias;
                pts.push(pe);
                widths.push(seg.extrusion_width.max(0.05));
                heights.push((seg.layer_height * VERTICAL_OVERLAP).max(0.02));
                heats.push(seg.heat_rgb);
            }

            let n = pts.len();
            let mut stations = Vec::with_capacity(n);
            for k in 0..n {
                let t = if k == 0 {
                    norm3([
                        pts[1][0] - pts[0][0],
                        pts[1][1] - pts[0][1],
                        pts[1][2] - pts[0][2],
                    ])
                } else if k + 1 == n {
                    norm3([
                        pts[n - 1][0] - pts[n - 2][0],
                        pts[n - 1][1] - pts[n - 2][1],
                        pts[n - 1][2] - pts[n - 2][2],
                    ])
                } else {
                    let d0 = norm3([
                        pts[k][0] - pts[k - 1][0],
                        pts[k][1] - pts[k - 1][1],
                        pts[k][2] - pts[k - 1][2],
                    ]);
                    let d1 = norm3([
                        pts[k + 1][0] - pts[k][0],
                        pts[k + 1][1] - pts[k][1],
                        pts[k + 1][2] - pts[k][2],
                    ]);
                    let sum = [d0[0] + d1[0], d0[1] + d1[1], d0[2] + d1[2]];
                    if sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2] > 1e-6 {
                        norm3(sum)
                    } else {
                        d1
                    }
                };
                stations.push(SweepStation {
                    pos: pts[k],
                    tangent: t,
                    width_mm: widths[k],
                    height_mm: heights[k],
                });
            }

            let hull = sweep_tube(&stations, sides, true, true);
            let base_v = hot.len() as u32;
            for (vi, (&pos, &normal)) in hull.positions.iter().zip(hull.normals.iter()).enumerate() {
                let station_idx = (vi / sides).min(n - 1);
                hot.push(SweptVertexHot {
                    pos,
                    line_type: first.line_type,
                });
                cold.push(SweptVertexCold {
                    normal,
                    heat: heats[station_idx],
                });
            }
            for idx in hull.indices {
                indices.push(base_v + idx);
            }

            i = end;
        }
        (hot, cold, indices)
    }

    fn assert_swept_mesh_bit_identical(
        got: &(Vec<SweptVertexHot>, Vec<SweptVertexCold>, Vec<u32>),
        want: &(Vec<SweptVertexHot>, Vec<SweptVertexCold>, Vec<u32>),
    ) {
        assert_eq!(got.0.len(), want.0.len(), "hot vertex count mismatch");
        assert_eq!(got.1.len(), want.1.len(), "cold vertex count mismatch");
        assert_eq!(got.2, want.2, "index buffer mismatch");
        for (idx, (a, b)) in got.0.iter().zip(want.0.iter()).enumerate() {
            assert_eq!(
                bytemuck::bytes_of(a),
                bytemuck::bytes_of(b),
                "hot vertex {idx} differs bit-wise: got={a:?} want={b:?}"
            );
        }
        for (idx, (a, b)) in got.1.iter().zip(want.1.iter()).enumerate() {
            assert_eq!(
                bytemuck::bytes_of(a),
                bytemuck::bytes_of(b),
                "cold vertex {idx} differs bit-wise: got={a:?} want={b:?}"
            );
        }
    }

    #[test]
    fn sweep_segments_matches_reference_across_edge_cases() {
        let mk = |s: [f32; 3], e: [f32; 3], lt: u32, w: f32, h: f32, heat: [f32; 3]| {
            ToolpathSegmentInstance {
                start_pos: s,
                extrusion_width: w,
                end_pos: e,
                layer_height: h,
                heat_rgb: heat,
                line_type: lt,
            }
        };

        let mixed = vec![
            // Leading travel & zero-length degenerate.
            mk([0.0, 0.0, 0.2], [1.0, 0.0, 0.2], 14, 0.4, 0.2, [0.0, 0.0, 0.0]),
            mk([1.0, 0.0, 0.2], [1.0, 0.0, 0.2], 1, 0.4, 0.2, [0.1, 0.2, 0.3]),
            // Run 1: varying heat_rgb (verifies cap-center heat invariant), 180-deg reversal,
            // and micro-gap within CONTIGUOUS_EPS2.
            mk([1.0, 0.0, 0.2], [3.0, 0.0, 0.2], 1, 0.42, 0.20, [0.1, 0.0, 0.0]),
            mk([3.0005, 0.0, 0.2], [1.0, 0.0, 0.2], 1, 0.45, 0.22, [0.9, 0.4, 0.2]),
            // Zero-length break inside same line_type forces run split.
            mk([1.0, 0.0, 0.2], [1.0, 0.0, 0.2], 1, 0.42, 0.20, [0.2, 0.2, 0.2]),
            // Run 2: vertical tangent (+Z and -Z) on role 2.
            mk([1.0, 0.0, 0.2], [1.0, 0.0, 2.2], 2, 0.38, 0.18, [0.2, 0.8, 0.1]),
            mk([1.0, 0.0, 2.2], [1.0, 0.0, 0.5], 2, 0.40, 0.20, [0.3, 0.7, 0.9]),
            // Line-type switch without gap starts a new run.
            mk([1.0, 0.0, 0.5], [4.0, 2.0, 0.5], 4, 0.50, 0.25, [0.6, 0.6, 0.6]),
            // Travel break then final clamped minimum width/height run.
            mk([4.0, 2.0, 0.5], [10.0, 10.0, 0.5], 14, 0.4, 0.2, [0.0; 3]),
            mk([10.0, 10.0, 0.5], [12.0, 10.0, 0.5], 3, 0.001, 0.001, [1.0, 0.5, 0.0]),
        ];

        for sides in [3usize, 6, 8, 40] {
            let got = sweep_segments_to_mesh(&mixed, sides);
            let want = ref_sweep_segments_to_mesh(&mixed, sides);
            assert_swept_mesh_bit_identical(&got, &want);

            // Empty and travel/degenerate-only slices stay empty.
            let empty_res = sweep_segments_to_mesh(&[], sides);
            assert!(empty_res.0.is_empty() && empty_res.1.is_empty() && empty_res.2.is_empty());
            let travel_only = [
                mk([0.0, 0.0, 0.0], [5.0, 0.0, 0.0], 14, 0.4, 0.2, [0.0; 3]),
                mk([5.0, 0.0, 0.0], [5.0, 0.0, 0.0], 1, 0.4, 0.2, [0.0; 3]),
            ];
            let tr_res = sweep_segments_to_mesh(&travel_only, sides);
            assert!(tr_res.0.is_empty() && tr_res.1.is_empty() && tr_res.2.is_empty());
        }
    }

    #[test]
    #[should_panic(expected = "tube needs at least 3 sides")]
    fn sweep_segments_panics_when_sides_lt_3_even_on_empty() {
        let _ = sweep_segments_to_mesh(&[], 2);
    }

    #[test]
    fn sweep_tube_edge_cases_caps_sides_and_zero_tangent() {
        let stations = [
            SweepStation {
                pos: [0.0, 0.0, 0.2],
                tangent: [1.0, 0.0, 0.0],
                width_mm: 0.42,
                height_mm: 0.22,
            },
            SweepStation {
                pos: [2.0, 0.5, 0.4],
                tangent: [0.0, 0.0, 1.0],
                width_mm: 0.46,
                height_mm: 0.24,
            },
            SweepStation {
                pos: [2.0, 0.5, 2.4],
                tangent: [0.0, 0.0, 1.0],
                width_mm: 0.42,
                height_mm: 0.22,
            },
        ];

        for sides in [3usize, 6, 40] {
            for (cap_s, cap_e) in [(true, false), (false, true)] {
                let hull = sweep_tube(&stations, sides, cap_s, cap_e);
                assert_eq!(hull.rings.len(), stations.len());
                assert_eq!(
                    hull.positions.len(),
                    stations.len() * sides + usize::from(cap_s) + usize::from(cap_e)
                );
                let expected_idx = (stations.len() - 1) * sides * 6
                    + (usize::from(cap_s) + usize::from(cap_e)) * sides * 3;
                assert_eq!(hull.indices.len(), expected_idx);
                let (_, _, _, _, _, boundary, degenerate, nan) = audit_hull(&hull);
                assert_eq!(nan, 0, "sides={sides}");
                assert_eq!(degenerate, 0, "sides={sides}");
                assert_eq!(boundary, sides, "exactly one open ring of {sides} edges");
            }
        }

        // Zero-tangent fallback: must stay finite with no NaNs.
        let zero_t = [
            SweepStation {
                pos: [0.0, 0.0, 0.0],
                tangent: [0.0, 0.0, 0.0],
                width_mm: 0.4,
                height_mm: 0.2,
            },
            SweepStation {
                pos: [1.0, 0.0, 0.0],
                tangent: [0.0, 0.0, 0.0],
                width_mm: 0.4,
                height_mm: 0.2,
            },
        ];
        let hull = sweep_tube(&zero_t, 6, true, true);
        assert_eq!(hull.positions.len(), 2 * 6 + 2);
        assert!(hull
            .positions
            .iter()
            .chain(hull.normals.iter())
            .all(|v| v[0].is_finite() && v[1].is_finite() && v[2].is_finite()));
    }

    #[test]
    fn bench_sweep_segments_to_mesh_10k() {
        let mut segs = Vec::with_capacity(10_000);
        let mut pos = [0.0f32, 0.0, 0.2];
        for idx in 0..10_000usize {
            let angle = (idx as f32) * 0.13;
            let is_travel = idx % 25 == 24;
            let next = if is_travel {
                [pos[0] + 3.0, pos[1] + 1.5, pos[2] + 0.2]
            } else {
                [
                    pos[0] + angle.cos() * 0.8,
                    pos[1] + angle.sin() * 0.8,
                    pos[2],
                ]
            };
            segs.push(ToolpathSegmentInstance {
                start_pos: pos,
                extrusion_width: 0.42,
                end_pos: next,
                layer_height: 0.2,
                heat_rgb: [(idx % 10) as f32 * 0.1, 0.4, 0.7],
                line_type: if is_travel { 14 } else { ((idx / 25) % 4 + 1) as u32 },
            });
            pos = next;
        }

        let t0 = std::time::Instant::now();
        let got = sweep_segments_to_mesh(&segs, 8);
        let new_dt = t0.elapsed();

        let t1 = std::time::Instant::now();
        let want = ref_sweep_segments_to_mesh(&segs, 8);
        let ref_dt = t1.elapsed();

        assert_swept_mesh_bit_identical(&got, &want);
        eprintln!(
            "[bench] sweep_segments_to_mesh 10k segments (sides=8): new={:.3}ms vs ref={:.3}ms (verts={}, indices={})",
            new_dt.as_secs_f64() * 1000.0,
            ref_dt.as_secs_f64() * 1000.0,
            got.0.len(),
            got.2.len(),
        );
    }

    #[test]
    fn horizontal_bead_width_is_in_xy_and_height_is_in_z() {
        // Horizontal bead along +X with width=0.50mm, height=0.20mm at z=1.0mm.
        // Cross-section width MUST lie horizontally in Y (0.50mm), height MUST lie
        // vertically in Z (0.20mm), vertex 0 at exact layer bottom (z = 0.90mm),
        // and normals must point outward.
        let stations = vec![
            SweepStation {
                pos: [0.0, 0.0, 1.0],
                tangent: [1.0, 0.0, 0.0],
                width_mm: 0.50,
                height_mm: 0.20,
            },
            SweepStation {
                pos: [10.0, 0.0, 1.0],
                tangent: [1.0, 0.0, 0.0],
                width_mm: 0.50,
                height_mm: 0.20,
            },
        ];
        let hull = sweep_tube(&stations, 8, false, false);
        let (mut min_y, mut max_y) = (f32::MAX, f32::MIN);
        let (mut min_z, mut max_z) = (f32::MAX, f32::MIN);
        for (p, n) in hull.positions.iter().zip(hull.normals.iter()) {
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
            min_z = min_z.min(p[2]);
            max_z = max_z.max(p[2]);
            // Outward normal dot (p - centerline) must be positive
            let dy = p[1];
            let dz = p[2] - 1.0;
            assert!(
                dy * n[1] + dz * n[2] > 0.0,
                "normal {:?} not outward at {:?}",
                n,
                p
            );
        }
        assert!(
            ((max_y - min_y) - 0.50).abs() < 1e-4,
            "expected horizontal width 0.50mm, got {:.4}mm",
            max_y - min_y
        );
        assert!(
            ((max_z - min_z) - 0.20).abs() < 1e-4,
            "expected vertical height 0.20mm, got {:.4}mm",
            max_z - min_z
        );
        // Vertex 0 of ring 0 must be at exact layer bottom (z = 1.0 - 0.10 = 0.90)
        assert!((hull.positions[0][2] - 0.90).abs() < 1e-5);

        // Also verify sweep_segments_to_mesh agrees
        let seg = ToolpathSegmentInstance {
            start_pos: [0.0, 0.0, 1.0],
            extrusion_width: 0.50,
            end_pos: [10.0, 0.0, 1.0],
            layer_height: 0.20,
            heat_rgb: [1.0, 0.5, 0.0],
            line_type: 4,
        };
        let (verts, _cold, _idx) = sweep_segments_to_mesh(&[seg], 8);
        let vy_span = verts.iter().map(|v| v.pos[1]).fold(f32::MIN, f32::max)
            - verts.iter().map(|v| v.pos[1]).fold(f32::MAX, f32::min);
        let vz_span = verts.iter().map(|v| v.pos[2]).fold(f32::MIN, f32::max)
            - verts.iter().map(|v| v.pos[2]).fold(f32::MAX, f32::min);
        assert!((vy_span - 0.50).abs() < 1e-4, "vy_span={vy_span}");
        // `sweep_segments_to_mesh` applies `VERTICAL_OVERLAP = 1.02` to Z height.
        assert!((vz_span - 0.20 * 1.02).abs() < 1e-4, "vz_span={vz_span}");
    }

    #[test]
    fn fdm_stadium_cross_section_seals_45deg_gyroid_layers() {
        // Two stacked 45-deg Gyroid layers: dz = 0.228mm, dy = 0.228mm,
        // w = 0.45mm, h = 0.228mm. With the old 4-sided diamond `(0,-1),(1,0),...`,
        // top/bottom width was 0 and a massive daylight gap opened between layers.
        // With the flat-top/flat-bottom stadium profile (sides=4 & sides=6),
        // layer L's top flat and layer L+1's bottom flat overlap cleanly.
        for sides in [4usize, 6] {
            let seg_lo = ToolpathSegmentInstance::new(
                [0.0, 0.0, 1.000],
                [10.0, 0.0, 1.000],
                4,
                0.45,
                0.45,
                0.228,
                0.228,
            );
            let seg_hi = ToolpathSegmentInstance::new(
                [0.0, 0.228, 1.228],
                [10.0, 0.228, 1.228],
                4,
                0.45,
                0.45,
                0.228,
                0.228,
            );
            let (v_lo, _, _) = sweep_segments_to_mesh(&[seg_lo], sides);
            let (v_hi, _, _) = sweep_segments_to_mesh(&[seg_hi], sides);
            let lo_top_z = v_lo.iter().map(|v| v.pos[2]).fold(f32::MIN, f32::max);
            let hi_bot_z = v_hi.iter().map(|v| v.pos[2]).fold(f32::MAX, f32::min);
            assert!(
                lo_top_z > hi_bot_z,
                "sides={sides}: layers must overlap vertically ({lo_top_z} vs {hi_bot_z})"
            );
            let lo_top_max_y = v_lo
                .iter()
                .filter(|v| (v.pos[2] - lo_top_z).abs() < 1e-3)
                .map(|v| v.pos[1])
                .fold(f32::MIN, f32::max);
            let hi_bot_min_y = v_hi
                .iter()
                .filter(|v| (v.pos[2] - hi_bot_z).abs() < 1e-3)
                .map(|v| v.pos[1])
                .fold(f32::MAX, f32::min);
            assert!(
                lo_top_max_y > hi_bot_min_y,
                "sides={sides}: 45-deg sloped layers must overlap horizontally at mating face \
                 (lo_top_max_y={lo_top_max_y:.4} vs hi_bot_min_y={hi_bot_min_y:.4})"
            );
        }
    }
}
