//! 2D Polygon Clipping, Orientation Normalization, Miter Offsetting & Douglas-Peucker Decimation.
//!
//! Provides strict `#![no_std]` planar polygon operations for slice contours:
//! 1. `polygon_signed_area_mm2`: Shoelace formula in `f64`.
//! 2. `ensure_winding_orientation`: Reverses vertices if winding does not match CCW/CW requirement.
//! 3. `offset_polygon_contour`: Inward (< 0) or outward (> 0) vertex-bisector miter offsets with spike clamping.
//! 4. `generate_multiwall_perimeters`: Concentric perimeter generation with infill boundary.
//! 5. `decimate_contour_douglas_peucker`: Ramer-Douglas-Peucker polygon simplification.

extern crate alloc;
use crate::mesh_slicer::PolygonContour2D;
use alloc::vec;
use alloc::vec::Vec;
use vectra_core::math::sqrt_f64;

/// Computes the signed 2D area ($\text{mm}^2$) of `contour` using the Shoelace formula in `f64`.
///
/// Returns positive area for Counter-Clockwise (CCW) outer perimeters, and negative
/// area for Clockwise (CW) internal hole perimeters.
#[inline]
pub fn polygon_signed_area_mm2(contour: &PolygonContour2D) -> f64 {
    let pts = &contour.vertices;
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    for i in 0..n - 1 {
        let p = pts[i];
        let q = pts[i + 1];
        sum += p[0] * q[1] - q[0] * p[1];
    }
    // Handle the closing edge explicitly
    let p = pts[n - 1];
    let q = pts[0];
    sum += p[0] * q[1] - q[0] * p[1];

    0.5 * sum
}

/// Enforces the specified winding orientation on `contour`.
///
/// If `counter_clockwise` is `true`, ensures the vertices are ordered CCW (signed area $\ge 0.0$).
/// If `counter_clockwise` is `false`, ensures the vertices are ordered CW (signed area $\le 0.0$).
/// If the current orientation does not match, vertices are reversed in-place and `signed_area_mm2` is negated.
pub fn ensure_winding_orientation(contour: &mut PolygonContour2D, counter_clockwise: bool) {
    let area = polygon_signed_area_mm2(contour);
    let is_ccw = area >= 0.0;
    if is_ccw != counter_clockwise {
        contour.vertices.reverse();
        contour.signed_area_mm2 = -area;
    } else {
        contour.signed_area_mm2 = area;
    }
}

/// Computes an inward (`offset_mm < 0.0`) or outward (`offset_mm > 0.0`) vertex-bisector miter
/// offset along the closed polygon loop `contour`.
///
/// - For CCW contours (outer boundaries), `offset_mm < 0.0` shrinks the contour inward, and
///   `offset_mm > 0.0` expands it outward.
/// - Clamps sharp miter spikes using `miter_limit_ratio` (e.g. `2.0 * |offset_mm|`).
/// - Prunes degenerate self-collapsing loops whose bounding box or area vanishes ($|A| < 0.01\text{ mm}^2$),
///   or where an inward offset causes topological self-inversion.
pub fn offset_polygon_contour(
    contour: &PolygonContour2D,
    offset_mm: f64,
    miter_limit_ratio: f64,
) -> Option<PolygonContour2D> {
    let mut out_pts = Vec::with_capacity(contour.vertices.len());
    let new_area = offset_polygon_contour_into(contour, offset_mm, miter_limit_ratio, &mut out_pts)?;
    Some(PolygonContour2D {
        vertices: out_pts,
        signed_area_mm2: new_area,
    })
}

/// Scratch-reusing twin of [`offset_polygon_contour`]. Writes valid offset vertices into
/// `out_pts` and returns `Some(signed_area_mm2)` (so rejected attempts cost zero allocations).
pub(crate) fn offset_polygon_contour_into(
    contour: &PolygonContour2D,
    offset_mm: f64,
    miter_limit_ratio: f64,
    out_pts: &mut Vec<[f64; 2]>,
) -> Option<f64> {
    out_pts.clear();
    // Zero-alloc closing-duplicate trim (CLAIM-344): slice off the duplicate closing vertex
    // without cloning the input vertex buffer.
    let verts: &[[f64; 2]] = if contour.vertices.len() >= 2 {
        let first = contour.vertices[0];
        let last = contour.vertices[contour.vertices.len() - 1];
        let dx = last[0] - first[0];
        let dy = last[1] - first[1];
        if dx * dx + dy * dy < 1e-8 {
            &contour.vertices[..contour.vertices.len() - 1]
        } else {
            &contour.vertices
        }
    } else {
        &contour.vertices
    };

    let n = verts.len();
    if n < 3 {
        return None;
    }
    if out_pts.capacity() < n {
        out_pts.reserve(n.max(16).next_power_of_two());
    }
    if offset_mm.abs() < 1e-9 {
        out_pts.extend_from_slice(verts);
        return Some(contour.signed_area_mm2);
    }

    let orig_area = {
        let mut sum = 0.0f64;
        for i in 0..(n - 1) {
            let p1 = verts[i];
            let p2 = verts[i + 1];
            sum += p1[0] * p2[1] - p2[0] * p1[1];
        }
        let p1 = verts[n - 1];
        let p2 = verts[0];
        sum += p1[0] * p2[1] - p2[0] * p1[1];
        0.5 * sum
    };
    if orig_area.abs() < 0.01 {
        return None;
    }

    let sign = if orig_area >= 0.0 { 1.0 } else { -1.0 };
    let abs_offset = offset_mm.abs();
    let max_miter = (miter_limit_ratio.abs() * abs_offset).max(abs_offset);

    if out_pts.capacity() < n {
        out_pts.reserve(n - out_pts.len());
    }

    let prev = verts[n - 1];
    let mut curr = verts[0];

    let e1 = [curr[0] - prev[0], curr[1] - prev[1]];
    let mut l1 = sqrt_f64(e1[0] * e1[0] + e1[1] * e1[1]);
    let mut n1 = if l1 >= 1e-9 {
        [sign * e1[1] / l1, -sign * e1[0] / l1]
    } else {
        [0.0, 0.0]
    };

    for i in 0..n {
        let next = if i + 1 < n {
            verts[i + 1]
        } else {
            verts[0]
        };

        let e2 = [next[0] - curr[0], next[1] - curr[1]];
        let l2 = sqrt_f64(e2[0] * e2[0] + e2[1] * e2[1]);

        let n2 = if l2 >= 1e-9 {
            [sign * e2[1] / l2, -sign * e2[0] / l2]
        } else {
            [0.0, 0.0]
        };

        if l1 < 1e-9 || l2 < 1e-9 {
            curr = next;
            l1 = l2;
            n1 = n2;
            continue;
        }

        let bx = n1[0] + n2[0];
        let by = n1[1] + n2[1];
        let b_len = sqrt_f64(bx * bx + by * by);

        let (ox, oy) = if b_len > 1e-5 {
            let u_bx = bx / b_len;
            let u_by = by / b_len;
            let cos_half = n1[0] * u_bx + n1[1] * u_by;

            let miter = if cos_half > 0.15 {
                let unclipped = offset_mm / cos_half;
                if unclipped.abs() > max_miter {
                    if unclipped >= 0.0 { max_miter } else { -max_miter }
                } else {
                    unclipped
                }
            } else if offset_mm >= 0.0 {
                max_miter
            } else {
                -max_miter
            };

            (u_bx * miter, u_by * miter)
        } else {
            (n1[0] * offset_mm, n1[1] * offset_mm)
        };

        out_pts.push([curr[0] + ox, curr[1] + oy]);

        curr = next;
        l1 = l2;
        n1 = n2;
    }

    if out_pts.len() < 3 {
        return None;
    }

    let mut min_x = out_pts[0][0];
    let mut max_x = out_pts[0][0];
    let mut min_y = out_pts[0][1];
    let mut max_y = out_pts[0][1];
    for p in &out_pts[1..] {
        if p[0] < min_x { min_x = p[0]; }
        if p[0] > max_x { max_x = p[0]; }
        if p[1] < min_y { min_y = p[1]; }
        if p[1] > max_y { max_y = p[1]; }
    }

    if (max_x - min_x) < 0.01 || (max_y - min_y) < 0.01 {
        return None;
    }

    let new_area = {
        let m = out_pts.len();
        let mut sum = 0.0f64;
        for i in 0..(m - 1) {
            let p1 = out_pts[i];
            let p2 = out_pts[i + 1];
            sum += p1[0] * p2[1] - p2[0] * p1[1];
        }
        let p1 = out_pts[m - 1];
        let p2 = out_pts[0];
        sum += p1[0] * p2[1] - p2[0] * p1[1];
        0.5 * sum
    };

    if new_area.abs() < 0.01 {
        return None;
    }

    if (new_area >= 0.0) != (orig_area >= 0.0) {
        return None;
    }

    if offset_mm < 0.0 && out_pts.len() == n {
        let mut reversed_count = 0usize;
        let mut significant_count = 0usize;
        for i in 0..n {
            let next_i = if i + 1 == n { 0 } else { i + 1 };
            let orig_dx = verts[next_i][0] - verts[i][0];
            let orig_dy = verts[next_i][1] - verts[i][1];
            let orig_len_sq = orig_dx * orig_dx + orig_dy * orig_dy;
            if orig_len_sq < 0.25 {
                continue;
            }
            significant_count += 1;
            let new_dx = out_pts[next_i][0] - out_pts[i][0];
            let new_dy = out_pts[next_i][1] - out_pts[i][1];
            if orig_dx * new_dx + orig_dy * new_dy <= 0.0 {
                reversed_count += 1;
            }
        }
        if significant_count > 0 && reversed_count * 2 >= significant_count {
            return None;
        }
    }

    if offset_mm < 0.0 && out_pts.len() == n {
        let v0 = out_pts[0];
        let mut w = 0usize;
        let mut skip_next = false;
        for i in 0..n {
            if skip_next {
                skip_next = false;
                continue;
            }
            let next_i = if i + 1 == n { 0 } else { i + 1 };
            let orig_dx = verts[next_i][0] - verts[i][0];
            let orig_dy = verts[next_i][1] - verts[i][1];
            let vi = out_pts[i];
            let v_next = if next_i == 0 { v0 } else { out_pts[next_i] };
            let new_dx = v_next[0] - vi[0];
            let new_dy = v_next[1] - vi[1];
            if orig_dx * new_dx + orig_dy * new_dy <= 0.0 {
                let mx = 0.5 * (vi[0] + v_next[0]);
                let my = 0.5 * (vi[1] + v_next[1]);
                out_pts[w] = [mx, my];
                w += 1;
                skip_next = true;
            } else {
                out_pts[w] = vi;
                w += 1;
            }
        }
        out_pts.truncate(w);
    }

    if out_pts.len() < 3 {
        return None;
    }

    if offset_mm < 0.0 && new_area.abs() > orig_area.abs() * 1.05 {
        return None;
    }

    Some(new_area)
}

/// Post-vertex-generation validation for a single offset ring (exact match with
/// `offset_polygon_contour_into` lines 207..309).
#[inline]
fn finish_offset_ring_pts(
    verts: &[[f64; 2]],
    orig_area: f64,
    offset_mm: f64,
    out_pts: &mut Vec<[f64; 2]>,
) -> Option<f64> {
    let n = verts.len();
    if out_pts.len() < 3 {
        return None;
    }

    let mut min_x = out_pts[0][0];
    let mut max_x = out_pts[0][0];
    let mut min_y = out_pts[0][1];
    let mut max_y = out_pts[0][1];
    for p in &out_pts[1..] {
        if p[0] < min_x { min_x = p[0]; }
        if p[0] > max_x { max_x = p[0]; }
        if p[1] < min_y { min_y = p[1]; }
        if p[1] > max_y { max_y = p[1]; }
    }

    if (max_x - min_x) < 0.01 || (max_y - min_y) < 0.01 {
        return None;
    }

    let new_area = {
        let m = out_pts.len();
        let mut sum = 0.0f64;
        for i in 0..(m - 1) {
            let p1 = out_pts[i];
            let p2 = out_pts[i + 1];
            sum += p1[0] * p2[1] - p2[0] * p1[1];
        }
        let p1 = out_pts[m - 1];
        let p2 = out_pts[0];
        sum += p1[0] * p2[1] - p2[0] * p1[1];
        0.5 * sum
    };

    if new_area.abs() < 0.01 {
        return None;
    }

    if (new_area >= 0.0) != (orig_area >= 0.0) {
        return None;
    }

    if offset_mm < 0.0 && out_pts.len() == n {
        let mut reversed_count = 0usize;
        let mut significant_count = 0usize;
        for i in 0..n {
            let next_i = if i + 1 == n { 0 } else { i + 1 };
            let orig_dx = verts[next_i][0] - verts[i][0];
            let orig_dy = verts[next_i][1] - verts[i][1];
            let orig_len_sq = orig_dx * orig_dx + orig_dy * orig_dy;
            if orig_len_sq < 0.25 {
                continue;
            }
            significant_count += 1;
            let new_dx = out_pts[next_i][0] - out_pts[i][0];
            let new_dy = out_pts[next_i][1] - out_pts[i][1];
            if orig_dx * new_dx + orig_dy * new_dy <= 0.0 {
                reversed_count += 1;
            }
        }
        if significant_count > 0 && reversed_count * 2 >= significant_count {
            return None;
        }
    }

    if offset_mm < 0.0 && out_pts.len() == n {
        let v0 = out_pts[0];
        let mut w = 0usize;
        let mut skip_next = false;
        for i in 0..n {
            if skip_next {
                skip_next = false;
                continue;
            }
            let next_i = if i + 1 == n { 0 } else { i + 1 };
            let orig_dx = verts[next_i][0] - verts[i][0];
            let orig_dy = verts[next_i][1] - verts[i][1];
            let vi = out_pts[i];
            let v_next = if next_i == 0 { v0 } else { out_pts[next_i] };
            let new_dx = v_next[0] - vi[0];
            let new_dy = v_next[1] - vi[1];
            if orig_dx * new_dx + orig_dy * new_dy <= 0.0 {
                let mx = 0.5 * (vi[0] + v_next[0]);
                let my = 0.5 * (vi[1] + v_next[1]);
                out_pts[w] = [mx, my];
                w += 1;
                skip_next = true;
            } else {
                out_pts[w] = vi;
                w += 1;
            }
        }
        out_pts.truncate(w);
    }

    if out_pts.len() < 3 {
        return None;
    }

    if offset_mm < 0.0 && new_area.abs() > orig_area.abs() * 1.05 {
        return None;
    }

    Some(new_area)
}

