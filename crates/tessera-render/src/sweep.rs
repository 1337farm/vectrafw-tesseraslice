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

#[cfg(test)]
use vectra_core::vectra_ir::FeedforwardEventFlags;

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

/// Parallel-transport frames: each normal is the previous normal minus its
/// tangent component, renormalized. No Frenet flips on near-straight runs.
/// Returns (normals, binormals), one per station.
pub fn parallel_transport_frames(tangents: &[[f32; 3]]) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
    fn dot(a: &[f32; 3], b: &[f32; 3]) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }
    fn sub(a: &[f32; 3], b: &[f32; 3]) -> [f32; 3] {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }
    fn scale(a: &[f32; 3], s: f32) -> [f32; 3] {
        [a[0] * s, a[1] * s, a[2] * s]
    }
    fn cross(a: &[f32; 3], b: &[f32; 3]) -> [f32; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }
    fn norm(a: &[f32; 3]) -> f32 {
        (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
    }
    let n = tangents.len();
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(n);
    let mut binormals: Vec<[f32; 3]> = Vec::with_capacity(n);
    let first = if n > 0 { tangents[0] } else { [1.0, 0.0, 0.0] };
    let reference: [f32; 3] = if first[2].abs() > 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let mut nv = sub(&reference, &scale(&first, dot(&reference, &first)));
    let mut nl = norm(&nv);
    if nl < 1e-9 {
        nv = [1.0, 0.0, 0.0];
        nl = 1.0;
    }
    nv = scale(&nv, 1.0 / nl);
    for t in tangents.iter() {
        if !normals.is_empty() {
            nv = sub(&nv, &scale(t, dot(&nv, t)));
            let l = norm(&nv);
            if l < 1e-9 {
                let fb: [f32; 3] = if t[2].abs() > 0.9 {
                    [1.0, 0.0, 0.0]
                } else {
                    [0.0, 0.0, 1.0]
                };
                nv = sub(&fb, &scale(t, dot(&fb, t)));
                let l2 = norm(&nv).max(1e-9);
                nv = scale(&nv, 1.0 / l2);
            } else {
                nv = scale(&nv, 1.0 / l);
            }
        }
        let b = cross(t, &nv);
        let bl = norm(&b).max(1e-9);
        normals.push(nv);
        binormals.push(scale(&b, 1.0 / bl));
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
    let tangents: Vec<[f32; 3]> = stations.iter().map(|s| s.tangent).collect();
    let (normals, binormals) = parallel_transport_frames(&tangents);
    let mut hull = SweptHull::default();
    for (r, st) in stations.iter().enumerate() {
        let mut ring = Vec::with_capacity(sides);
        let w2 = st.width_mm / 2.0;
        let h2 = st.height_mm / 2.0;
        for i in 0..sides {
            let theta = -core::f32::consts::FRAC_PI_2
                + 2.0 * core::f32::consts::PI * (i as f32) / (sides as f32);
            let (cn, sn) = (theta.cos(), theta.sin());
            ring.push(hull.positions.len() as u32);
            hull.positions.push([
                st.pos[0] + normals[r][0] * cn * w2 + binormals[r][0] * sn * h2,
                st.pos[1] + normals[r][1] * cn * w2 + binormals[r][1] * sn * h2,
                st.pos[2] + normals[r][2] * cn * w2 + binormals[r][2] * sn * h2,
            ]);
            let w2s = w2.max(1e-9);
            let h2s = h2.max(1e-9);
            let nx = normals[r][0] * cn / w2s + binormals[r][0] * sn / h2s;
            let ny = normals[r][1] * cn / w2s + binormals[r][1] * sn / h2s;
            let nz = normals[r][2] * cn / w2s + binormals[r][2] * sn / h2s;
            let l = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-9);
            hull.normals.push([nx / l, ny / l, nz / l]);
        }
        hull.rings.push(ring);
    }
    let n_r = stations.len();
    for r in 0..n_r - 1 {
        for i in 0..sides {
            let j = if i + 1 == sides { 0 } else { i + 1 };
            let a = hull.rings[r][i];
            let b = hull.rings[r][j];
            let c = hull.rings[r + 1][j];
            let d = hull.rings[r + 1][i];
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
            hull.indices.extend_from_slice(&[c, hull.rings[0][j], hull.rings[0][i]]);
        }
    }
    if cap_end {
        let c = hull.positions.len() as u32;
        let last = n_r - 1;
        hull.positions.push(stations[last].pos);
        hull.normals.push(stations[last].tangent);
        for i in 0..sides {
            let j = if i + 1 == sides { 0 } else { i + 1 };
            hull
                .indices
                .extend_from_slice(&[c, hull.rings[last][i], hull.rings[last][j]]);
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

/// Vertex for continuous swept-tube rendering (`swept_v2.wgsl`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct SweptVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub heat: [f32; 3],
    pub line_type: u32,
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

/// Group contiguous extrusion segments (`line_type != 14`) into continuous
/// polylines and sweep each with parallel-transport frames (`sweep_tube`).
pub fn sweep_segments_to_mesh(
    segments: &[ToolpathSegmentInstance],
    sides: usize,
) -> (Vec<SweptVertex>, Vec<u32>) {
    const VERTICAL_OVERLAP: f32 = 1.18;
    const CONTIGUOUS_EPS2: f32 = 1e-6; // (0.001 mm)^2

    let mut verts = Vec::with_capacity(segments.len() * sides + 2);
    let mut indices = Vec::with_capacity(segments.len() * sides * 6);
    let mut i = 0;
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

        let run = &segments[i..end];
        let mut pts: Vec<[f32; 3]> = Vec::with_capacity(run.len() + 1);
        let mut widths: Vec<f32> = Vec::with_capacity(run.len() + 1);
        let mut heights: Vec<f32> = Vec::with_capacity(run.len() + 1);
        let mut heats: Vec<[f32; 3]> = Vec::with_capacity(run.len() + 1);

        pts.push(run[0].start_pos);
        widths.push(run[0].extrusion_width.max(0.05));
        heights.push((run[0].layer_height * VERTICAL_OVERLAP).max(0.02));
        heats.push(run[0].heat_rgb);
        for seg in run {
            pts.push(seg.end_pos);
            widths.push(seg.extrusion_width.max(0.05));
            heights.push((seg.layer_height * VERTICAL_OVERLAP).max(0.02));
            heats.push(seg.heat_rgb);
        }

        let n = pts.len();
        let mut stations = Vec::with_capacity(n);
        for k in 0..n {
            let t = if k == 0 {
                norm3([pts[1][0] - pts[0][0], pts[1][1] - pts[0][1], pts[1][2] - pts[0][2]])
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
        let base_v = verts.len() as u32;
        for (vi, (&pos, &normal)) in hull.positions.iter().zip(hull.normals.iter()).enumerate() {
            let station_idx = (vi / sides).min(n - 1);
            verts.push(SweptVertex {
                pos,
                normal,
                heat: heats[station_idx],
                line_type: first.line_type,
            });
        }
        for idx in hull.indices {
            indices.push(base_v + idx);
        }

        i = end;
    }

    (verts, indices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytemuck::{Pod, Zeroable};
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;
use crate::instance::ToolpathSegmentInstance;

#[cfg(test)]
use vectra_core::vectra_ir::FeedforwardEventFlags;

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
        let (verts, indices) = sweep_segments_to_mesh(&segs, 8);
        // 4 stations * 8 sides + 2 cap centers = 34 vertices
        assert_eq!(verts.len(), 34);
        assert!(!indices.is_empty());
        assert!(verts.iter().all(|v| v.line_type == 1));
    }
}
