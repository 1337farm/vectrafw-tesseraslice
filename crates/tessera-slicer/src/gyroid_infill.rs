//! Triply Periodic Minimal Surface (TPMS) Gyroid Lattice Infill Engine (`gyroid_infill.rs`).
//!
//! Generates continuous, self-supporting isotropic Gyroid infill toolpaths:
//! $$f(x, y, z) = \sin(k x)\cos(k y) + \sin(k y)\cos(k z) + \sin(k z)\cos(k x) - t$$
//! using deterministic `no_std` trigonometric approximations (`sin_f32`, `cos_f32`).
//! Extracts zero-crossing isocontours via 2D Marching Squares and chains them into
//! continuous extrusion beads tagged `"Infill::Gyroid"` with `is_closed_loop: false`.

extern crate alloc;
use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld};
use crate::mesh_slicer::{PolygonContour2D, SliceSegment2D};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use vectra_core::math::{ceil_f64, cos_f32, sin_f32};

/// Ray-casting point-in-polygon containment test for closed planar contours.
#[inline]
pub fn point_in_polygon(pt: [f64; 2], poly: &PolygonContour2D) -> bool {
    crate::polygon_clipper::point_in_polygon_vertices(pt[0], pt[1], &poly.vertices)
}

/// 3D Isotropic Triply Periodic Minimal Surface (TPMS) Gyroid Lattice Infill Pass.
#[derive(Clone, Copy, Debug)]
pub struct GyroidLatticeInfillPass {
    /// Spatial unit cell wavelength $\lambda$ in millimeters (default: $10.0\text{ mm}$).
    pub cell_size_mm: f64,
    /// Isosurface level offset $t$ (controls volume density / wall thickness).
    pub target_thickness_t: f64,
    /// Spatial discretization step size in millimeters for 2D Marching Squares sampling.
    pub sample_step_mm: f64,
}

impl GyroidLatticeInfillPass {
    /// Constructs a new Gyroid infill pass with cell wavelength `cell_size_mm` and offset `target_thickness_t`.
    pub const fn new(cell_size_mm: f64, target_thickness_t: f64) -> Self {
        Self {
            cell_size_mm,
            target_thickness_t,
            sample_step_mm: 1.0,
        }
    }

    /// Default 15% density Gyroid infill configuration.
    pub const fn new_default() -> Self {
        Self::new(10.0, 0.0)
    }

    /// Evaluates the 3D TPMS scalar Gyroid potential field:
    /// $$f(x, y, z) = \sin(k x)\cos(k y) + \sin(k y)\cos(k z) + \sin(k z)\cos(k x) - t$$
    pub fn evaluate_field(&self, x_mm: f64, y_mm: f64, z_mm: f64) -> f64 {
        let k = core::f64::consts::TAU / self.cell_size_mm;
        let kx = (k * x_mm) as f32;
        let ky = (k * y_mm) as f32;
        let kz = (k * z_mm) as f32;

        let term1 = sin_f32(kx) * cos_f32(ky);
        let term2 = sin_f32(ky) * cos_f32(kz);
        let term3 = sin_f32(kz) * cos_f32(kx);

        (term1 + term2 + term3) as f64 - self.target_thickness_t
    }