/// Fused multi-offset bisector pass: computes edge normals, bisectors, and `cos_half`
/// ONCE per vertex across up to 8 concentric offsets (exact IEEE-754 match with calling
/// `offset_polygon_contour_into` for each offset individually).
fn offset_polygon_multi_into(
    contour: &PolygonContour2D,
    offsets_mm: &[f64],
    miter_limit_ratio: f64,
    out_bufs: &mut [Vec<[f64; 2]>],
    out_areas: &mut [Option<f64>],
) {
    let k_cnt = offsets_mm.len();
    for r in 0..k_cnt {
        out_bufs[r].clear();
        out_areas[r] = None;
    }
    let verts: &[[f64; 2]] = if contour.vertices.len() >= 2 {
        let first = contour.vertices[0];
        let last = contour.vertices[contour.vertices.len() - 1];
        let dx = last[0] - first[0];
        let dy = last[1] - first[1];
        if dx * dx + dy * dy < 1e-8 {
            &contour.vertices[..contour.vertices.len() - 1]
        } else {
            &contour.vertices
        }
    } else {
        &contour.vertices
    };

    let n = verts.len();
    if n < 3 {
        return;
    }

    let orig_area = {
        let mut sum = 0.0f64;
        for i in 0..(n - 1) {
            let p1 = verts[i];
            let p2 = verts[i + 1];
            sum += p1[0] * p2[1] - p2[0] * p1[1];
        }
        let p1 = verts[n - 1];
        let p2 = verts[0];
        sum += p1[0] * p2[1] - p2[0] * p1[1];
        0.5 * sum
    };
    if orig_area.abs() < 0.01 {
        return;
    }

    let sign = if orig_area >= 0.0 { 1.0 } else { -1.0 };
    let miter_abs = miter_limit_ratio.abs();
    let mut max_miters = [0.0f64; 8];
    for r in 0..k_cnt {
        let abs_off = offsets_mm[r].abs();
        max_miters[r] = (miter_abs * abs_off).max(abs_off);
        if out_bufs[r].capacity() < n {
            out_bufs[r].reserve(n.max(16).next_power_of_two() - out_bufs[r].len());
        }
    }

    let prev = verts[n - 1];
    let mut curr = verts[0];
    let e1 = [curr[0] - prev[0], curr[1] - prev[1]];
    let mut l1 = sqrt_f64(e1[0] * e1[0] + e1[1] * e1[1]);
    let mut n1 = if l1 >= 1e-9 {
        [sign * e1[1] / l1, -sign * e1[0] / l1]
    } else {
        [0.0, 0.0]
    };

    for i in 0..n {
        let next = if i + 1 < n { verts[i + 1] } else { verts[0] };
        let e2 = [next[0] - curr[0], next[1] - curr[1]];
        let l2 = sqrt_f64(e2[0] * e2[0] + e2[1] * e2[1]);
        let n2 = if l2 >= 1e-9 {
            [sign * e2[1] / l2, -sign * e2[0] / l2]
        } else {
            [0.0, 0.0]
        };

        if l1 < 1e-9 || l2 < 1e-9 {
            curr = next;
            l1 = l2;
            n1 = n2;
            continue;
        }

        let bx = n1[0] + n2[0];
        let by = n1[1] + n2[1];
        let b_len = sqrt_f64(bx * bx + by * by);

        if b_len > 1e-5 {
            let u_bx = bx / b_len;
            let u_by = by / b_len;
            let cos_half = n1[0] * u_bx + n1[1] * u_by;
            if cos_half > 0.15 {
                for r in 0..k_cnt {
                    let off = offsets_mm[r];
                    let mm = max_miters[r];
                    let unclipped = off / cos_half;
                    let miter = if unclipped.abs() > mm {
                        if unclipped >= 0.0 { mm } else { -mm }
                    } else {
                        unclipped
                    };
                    out_bufs[r].push([curr[0] + u_bx * miter, curr[1] + u_by * miter]);
                }
            } else {
                for r in 0..k_cnt {
                    let mm = max_miters[r];
                    let miter = if offsets_mm[r] >= 0.0 { mm } else { -mm };
                    out_bufs[r].push([curr[0] + u_bx * miter, curr[1] + u_by * miter]);
                }
            }
        } else {
            for r in 0..k_cnt {
                let off = offsets_mm[r];
                out_bufs[r].push([curr[0] + n1[0] * off, curr[1] + n1[1] * off]);
            }
        }

        curr = next;
        l1 = l2;
        n1 = n2;
    }

    for r in 0..k_cnt {
        out_areas[r] = finish_offset_ring_pts(verts, orig_area, offsets_mm[r], &mut out_bufs[r]);
    }
}

/// Checks if two 2D segments intersect strictly (excluding shared/touching endpoints).
pub fn segments_intersect_proper(a1: [f64; 2], a2: [f64; 2], b1: [f64; 2], b2: [f64; 2]) -> bool {
    let a_min_x = a1[0].min(a2[0]);
    let a_max_x = a1[0].max(a2[0]);
    let a_min_y = a1[1].min(a2[1]);
    let a_max_y = a1[1].max(a2[1]);
    let b_min_x = b1[0].min(b2[0]);
    let b_max_x = b1[0].max(b2[0]);
    let b_min_y = b1[1].min(b2[1]);
    let b_max_y = b1[1].max(b2[1]);

    if a_max_x < b_min_x || b_max_x < a_min_x || a_max_y < b_min_y || b_max_y < a_min_y {
        return false;
    }

    let dist_sq =
        |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]) * (p[0] - q[0]) + (p[1] - q[1]) * (p[1] - q[1]);
    if dist_sq(a1, b1) < 1e-8
        || dist_sq(a1, b2) < 1e-8
        || dist_sq(a2, b1) < 1e-8
        || dist_sq(a2, b2) < 1e-8
    {
        return false;
    }

    let cross = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };

    let o1 = cross(a1, a2, b1);
    let o2 = cross(a1, a2, b2);
    let o3 = cross(b1, b2, a1);
    let o4 = cross(b1, b2, a2);

    (o1 * o2 < -1e-12) && (o3 * o4 < -1e-12)
}

/// Checks if a polygon self-intersects by testing all non-adjacent edge pairs.
/// Returns `true` if any two non-adjacent edges intersect.
pub fn polygon_self_intersects(contour: &PolygonContour2D) -> bool {
    let pts = &contour.vertices;
    let n = pts.len();
    if n < 4 {
        return false; // Triangle or fewer cannot self-intersect
    }

    // Check all pairs of non-adjacent edges for intersection
    for i in 0..n {
        let i_next = if i + 1 == n { 0 } else { i + 1 };
        let a1 = pts[i];
        let a2 = pts[i_next];

        for j in (i + 2)..n {
            // Skip adjacent edges (share a vertex)
            let j_next = if j + 1 == n { 0 } else { j + 1 };
            if i == 0 && j_next == 0 {
                continue; // First and last edge are adjacent
            }
            let b1 = pts[j];
            let b2 = pts[j_next];

            if segments_intersect_proper(a1, a2, b1, b2) {
                return true;
            }
        }
    }
    false
}

/// Removes acute miter hairpin fold-over spikes (acute backtracks with cos < -0.85).
pub fn remove_miter_hairpin_spikes(vertices: &[[f64; 2]], max_spike_len_mm: f64) -> Vec<[f64; 2]> {
    if vertices.len() < 4 {
        return vertices.to_vec();
    }
    let max_len_sq = max_spike_len_mm * max_spike_len_mm;
    let mut cur: Vec<[f64; 2]> = vertices.to_vec();
    let mut out: Vec<[f64; 2]> = Vec::with_capacity(cur.len());
    for _ in 0..4 {
        if cur.len() < 4 {
            break;
        }
        let n = cur.len();
        out.clear();
        let mut removed = 0usize;
        for i in 0..n {
            let a = cur[if i == 0 { n - 1 } else { i - 1 }];
            let b = cur[i];
            let c = cur[if i + 1 == n { 0 } else { i + 1 }];
            let ab = [b[0] - a[0], b[1] - a[1]];
            let bc = [c[0] - b[0], c[1] - b[1]];
            let lab2 = ab[0] * ab[0] + ab[1] * ab[1];
            let lbc2 = bc[0] * bc[0] + bc[1] * bc[1];
            let dot = ab[0] * bc[0] + ab[1] * bc[1];
            if dot < 0.0 && (lab2 < max_len_sq || lbc2 < max_len_sq) {
                let denom = vectra_core::math::sqrt_f64(lab2 * lbc2).max(1e-9);
                let cos_theta = dot / denom;
                if cos_theta < -0.85 {
                    removed += 1;
                    continue; // drop acute miter fold-over spike
                }
            }
            out.push(b);
        }
        if removed == 0 {
            break;
        }
        core::mem::swap(&mut cur, &mut out);
    }
    cur
}

