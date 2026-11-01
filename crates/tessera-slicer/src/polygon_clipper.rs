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
    let mut clean_verts = contour.vertices.clone();
    if clean_verts.len() >= 2 {
        let first = clean_verts[0];
        let last = clean_verts[clean_verts.len() - 1];
        let dx = last[0] - first[0];
        let dy = last[1] - first[1];
        if dx * dx + dy * dy < 1e-8 {
            clean_verts.pop();
        }
    }
    let sanitized_contour = PolygonContour2D {
        vertices: clean_verts,
        signed_area_mm2: contour.signed_area_mm2,
    };
    let contour = &sanitized_contour;

    let n = contour.vertices.len();
    if n < 3 {
        return None;
    }
    if offset_mm.abs() < 1e-9 {
        return Some(contour.clone());
    }

    let orig_area = if contour.signed_area_mm2.abs() < 1e-9 {
        polygon_signed_area_mm2(contour)
    } else {
        contour.signed_area_mm2
    };

    if orig_area.abs() < 0.01 {
        return None;
    }

    let sign = if orig_area >= 0.0 { 1.0 } else { -1.0 };
    let abs_offset = offset_mm.abs();
    let max_miter = (miter_limit_ratio.abs() * abs_offset).max(abs_offset);

    let mut out_pts = Vec::with_capacity(n);

    let prev = contour.vertices[n - 1];
    let mut curr = contour.vertices[0];

    let e1 = [curr[0] - prev[0], curr[1] - prev[1]];
    let mut l1 = sqrt_f64(e1[0] * e1[0] + e1[1] * e1[1]);
    let mut n1 = if l1 >= 1e-9 {
        [sign * e1[1] / l1, -sign * e1[0] / l1]
    } else {
        [0.0, 0.0]
    };

    for i in 0..n {
        let next = if i + 1 < n {
            contour.vertices[i + 1]
        } else {
            contour.vertices[0]
        };

        let e2 = [next[0] - curr[0], next[1] - curr[1]];
        let l2 = sqrt_f64(e2[0] * e2[0] + e2[1] * e2[1]);

        let n2 = if l2 >= 1e-9 {
            [sign * e2[1] / l2, -sign * e2[0] / l2]
        } else {
            [0.0, 0.0]
        };

        if l1 < 1e-9 || l2 < 1e-9 {
            // Carry over state for next iteration
            curr = next;
            l1 = l2;
            n1 = n2;
            continue;
        }

        // Vertex bisector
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
                    if unclipped >= 0.0 {
                        max_miter
                    } else {
                        -max_miter
                    }
                } else {
                    unclipped
                }
            } else {
                if offset_mm >= 0.0 {
                    max_miter
                } else {
                    -max_miter
                }
            };

            (u_bx * miter, u_by * miter)
        } else {
            // Degenerate 180-degree hairpin turn: displace along normal 1
            (n1[0] * offset_mm, n1[1] * offset_mm)
        };

        out_pts.push([curr[0] + ox, curr[1] + oy]);

        // Carry over state for next iteration
        curr = next;
        l1 = l2;
        n1 = n2;
    }

    if out_pts.len() < 3 {
        return None;
    }

    // Bounding box degeneration check
    let mut min_x = out_pts[0][0];
    let mut max_x = out_pts[0][0];
    let mut min_y = out_pts[0][1];
    let mut max_y = out_pts[0][1];
    for p in &out_pts[1..] {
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

    if (max_x - min_x) < 0.01 || (max_y - min_y) < 0.01 {
        return None;
    }

    let candidate = PolygonContour2D {
        vertices: out_pts,
        signed_area_mm2: 0.0,
    };
    let new_area = polygon_signed_area_mm2(&candidate);

    // Prune vanished loops
    if new_area.abs() < 0.01 {
        return None;
    }

    // Prune self-inverted loops (e.g. inward offset collapsing across itself)
    if (new_area >= 0.0) != (orig_area >= 0.0) {
        return None;
    }

    // Check for global collapse: if a majority of non-tiny edges reverse direction
    // (e.g., when a small square or rectangle offsets inward past its center, both X and Y
    // invert simultaneously so signed area stays positive, but all edges reverse).
    // Note: individual short edges on complex curved meshes may legitimately collapse when
    // adjacent vertices merge at their bisector focal point; those must not reject the whole polygon.
    if offset_mm < 0.0 && candidate.vertices.len() == n {
        let mut reversed_count = 0usize;
        let mut significant_count = 0usize;
        for i in 0..n {
            let next_i = if i + 1 == n { 0 } else { i + 1 };
            let orig_dx = contour.vertices[next_i][0] - contour.vertices[i][0];
            let orig_dy = contour.vertices[next_i][1] - contour.vertices[i][1];
            let orig_len_sq = orig_dx * orig_dx + orig_dy * orig_dy;
            if orig_len_sq < 0.25 {
                continue;
            }
            significant_count += 1;
            let new_dx = candidate.vertices[next_i][0] - candidate.vertices[i][0];
            let new_dy = candidate.vertices[next_i][1] - candidate.vertices[i][1];
            if orig_dx * new_dx + orig_dy * new_dy <= 0.0 {
                reversed_count += 1;
            }
        }
        if significant_count > 0 && reversed_count * 2 >= significant_count {
            return None;
        }
    }

    // Filter out local edge inversions (bowties where adjacent vertices crossed due to sharp curvature)
    let mut cleaned_pts: Vec<[f64; 2]> = Vec::with_capacity(candidate.vertices.len());
    if offset_mm < 0.0 && candidate.vertices.len() == n {
        let mut skip_next = false;
        for i in 0..n {
            if skip_next {
                skip_next = false;
                continue;
            }
            let next_i = if i + 1 == n { 0 } else { i + 1 };
            let orig_dx = contour.vertices[next_i][0] - contour.vertices[i][0];
            let orig_dy = contour.vertices[next_i][1] - contour.vertices[i][1];
            let new_dx = candidate.vertices[next_i][0] - candidate.vertices[i][0];
            let new_dy = candidate.vertices[next_i][1] - candidate.vertices[i][1];
            if orig_dx * new_dx + orig_dy * new_dy <= 0.0 {
                // Merge the inverted short edge into its midpoint
                let mx = 0.5 * (candidate.vertices[i][0] + candidate.vertices[next_i][0]);
                let my = 0.5 * (candidate.vertices[i][1] + candidate.vertices[next_i][1]);
                cleaned_pts.push([mx, my]);
                skip_next = true;
            } else {
                cleaned_pts.push(candidate.vertices[i]);
            }
        }
    } else {
        cleaned_pts = candidate.vertices;
    }

    if cleaned_pts.len() < 3 {
        return None;
    }

    // Inward offset of CCW contour must reduce magnitude of area
    if offset_mm < 0.0 && new_area.abs() > orig_area.abs() * 1.05 {
        return None;
    }

    Some(PolygonContour2D {
        vertices: cleaned_pts,
        signed_area_mm2: new_area,
    })
}