    /// Samples the interior of `contour` at elevation $Z = z_{\text{mm}}$ and extracts
    /// continuous Gyroid zero-crossing toolpath beads (`"Infill::Gyroid"`).
    pub fn generate_infill_beads_for_contour(
        &self,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        if contour.vertices.len() < 3 {
            return Vec::new();
        }

        let mut min_x = f64::MAX;
        let mut max_x = f64::MIN;
        let mut min_y = f64::MAX;
        let mut max_y = f64::MIN;
        for p in &contour.vertices {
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

        if max_x <= min_x || max_y <= min_y {
            return Vec::new();
        }

        // Apply grid discretization
        let step = if self.sample_step_mm > 0.1 {
            self.sample_step_mm
        } else {
            1.0
        };
        let nx = (ceil_f64((max_x - min_x) / step) as usize + 1).clamp(2, 500);
        let ny = (ceil_f64((max_y - min_y) / step) as usize + 1).clamp(2, 500);

        // Precompute field values on the 2D grid.
        // LEAN: the gyroid field f = sin(kx)cos(ky) + sin(ky)cos(kz) + sin(kz)cos(kx) - t
        // is separable in x/y for fixed z, so per-column/per-row trig is precomputed
        // once (2 trig per row+col instead of 6 per cell — up to 500x500 cells).
        // Addition association ((t1+t2)+t3) is unchanged, so every grid value is
        // bit-identical to `evaluate_field`.
        let k = core::f64::consts::TAU / self.cell_size_mm;
        let cz = cos_f32((k * z_mm) as f32);
        let sz = sin_f32((k * z_mm) as f32);
        let col_s: Vec<f32> = (0..nx)
            .map(|i| sin_f32((k * (min_x + (i as f64) * step)) as f32))
            .collect();
        let col_c: Vec<f32> = (0..nx)
            .map(|i| cos_f32((k * (min_x + (i as f64) * step)) as f32))
            .collect();
        let row_s: Vec<f32> = (0..ny)
            .map(|j| sin_f32((k * (min_y + (j as f64) * step)) as f32))
            .collect();
        let row_c: Vec<f32> = (0..ny)
            .map(|j| cos_f32((k * (min_y + (j as f64) * step)) as f32))
            .collect();

        let mut grid = Vec::with_capacity(nx * ny);
        for j in 0..ny {
            for i in 0..nx {
                let term1 = col_s[i] * row_c[j];
                let term2 = row_s[j] * cz;
                let term3 = sz * col_c[i];
                grid.push((term1 + term2 + term3) as f64 - self.target_thickness_t);
            }
        }

        let get_val = |gr: &[f64], i: usize, j: usize| gr[j * nx + i];

        let interp = |pa: [f64; 2], pb: [f64; 2], va: f64, vb: f64| -> [f64; 2] {
            let diff = vb - va;
            let t = if diff.abs() < 1e-12 {
                0.5
            } else {
                (-va / diff).clamp(0.0, 1.0)
            };
            [pa[0] + t * (pb[0] - pa[0]), pa[1] + t * (pb[1] - pa[1])]
        };

        let mut segments: Vec<SliceSegment2D> = Vec::new();

        for j in 0..(ny - 1) {
            let y0 = min_y + (j as f64) * step;
            let y1 = y0 + step;
            for i in 0..(nx - 1) {
                let x0 = min_x + (i as f64) * step;
                let x1 = x0 + step;

                let c0 = [x0, y0];
                let c1 = [x1, y0];
                let c2 = [x1, y1];
                let c3 = [x0, y1];

                let v0 = get_val(&grid, i, j);
                let v1 = get_val(&grid, i + 1, j);
                let v2 = get_val(&grid, i + 1, j + 1);
                let v3 = get_val(&grid, i, j + 1);

                let mut case_idx = 0;
                if v0 >= 0.0 {
                    case_idx |= 1;
                }
                if v1 >= 0.0 {
                    case_idx |= 2;
                }
                if v2 >= 0.0 {
                    case_idx |= 4;
                }
                if v3 >= 0.0 {
                    case_idx |= 8;
                }

                if case_idx == 0 || case_idx == 15 {
                    continue;
                }

                let e0 = interp(c0, c1, v0, v1); // bottom
                let e1 = interp(c1, c2, v1, v2); // right
                let e2 = interp(c3, c2, v3, v2); // top
                let e3 = interp(c0, c3, v0, v3); // left

                match case_idx {
                    1 | 14 => {
                        segments.push(SliceSegment2D { p0: e3, p1: e0 });
                    }
                    2 | 13 => {
                        segments.push(SliceSegment2D { p0: e0, p1: e1 });
                    }
                    3 | 12 => {
                        segments.push(SliceSegment2D { p0: e3, p1: e1 });
                    }
                    4 | 11 => {
                        segments.push(SliceSegment2D { p0: e1, p1: e2 });
                    }
                    5 => {
                        let center_val = 0.25 * (v0 + v1 + v2 + v3);
                        if center_val >= 0.0 {
                            segments.push(SliceSegment2D { p0: e3, p1: e2 });
                            segments.push(SliceSegment2D { p0: e0, p1: e1 });
                        } else {
                            segments.push(SliceSegment2D { p0: e3, p1: e0 });
                            segments.push(SliceSegment2D { p0: e1, p1: e2 });
                        }
                    }
                    6 | 9 => {
                        segments.push(SliceSegment2D { p0: e0, p1: e2 });
                    }
                    7 | 8 => {
                        segments.push(SliceSegment2D { p0: e3, p1: e2 });
                    }
                    10 => {
                        let center_val = 0.25 * (v0 + v1 + v2 + v3);
                        if center_val >= 0.0 {
                            segments.push(SliceSegment2D { p0: e3, p1: e0 });
                            segments.push(SliceSegment2D { p0: e1, p1: e2 });
                        } else {
                            segments.push(SliceSegment2D { p0: e0, p1: e1 });
                            segments.push(SliceSegment2D { p0: e2, p1: e3 });
                        }
                    }
                    _ => {}
                }
            }
        }

        // Precompute row-wise scanline X-intervals for rapid O(1) containment queries
        let mut row_intervals: Vec<Vec<(f64, f64)>> = Vec::with_capacity(ny);
        let num_v = contour.vertices.len();
        for j in 0..ny {
            let scan_y = min_y + (j as f64 + 0.5) * step;
            let mut x_inters = Vec::new();
            for vi in 0..num_v {
                let p0 = contour.vertices[vi];
                let p1 = contour.vertices[if vi + 1 == num_v { 0 } else { vi + 1 }];
                if (p0[1] <= scan_y && p1[1] > scan_y) || (p1[1] <= scan_y && p0[1] > scan_y) {
                    let dy = p1[1] - p0[1];
                    if dy.abs() > 1e-12 {
                        let t = (scan_y - p0[1]) / dy;
                        let x = p0[0] + t * (p1[0] - p0[0]);
                        x_inters.push(x);
                    }
                }
            }
            x_inters.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
            let mut intervals = Vec::new();
            let mut idx = 0;
            while idx + 1 < x_inters.len() {
                intervals.push((x_inters[idx], x_inters[idx + 1]));
                idx += 2;
            }
            row_intervals.push(intervals);
        }

        // Fast scanline clipping: test midpoint against row X-intervals
        let is_inside_scanline = |mid: [f64; 2]| -> bool {
            let dy = mid[1] - min_y;
            let row = if dy >= 0.0 { (dy / step) as isize } else { -1 };
            if row >= 0 && (row as usize) < row_intervals.len() {
                let intervals = &row_intervals[row as usize];
                for &(x0, x1) in intervals {
                    if mid[0] >= x0 && mid[0] <= x1 {
                        return true;
                    }
                }
                // Fallback for points close to polygon boundaries
                point_in_polygon(mid, contour)
            } else {
                point_in_polygon(mid, contour)
            }
        };

        segments.retain(|seg| {
            let mid = [0.5 * (seg.p0[0] + seg.p1[0]), 0.5 * (seg.p0[1] + seg.p1[1])];
            is_inside_scanline(mid)
        });

        if segments.is_empty() {
            return Vec::new();
        }

        // Chain segments into open polylines using O(S) quantized endpoint spatial hash
        let tol_sq = (step * 0.35) * (step * 0.35);
        let dist_sq = |a: [f64; 2], b: [f64; 2]| -> f64 {
            let dx = a[0] - b[0];
            let dy = a[1] - b[1];
            dx * dx + dy * dy
        };

        let quantize =
            |p: [f64; 2]| -> (i64, i64) { ((p[0] * 100.0) as i64, (p[1] * 100.0) as i64) };

        let mut spatial_map: BTreeMap<(i64, i64), Vec<(usize, u8)>> = BTreeMap::new();
        for (idx, seg) in segments.iter().enumerate() {
            spatial_map
                .entry(quantize(seg.p0))
                .or_default()
                .push((idx, 0));
            spatial_map
                .entry(quantize(seg.p1))
                .or_default()
                .push((idx, 1));
        }

        let mut used = alloc::vec![false; segments.len()];
        let mut polylines: Vec<Vec<[f64; 2]>> = Vec::new();

        let find_neighbor = |pt: [f64; 2],
                             used: &[bool],
                             segments: &[SliceSegment2D],
                             map: &BTreeMap<(i64, i64), Vec<(usize, u8)>>,
                             tol_sq: f64|
         -> Option<(usize, u8)> {
            let q = quantize(pt);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    if let Some(candidates) = map.get(&(q.0 + dx, q.1 + dy)) {
                        for &(cand_idx, which_end) in candidates {
                            if !used[cand_idx] {
                                let cand_pt = if which_end == 0 {
                                    segments[cand_idx].p0
                                } else {
                                    segments[cand_idx].p1
                                };
                                if dist_sq(cand_pt, pt) <= tol_sq {
                                    return Some((cand_idx, which_end));
                                }
                            }
                        }
                    }
                }
            }
            None
        };