/// Validates a contour after offsetting: checks area, sign preservation, and minimum size.
/// Returns `true` if valid without cloning the vertex buffer.
fn is_valid_offset_contour(
    contour: &PolygonContour2D,
    original_area: f64,
    is_inward: bool,
) -> bool {
    if contour.vertices.len() < 3 {
        return false;
    }

    let area = polygon_signed_area_mm2(contour);
    if area.abs() < 0.01 {
        return false;
    }

    // Inward offset of CCW must reduce area magnitude.
    // Allow up to 20% temporary area increase from miter joins at concave corners.
    if is_inward && area.abs() > original_area.abs() * 1.20 {
        return false;
    }

    // Sign must not flip
    if (area >= 0.0) != (original_area >= 0.0) {
        return false;
    }

    // Bounding box check
    let mut min_x = contour.vertices[0][0];
    let mut max_x = contour.vertices[0][0];
    let mut min_y = contour.vertices[0][1];
    let mut max_y = contour.vertices[0][1];
    for p in &contour.vertices[1..] {
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    (max_x - min_x) >= 0.01 && (max_y - min_y) >= 0.01
}

/// Drops offset-ring vertices on the wrong side of the base contour.
///
/// Vertex-bisector miter offsets spike outside the source when the stitched
/// contour zigzags at sub-resolution scale (e.g. 5 µm y-reversals on a
/// vertical hull edge: benchy L25). The spike folds the ring across the
/// boundary and the generating-pass whole-bead veto (`bead_inside_solid`,
/// `pipeline.rs:454`) then drops the ENTIRE wall loop — L25 lost all 4 hull
/// rings (~500 mm of walls) to 3-6 out-of-part samples per ring.
///
/// Inward rings must lie inside-or-on the base; outward (hole) rings
/// outside-or-on it. Samples within `EPS` of the boundary are kept: boundary
/// fuzz is undefeatable at this scale and the veto's 0.05 mm guard band
/// already tolerates it. Returns `None` when fewer than 3 vertices survive
/// (caller treats it like any other collapsed ring).
///
/// NOTE (freeze rationale, 2026-11-02): `polygon_clipper.rs` was frozen by the
/// Nov-1 plan until nightly verdict, but the e2e gate is RED on a real defect
/// (missing walls, user-reported for L25/45/47) whose only correct repair is at
/// this generating pass (AGENTS.md: fix at the generating pass). Minimal,
/// regression-tested below; veto semantics untouched.
/// Y-band edge index for repeated point-in-polygon queries against one contour.
///
/// `contain_ring_vertices` asks "is this vertex inside the base contour?" for every
/// vertex of every ring, which is O(ring verts x base verts) with the plain
/// [`point_in_polygon_vertices`] call — measured at exponent 1.89 (quadratic) by
/// `audit_perf_algorithms`. Bucketing edges by their Y span makes each query cost
/// only the edges that span the query's Y.
///
/// The answer is identical to [`point_in_polygon_vertices`]: edges are stored in the
/// same `(pts[i], pts[i - 1])` order and evaluated with the same predicate, so the
/// crossing toggles — and hence the parity — match exactly.
/// `banded_contains_matches_point_in_polygon` pins it.
/// Flat CSR Y-band edge index: two contiguous allocations instead of one `Vec`
/// per Y band, reusable across every concentric wall ring of the same base contour.
#[derive(Default)]
struct PolygonEdgeBands {
    band_min_y: f64,
    inv_band_h: f64,
    band_count: usize,
    band_off: Vec<u32>,
    band_edges: Vec<u32>,
    /// Per-band maximum edge Y-extent. Each band's edge list is sorted by edge
    /// `min_y` at rebuild, so queries can binary-search the window of edges that
    /// can possibly span the query height instead of scanning the whole band
    /// (a smooth dense contour puts a constant fraction of all edges in every
    /// band, making whole-band scans O(n) per query and O(n^2) overall).
    band_max_dy: Vec<f64>,
}

#[inline]
fn edge_min_y(pts: &[[f64; 2]], n: usize, i: usize) -> f64 {
    pts[i][1].min(pts[if i == 0 { n - 1 } else { i - 1 }][1])
}

/// Reusable per-layer scratch buffers for multi-wall perimeter generation.
#[derive(Default)]
pub(crate) struct WallOffsetScratch {
    bands: PolygonEdgeBands,
    hairpin_cur: Vec<[f64; 2]>,
    hairpin_out: Vec<[f64; 2]>,
    offset_pts: Vec<[f64; 2]>,
    vertex_pool: Vec<Vec<[f64; 2]>>,
}

impl WallOffsetScratch {
    const MAX_POOL: usize = 16;

    #[inline]
    fn take_from_pool_for(pool: &mut Vec<Vec<[f64; 2]>>, need: usize) -> Vec<[f64; 2]> {
        let mut best_fit: Option<(usize, usize)> = None;
        let mut largest: Option<(usize, usize)> = None;
        for (i, v) in pool.iter().enumerate() {
            let cap = v.capacity();
            if cap >= need && best_fit.is_none_or(|(_, bc)| cap < bc) {
                best_fit = Some((i, cap));
            }
            if largest.is_none_or(|(_, lc)| cap > lc) {
                largest = Some((i, cap));
            }
        }
        if let Some((idx, _)) = best_fit.or(largest) {
            return pool.swap_remove(idx);
        }
        Vec::with_capacity(need.max(16).next_power_of_two())
    }

    #[inline]
    pub(crate) fn take_pts_for(&mut self, need: usize) -> Vec<[f64; 2]> {
        Self::take_from_pool_for(&mut self.vertex_pool, need)
    }

    #[inline]
    pub(crate) fn recycle_pts(&mut self, mut v: Vec<[f64; 2]>) {
        if self.vertex_pool.len() < Self::MAX_POOL {
            v.clear();
            self.vertex_pool.push(v);
        }
    }
}

impl PolygonEdgeBands {
    /// Only sort a band and binary-search it when it has more than this many edges;
    /// small bands are faster to scan linearly and avoid sorting + indirect binary searches.
    const BAND_SORT_THRESHOLD: usize = 24;
    #[cfg(test)]
    fn new(pts: &[[f64; 2]]) -> Self {
        let mut s = Self::default();
        s.rebuild(pts);
        s
    }

    fn rebuild(&mut self, pts: &[[f64; 2]]) {
        let n = pts.len();
        if n >= 3 {
            let (mut min_y, mut max_y) = (f64::MAX, f64::MIN);
            let mut has_edge = false;
            for i in 0..n {
                let a = pts[i];
                let b = pts[if i == 0 { n - 1 } else { i - 1 }];
                if a[0] == b[0] && a[1] == b[1] {
                    continue;
                }
                has_edge = true;
                min_y = min_y.min(a[1]).min(b[1]);
                max_y = max_y.max(a[1]).max(b[1]);
            }
            if has_edge {
                let target_bands = n.clamp(16, 512) as f64;
                let band_h = ((max_y - min_y) / target_bands).max(0.05);
                let inv_band_h = 1.0 / band_h;
                let band_count = (((max_y - min_y) * inv_band_h) as usize).saturating_add(2);
                let last_band = band_count - 1;
                self.band_off.clear();
                self.band_off.resize(band_count + 1, 0);
                for i in 0..n {
                    let a = pts[i];
                    let b = pts[if i == 0 { n - 1 } else { i - 1 }];
                    if a[0] == b[0] && a[1] == b[1] {
                        continue;
                    }
                    let lo = (((a[1].min(b[1]) - min_y) * inv_band_h) as isize).max(0) as usize;
                    let hi = ((((a[1].max(b[1]) - min_y) * inv_band_h) as isize).max(0) as usize)
                        .min(last_band);
                    for c in &mut self.band_off[lo + 1..=hi + 1] {
                        *c += 1;
                    }
                }
                let mut total = 0u32;
                for b in 0..band_count {
                    let c = self.band_off[b + 1];
                    self.band_off[b] = total;
                    total += c;
                }
                self.band_off[band_count] = total;
                self.band_edges.clear();
                self.band_edges.resize(total as usize, 0);
                for i in 0..n {
                    let a = pts[i];
                    let b = pts[if i == 0 { n - 1 } else { i - 1 }];
                    if a[0] == b[0] && a[1] == b[1] {
                        continue;
                    }
                    let lo = (((a[1].min(b[1]) - min_y) * inv_band_h) as isize).max(0) as usize;
                    let hi = ((((a[1].max(b[1]) - min_y) * inv_band_h) as isize).max(0) as usize)
                        .min(last_band);
                    let edge_id = i as u32;
                    for slot in &mut self.band_off[lo..=hi] {
                        let dst = *slot as usize;
                        self.band_edges[dst] = edge_id;
                        *slot = (dst + 1) as u32;
                    }
                }
                for b in (1..=band_count).rev() {
                    self.band_off[b] = self.band_off[b - 1];
                }
                self.band_off[0] = 0;
                self.band_min_y = min_y;
                self.inv_band_h = inv_band_h;
                self.band_count = band_count;
                self.band_max_dy.clear();
                self.band_max_dy.resize(band_count, 0.0);
                for b in 0..band_count {
                    let (s, e) = (self.band_off[b] as usize, self.band_off[b + 1] as usize);
                    let slice = &mut self.band_edges[s..e];
                    if slice.len() > Self::BAND_SORT_THRESHOLD {
                        slice.sort_unstable_by(|&a, &b| {
                            edge_min_y(pts, n, a as usize)
                                .total_cmp(&edge_min_y(pts, n, b as usize))
                        });
                        let mut m: f64 = 0.0;
                        for &id in slice.iter() {
                            let i = id as usize;
                            let a = pts[i][1];
                            let c = pts[if i == 0 { n - 1 } else { i - 1 }][1];
                            m = m.max((a - c).abs());
                        }
                        self.band_max_dy[b] = m;
                    }
                }
                return;
            }
        }
        self.band_min_y = 0.0;
        self.inv_band_h = 1.0;
        self.band_count = 0;
        self.band_off.clear();
        self.band_edges.clear();
        self.band_max_dy.clear();
    }

    #[inline]
    fn contains(&self, pts: &[[f64; 2]], px: f64, py: f64) -> bool {
        if self.band_count == 0 {
            return false;
        }
        let band = ((py - self.band_min_y) * self.inv_band_h) as isize;
        if band < 0 || band as usize >= self.band_count {
            return false;
        }
        let n = pts.len();
        let b_idx = band as usize;
        let start = self.band_off[b_idx] as usize;
        let end = self.band_off[b_idx + 1] as usize;
        let slice = &self.band_edges[start..end];
        let window = if slice.len() > Self::BAND_SORT_THRESHOLD {
            let d = self.band_max_dy[b_idx];
            // An edge spans py only if min_y <= py < max_y; with max_y <=
            // min_y + d, edges with min_y < py - d can never span py and
            // contribute no crossing, and edges with min_y > py lie entirely
            // above it. Both bounds are exact, so the scan window is a
            // binary-searched slice of the min_y-sorted band.
            let lo = slice.partition_point(|&id| edge_min_y(pts, n, id as usize) < py - d);
            let hi = lo + slice[lo..].partition_point(|&id| edge_min_y(pts, n, id as usize) <= py);
            &slice[lo..hi]
        } else {
            slice
        };
        let mut crossings = 0usize;
        for &idx in window {
            let i = idx as usize;
            let a = pts[i];
            let b = pts[if i == 0 { n - 1 } else { i - 1 }];
            let (xi, yi) = (a[0], a[1]);
            let (xj, yj) = (b[0], b[1]);
            if (yi > py) != (yj > py) {
                if px >= xi.max(xj) {
                    continue;
                }
                if px < xi.min(xj) || px < (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi {
                    crossings += 1;
                }
            }
        }
        (crossings & 1) != 0
    }

    /// Returns `true` if `(px, py)` is within squared distance `eps_sq` of any
    /// edge in `self` (where `eps = sqrt(eps_sq)`). Only inspects bands whose
    /// Y range overlaps `[py - eps, py + eps]`, avoiding an O(N) full scan.
    #[inline]
    fn is_within_eps(&self, pts: &[[f64; 2]], px: f64, py: f64, eps: f64, eps_sq: f64) -> bool {
        if self.band_count == 0 {
            return false;
        }
        let lo = (((py - eps - self.band_min_y) * self.inv_band_h) as isize).max(0) as usize;
        if lo >= self.band_count {
            return false;
        }
        let hi_raw = ((py + eps - self.band_min_y) * self.inv_band_h) as isize;
        if hi_raw < 0 {
            return false;
        }
        let n = pts.len();
        let hi = (hi_raw as usize).min(self.band_count - 1);
        for b_idx in lo..=hi {
            let start = self.band_off[b_idx] as usize;
            let end = self.band_off[b_idx + 1] as usize;
            let slice = &self.band_edges[start..end];
            let window = if slice.len() > Self::BAND_SORT_THRESHOLD {
                let d = self.band_max_dy[b_idx];
                // A segment within eps of py needs min_y <= py + eps and
                // max_y >= py - eps; with max_y <= min_y + d that means
                // min_y >= py - eps - d. Both bounds are exact.
                let w_lo =
                    slice.partition_point(|&id| edge_min_y(pts, n, id as usize) < py - eps - d);
                let w_hi = w_lo
                    + slice[w_lo..]
                        .partition_point(|&id| edge_min_y(pts, n, id as usize) <= py + eps);
                &slice[w_lo..w_hi]
            } else {
                slice
            };
            for &idx in window {
                let i = idx as usize;
                let a = pts[i];
                let b = pts[if i == 0 { n - 1 } else { i - 1 }];
                let min_x = a[0].min(b[0]) - eps;
                let max_x = a[0].max(b[0]) + eps;
                if px < min_x || px > max_x {
                    continue;
                }
                let dx = a[0] - b[0];
                let dy = a[1] - b[1];
                let len2 = dx * dx + dy * dy;
                let d2 = if len2 < 1e-12 {
                    (px - b[0]) * (px - b[0]) + (py - b[1]) * (py - b[1])
                } else {
                    let t = (((px - b[0]) * dx + (py - b[1]) * dy) / len2).clamp(0.0, 1.0);
                    let qx = b[0] + t * dx;
                    let qy = b[1] + t * dy;
                    (px - qx) * (px - qx) + (py - qy) * (py - qy)
                };
                if d2 <= eps_sq {
                    return true;
                }
            }
        }
        false
    }
}

fn contain_ring_vertices_indexed_in_place(
    poly: &mut PolygonContour2D,
    base_pts: &[[f64; 2]],
    base_bands: &PolygonEdgeBands,
    bb: Option<[f64; 4]>,
    want_inside: bool,
) -> bool {
    const EPS_SQ: f64 = 0.01 * 0.01; // 10 µm: below printer resolution and the veto guard
    const EPS: f64 = 0.01;
    poly.vertices.retain(|v| {
        if let Some([min_x, min_y, max_x, max_y]) = bb {
            if v[0] < min_x - EPS || v[0] > max_x + EPS || v[1] < min_y - EPS || v[1] > max_y + EPS
            {
                return !want_inside;
            }
        }
        let inside = base_bands.contains(base_pts, v[0], v[1]);
        if inside == want_inside {
            return true;
        }
        base_bands.is_within_eps(base_pts, v[0], v[1], EPS, EPS_SQ)
    });
    if poly.vertices.len() < 3 {
        return false;
    }
    poly.signed_area_mm2 = PolygonContour2D::compute_signed_area(&poly.vertices);
    true
}

#[cfg(test)]
fn contain_ring_vertices_indexed(
    mut poly: PolygonContour2D,
    base_pts: &[[f64; 2]],
    base_bands: &PolygonEdgeBands,
    bb: Option<[f64; 4]>,
    want_inside: bool,
) -> Option<PolygonContour2D> {
    if contain_ring_vertices_indexed_in_place(&mut poly, base_pts, base_bands, bb, want_inside) {
        Some(poly)
    } else {
        None
    }
}

#[cfg(test)]
fn contain_ring_vertices(
    poly: &PolygonContour2D,
    base: &PolygonContour2D,
    want_inside: bool,
) -> Option<PolygonContour2D> {
    let bb = contour_bbox_mm(base);
    let base_bands = PolygonEdgeBands::new(&base.vertices);
    contain_ring_vertices_indexed(poly.clone(), &base.vertices, &base_bands, bb, want_inside)
}

/// Removes sub-resolution hairpin reversals from a closed contour: vertex B is
/// dropped when edges AB and BC double back (dot < 0) and the shorter edge is
/// micro-scale (< 0.1 mm). Stitch zigzags on straight runs (µm y-reversals
/// with a long continuation, benchy L25 hull min-x edge) otherwise survive
/// into the miter offset as folds whose chords bow outside the part and trip
/// the whole-bead veto. 0.1 mm is below printer resolution and the veto guard
/// band, so no printable feature is altered; closed loops stay closed.
/// Iterated to fixpoint (≤3).
/// Returns `true` if any hairpin was removed (writing the cleaned contour into
/// `cur`), or `false` if `vertices` had zero hairpins (zero allocations).
#[cfg(test)]
fn remove_hairpin_reversals(vertices: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut cur = Vec::new();
    let mut out = Vec::new();
    if remove_hairpin_reversals_into(vertices, &mut cur, &mut out) {
        cur
    } else {
        vertices.to_vec()
    }
}

fn remove_hairpin_reversals_into(
    vertices: &[[f64; 2]],
    cur: &mut Vec<[f64; 2]>,
    out: &mut Vec<[f64; 2]>,
) -> bool {
    let n0 = vertices.len();
    if n0 < 4 {
        return false;
    }
    const HAIRPIN_MAX_SQ: f64 = 0.1 * 0.1;
    // Fast read-only check on pass 0: if zero hairpins exist, skip all copies.
    // Slide (ab, lab2) from the previous iteration's (bc, lbc2) to halve edge math.
    let mut first_bad = None;
    let mut b = vertices[0];
    let mut ab = [b[0] - vertices[n0 - 1][0], b[1] - vertices[n0 - 1][1]];
    let mut lab2 = ab[0] * ab[0] + ab[1] * ab[1];
    for i in 0..n0 {
        let c = vertices[if i + 1 == n0 { 0 } else { i + 1 }];
        let bc = [c[0] - b[0], c[1] - b[1]];
        let lbc2 = bc[0] * bc[0] + bc[1] * bc[1];
        if (lab2 < HAIRPIN_MAX_SQ || lbc2 < HAIRPIN_MAX_SQ) && ab[0] * bc[0] + ab[1] * bc[1] < 0.0 {
            first_bad = Some(i);
            break;
        }
        b = c;
        ab = bc;
        lab2 = lbc2;
    }
    let Some(start_bad) = first_bad else {
        return false;
    };
    // Complete pass 0 into `cur`.
    cur.clear();
    cur.extend_from_slice(&vertices[..start_bad]);
    if start_bad + 1 < n0 {
        let mut b = vertices[start_bad + 1];
        let mut ab = [b[0] - vertices[start_bad][0], b[1] - vertices[start_bad][1]];
        let mut lab2 = ab[0] * ab[0] + ab[1] * ab[1];
        for i in (start_bad + 1)..n0 {
            let c = vertices[if i + 1 == n0 { 0 } else { i + 1 }];
            let bc = [c[0] - b[0], c[1] - b[1]];
            let lbc2 = bc[0] * bc[0] + bc[1] * bc[1];
            if !((lab2 < HAIRPIN_MAX_SQ || lbc2 < HAIRPIN_MAX_SQ)
                && ab[0] * bc[0] + ab[1] * bc[1] < 0.0)
            {
                cur.push(b);
            }
            b = c;
            ab = bc;
            lab2 = lbc2;
        }
    }
    // Up to 2 more fixpoint passes (3 total, identical to previous loop).
    for _ in 1..3 {
        if cur.len() < 4 {
            break;
        }
        let n = cur.len();
        out.clear();
        let mut removed = 0usize;
        let mut b = cur[0];
        let mut ab = [b[0] - cur[n - 1][0], b[1] - cur[n - 1][1]];
        let mut lab2 = ab[0] * ab[0] + ab[1] * ab[1];
        for i in 0..n {
            let c = cur[if i + 1 == n { 0 } else { i + 1 }];
            let bc = [c[0] - b[0], c[1] - b[1]];
            let lbc2 = bc[0] * bc[0] + bc[1] * bc[1];
            if (lab2 < HAIRPIN_MAX_SQ || lbc2 < HAIRPIN_MAX_SQ)
                && ab[0] * bc[0] + ab[1] * bc[1] < 0.0
            {
                removed += 1;
            } else {
                out.push(b);
            }
            b = c;
            ab = bc;
            lab2 = lbc2;
        }
        if removed == 0 {
            break;
        }
        core::mem::swap(cur, out);
    }
    true
}

/// Generates `wall_count` concentric inward perimeter loops with ring-collapse protection.
/// Stops early if an inset would self-intersect or collapse, or if the remaining core
/// area would drop below 15% of the original after all requested walls (prevents
/// over-extrusion on narrow features).
pub fn generate_multiwall_perimeters(
    outer_contour: &PolygonContour2D,
    wall_count: usize,
    wall_width_mm: f64,
) -> (Vec<PolygonContour2D>, Option<PolygonContour2D>) {
    let mut scratch = WallOffsetScratch::default();
    generate_multiwall_perimeters_scratch(outer_contour, wall_count, wall_width_mm, &mut scratch)
}

pub(crate) fn generate_multiwall_perimeters_scratch(
    outer_contour: &PolygonContour2D,
    wall_count: usize,
    wall_width_mm: f64,
    scratch: &mut WallOffsetScratch,
) -> (Vec<PolygonContour2D>, Option<PolygonContour2D>) {
    let mut perimeters = Vec::with_capacity(wall_count);
    let infill = generate_multiwall_perimeters_into(
        outer_contour,
        wall_count,
        wall_width_mm,
        scratch,
        &mut perimeters,
    );
    (perimeters, infill)
}

pub(crate) fn generate_multiwall_perimeters_into(
    outer_contour: &PolygonContour2D,
    wall_count: usize,
    wall_width_mm: f64,
    scratch: &mut WallOffsetScratch,
    perimeters: &mut Vec<PolygonContour2D>,
) -> Option<PolygonContour2D> {
    perimeters.clear();

    if wall_count == 0 || wall_width_mm <= 0.0 {
        return None;
    }

    // Ensure outer contour is counter-clockwise
    let area = polygon_signed_area_mm2(outer_contour);
    let mut reversed_owned: Option<PolygonContour2D> = None;
    let base_contour = if area >= 0.0 {
        outer_contour
    } else {
        let mut buf = core::mem::take(&mut scratch.offset_pts);
        buf.clear();
        buf.extend_from_slice(&outer_contour.vertices);
        buf.reverse();
        reversed_owned = Some(PolygonContour2D {
            vertices: buf,
            signed_area_mm2: -area,
        });
        reversed_owned.as_ref().unwrap()
    };

    let orig_area = area.abs();

    // Strip sub-resolution hairpin reversals before offsetting (zero-alloc when none exist).
    let mut cleaned_owned = None;
    let base_contour = if remove_hairpin_reversals_into(
        &base_contour.vertices,
        &mut scratch.hairpin_cur,
        &mut scratch.hairpin_out,
    ) && scratch.hairpin_cur.len() >= 3
    {
        cleaned_owned.insert(PolygonContour2D {
            vertices: core::mem::take(&mut scratch.hairpin_cur),
            signed_area_mm2: base_contour.signed_area_mm2,
        })
    } else {
        base_contour
    };

    // Rebuild reusable Y-band edge index and bbox ONCE per base contour.
    let base_bb = contour_bbox_mm(base_contour);
    scratch.bands.rebuild(&base_contour.vertices);

    let try_valid = |offset: f64, pool: &mut Vec<Vec<[f64; 2]>>| -> Option<PolygonContour2D> {
        let mut buf = WallOffsetScratch::take_from_pool_for(pool, base_contour.vertices.len());
        let Some(area) = offset_polygon_contour_into(base_contour, offset, 2.5, &mut buf) else {
            if pool.len() < WallOffsetScratch::MAX_POOL {
                buf.clear();
                pool.push(buf);
            }
            return None;
        };
        let cand = PolygonContour2D {
            vertices: buf,
            signed_area_mm2: area,
        };
        if is_valid_offset_contour(&cand, orig_area, true) {
            Some(cand)
        } else {
            if pool.len() < WallOffsetScratch::MAX_POOL {
                let mut v = cand.vertices;
                v.clear();
                pool.push(v);
            }
            None
        }
    };

    let infill_boundary = if wall_count + 1 <= 8 {
        let total_rings = wall_count + 1;
        let mut offsets = [0.0f64; 8];
        for k in 0..wall_count {
            offsets[k] = -(k as f64 + 0.5) * wall_width_mm;
        }
        offsets[wall_count] = -(wall_count as f64) * wall_width_mm;

        let mut bufs: [Vec<[f64; 2]>; 8] = Default::default();
        for r in 0..total_rings {
            bufs[r] = WallOffsetScratch::take_from_pool_for(
                &mut scratch.vertex_pool,
                base_contour.vertices.len(),
            );
        }
        let mut areas = [None; 8];
        offset_polygon_multi_into(
            base_contour,
            &offsets[..total_rings],
            2.5,
            &mut bufs[..total_rings],
            &mut areas[..total_rings],
        );

        let mut failed_wall = false;
        for k in 0..wall_count {
            let buf = core::mem::take(&mut bufs[k]);
            let mut attempt = if let Some(area) = areas[k] {
                let cand = PolygonContour2D {
                    vertices: buf,
                    signed_area_mm2: area,
                };
                if is_valid_offset_contour(&cand, orig_area, true) {
                    Some(cand)
                } else {
                    scratch.recycle_pts(cand.vertices);
                    None
                }
            } else {
                scratch.recycle_pts(buf);
                None
            };
            if failed_wall {
                if let Some(p) = attempt {
                    scratch.recycle_pts(p.vertices);
                }
                continue;
            }
            if attempt.is_none() && k == 0 {
                let mut inset = 0.5 * wall_width_mm;
                while inset > 0.005 {
                    inset *= 0.5;
                    if let Some(p) = try_valid(-inset, &mut scratch.vertex_pool) {
                        attempt = Some(p);
                        break;
                    }
                }
            }
            if let Some(mut poly) = attempt {
                if contain_ring_vertices_indexed_in_place(
                    &mut poly,
                    &base_contour.vertices,
                    &scratch.bands,
                    base_bb,
                    true,
                ) {
                    perimeters.push(poly);
                } else {
                    scratch.recycle_pts(poly.vertices);
                    failed_wall = true;
                }
            } else {
                failed_wall = true;
            }
        }

        let infill_buf = core::mem::take(&mut bufs[wall_count]);
        if let Some(area) = areas[wall_count] {
            let mut cand = PolygonContour2D {
                vertices: infill_buf,
                signed_area_mm2: area,
            };
            if is_valid_offset_contour(&cand, orig_area, true)
                && contain_ring_vertices_indexed_in_place(
                    &mut cand,
                    &base_contour.vertices,
                    &scratch.bands,
                    base_bb,
                    true,
                )
            {
                Some(cand)
            } else {
                scratch.recycle_pts(cand.vertices);
                None
            }
        } else {
            scratch.recycle_pts(infill_buf);
            None
        }
    } else {
        for k in 0..wall_count {
            let offset = -(k as f64 + 0.5) * wall_width_mm;
            let mut attempt = try_valid(offset, &mut scratch.vertex_pool);
            if attempt.is_none() && k == 0 {
                let mut inset = 0.5 * wall_width_mm;
                while inset > 0.005 {
                    inset *= 0.5;
                    if let Some(p) = try_valid(-inset, &mut scratch.vertex_pool) {
                        attempt = Some(p);
                        break;
                    }
                }
            }
            if let Some(mut poly) = attempt {
                if contain_ring_vertices_indexed_in_place(&mut poly, &base_contour.vertices, &scratch.bands, base_bb, true) {
                    perimeters.push(poly);
                } else {
                    scratch.recycle_pts(poly.vertices);
                    break;
                }
            } else {
                break;
            }
        }

        let infill_offset = -(wall_count as f64) * wall_width_mm;
        match try_valid(infill_offset, &mut scratch.vertex_pool) {
            Some(mut b) => {
                if contain_ring_vertices_indexed_in_place(&mut b, &base_contour.vertices, &scratch.bands, base_bb, true) {
                    Some(b)
                } else {
                    scratch.recycle_pts(b.vertices);
                    None
                }
            }
            None => None,
        }
    };

    if let Some(owned) = cleaned_owned {
        scratch.hairpin_cur = owned.vertices;
    }
    if let Some(rev) = reversed_owned {
        scratch.offset_pts = rev.vertices;
    }

    infill_boundary
}

/// Generates `wall_count` concentric perimeter loops around an internal hole (void)
/// contour, offsetting **outward into the surrounding material** by `+0.5 * w`,
/// `+1.5 * w`, ... so the walls bond to the material instead of being inset into the
/// empty void (which would extrude floating walls in mid-air).
///
/// Hole loops arrive CCW-normalized from the topological stitcher, so a positive miter
/// offset moves away from the loop interior (= the void) and into the material. The
/// `infill_boundary` return is the outermost expansion (unused for holes, which never
/// receive infill, but kept for signature symmetry).
pub fn generate_multiwall_perimeters_around_hole(
    hole_contour: &PolygonContour2D,
    wall_count: usize,
    wall_width_mm: f64,
) -> (Vec<PolygonContour2D>, Option<PolygonContour2D>) {
    generate_multiwall_perimeters_around_hole_with_outset(
        hole_contour,
        wall_count,
        wall_width_mm,
        0.0,
    )
}

/// Like [`generate_multiwall_perimeters_around_hole`], with an extra `outset_mm`
/// applied to every ring straight from the original hole boundary.
///
/// First-layer elephant-foot compensation has to widen a hole by a few tenths of a
/// millimetre. Offsetting the already-offset contour a second time folds a narrow letter
/// stroke onto itself (miter artifacts up to hundreds of microns), which then trips the
/// material checks in the pipeline and costs the void its only wall. Folding the whole
/// compensation into the single offset from the original boundary avoids that composition.
pub fn generate_multiwall_perimeters_around_hole_with_outset(
    hole_contour: &PolygonContour2D,
    wall_count: usize,
    wall_width_mm: f64,
    outset_mm: f64,
) -> (Vec<PolygonContour2D>, Option<PolygonContour2D>) {
    let mut scratch = WallOffsetScratch::default();
    generate_multiwall_perimeters_around_hole_with_outset_scratch(
        hole_contour,
        wall_count,
        wall_width_mm,
        outset_mm,
        &mut scratch,
    )
}

pub(crate) fn generate_multiwall_perimeters_around_hole_with_outset_scratch(
    hole_contour: &PolygonContour2D,
    wall_count: usize,
    wall_width_mm: f64,
    outset_mm: f64,
    scratch: &mut WallOffsetScratch,
) -> (Vec<PolygonContour2D>, Option<PolygonContour2D>) {
    let mut perimeters = Vec::with_capacity(wall_count);
    let outer = generate_multiwall_perimeters_around_hole_with_outset_into(
        hole_contour,
        wall_count,
        wall_width_mm,
        outset_mm,
        scratch,
        &mut perimeters,
    );
    (perimeters, outer)
}

pub(crate) fn generate_multiwall_perimeters_around_hole_with_outset_into(
    hole_contour: &PolygonContour2D,
    wall_count: usize,
    wall_width_mm: f64,
    outset_mm: f64,
    scratch: &mut WallOffsetScratch,
    perimeters: &mut Vec<PolygonContour2D>,
) -> Option<PolygonContour2D> {
    perimeters.clear();

    if wall_count == 0 || wall_width_mm <= 0.0 {
        return None;
    }

    // Normalize the hole to CCW; its geometric interior is the void.
    let area = polygon_signed_area_mm2(hole_contour);
    let mut reversed_owned: Option<PolygonContour2D> = None;
    let base_contour = if area >= 0.0 {
        hole_contour
    } else {
        let mut buf = core::mem::take(&mut scratch.hairpin_cur);
        buf.clear();
        buf.extend_from_slice(&hole_contour.vertices);
        buf.reverse();
        reversed_owned = Some(PolygonContour2D {
            vertices: buf,
            signed_area_mm2: -area,
        });
        reversed_owned.as_ref().unwrap()
    };

    let orig_area = area.abs();
    let outset = outset_mm.max(0.0);
    const HOLE_MAX_AREA_RATIO: f64 = 5.0;

    let base_bb = contour_bbox_mm(base_contour);
    scratch.bands.rebuild(&base_contour.vertices);

    let mut cached_outermost: Option<(f64, Vec<[f64; 2]>)> = None;
    let mut cached_outermost_none = false;
    for k in 0..wall_count {
        let offset = (k as f64 + 0.5) * wall_width_mm + outset;
        let mut buf = scratch.take_pts_for(base_contour.vertices.len());
        if let Some(area) = offset_polygon_contour_into(base_contour, offset, 2.5, &mut buf) {
            let poly = PolygonContour2D {
                vertices: buf,
                signed_area_mm2: area,
            };
            if !is_valid_offset_contour(&poly, orig_area, false) {
                scratch.recycle_pts(poly.vertices);
                break;
            }
            let mut poly = poly;
            if !contain_ring_vertices_indexed_in_place(&mut poly, &base_contour.vertices, &scratch.bands, base_bb, false) {
                scratch.recycle_pts(poly.vertices);
                break;
            }
            // Heuristic: if next boundary would exceed 5x original area (void growing too large), stop
            let next_outermost_offset = ((k + 1) as f64) * wall_width_mm + outset;
            if k + 1 == wall_count {
                let mut obuf = scratch.take_pts_for(base_contour.vertices.len());
                if let Some(next_area_signed) = offset_polygon_contour_into(
                    base_contour,
                    next_outermost_offset,
                    2.5,
                    &mut obuf,
                ) {
                    cached_outermost = Some((next_area_signed, obuf));
                    if next_area_signed.abs() > orig_area * HOLE_MAX_AREA_RATIO {
                        perimeters.push(poly);
                        break;
                    }
                } else {
                    scratch.recycle_pts(obuf);
                    cached_outermost_none = true;
                }
            } else if let Some(next_area_signed) = offset_polygon_contour_into(
                base_contour,
                next_outermost_offset,
                2.5,
                &mut scratch.offset_pts,
            ) {
                if next_area_signed.abs() > orig_area * HOLE_MAX_AREA_RATIO {
                    perimeters.push(poly);
                    break;
                }
            }
            perimeters.push(poly);
        } else {
            scratch.recycle_pts(buf);
            break;
        }
    }

    let outermost_offset = (wall_count as f64) * wall_width_mm + outset;
    let outermost_res = if let Some((area, obuf)) = cached_outermost {
        Some((area, obuf))
    } else if cached_outermost_none {
        None
    } else {
        let mut obuf = scratch.take_pts_for(base_contour.vertices.len());
        match offset_polygon_contour_into(base_contour, outermost_offset, 2.5, &mut obuf) {
            Some(area) => Some((area, obuf)),
            None => {
                scratch.recycle_pts(obuf);
                None
            }
        }
    };
    let outermost_boundary = match outermost_res {
        Some((area, obuf)) => {
            let b = PolygonContour2D {
                vertices: obuf,
                signed_area_mm2: area,
            };
            if is_valid_offset_contour(&b, orig_area, false) {
                Some(b)
            } else {
                scratch.recycle_pts(b.vertices);
                None
            }
        }
        None => None
    };

    if let Some(rev) = reversed_owned {
        scratch.hairpin_cur = rev.vertices;
    }

    outermost_boundary
}

/// Recursive Ramer-Douglas-Peucker simplification on an open polyline slice.
fn rdp_open_segment(pts: &[[f64; 2]], epsilon_mm: f64, out: &mut Vec<[f64; 2]>) {
    if pts.len() <= 2 {
        if pts.len() == 2 {
            out.push(pts[0]);
        }
        return;
    }

    let p_start = pts[0];
    let p_end = pts[pts.len() - 1];

    let dx = p_end[0] - p_start[0];
    let dy = p_end[1] - p_start[1];
    let len = sqrt_f64(dx * dx + dy * dy);

    let mut max_dist = 0.0f64;
    let mut max_idx = 0usize;

    for (i, &p) in pts.iter().enumerate().take(pts.len() - 1).skip(1) {
        let dist = if len > 1e-9 {
            // Perpendicular point-line distance: |cross product| / len
            let cross = ((p_end[0] - p_start[0]) * (p_start[1] - p[1])
                - (p_start[0] - p[0]) * (p_end[1] - p_start[1]))
                .abs();
            cross / len
        } else {
            let dpx = p[0] - p_start[0];
            let dpy = p[1] - p_start[1];
            sqrt_f64(dpx * dpx + dpy * dpy)
        };

        if dist > max_dist {
            max_dist = dist;
            max_idx = i;
        }
    }

    if max_dist > epsilon_mm {
        rdp_open_segment(&pts[..=max_idx], epsilon_mm, out);
        rdp_open_segment(&pts[max_idx..], epsilon_mm, out);
    } else {
        out.push(p_start);
    }
}

/// Simplifies nearly-collinear vertices within `epsilon_mm` tolerance using the
/// Ramer-Douglas-Peucker (RDP) algorithm on a closed `PolygonContour2D`.
pub fn decimate_contour_douglas_peucker(
    contour: &PolygonContour2D,
    epsilon_mm: f64,
) -> PolygonContour2D {
    let n = contour.vertices.len();
    if n <= 3 || epsilon_mm <= 0.0 {
        return contour.clone();
    }

    // For a closed polygon, find the vertex furthest from vertex 0 to split into two open chains
    let p0 = contour.vertices[0];
    let mut farthest_idx = 1usize;
    let mut max_dist_sq = 0.0f64;

    for i in 1..n {
        let p = contour.vertices[i];
        let dx = p[0] - p0[0];
        let dy = p[1] - p0[1];
        let d_sq = dx * dx + dy * dy;
        if d_sq > max_dist_sq {
            max_dist_sq = d_sq;
            farthest_idx = i;
        }
    }

    if farthest_idx == 0 || farthest_idx >= n - 1 {
        farthest_idx = n / 2;
    }

    // Chain 1: 0 ..= farthest_idx (zero-copy slice)
    let chain1 = &contour.vertices[0..=farthest_idx];

    // Chain 2: farthest_idx .. n + 0 (wrapping back to 0)
    let mut chain2: Vec<[f64; 2]> = Vec::with_capacity(n - farthest_idx + 1);
    chain2.extend_from_slice(&contour.vertices[farthest_idx..]);
    chain2.push(p0);

    let mut out_vertices = Vec::with_capacity(n);
    rdp_open_segment(chain1, epsilon_mm, &mut out_vertices);
    rdp_open_segment(&chain2, epsilon_mm, &mut out_vertices);

    if out_vertices.len() < 3 {
        return contour.clone();
    }

    let area = PolygonContour2D::compute_signed_area(&out_vertices);

    PolygonContour2D {
        vertices: out_vertices,
        signed_area_mm2: area,
    }
}

/// Returns `true` if 2D point `(px, py)` is inside or on the boundary of polygon `pts`.
#[inline]
pub fn point_in_polygon_vertices(px: f64, py: f64, pts: &[[f64; 2]]) -> bool {
    let n = pts.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = (pts[i][0], pts[i][1]);
        let (xj, yj) = (pts[j][0], pts[j][1]);
        let intersect =
            ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Computes the minimum squared distance ($\text{mm}^2$) from 2D point `(px, py)` to the boundary of polygon `pts`.
#[inline]
pub fn min_dist_sq_to_polygon_boundary(px: f64, py: f64, pts: &[[f64; 2]]) -> f64 {
    let n = pts.len();
    if n < 2 {
        return f64::MAX;
    }
    let mut min_d2 = f64::MAX;
    for i in 0..n {
        let p1 = pts[i];
        let p2 = pts[if i + 1 == n { 0 } else { i + 1 }];
        let dx = p2[0] - p1[0];
        let dy = p2[1] - p1[1];
        let len2 = dx * dx + dy * dy;
        let d2 = if len2 < 1e-12 {
            (px - p1[0]) * (px - p1[0]) + (py - p1[1]) * (py - p1[1])
        } else {
            let t = (((px - p1[0]) * dx + (py - p1[1]) * dy) / len2).clamp(0.0, 1.0);
            let qx = p1[0] + t * dx;
            let qy = p1[1] + t * dy;
            (px - qx) * (px - qx) + (py - qy) * (py - qy)
        };
        if d2 < min_d2 {
            min_d2 = d2;
        }
    }
    min_d2
}

/// Computes the axis-aligned bounding box `[min_x, min_y, max_x, max_y]` (mm) of
/// `contour`. Returns `None` for contours with no vertices.
#[inline]
pub fn contour_bbox_mm(contour: &PolygonContour2D) -> Option<[f64; 4]> {
    let pts = &contour.vertices;
    if pts.is_empty() {
        return None;
    }
    let mut min_x = pts[0][0];
    let mut max_x = pts[0][0];
    let mut min_y = pts[0][1];
    let mut max_y = pts[0][1];
    for p in &pts[1..] {
        if p[0] < min_x {
            min_x = p[0];
        }
        if p[0] > max_x {
            max_x = p[0];
        }
        if p[1] < min_y {
            min_y = p[1];
        }
        if p[1] > max_y {
            max_y = p[1];
        }
    }
    Some([min_x, min_y, max_x, max_y])
}

/// Returns the outermost (nesting depth 0) contours of `contours`: every contour
/// that is not strictly contained in a larger sibling contour.
///
/// This mirrors the depth-0 half of `classify_contour_nesting` (pipeline.rs): a
/// contour has a parent iff all its vertices lie inside a strictly larger
/// contour, so holes (depth 1) and nested solid islands such as letter counters
/// (depth 2) are both dropped — only true outer hulls survive. BROKEN-002 uses
/// this so the skirt can be computed from the raw layer-0 contour set.
pub fn outermost_contours(contours: &[PolygonContour2D]) -> Vec<PolygonContour2D> {
    let n = contours.len();
    let mut out = Vec::new();
    // LEAN: precompute bboxes — a container of ci must bbox-overlap ci, so
    // non-overlapping candidates are skipped without any ray casts.
    let boxes: Vec<Option<[f64; 4]>> = contours.iter().map(contour_bbox_mm).collect();
    for i in 0..n {
        let ci = &contours[i];
        if ci.vertices.len() < 3 {
            continue;
        }
        let area_i = ci.signed_area_mm2.abs();
        let bi = boxes[i];
        let mut contained = false;
        for j in 0..n {
            if i == j {
                continue;
            }
            let cj = &contours[j];
            if cj.vertices.len() < 3 {
                continue;
            }
            let area_j = cj.signed_area_mm2.abs();
            // Container must be strictly larger (same rule as pipeline.rs).
            if area_j <= area_i + 1e-9 {
                continue;
            }
            // LEAN bbox prefilter: containment implies bbox containment (stronger
            // than overlap) -> non-contained pairs skip the ray casts. Same decisions.
            if let (Some(a), Some(b)) = (bi, boxes[j]) {
                if a[0] < b[0] || a[1] < b[1] || a[2] > b[2] || a[3] > b[3] {
                    continue;
                }
            }
            if ci
                .vertices
                .iter()
                .all(|v| point_in_polygon_vertices(v[0], v[1], &cj.vertices))
            {
                contained = true;
                break;
            }
        }
        if !contained {
            push_contour_copy(&mut out, ci);
        }
    }
    out
}

#[inline]
fn push_contour_copy(dst: &mut Vec<PolygonContour2D>, src: &PolygonContour2D) {
    dst.push(src.clone());
}

/// Path-compression root lookup for the union-find inside
/// [`union_outer_hull_bbox_chain`].
fn find_root(parent: &mut Vec<usize>, mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// Bbox-chaining union outer hull (BROKEN-002 design doc §3.1, Option A).
///
/// Given per-island skirt footprints `footprints` (already offset outward from the
/// part by the caller), greedily chain footprints whose bboxes — each expanded by
/// `tightness_mm` — overlap (O(K²) bbox tests, no new geometry code), then emit
/// one merged exterior loop per chain group:
///
/// - A singleton group keeps its member footprint unchanged (per-island skirt,
///   the common multi-part plate case).
/// - A multi-member group emits the group's bbox hull as a CCW rectangle covering
///   every member. This is deliberately conservative (extra skirt area inside
///   concave notches between chained islands) but guarantees the merged loop
///   clears every member by at least the caller's footprint offset, since merging
///   only ever grows the exterior. Interior holes of the union are never traced.
///
/// Footprints with no vertices are skipped; a group whose merged bbox is
/// degenerate (< 0.01 mm in either axis) falls back to per-member loops.
pub fn union_outer_hull_bbox_chain(
    footprints: &[PolygonContour2D],
    tightness_mm: f64,
) -> Vec<PolygonContour2D> {
    let n = footprints.len();
    let mut hull = Vec::new();
    if n == 0 {
        return hull;
    }
    let t = tightness_mm.max(0.0);

    // Expanded bbox per footprint; expansion by `t` implements the
    // "come within tightness" chaining test.
    let mut boxes: Vec<Option<[f64; 4]>> = Vec::with_capacity(n);
    for fp in footprints {
        boxes.push(contour_bbox_mm(fp).map(|b| [b[0] - t, b[1] - t, b[2] + t, b[3] + t]));
    }

    // Union-find over inclusive expanded-box overlap (touching counts as chained).
    let mut parent: Vec<usize> = (0..n).collect();
    for i in 0..n {
        for j in (i + 1)..n {
            if let (Some(a), Some(b)) = (boxes[i], boxes[j]) {
                if a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3] {
                    let ri = find_root(&mut parent, i);
                    let rj = find_root(&mut parent, j);
                    if ri != rj {
                        parent[ri] = rj;
                    }
                }
            }
        }
    }

    // Group members by root, preserving first-appearance order for stable output.
    let mut group_roots: Vec<usize> = Vec::new();
    let mut group_members: Vec<Vec<usize>> = Vec::new();
    for i in 0..n {
        if boxes[i].is_none() {
            continue;
        }
        let r = find_root(&mut parent, i);
        if let Some(pos) = group_roots.iter().position(|&root| root == r) {
            group_members[pos].push(i);
        } else {
            group_roots.push(r);
            group_members.push(vec![i]);
        }
    }

    for members in group_members {
        if members.len() == 1 {
            push_contour_copy(&mut hull, &footprints[members[0]]);
            continue;
        }
        // Merged loop = bbox hull over the members' actual (unexpanded) bboxes.
        let mut min_x = f64::MAX;
        let mut min_y = f64::MAX;
        let mut max_x = f64::MIN;
        let mut max_y = f64::MIN;
        let mut any = false;
        for &m in &members {
            if let Some(b) = contour_bbox_mm(&footprints[m]) {
                any = true;
                if b[0] < min_x {
                    min_x = b[0];
                }
                if b[1] < min_y {
                    min_y = b[1];
                }
                if b[2] > max_x {
                    max_x = b[2];
                }
                if b[3] > max_y {
                    max_y = b[3];
                }
            }
        }
        let dx = max_x - min_x;
        let dy = max_y - min_y;
        if any && dx >= 0.01 && dy >= 0.01 {
            hull.push(PolygonContour2D {
                vertices: vec![
                    [min_x, min_y],
                    [max_x, min_y],
                    [max_x, max_y],
                    [min_x, max_y],
                ],
                signed_area_mm2: dx * dy,
            });
        } else {
            // Degenerate merged bbox: keep per-member loops instead.
            for &m in &members {
                push_contour_copy(&mut hull, &footprints[m]);
            }
        }
    }

    hull
}

/// Computes the 2D convex hull of a set of 2D points using Andrew's Monotone Chain algorithm.
/// Returns vertices in CCW order without duplicating the first point at the end.
pub(crate) fn convex_hull_2d_into(
    points: &[[f64; 2]],
    pts: &mut Vec<[f64; 2]>,
    out: &mut Vec<[f64; 2]>,
) {
    pts.clear();
    pts.extend_from_slice(points);
    out.clear();
    if pts.len() <= 2 {
        out.extend_from_slice(pts);
        return;
    }
    pts.sort_by(|a, b| {
        a[0].partial_cmp(&b[0])
            .unwrap_or(core::cmp::Ordering::Equal)
            .then_with(|| {
                a[1].partial_cmp(&b[1])
                    .unwrap_or(core::cmp::Ordering::Equal)
            })
    });
    pts.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6);
    if pts.len() <= 2 {
        out.extend_from_slice(pts);
        return;
    }
    let cross = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| -> f64 {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    for &p in pts.iter() {
        while out.len() >= 2 && cross(out[out.len() - 2], out[out.len() - 1], p) <= 1e-9 {
            out.pop();
        }
        out.push(p);
    }
    out.pop();
    let lower_len = out.len();
    for &p in pts.iter().rev() {
        while out.len() >= lower_len + 2
            && cross(out[out.len() - 2], out[out.len() - 1], p) <= 1e-9
        {
            out.pop();
        }
        out.push(p);
    }
    out.pop();
}

pub fn convex_hull_2d(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut pts = Vec::with_capacity(points.len());
    let mut out = Vec::new();
    convex_hull_2d_into(points, &mut pts, &mut out);
    out
}

/// Floor without `std`/`libm`: truncation rounds toward zero, so subtract one
/// for negative non-integers.
#[inline]
pub(crate) fn floor_to_isize(x: f64) -> isize {
    let trunc = x as isize;
    if x < 0.0 && x != trunc as f64 {
        trunc.saturating_sub(1)
    } else {
        trunc
    }
}

/// Linearly interpolates all fields of a [`crate::ecs_world::BeadVertex`] at parameter `t`.
#[inline]
pub(crate) fn interpolate_bead_vertex(
    a: crate::ecs_world::BeadVertex,
    b: crate::ecs_world::BeadVertex,
    t: f64,
) -> crate::ecs_world::BeadVertex {
    crate::ecs_world::BeadVertex {
        x: a.x + (b.x - a.x) * t,
        y: a.y + (b.y - a.y) * t,
        z: a.z + (b.z - a.z) * t,
        width_mm: a.width_mm + (b.width_mm - a.width_mm) * t,
        height_mm: a.height_mm + (b.height_mm - a.height_mm) * t,
    }
}

#[derive(Clone, Copy)]
struct SpatialCellSlot {
    key: (i64, i64),
    head: u32,
    tail: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct SpatialCellEntry {
    pub(crate) idx: u32,
    pub(crate) flag: bool,
    pub(crate) next: u32,
}

/// Flat open-addressing chained 2D `(i64, i64)` cell hash grid with insertion-order
/// bucket chaining and zero per-cell allocations.
#[derive(Default)]
pub(crate) struct SpatialCellGrid {
    slots: Vec<SpatialCellSlot>,
    touched_slots: Vec<u32>,
    pub(crate) entries: Vec<SpatialCellEntry>,
    mask: usize,
}

impl SpatialCellGrid {
    const EMPTY_SLOT: SpatialCellSlot = SpatialCellSlot {
        key: (0, 0),
        head: u32::MAX,
        tail: u32::MAX,
    };

    #[inline]
    fn hash_key(kx: i64, ky: i64) -> usize {
        let mut h = (kx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (ky as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h ^= h >> 30;
        h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h ^= h >> 27;
        h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
        h ^= h >> 31;
        h as usize
    }

    pub(crate) fn with_entry_capacity(max_entries: usize) -> Self {
        let mut g = Self::default();
        g.reset_with_entry_capacity(max_entries);
        g
    }

    pub(crate) fn reset_with_entry_capacity(&mut self, max_entries: usize) {
        self.entries.clear();
        if self.entries.capacity() < max_entries {
            self.entries.reserve(max_entries - self.entries.len());
        }
        let cap = (max_entries.max(8) * 2).next_power_of_two();
        if self.slots.len() >= cap {
            for &s in &self.touched_slots {
                self.slots[s as usize].head = u32::MAX;
                self.slots[s as usize].tail = u32::MAX;
            }
            self.touched_slots.clear();
        } else {
            self.touched_slots.clear();
            self.slots.clear();
            self.slots.resize(cap, Self::EMPTY_SLOT);
            self.mask = cap - 1;
        }
    }

    pub(crate) fn push(&mut self, key: (i64, i64), idx: usize, flag: bool) {
        let e_idx = self.entries.len() as u32;
        self.entries.push(SpatialCellEntry {
            idx: idx as u32,
            flag,
            next: u32::MAX,
        });
        let mut slot_idx = Self::hash_key(key.0, key.1) & self.mask;
        loop {
            let slot = &mut self.slots[slot_idx];
            if slot.head == u32::MAX {
                slot.key = key;
                slot.head = e_idx;
                slot.tail = e_idx;
                self.touched_slots.push(slot_idx as u32);
                return;
            }
            if slot.key == key {
                let prev_tail = slot.tail as usize;
                slot.tail = e_idx;
                self.entries[prev_tail].next = e_idx;
                return;
            }
            slot_idx = (slot_idx + 1) & self.mask;
        }
    }

    #[inline]
    pub(crate) fn head(&self, key: (i64, i64)) -> u32 {
        let mut slot_idx = Self::hash_key(key.0, key.1) & self.mask;
        loop {
            let slot = &self.slots[slot_idx];
            if slot.head == u32::MAX {
                return u32::MAX;
            }
            if slot.key == key {
                return slot.head;
            }
            slot_idx = (slot_idx + 1) & self.mask;
        }
    }
}

#[cfg(test)]
mod tests {
    /// LEAN pin: the Y-band containment index answers exactly like
    /// `point_in_polygon_vertices` over a dense grid on a concave 64-vertex star,
    /// so `contain_ring_vertices` keeps dropping/keeping the same ring vertices.
    #[test]
    fn banded_contains_matches_point_in_polygon() {
        let mut pts: Vec<[f64; 2]> = Vec::new();
        for i in 0..64 {
            let a = core::f64::consts::TAU * i as f64 / 64.0;
            let r = if i % 2 == 0 { 20.0 } else { 12.0 };
            pts.push([r * a.cos(), r * a.sin()]);
        }
        let bands = PolygonEdgeBands::new(&pts);
        let (mut inside, mut outside) = (0usize, 0usize);
        for iy in 0..=400 {
            for ix in 0..=400 {
                let px = -22.0 + ix as f64 * 0.11;
                let py = -22.0 + iy as f64 * 0.11;
                let expect = point_in_polygon_vertices(px, py, &pts);
                assert_eq!(bands.contains(&pts, px, py), expect, "mismatch at ({px}, {py})");
                if expect {
                    inside += 1;
                } else {
                    outside += 1;
                }
            }
        }
        assert!(
            inside > 1_000 && outside > 1_000,
            "grid must exercise both states: inside={inside} outside={outside}"
        );

        // Degenerate inputs contain nothing, matching the brute-force early return.
        let d2 = [[0.0, 0.0], [1.0, 1.0]];
        assert!(!PolygonEdgeBands::new(&d2).contains(&d2, 0.5, 0.5));
        assert!(!PolygonEdgeBands::new(&[]).contains(&[], 0.0, 0.0));
    }

    use super::*;
    use alloc::vec;

    use crate::mesh_slicer::PolygonContour2D;

    #[test]
    fn test_polygon_signed_area_degenerate() {
        let c = PolygonContour2D {
            vertices: vec![],
            signed_area_mm2: 0.0,
        };
        assert_eq!(polygon_signed_area_mm2(&c), 0.0);
        let c2 = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [1.0, 0.0]],
            signed_area_mm2: 0.0,
        };
        assert_eq!(polygon_signed_area_mm2(&c2), 0.0);
    }

    #[test]
    fn test_ensure_winding_orientation() {
        let mut c = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [0.0, 10.0], [10.0, 10.0], [10.0, 0.0]], // CW
            signed_area_mm2: 0.0,
        };
        ensure_winding_orientation(&mut c, true); // force CCW
        assert!(c.signed_area_mm2 >= 0.0);
        // Already CCW
        let mut c2 = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 0.0,
        };
        ensure_winding_orientation(&mut c2, true);
        assert!(c2.signed_area_mm2 >= 0.0);
        // Force CW
        ensure_winding_orientation(&mut c2, false);
        assert!(c2.signed_area_mm2 <= 0.0);
    }

    #[test]
    fn test_offset_polygon_contour_variants() {
        let square = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };

        // Too few vertices
        let small = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [1.0, 0.0]],
            signed_area_mm2: 0.0,
        };
        assert!(offset_polygon_contour(&small, -1.0, 2.0).is_none());

        // Zero offset returns clone
        let zero = offset_polygon_contour(&square, 0.0, 2.0).unwrap();
        assert_eq!(zero.vertices, square.vertices);

        // Inward offset
        let inward = offset_polygon_contour(&square, -1.0, 2.0);
        assert!(inward.is_some());

        // Outward offset
        let outward = offset_polygon_contour(&square, 1.0, 2.0);
        assert!(outward.is_some());

        // Degenerate area
        let degenerate = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 0.0,
        };
        // area will be computed from vertices
        let _ = offset_polygon_contour(&degenerate, -1.0, 2.0);

        // Closed loop dedup (last == first)
        let closed = PolygonContour2D {
            vertices: vec![
                [0.0, 0.0],
                [10.0, 0.0],
                [10.0, 10.0],
                [0.0, 10.0],
                [0.0, 0.0],
            ],
            signed_area_mm2: 100.0,
        };
        let r = offset_polygon_contour(&closed, -1.0, 2.0);
        assert!(r.is_some());

        // Degenerate edge (zero-length) -> continue
        let deg_edge = PolygonContour2D {
            vertices: vec![
                [0.0, 0.0],
                [0.0, 0.0],
                [10.0, 0.0],
                [10.0, 10.0],
                [0.0, 10.0],
            ],
            signed_area_mm2: 100.0,
        };
        let _ = offset_polygon_contour(&deg_edge, -1.0, 2.0);

        // Sharp miter spike (cos_half <= 0.15) -> clamped
        let sharp = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 0.1], [0.0, 10.0]],
            signed_area_mm2: 0.0,
        };
        let _ = offset_polygon_contour(&sharp, -1.0, 2.0);

        // Inward collapse (reversed_count >= significant_count / 2)
        let small_sq = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]],
            signed_area_mm2: 4.0,
        };
        let r2 = offset_polygon_contour(&small_sq, -1.5, 2.0);
        let _ = r2;

        // Inward offset with edge inversion (skip_next)
        let _ = offset_polygon_contour(&small_sq, -0.9, 2.0);
    }

    /// contain_ring_vertices bbox prefilter must keep the exact old semantics:
    /// for want_inside=false (hole rings) a vertex outside the base bbox is KEPT
    /// (not inside == want), for want_inside=true it is dropped.
    #[test]
    fn test_contain_ring_bbox_prefilter_exact() {
        let base = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };
        // ring with one vertex far outside the base bbox and the rest outside-but-near
        let ring_out = PolygonContour2D {
            // far vertex outside bbox + three within 10 µm of the base boundary
            vertices: vec![[50.0, 50.0], [10.005, 5.0], [5.0, 10.005], [0.0, -0.005]],
            signed_area_mm2: 1.0,
        };
        // want_inside=true: the far vertex must be dropped (old code dropped it too)
        let kept_in = contain_ring_vertices(&ring_out, &base, true).unwrap();
        assert!(kept_in.vertices.iter().all(|v| v[0] < 20.0));
        // want_inside=false: the far vertex must be KEPT (old code kept it)
        let kept_out = contain_ring_vertices(&ring_out, &base, false).unwrap();
        assert!(kept_out.vertices.iter().any(|v| v[0] > 20.0));
    }

    #[test]
    fn test_generate_multiwall_perimeters() {
        let square = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };
        // wall_count = 0
        let (p, b) = generate_multiwall_perimeters(&square, 0, 0.5);
        assert!(p.is_empty());
        assert!(b.is_none());
        // wall_width <= 0
        let (p2, b2) = generate_multiwall_perimeters(&square, 3, 0.0);
        assert!(p2.is_empty());
        assert!(b2.is_none());
        // normal
        let (p3, b3) = generate_multiwall_perimeters(&square, 2, 0.5);
        assert!(!p3.is_empty());
        assert!(b3.is_some());
    }

    /// BROKEN-007 regression: a dot island narrower than one wall width must still
    /// get its outer wall (ring 0) via the clamped-inset fallback.
    #[test]
    fn test_dot_island_keeps_outer_wall() {
        // 0.4 mm dot, 0.42 mm wall: nominal ring-0 inset 0.21 > half-side 0.2 would
        // invert the loop; the fallback must still emit exactly one valid ring.
        let dot = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [0.4, 0.0], [0.4, 0.4], [0.0, 0.4]],
            signed_area_mm2: 0.16,
        };
        let (rings, _) = generate_multiwall_perimeters(&dot, 2, 0.42);
        assert_eq!(
            rings.len(),
            1,
            "dot must keep its outer wall, got {:?}",
            rings.len()
        );
        let ring = &rings[0];
        assert!(ring.vertices.len() >= 3);
        // ring stays inside the dot contour
        for v in &ring.vertices {
            assert!(point_in_polygon_vertices(v[0], v[1], &dot.vertices));
        }
    }

    /// BROKEN-007: a 2 mm island fits two 0.42 mm walls — inner wall must survive
    /// (ring 1 inset 0.63 < half-side 1.0), unchanged by the fallback.
    #[test]
    fn test_two_mm_island_keeps_outer_and_inner_walls() {
        let dot = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]],
            signed_area_mm2: 4.0,
        };
        let (rings, _) = generate_multiwall_perimeters(&dot, 2, 0.42);
        assert_eq!(rings.len(), 2, "2 mm island must keep outer+inner walls");
        // outer ring closer to the boundary than the inner ring
        let d0 = min_dist_sq_to_polygon_boundary(
            rings[0].vertices[0][0],
            rings[0].vertices[0][1],
            &dot.vertices,
        );
        let d1 = min_dist_sq_to_polygon_boundary(
            rings[1].vertices[0][0],
            rings[1].vertices[0][1],
            &dot.vertices,
        );
        assert!(d0 < d1);
    }

    /// Regression: EFC inward offset + wall ring offset must keep wall centerlines
    /// inside the original contour. If `offset_inward` or `offset_polygon_contour`
    /// has a sign flip, wall beads escape the model cross-section (BROKEN-004).
    #[test]
    fn test_efc_plus_wall_stays_inside() {
        // 10x10 mm square CCW outer contour
        let square = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };

        // Debug: print what offset generate_multiwall_perimeters uses
        let (rings, _) = generate_multiwall_perimeters(&square, 1, 0.42);
        if let Some(ring) = rings.first() {
            let min_v = ring
                .vertices
                .iter()
                .map(|v| v[0])
                .fold(f64::INFINITY, f64::min);
            // No EFC in this direct call: wall centerline at 0.5*0.42 = 0.21 inward from x=0
            assert!(
                (min_v - 0.21).abs() < 1e-6,
                "wall ring min_x = {:.4}, expected ~0.21",
                min_v
            );
        }
        let square = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };

        // Step 1: EFC inward offset (layer 0: d_input=0.15, linear decay → 0.15 mm)
        let efc_contour = square.offset_inward(0.15).expect("EFC offset must succeed");
        // EFC-shrunk square should be entirely inside original
        for v in &efc_contour.vertices {
            assert!(
                v[0] >= 0.0 && v[0] <= 10.0 && v[1] >= 0.0 && v[1] <= 10.0,
                "EFC vertex ({:.4},{:.4}) outside original square",
                v[0],
                v[1]
            );
        }

        // Step 2: wall ring 0 offset from EFC contour (-0.5 * 0.42 = -0.21 mm inward)
        let (rings, _) = generate_multiwall_perimeters(&efc_contour, 1, 0.42);
        assert_eq!(rings.len(), 1, "must generate one wall ring");
        let ring = &rings[0];

        // All wall ring vertices must be inside the ORIGINAL square
        for v in &ring.vertices {
            let inside = point_in_polygon_vertices(v[0], v[1], &square.vertices);
            let d2 = min_dist_sq_to_polygon_boundary(v[0], v[1], &square.vertices);
            assert!(
                inside || d2 <= 1e-8,
                "wall vertex ({:.4},{:.4}) outside original square (d={:.6})",
                v[0],
                v[1],
                d2.sqrt()
            );
        }

        // Wall centerline should be at least 0.15 mm inside (EFC) on all sides
        for v in &ring.vertices {
            assert!(
                v[0] >= 0.14,
                "wall vertex x={:.4} < 0.14 (EFC+shrink+wall/2)",
                v[0]
            );
            assert!(v[0] <= 9.86, "wall vertex x={:.4} > 9.86", v[0]);
            assert!(v[1] >= 0.14, "wall vertex y={:.4} < 0.14", v[1]);
            assert!(v[1] <= 9.86, "wall vertex y={:.4} > 9.86", v[1]);
        }
    }

    /// Full real benchy L25 hull contour (160 vertices as stitched, CCW).
    /// Its min-x edge carries µm-scale stitch zigzags that folded miter rings
    /// across the boundary. Using the full loop avoids artificial closures.
    fn l25_zigzag_loop() -> Vec<[f64; 2]> {
        vec![
            [82.8857, 100.4752],
            [83.1383, 100.4322],
            [83.7158, 100.3753],
            [85.2477, 100.2258],
            [85.9645, 100.1562],
            [87.3982, 100.0187],
            [89.0929, 99.8545],
            [89.9228, 99.7728],
            [92.2180, 99.5495],
            [93.0478, 99.4688],
            [95.3460, 99.2455],
            [97.6470, 99.0221],
            [98.4790, 98.9393],
            [100.7889, 98.7131],
            [101.6251, 98.6313],
            [103.9468, 98.4021],
            [104.7883, 98.3172],
            [105.9521, 98.1997],
            [107.2747, 98.0666],
            [108.7667, 97.9402],
            [110.2349, 97.9042],
            [111.6512, 97.9593],
            [113.0704, 98.1025],
            [114.4845, 98.3348],
            [115.8847, 98.6550],
            [117.2679, 99.0662],
            [118.6260, 99.5624],
            [119.9004, 100.1233],
            [121.2165, 100.7993],
            [122.4637, 101.5504],
            [123.6584, 102.3782],
            [124.8010, 103.2789],
            [125.8837, 104.2512],
            [126.9013, 105.2949],
            [127.8469, 106.3957],
            [128.7204, 107.5559],
            [129.5170, 108.7642],
            [129.8960, 109.4160],
            [130.0215, 109.8800],
            [129.9893, 110.2994],
            [129.8527, 110.6699],
            [129.0736, 111.9258],
            [128.2174, 113.1313],
            [127.2972, 114.2574],
            [126.3089, 115.3270],
            [125.2522, 116.3286],
            [124.1349, 117.2587],
            [122.9581, 118.1193],
            [121.7293, 118.8998],
            [120.4565, 119.6003],
            [119.1183, 120.2309],
            [117.7690, 120.7608],
            [116.3957, 121.2016],
            [114.9994, 121.5555],
            [113.5882, 121.8203],
            [112.1720, 121.9971],
            [110.7488, 122.0820],
            [109.3336, 122.0817],
            [107.8755, 121.9882],
            [106.3904, 121.8417],
            [105.2238, 121.7242],
            [104.8003, 121.6817],
            [102.4787, 121.4525],
            [101.6371, 121.3687],
            [99.3273, 121.1424],
            [98.4910, 121.0596],
            [96.1870, 120.8333],
            [95.3540, 120.7516],
            [94.5230, 120.6699],
            [92.2249, 120.4465],
            [91.3950, 120.3659],
            [89.0969, 120.1455],
            [87.4022, 119.9792],
            [85.9685, 119.8398],
            [85.2498, 119.7702],
            [83.7158, 119.6207],
            [83.0157, 119.5497],
            [82.6345, 119.4452],
            [82.1921, 119.1896],
            [81.8676, 118.8496],
            [81.6487, 118.4548],
            [81.5370, 118.0470],
            [81.5104, 117.7100],
            [81.5120, 117.0000],
            [81.4029, 117.0000],
            [81.4025, 116.3852],
            [81.4030, 114.8930],
            [81.4025, 114.6457],
            [81.4025, 114.6509],
            [81.4027, 114.5592],
            [81.4027, 114.5625],
            [81.4040, 114.4320],
            [81.5120, 114.4000],
            [81.5120, 113.7760],
            [81.4027, 113.6707],
            [81.4025, 113.6095],
            [81.4025, 113.6131],
            [81.4028, 113.3640],
            [81.4028, 113.3683],
            [81.4010, 113.2560],
            [81.4025, 113.2605],
            [81.4013, 113.2360],
            [81.4027, 113.2400],
            [81.4030, 113.0565],
            [81.4030, 113.0590],
            [81.4040, 112.9360],
            [81.5128, 112.8812],
            [81.5100, 112.0540],
            [81.4020, 111.9520],
            [81.4021, 111.5341],
            [81.4021, 111.5404],
            [81.4040, 111.2560],
            [81.5128, 111.2012],
            [81.5120, 110.5280],
            [81.4040, 110.3960],
            [81.4040, 109.6080],
            [81.5120, 109.5000],
            [81.5120, 108.8160],
            [81.4040, 108.7800],
            [81.4020, 108.4160],
            [81.5107, 108.3880],
            [81.5094, 108.3741],
            [81.5098, 108.3742],
            [81.5116, 108.3592],
            [81.5104, 108.3596],
            [81.5120, 108.2560],
            [81.4040, 108.2240],
            [81.4020, 107.6100],
            [81.5107, 107.5827],
            [81.5120, 107.4480],
            [81.4040, 107.4200],
            [81.4030, 107.3215],
            [81.4030, 107.3250],
            [81.4040, 106.8680],
            [81.5105, 106.7665],
            [81.5120, 106.2680],
            [81.4020, 106.2360],
            [81.4040, 105.9440],
            [81.5107, 105.9147],
            [81.5120, 105.7840],
            [81.4040, 105.7520],
            [81.4020, 105.1400],
            [81.5107, 105.1107],
            [81.5093, 105.0533],
            [81.5093, 105.0547],
            [81.5120, 104.9760],
            [81.4040, 104.9480],
            [81.4030, 104.3080],
            [81.5097, 104.3214],
            [81.5101, 104.1033],
            [81.4029, 104.0895],
            [81.4035, 103.0000],
            [81.5104, 103.0000],
            [81.5148, 102.1547],
            [81.5731, 101.7802],
            [81.7034, 101.4232],
            [81.9965, 100.9885],
            [82.3657, 100.6873],
            [82.6735, 100.5391],
            [82.8857, 100.4752],
        ]
    }

    #[test]
    fn test_hairpin_cleanup_on_real_l25_run() {
        let loop_pts = l25_zigzag_loop();
        let orig_area = polygon_signed_area_mm2(&PolygonContour2D {
            vertices: loop_pts.clone(),
            signed_area_mm2: 0.0,
        })
        .abs();
        let clean = remove_hairpin_reversals(&loop_pts);
        // Must delete only: every kept vertex is a verbatim original.
        assert!(clean.len() >= 4, "loop stays a loop");
        assert!(
            clean.len() < loop_pts.len(),
            "the excerpt has reversals to remove"
        );
        for v in &clean {
            assert!(
                loop_pts.contains(v),
                "cleaner only deletes, never invents ({v:?})"
            );
        }
        let clean_area = polygon_signed_area_mm2(&PolygonContour2D {
            vertices: clean.clone(),
            signed_area_mm2: 0.0,
        })
        .abs();
        assert!(
            (clean_area - orig_area).abs() / orig_area < 0.02,
            "area preserved within 2% (shape unchanged)"
        );
    }

    /// Regression for benchy L25 losing ALL hull walls (e2e
    /// `benchy_every_layer_has_walls` + user report "L25/45/47 missing outer
    /// wall"): sub-resolution stitch zigzags fold the miter ring across the
    /// boundary, and the generating-pass whole-bead veto then drops every
    /// ring. Rings must stay contained; the veto must have nothing to fire on.
    #[test]
    fn test_wall_rings_contained_on_real_l25_zigzag() {
        let verts = l25_zigzag_loop();
        let area = polygon_signed_area_mm2(&PolygonContour2D {
            vertices: verts.clone(),
            signed_area_mm2: 0.0,
        });
        let hull = PolygonContour2D {
            vertices: verts,
            signed_area_mm2: area,
        };
        assert!(area > 0.0, "test loop must be CCW like the stitcher output");
        let (rings, _) = generate_multiwall_perimeters(&hull, 4, 0.42);
        assert_eq!(rings.len(), 4, "zigzag must not cost wall rings");
        for (k, ring) in rings.iter().enumerate() {
            for v in &ring.vertices {
                let inside = point_in_polygon_vertices(v[0], v[1], &hull.vertices);
                let d2 = min_dist_sq_to_polygon_boundary(v[0], v[1], &hull.vertices);
                assert!(
                    inside || d2 <= 0.01 * 0.01,
                    "ring {k} vertex ({:.4},{:.4}) outside base (d={:.4})",
                    v[0],
                    v[1],
                    d2.sqrt()
                );
            }
        }
    }

    /// Mirror case for outward (hole) offsets: rings must stay outside-or-on
    /// the void contour.
    #[test]
    fn test_hole_rings_contained_outside_despite_zigzag() {
        let hole = PolygonContour2D {
            vertices: vec![
                [2.0, 2.0],
                [8.0, 2.0],
                [8.0, 8.0],
                [5.0, 8.0],
                [5.005, 5.0], // 5 µm jog
                [5.0, 4.995],
                [2.0, 8.0],
            ],
            signed_area_mm2: 36.0,
        };
        let (rings, _) = generate_multiwall_perimeters_around_hole(&hole, 2, 0.5);
        assert!(!rings.is_empty(), "hole keeps its wall");
        for (k, ring) in rings.iter().enumerate() {
            for v in &ring.vertices {
                let inside_void = point_in_polygon_vertices(v[0], v[1], &hole.vertices);
                let d2 = min_dist_sq_to_polygon_boundary(v[0], v[1], &hole.vertices);
                assert!(
                    !inside_void || d2 <= 0.01 * 0.01,
                    "hole ring {k} vertex ({:.4},{:.4}) inside void (d={:.4})",
                    v[0],
                    v[1],
                    d2.sqrt()
                );
            }
        }
    }

    #[test]
    fn test_remove_hairpin_reversals_keeps_real_corners() {
        // Closed square with a 5 µm backtrack on the left edge (stitch-zigzag shape).
        let noisy = vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
            [0.001, 7.0],
            [0.0, 7.005], // 5 µm reversal
            [0.002, 5.0],
            [0.0, 4.995], // 5 µm reversal
            [0.001, 3.0],
        ];
        let clean = remove_hairpin_reversals(&noisy);
        assert!(clean.len() < noisy.len(), "micro backtracks removed");
        assert!(clean.len() >= 4, "loop stays a loop");
        // Real corners survive: extremes preserved.
        let xs: Vec<f64> = clean.iter().map(|p| p[0]).collect();
        assert!(
            xs.iter().any(|&x| (x - 10.0).abs() < 1e-9),
            "far corner kept"
        );
        // A genuine 90° corner with long edges is never a hairpin.
        let square = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        assert_eq!(remove_hairpin_reversals(&square).len(), 4);
        // Degenerate input passes through.
        assert!(remove_hairpin_reversals(&[[0.0, 0.0]]).len() < 4);
    }

    #[test]
    fn test_generate_multiwall_perimeters_around_hole() {
        let hole = PolygonContour2D {
            vertices: vec![[2.0, 2.0], [8.0, 2.0], [8.0, 8.0], [2.0, 8.0]],
            signed_area_mm2: 36.0,
        };
        let (p, b) = generate_multiwall_perimeters_around_hole(&hole, 0, 0.5);
        assert!(p.is_empty());
        assert!(b.is_none());
        let (p2, _) = generate_multiwall_perimeters_around_hole(&hole, 2, 0.5);
        assert!(!p2.is_empty());
    }

    #[test]
    fn test_decimate_contour_douglas_peucker() {
        let square = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };
        // n <= 3 or epsilon <= 0 -> clone
        let r1 = decimate_contour_douglas_peucker(&square, 0.0);
        assert_eq!(r1.vertices, square.vertices);
        let small = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            signed_area_mm2: 0.5,
        };
        let r2 = decimate_contour_douglas_peucker(&small, 0.5);
        assert_eq!(r2.vertices, small.vertices);
        // normal decimation
        let dense = PolygonContour2D {
            vertices: vec![
                [0.0, 0.0],
                [1.0, 0.0],
                [2.0, 0.0],
                [3.0, 0.0],
                [3.0, 3.0],
                [0.0, 3.0],
            ],
            signed_area_mm2: 9.0,
        };
        let r3 = decimate_contour_douglas_peucker(&dense, 0.5);
        assert!(r3.vertices.len() <= dense.vertices.len());
    }

    #[test]
    fn test_point_in_polygon_vertices() {
        let square = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        assert!(point_in_polygon_vertices(5.0, 5.0, &square));
        assert!(!point_in_polygon_vertices(15.0, 5.0, &square));
        // n < 3
        assert!(!point_in_polygon_vertices(
            0.5,
            0.5,
            &[[0.0, 0.0], [1.0, 0.0]]
        ));
    }

    #[test]
    fn test_min_dist_sq_to_polygon_boundary() {
        let square = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        // n < 2
        assert_eq!(min_dist_sq_to_polygon_boundary(0.0, 0.0, &[]), f64::MAX);
        assert_eq!(
            min_dist_sq_to_polygon_boundary(0.0, 0.0, &[[0.0, 0.0]]),
            f64::MAX
        );
        // point on edge
        let d = min_dist_sq_to_polygon_boundary(5.0, 0.0, &square);
        assert!(d < 1e-9);
        // point far away
        let d2 = min_dist_sq_to_polygon_boundary(100.0, 100.0, &square);
        assert!(d2 > 100.0);
        // degenerate edge (zero-length segment)
        let deg = vec![
            [0.0, 0.0],
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
        ];
        let d3 = min_dist_sq_to_polygon_boundary(0.0, 0.0, &deg);
        assert!(d3 >= 0.0);
    }

    #[test]
    fn test_polygon_self_intersects() {
        // Bowtie (self-intersecting)
        let bowtie = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 10.0], [0.0, 10.0], [10.0, 0.0]],
            signed_area_mm2: 0.0,
        };
        assert!(polygon_self_intersects(&bowtie));

        // Simple square (no self-intersection)
        let square = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };
        assert!(!polygon_self_intersects(&square));

        // Triangle (cannot self-intersect)
        let triangle = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [5.0, 10.0]],
            signed_area_mm2: 50.0,
        };
        assert!(!polygon_self_intersects(&triangle));
    }

    #[test]
    fn test_generate_multiwall_perimeters_ring_collapse() {
        // Narrow rectangle: 4 walls @ 0.42mm on 2.5mm width should stop at 2-3 rings
        let narrow = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [2.5, 0.0], [2.5, 20.0], [0.0, 20.0]],
            signed_area_mm2: 50.0,
        };
        let (perimeters, _) = generate_multiwall_perimeters(&narrow, 4, 0.42);
        // Should generate fewer than 4 rings due to collapse
        assert!(perimeters.len() <= 3);
        // At least 1 ring should be generated
        assert!(perimeters.len() >= 1);
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64, ccw: bool) -> PolygonContour2D {
        let mut vertices = vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        if !ccw {
            vertices.reverse();
        }
        let signed_area_mm2 = PolygonContour2D::compute_signed_area(&vertices);
        PolygonContour2D {
            vertices,
            signed_area_mm2,
        }
    }

    #[test]
    fn test_contour_bbox_mm() {
        assert!(contour_bbox_mm(&PolygonContour2D {
            vertices: vec![],
            signed_area_mm2: 0.0
        })
        .is_none());
        let r = rect(1.0, 2.0, 5.0, 9.0, true);
        assert_eq!(contour_bbox_mm(&r), Some([1.0, 2.0, 5.0, 9.0]));
    }

    #[test]
    fn test_outermost_contours_drops_holes_and_nested_islands() {
        let outer = rect(0.0, 0.0, 20.0, 20.0, true);
        let hole = rect(5.0, 5.0, 15.0, 15.0, false); // CW void
        let counter = rect(8.0, 8.0, 12.0, 12.0, true); // depth-2 island inside the void
        let far = rect(100.0, 100.0, 110.0, 110.0, true); // second board island
        let out = outermost_contours(&[outer.clone(), hole, counter, far.clone()]);
        assert_eq!(out.len(), 2);
        assert!(out.contains(&outer));
        assert!(out.contains(&far));
    }

    #[test]
    fn test_union_outer_hull_bbox_chain_merges_nearby_falls_back_when_far() {
        // Two footprints whose expanded bboxes (tightness 0.5) overlap -> one hull.
        let a = rect(0.0, 0.0, 10.0, 10.0, true);
        let b = rect(10.4, 0.0, 20.0, 10.0, true); // 0.4 mm gap < 2 * 0.5 tightness
        let hull = union_outer_hull_bbox_chain(&[a.clone(), b.clone()], 0.5);
        assert_eq!(hull.len(), 1, "chained footprints must merge into one hull");
        let bb = contour_bbox_mm(&hull[0]).unwrap();
        assert!((bb[0] - 0.0).abs() < 1e-9 && (bb[2] - 20.0).abs() < 1e-9);
        assert!(hull[0].signed_area_mm2 > 0.0);

        // Far apart -> per-member loops preserved.
        let c = rect(100.0, 0.0, 110.0, 10.0, true);
        let hull2 = union_outer_hull_bbox_chain(&[a, c], 0.5);
        assert_eq!(hull2.len(), 2);

        // Empty input.
        assert!(union_outer_hull_bbox_chain(&[], 1.0).is_empty());
    }

    /// CLAIM-211 pin: on a concave (L-shaped) contour every wall ring must sit
    /// *inside* the model and shrink monotonically. The offset sign is derived from
    /// the orientation, so a concave vertex is where a wrong convention would show
    /// up first — as a ring bulging outside the part or growing instead of shrinking.
    #[test]
    fn multiwall_rings_stay_inside_concave_contour() {
        let pts = vec![
            [0.0, 0.0],
            [20.0, 0.0],
            [20.0, 10.0],
            [10.0, 10.0],
            [10.0, 20.0],
            [0.0, 20.0],
        ];
        let signed = polygon_signed_area_mm2(&PolygonContour2D {
            vertices: pts.clone(),
            signed_area_mm2: 0.0,
        });
        assert!(
            signed > 0.0,
            "fixture must be counter-clockwise, area={signed}"
        );
        let contour = PolygonContour2D {
            vertices: pts.clone(),
            signed_area_mm2: signed,
        };

        let wall_count = 3usize;
        let wall_width = 0.45;
        let (rings, _) = generate_multiwall_perimeters(&contour, wall_count, wall_width);
        assert_eq!(
            rings.len(),
            wall_count,
            "one closed ring per requested wall"
        );

        let mut prev_area = signed.abs();
        for (k, ring) in rings.iter().enumerate() {
            let area = ring.signed_area_mm2.abs();
            assert!(
                area < prev_area,
                "ring {k} must be strictly inside ring {} (area {area} vs {prev_area})",
                k.saturating_sub(1)
            );
            prev_area = area;
            for v in &ring.vertices {
                assert!(
                    point_in_polygon_vertices(v[0], v[1], &pts),
                    "ring {k} vertex {v:?} escaped the concave contour"
                );
                // Centre-line must be at least k walls in from the boundary; corners
                // miter outward, so only the lower bound is exact.
                let d = min_dist_sq_to_polygon_boundary(v[0], v[1], &pts).sqrt();
                assert!(
                    d >= (k as f64) * wall_width - 1e-9,
                    "ring {k} vertex {v:?} too close to the boundary: d={d}"
                );
            }
        }
    }

    #[test]
    fn test_contain_ring_vertices_area_and_degenerate_collapse() {
        let base = rect(0.0, 0.0, 10.0, 10.0, true);
        let inside_ring = rect(2.0, 2.0, 8.0, 8.0, true);
        let kept = contain_ring_vertices(&inside_ring, &base, true).unwrap();
        assert_eq!(kept.vertices, inside_ring.vertices);
        assert!(
            (kept.signed_area_mm2 - 36.0).abs() < 1e-9,
            "area must be recomputed via compute_signed_area"
        );

        // Fewer than 3 surviving vertices -> None
        let mostly_outside = PolygonContour2D {
            vertices: vec![[5.0, 5.0], [50.0, 50.0], [60.0, 60.0], [6.0, 6.0]],
            signed_area_mm2: 1.0,
        };
        assert!(contain_ring_vertices(&mostly_outside, &base, true).is_none());
    }

    #[test]
    fn test_hairpin_and_miter_spike_edge_cases_and_multipass() {
        // 0/1/3-vertex degenerate inputs pass through unchanged
        assert!(remove_hairpin_reversals(&[]).is_empty());
        assert_eq!(remove_hairpin_reversals(&[[1.0, 2.0]]).len(), 1);
        assert_eq!(
            remove_hairpin_reversals(&[[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]]).len(),
            3
        );
        assert!(remove_miter_hairpin_spikes(&[], 1.0).is_empty());
        assert_eq!(remove_miter_hairpin_spikes(&[[1.0, 2.0]], 1.0).len(), 1);
        assert_eq!(
            remove_miter_hairpin_spikes(&[[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]], 1.0).len(),
            3
        );

        // 4-vertex square: zero removals (all 90 deg corners)
        let sq = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        assert_eq!(remove_hairpin_reversals(&sq), sq);
        assert_eq!(remove_miter_hairpin_spikes(&sq, 1.0), sq);

        // Multi-pass fixpoint: nested micro-backtracks requiring > 1 ping-pong pass
        let nested_hairpin = vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
            [0.0, 5.0],
            [0.02, 5.02], // fold 1
            [0.01, 5.00], // fold 2
            [0.03, 5.03], // fold 3
            [0.0, 2.0],
        ];
        let cleaned = remove_hairpin_reversals(&nested_hairpin);
        assert!(cleaned.len() < nested_hairpin.len());
        assert!(cleaned.len() >= 4);

        // Acute miter spike with short leg < max_spike_len_mm is pruned across passes
        let spiked = vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [5.0, 10.0],
            [5.01, 9.6], // acute spike protruding down-right then back
            [5.0, 10.01],
            [0.0, 10.0],
        ];
        let unspiked = remove_miter_hairpin_spikes(&spiked, 1.0);
        assert!(unspiked.len() < spiked.len());
        assert!(unspiked.len() >= 4);
    }

    #[test]
    fn test_decimate_contour_douglas_peucker_edges_and_timing() {
        extern crate std;
        let tri = rect(0.0, 0.0, 5.0, 5.0, true);
        // Negative epsilon -> clone
        assert_eq!(
            decimate_contour_douglas_peucker(&tri, -0.1).vertices,
            tri.vertices
        );
        // n <= 3 -> clone
        let three = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [5.0, 0.0], [2.5, 4.0]],
            signed_area_mm2: 10.0,
        };
        assert_eq!(
            decimate_contour_douglas_peucker(&three, 0.5).vertices,
            three.vertices
        );
        // Collinear ring -> falls back to clone when < 3 survive
        let collinear = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [3.0, 0.0]],
            signed_area_mm2: 0.0,
        };
        assert_eq!(
            decimate_contour_douglas_peucker(&collinear, 0.1).vertices,
            collinear.vertices
        );

        // Timing on a 512-vertex circle
        let mut circle_pts = Vec::with_capacity(512);
        for i in 0..512 {
            let a = core::f64::consts::TAU * (i as f64) / 512.0;
            circle_pts.push([20.0 * a.cos(), 20.0 * a.sin()]);
        }
        let circle = PolygonContour2D {
            signed_area_mm2: PolygonContour2D::compute_signed_area(&circle_pts),
            vertices: circle_pts,
        };
        let t0 = std::time::Instant::now();
        let dec = decimate_contour_douglas_peucker(&circle, 0.05);
        let elapsed_us = t0.elapsed().as_micros();
        assert!(dec.vertices.len() >= 16 && dec.vertices.len() < 512);
        assert!(dec.signed_area_mm2 > 0.0);
        std::println!(
            "[m4-bench] rdp_512verts={}us ({} -> {} verts)",
            elapsed_us,
            circle.vertices.len(),
            dec.vertices.len()
        );
    }
}