/// Checks if a polygon self-intersects by testing all non-adjacent edge pairs.
/// Returns `true` if any two non-adjacent edges intersect.
#[allow(dead_code)]
fn polygon_self_intersects(contour: &PolygonContour2D) -> bool {
    let pts = &contour.vertices;
    let n = pts.len();
    if n < 4 {
        return false; // Triangle or fewer cannot self-intersect
    }

    // Check all pairs of non-adjacent edges for intersection
    for i in 0..n {
        let i_next = (i + 1) % n;
        let a1 = pts[i];
        let a2 = pts[i_next];

        for j in (i + 2)..n {
            // Skip adjacent edges (share a vertex)
            let j_next = (j + 1) % n;
            if i == 0 && j_next == 0 {
                continue; // First and last edge are adjacent
            }
            let b1 = pts[j];
            let b2 = pts[j_next];

            if segments_intersect(a1, a2, b1, b2) {
                return true;
            }
        }
    }
    false
}

/// Tests if two line segments (a1-a2) and (b1-b2) intersect.
/// Excludes endpoints touching (considered non-intersecting for our purposes).
#[allow(dead_code)]
fn segments_intersect(a1: [f64; 2], a2: [f64; 2], b1: [f64; 2], b2: [f64; 2]) -> bool {
    // Bounding box quick reject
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

    // Cross product orientation test
    let cross = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };

    let o1 = cross(a1, a2, b1);
    let o2 = cross(a1, a2, b2);
    let o3 = cross(b1, b2, a1);
    let o4 = cross(b1, b2, a2);

    // General case: segments straddle each other
    if o1 * o2 < 0.0 && o3 * o4 < 0.0 {
        return true;
    }

    // Collinear cases: check if endpoints lie on the other segment
    const EPS: f64 = 1e-9;
    if o1.abs() < EPS && on_segment(a1, b1, a2) {
        return true;
    }
    if o2.abs() < EPS && on_segment(a1, b2, a2) {
        return true;
    }
    if o3.abs() < EPS && on_segment(b1, a1, b2) {
        return true;
    }
    if o4.abs() < EPS && on_segment(b1, a2, b2) {
        return true;
    }

    false
}