        for i in 0..segments.len() {
            if used[i] {
                continue;
            }
            used[i] = true;
            let mut forward = Vec::new();
            forward.push(segments[i].p0);
            forward.push(segments[i].p1);

            // Grow forward
            while let Some((next_idx, which_end)) = find_neighbor(
                *forward.last().unwrap(),
                &used,
                &segments,
                &spatial_map,
                tol_sq,
            ) {
                used[next_idx] = true;
                let next_pt = if which_end == 0 {
                    segments[next_idx].p1
                } else {
                    segments[next_idx].p0
                };
                forward.push(next_pt);
            }

            // Grow backward
            let mut backward = Vec::new();
            let mut head = forward[0];
            while let Some((next_idx, which_end)) =
                find_neighbor(head, &used, &segments, &spatial_map, tol_sq)
            {
                used[next_idx] = true;
                let prev_pt = if which_end == 0 {
                    segments[next_idx].p1
                } else {
                    segments[next_idx].p0
                };
                backward.push(prev_pt);
                head = prev_pt;
            }

            backward.reverse();
            backward.extend(forward);

            if backward.len() >= 2 {
                polylines.push(backward);
            }
        }

        // Convert polylines into ExtrusionBeadComponent
        polylines
            .into_iter()
            .map(|pts| {
                let vertices = pts
                    .into_iter()
                    .map(|p| BeadVertex {
                        x: p[0],
                        y: p[1],
                        z: z_mm,
                        width_mm,
                        height_mm: layer_height_mm,
                    })
                    .collect();
                ExtrusionBeadComponent {
                    vertices,
                    is_closed_loop: false,
                    role_tag: "Infill::Gyroid",
                }
            })
            .collect()
    }

    /// Alias for `generate_infill_beads_for_contour` implementing fast scanline and spatial hash infill generation.
    pub fn generate_gyroid_infill_for_contour(
        &self,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        self.generate_infill_beads_for_contour(contour, z_mm, layer_height_mm, width_mm)
    }

    /// Executes the Gyroid lattice infill pass over `contours`, spawning infill beads
    /// into `world` and returning the count of beads spawned.
    pub fn run_pass(
        &self,
        world: &mut SliceWorld,
        contours: &[PolygonContour2D],
        layer_index: u32,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> usize {
        let mut spawned = 0usize;
        for (contour_idx, contour) in contours.iter().enumerate() {
            let beads =
                self.generate_infill_beads_for_contour(contour, z_mm, layer_height_mm, width_mm);
            for bead in beads {
                let meta = PerimeterLoopComponent {
                    island_id: 30_000 + (contour_idx as u32 * 1_000) + (spawned as u32),
                    layer_index,
                    concentric_ring_index: 254,
                    has_upper_neighbor: false,
                    has_lower_neighbor: false,
                };
                world.spawn_perimeter(meta, bead);
                spawned += 1;
            }
        }
        spawned
    }
}

#[cfg(test)]
mod tests {
    /// The separable grid evaluation must be bit-identical to evaluate_field.
    #[test]
    fn separable_grid_matches_evaluate_field() {
        let g = GyroidLatticeInfillPass::new_default();
        let z = 3.7f64;
        let min_x = 12.3f64;
        let min_y = -4.1f64;
        let step = 1.7f64;
        let k = core::f64::consts::TAU / g.cell_size_mm;
        let cz = cos_f32((k * z) as f32);
        let sz = sin_f32((k * z) as f32);
        for j in 0..5usize {
            for i in 0..5usize {
                let x = min_x + (i as f64) * step;
                let y = min_y + (j as f64) * step;
                let direct = g.evaluate_field(x, y, z);
                let sx = sin_f32((k * x) as f32);
                let cx = cos_f32((k * x) as f32);
                let sy = sin_f32((k * y) as f32);
                let cy = cos_f32((k * y) as f32);
                let sep = ((sx * cy + sy * cz + sz * cx) as f64) - g.target_thickness_t;
                assert_eq!(
                    direct.to_bits(),
                    sep.to_bits(),
                    "field mismatch at ({x},{y})"
                );
            }
        }
    }

    use super::*;
    use alloc::vec;

    use crate::mesh_slicer::PolygonContour2D;