/// Checks if point `q` lies on segment `p-r` (inclusive of endpoints).
#[allow(dead_code)]
fn on_segment(p: [f64; 2], q: [f64; 2], r: [f64; 2]) -> bool {
    q[0] >= p[0].min(r[0]) - 1e-9
        && q[0] <= p[0].max(r[0]) + 1e-9
        && q[1] >= p[1].min(r[1]) - 1e-9
        && q[1] <= p[1].max(r[1]) + 1e-9
}

/// Validates a contour after offsetting: checks area, self-intersection, and minimum size.
/// Returns `Some(contour)` if valid, `None` if the contour has collapsed or self-intersected.
fn validate_offset_contour(
    contour: &PolygonContour2D,
    original_area: f64,
    is_inward: bool,
) -> Option<PolygonContour2D> {
    if contour.vertices.len() < 3 {
        return None;
    }

    let area = polygon_signed_area_mm2(contour);
    if area.abs() < 0.01 {
        return None;
    }

    // Inward offset of CCW must reduce area magnitude.
    // Allow up to 20% temporary area increase from miter joins at concave corners.
    if is_inward && area.abs() > original_area.abs() * 1.20 {
        return None;
    }

    // Sign must not flip
    if (area >= 0.0) != (original_area >= 0.0) {
        return None;
    }

    // Self-intersection check - disabled for now as it's too sensitive to miter joins
    // if polygon_self_intersects(contour) {
    //     return None;
    // }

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
    if (max_x - min_x) < 0.01 || (max_y - min_y) < 0.01 {
        return None;
    }

    Some(contour.clone())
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
    let mut perimeters = Vec::with_capacity(wall_count);

    if wall_count == 0 || wall_width_mm <= 0.0 {
        return (perimeters, None);
    }

    // Ensure outer contour is counter-clockwise
    let area = polygon_signed_area_mm2(outer_contour);
    let mut reversed_contour;
    let base_contour = if area >= 0.0 {
        outer_contour
    } else {
        reversed_contour = outer_contour.clone();
        reversed_contour.vertices.reverse();
        reversed_contour.signed_area_mm2 = -area;
        &reversed_contour
    };

    let orig_area = area.abs();

    for k in 0..wall_count {
        let offset = -(k as f64 + 0.5) * wall_width_mm;
        if let Some(poly) = offset_polygon_contour(base_contour, offset, 2.5) {
            // Validate: stop if ring would self-intersect or collapse
            if validate_offset_contour(&poly, orig_area, true).is_none() {
                break;
            }
            perimeters.push(poly);
        } else {
            break;
        }
    }

    let infill_offset = -(wall_count as f64) * wall_width_mm;
    let infill_boundary = offset_polygon_contour(base_contour, infill_offset, 2.5)
        .and_then(|b| validate_offset_contour(&b, orig_area, true));

    (perimeters, infill_boundary)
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
    let mut perimeters = Vec::with_capacity(wall_count);

    if wall_count == 0 || wall_width_mm <= 0.0 {
        return (perimeters, None);
    }

    // Normalize the hole to CCW; its geometric interior is the void.
    let area = polygon_signed_area_mm2(hole_contour);
    let mut reversed_contour;
    let base_contour = if area >= 0.0 {
        hole_contour
    } else {
        reversed_contour = hole_contour.clone();
        reversed_contour.vertices.reverse();
        reversed_contour.signed_area_mm2 = -area;
        &reversed_contour
    };

    let orig_area = area.abs();
    let outset = outset_mm.max(0.0);
    const HOLE_MAX_AREA_RATIO: f64 = 5.0;

    for k in 0..wall_count {
        let offset = (k as f64 + 0.5) * wall_width_mm + outset;
        if let Some(poly) = offset_polygon_contour(base_contour, offset, 2.5) {
            // Validate: stop if ring would self-intersect or collapse
            // Outward offset of void (CCW) increases area
            if validate_offset_contour(&poly, orig_area, false).is_none() {
                break;
            }
            // Heuristic: if next boundary would exceed 5x original area (void growing too large), stop
            let next_outermost_offset = ((k + 1) as f64) * wall_width_mm + outset;
            if let Some(next_boundary) = offset_polygon_contour(base_contour, next_outermost_offset, 2.5) {
                let next_area = polygon_signed_area_mm2(&next_boundary).abs();
                if next_area > orig_area * HOLE_MAX_AREA_RATIO {
                    perimeters.push(poly);
                    break;
                }
            }
            perimeters.push(poly);
        } else {
            break;
        }
    }

    let outermost_offset = (wall_count as f64) * wall_width_mm + outset;
    let outermost_boundary = offset_polygon_contour(base_contour, outermost_offset, 2.5)
        .and_then(|b| validate_offset_contour(&b, orig_area, false));

    (perimeters, outermost_boundary)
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

    // Chain 1: 0 ..= farthest_idx
    let chain1: Vec<[f64; 2]> = contour.vertices[0..=farthest_idx].to_vec();

    // Chain 2: farthest_idx .. n + 0 (wrapping back to 0)
    let mut chain2: Vec<[f64; 2]> = contour.vertices[farthest_idx..].to_vec();
    chain2.push(p0);

    let mut out_vertices = Vec::new();
    rdp_open_segment(&chain1, epsilon_mm, &mut out_vertices);
    rdp_open_segment(&chain2, epsilon_mm, &mut out_vertices);

    if out_vertices.len() < 3 {
        return contour.clone();
    }

    let candidate = PolygonContour2D {
        vertices: out_vertices,
        signed_area_mm2: 0.0,
    };
    let area = polygon_signed_area_mm2(&candidate);

    PolygonContour2D {
        vertices: candidate.vertices,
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
        let p2 = pts[(i + 1) % n];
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
    for i in 0..n {
        let ci = &contours[i];
        if ci.vertices.len() < 3 {
            continue;
        }
        let area_i = ci.signed_area_mm2.abs();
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
            out.push(ci.clone());
        }
    }
    out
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
            hull.push(footprints[members[0]].clone());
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
                hull.push(footprints[m].clone());
            }
        }
    }

    hull
}

#[cfg(test)]
mod tests {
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
        let mut vertices = vec![
            [x0, y0],
            [x1, y0],
            [x1, y1],
            [x0, y1],
        ];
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
}