    #[test]
    fn test_default() {
        let g = GyroidLatticeInfillPass::new_default();
        assert_eq!(g.cell_size_mm, 10.0);
        assert_eq!(g.target_thickness_t, 0.0);
    }

    #[test]
    fn test_evaluate_field() {
        let g = GyroidLatticeInfillPass::new(10.0, 0.0);
        let v = g.evaluate_field(0.0, 0.0, 0.0);
        assert!(v.is_finite());
    }

    #[test]
    fn test_generate_infill_too_few_vertices() {
        let g = GyroidLatticeInfillPass::new_default();
        let contour = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [1.0, 0.0]],
            signed_area_mm2: 0.0,
        };
        let beads = g.generate_infill_beads_for_contour(&contour, 0.0, 0.2, 0.4);
        assert!(beads.is_empty());
    }

    #[test]
    fn test_generate_infill_degenerate_contour() {
        let g = GyroidLatticeInfillPass::new_default();
        let contour = PolygonContour2D {
            vertices: vec![[5.0, 5.0], [5.0, 5.0], [5.0, 5.0]],
            signed_area_mm2: 0.0,
        };
        let beads = g.generate_infill_beads_for_contour(&contour, 0.0, 0.2, 0.4);
        assert!(beads.is_empty());
    }

    #[test]
    fn test_generate_infill_normal() {
        let g = GyroidLatticeInfillPass::new(10.0, 0.0);
        let contour = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            signed_area_mm2: 400.0,
        };
        let beads = g.generate_infill_beads_for_contour(&contour, 0.0, 0.2, 0.4);
        // May or may not produce beads; just no panic
        let _ = beads;
    }

    #[test]
    fn test_run_pass() {
        let g = GyroidLatticeInfillPass::new_default();
        let mut world = SliceWorld::new();
        let contour = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            signed_area_mm2: 400.0,
        };
        let count = g.run_pass(&mut world, &[contour], 0, 0.0, 0.2, 0.4);
        // count may be 0 or more
        let _ = count;
    }
}
