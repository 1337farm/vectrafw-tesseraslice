//! ray_probe: mesh-level ray-casting ground truth for solid/void questions.
//!
//! Slices (`audit_layer`) work in 2D per plane; this tool answers the 3D question
//! directly against the actual mesh triangles: is point P inside the solid,
//! and what does a vertical column through (x, y) hit on the way down?
//! Used to settle solid-vs-void disputes the 2D audits cannot (e.g. whether a
//! wall-adjacent bead sits in hull material or a void pocket).
//!
//! Usage:
//!   ray_probe <stl> [--dir +x|-x|+y|-y|+z|-z] [--column] [queries...]
//!   queries: `x,y,z` triplets (parity mode), or `x,y` pairs with --column
//!            (list every -Z surface crossing from above the part).
//!   no queries on the command line: read `x,y,z` (or `x,y` with --column)
//!   lines from stdin.
//!
//! Output (stdout, TSV): parity mode prints `x y z dir hits inside`;
//! column mode prints `x y n_hit z_top ...` (crossings top-down).
//! Diagnostics go to stderr. Exit 0 on success (this is measurement, not a
//! gate); exit 2 on usage/IO errors.
//!
//! Method: uniform 2 mm grid over the mesh bbox projected onto the plane
//! perpendicular to the ray; Möller–Trumbore intersection per candidate
//! triangle; origin nudged ~1 nm off-axis so rays through shared vertices
//! count once (same rationale as `audit_segments_vs_mesh.rs`). Inside =
//! odd crossing count (closed-mesh parity).

use std::io::BufRead;
use tessera_slicer::ingest_vault::QuantizedTriangleMicron;

/// `QuantizedTriangleMicron` stores coordinates in 4-micron fixed-point units.
const MM_PER_UNIT: f64 = 0.004;
/// Uniform grid cell size (mm), matching `audit_segments_vs_mesh.rs`.
const CELL_MM: f64 = 2.0;
/// Grid margin (mm) so near-boundary queries still find their triangles.
const GRID_MARGIN_MM: f64 = 2.0 * CELL_MM;
/// Ray origin nudge (mm) applied on the two non-ray axes; asymmetric so the
/// nudge is parallel to no axis-aligned or 45-degree mesh edge. ~1 nm, far
/// below the 4 um quantization step.
const RAY_EPS_A: f64 = 1.0e-6;
const RAY_EPS_B: f64 = 7.31e-7;
/// Minimum hit distance (mm): hits at/below this are the origin sitting on
/// the surface, not crossings.
const T_EPS: f64 = 1.0e-9;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Axis {
    X,
    Y,
    Z,
}

#[derive(Clone, Copy, Debug)]
struct RayDir {
    axis: Axis,
    sign: f64, // +1.0 or -1.0 along the axis
}

impl RayDir {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "+x" => Some(RayDir {
                axis: Axis::X,
                sign: 1.0,
            }),
            "-x" => Some(RayDir {
                axis: Axis::X,
                sign: -1.0,
            }),
            "+y" => Some(RayDir {
                axis: Axis::Y,
                sign: 1.0,
            }),
            "-y" => Some(RayDir {
                axis: Axis::Y,
                sign: -1.0,
            }),
            "+z" => Some(RayDir {
                axis: Axis::Z,
                sign: 1.0,
            }),
            "-z" => Some(RayDir {
                axis: Axis::Z,
                sign: -1.0,
            }),
            _ => None,
        }
    }

    fn name(&self) -> &'static str {
        match (self.axis, self.sign > 0.0) {
            (Axis::X, true) => "+x",
            (Axis::X, false) => "-x",
            (Axis::Y, true) => "+y",
            (Axis::Y, false) => "-y",
            (Axis::Z, true) => "+z",
            (Axis::Z, false) => "-z",
        }
    }

    /// Split a point into (ray-axis coordinate, projected 2D coords).
    fn split(&self, p: [f64; 3]) -> (f64, [f64; 2]) {
        match self.axis {
            Axis::X => (p[0], [p[1], p[2]]),
            Axis::Y => (p[1], [p[0], p[2]]),
            Axis::Z => (p[2], [p[0], p[1]]),
        }
    }
}

/// Triangle in mm with precomputed projection data for one ray axis.
struct TriProj {
    v: [[f64; 3]; 3],
    /// 2x signed area of the projection (> 0 after orientation fix; ~0 for
    /// edge-on triangles, which can never be crossed by this ray direction).
    area2: f64,
    pmin: [f64; 2],
    pmax: [f64; 2],
}

impl TriProj {
    fn from_quantized(t: &QuantizedTriangleMicron, axis: Axis) -> Self {
        let v = [
            [
                t.v0[0] as f64 * MM_PER_UNIT,
                t.v0[1] as f64 * MM_PER_UNIT,
                t.v0[2] as f64 * MM_PER_UNIT,
            ],
            [
                t.v1[0] as f64 * MM_PER_UNIT,
                t.v1[1] as f64 * MM_PER_UNIT,
                t.v1[2] as f64 * MM_PER_UNIT,
            ],
            [
                t.v2[0] as f64 * MM_PER_UNIT,
                t.v2[1] as f64 * MM_PER_UNIT,
                t.v2[2] as f64 * MM_PER_UNIT,
            ],
        ];
        // Project onto the plane perpendicular to the ray axis.
        let p = |q: &[f64; 3]| match axis {
            Axis::X => [q[1], q[2]],
            Axis::Y => [q[0], q[2]],
            Axis::Z => [q[0], q[1]],
        };
        let (p0, p1, p2) = (p(&v[0]), p(&v[1]), p(&v[2]));
        let mut area2 = (p1[0] - p0[0]) * (p2[1] - p0[1]) - (p2[0] - p0[0]) * (p1[1] - p0[1]);
        let mut v = v;
        if area2 < 0.0 {
            v.swap(1, 2);
            area2 = -area2;
        }
        let mut pmin = [f64::INFINITY; 2];
        let mut pmax = [f64::NEG_INFINITY; 2];
        for q in [p(&v[0]), p(&v[1]), p(&v[2])] {
            pmin[0] = pmin[0].min(q[0]);
            pmin[1] = pmin[1].min(q[1]);
            pmax[0] = pmax[0].max(q[0]);
            pmax[1] = pmax[1].max(q[1]);
        }
        Self {
            v,
            area2,
            pmin,
            pmax,
        }
    }
}

/// Uniform grid over the projected mesh bbox; each cell holds the triangles
/// whose projected bbox overlaps it.
struct ProjGrid {
    min: [f64; 2],
    nx: usize,
    ny: usize,
    cells: Vec<Vec<u32>>,
}

impl ProjGrid {
    fn build(tris: &[TriProj], bbox_min: [f64; 2], bbox_max: [f64; 2]) -> Self {
        let min = [bbox_min[0] - GRID_MARGIN_MM, bbox_min[1] - GRID_MARGIN_MM];
        let max = [bbox_max[0] + GRID_MARGIN_MM, bbox_max[1] + GRID_MARGIN_MM];
        let nx = (((max[0] - min[0]) / CELL_MM).ceil() as usize).max(1);
        let ny = (((max[1] - min[1]) / CELL_MM).ceil() as usize).max(1);
        let mut cells: Vec<Vec<u32>> = (0..nx * ny).map(|_| Vec::new()).collect();
        for (i, t) in tris.iter().enumerate() {
            let cx0 = (((t.pmin[0] - min[0]) / CELL_MM).floor() as isize).clamp(0, nx as isize - 1);
            let cx1 = (((t.pmax[0] - min[0]) / CELL_MM).floor() as isize).clamp(0, nx as isize - 1);
            let cy0 = (((t.pmin[1] - min[1]) / CELL_MM).floor() as isize).clamp(0, ny as isize - 1);
            let cy1 = (((t.pmax[1] - min[1]) / CELL_MM).floor() as isize).clamp(0, ny as isize - 1);
            for cy in cy0..=cy1 {
                for cx in cx0..=cx1 {
                    cells[cy as usize * nx + cx as usize].push(i as u32);
                }
            }
        }
        Self { min, nx, ny, cells }
    }

    fn cell_coords(&self, u: f64, v: f64) -> (usize, usize) {
        let cx = (((u - self.min[0]) / CELL_MM).floor() as isize).clamp(0, self.nx as isize - 1);
        let cy = (((v - self.min[1]) / CELL_MM).floor() as isize).clamp(0, self.ny as isize - 1);
        (cx as usize, cy as usize)
    }
}

/// Möller–Trumbore ray/triangle hit distance along `dir` (+1/-1 on `axis`),
/// or `None` on miss. `orig` must already carry the epsilon nudge.
fn ray_hit(orig: [f64; 3], dir: &RayDir, t: &TriProj) -> Option<f64> {
    if t.area2 <= 0.0 {
        return None; // edge-on to this ray direction
    }
    // Full 3D Möller–Trumbore with an axis-aligned direction.
    let d: [f64; 3] = match dir.axis {
        Axis::X => [dir.sign, 0.0, 0.0],
        Axis::Y => [0.0, dir.sign, 0.0],
        Axis::Z => [0.0, 0.0, dir.sign],
    };
    let (v0, v1, v2) = (t.v[0], t.v[1], t.v[2]);
    let e1 = [v1[0] - v0[0], v1[1] - v0[1], v1[2] - v0[2]];
    let e2 = [v2[0] - v0[0], v2[1] - v0[1], v2[2] - v0[2]];
    // p = d x e2
    let p = [
        d[1] * e2[2] - d[2] * e2[1],
        d[2] * e2[0] - d[0] * e2[2],
        d[0] * e2[1] - d[1] * e2[0],
    ];
    let det = e1[0] * p[0] + e1[1] * p[1] + e1[2] * p[2];
    if det.abs() < 1e-18 {
        return None;
    }
    let inv = 1.0 / det;
    let tv = [orig[0] - v0[0], orig[1] - v0[1], orig[2] - v0[2]];
    let u = (tv[0] * p[0] + tv[1] * p[1] + tv[2] * p[2]) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    // q = tv x e1
    let q = [
        tv[1] * e1[2] - tv[2] * e1[1],
        tv[2] * e1[0] - tv[0] * e1[2],
        tv[0] * e1[1] - tv[1] * e1[0],
    ];
    let v = (d[0] * q[0] + d[1] * q[1] + d[2] * q[2]) * inv;
    if !(0.0..=1.0).contains(&v) || u + v > 1.0 {
        return None;
    }
    let dist = (e2[0] * q[0] + e2[1] * q[1] + e2[2] * q[2]) * inv;
    if dist > T_EPS {
        Some(dist)
    } else {
        None
    }
}

/// All hit distances along `dir` from `orig` (nudged), ascending.
fn ray_hits(tris: &[TriProj], grid: &ProjGrid, dir: &RayDir, orig: [f64; 3]) -> Vec<f64> {
    let (_, puv) = dir.split(orig);
    // Nudge perpendicular to the ray so shared vertices/edges count once.
    let (nu, nv) = (puv[0] + RAY_EPS_A, puv[1] + RAY_EPS_B);
    let (cx, cy) = grid.cell_coords(nu, nv);
    let mut no = orig;
    match dir.axis {
        Axis::X => {
            no[1] = nu;
            no[2] = nv;
        }
        Axis::Y => {
            no[0] = nu;
            no[2] = nv;
        }
        Axis::Z => {
            no[0] = nu;
            no[1] = nv;
        }
    }
    let mut hits = Vec::new();
    for &ti in &grid.cells[cy * grid.nx + cx] {
        if let Some(t) = ray_hit(no, dir, &tris[ti as usize]) {
            hits.push(t);
        }
    }
    hits.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
    hits
}

/// Uniform 3D grid over the mesh bbox; each cell holds the triangles whose
/// own bbox overlaps it. Used for nearest-surface distance queries.
struct Grid3 {
    min: [f64; 3],
    n: [usize; 3],
    cells: Vec<Vec<u32>>,
}

impl Grid3 {
    fn build(tris: &[TriProj]) -> Self {
        let mut bb_min = [f64::INFINITY; 3];
        let mut bb_max = [f64::NEG_INFINITY; 3];
        for t in tris {
            for p in &t.v {
                for i in 0..3 {
                    bb_min[i] = bb_min[i].min(p[i]);
                    bb_max[i] = bb_max[i].max(p[i]);
                }
            }
        }
        let min = [
            bb_min[0] - GRID_MARGIN_MM,
            bb_min[1] - GRID_MARGIN_MM,
            bb_min[2] - GRID_MARGIN_MM,
        ];
        let max = [
            bb_max[0] + GRID_MARGIN_MM,
            bb_max[1] + GRID_MARGIN_MM,
            bb_max[2] + GRID_MARGIN_MM,
        ];
        let n = [
            (((max[0] - min[0]) / CELL_MM).ceil() as usize).max(1),
            (((max[1] - min[1]) / CELL_MM).ceil() as usize).max(1),
            (((max[2] - min[2]) / CELL_MM).ceil() as usize).max(1),
        ];
        let mut cells: Vec<Vec<u32>> = (0..n[0] * n[1] * n[2]).map(|_| Vec::new()).collect();
        for (i, t) in tris.iter().enumerate() {
            let mut tmin = [f64::INFINITY; 3];
            let mut tmax = [f64::NEG_INFINITY; 3];
            for p in &t.v {
                for k in 0..3 {
                    tmin[k] = tmin[k].min(p[k]);
                    tmax[k] = tmax[k].max(p[k]);
                }
            }
            let c0 = [
                (((tmin[0] - min[0]) / CELL_MM).floor() as isize).clamp(0, n[0] as isize - 1),
                (((tmin[1] - min[1]) / CELL_MM).floor() as isize).clamp(0, n[1] as isize - 1),
                (((tmin[2] - min[2]) / CELL_MM).floor() as isize).clamp(0, n[2] as isize - 1),
            ];
            let c1 = [
                (((tmax[0] - min[0]) / CELL_MM).floor() as isize).clamp(0, n[0] as isize - 1),
                (((tmax[1] - min[1]) / CELL_MM).floor() as isize).clamp(0, n[1] as isize - 1),
                (((tmax[2] - min[2]) / CELL_MM).floor() as isize).clamp(0, n[2] as isize - 1),
            ];
            for cz in c0[2]..=c1[2] {
                for cy in c0[1]..=c1[1] {
                    for cx in c0[0]..=c1[0] {
                        cells[(cz as usize * n[1] + cy as usize) * n[0] + cx as usize]
                            .push(i as u32);
                    }
                }
            }
        }
        Self { min, n, cells }
    }

    fn cell_of(&self, p: [f64; 3]) -> [isize; 3] {
        [
            ((p[0] - self.min[0]) / CELL_MM).floor() as isize,
            ((p[1] - self.min[1]) / CELL_MM).floor() as isize,
            ((p[2] - self.min[2]) / CELL_MM).floor() as isize,
        ]
    }
}

/// Squared point-to-triangle distance (Ericson, Real-Time Collision
/// Detection 5.1.5 — region tests, no sqrt until the caller needs it).
fn point_tri_dist2(p: [f64; 3], a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
    let d1 = ab[0] * ap[0] + ab[1] * ap[1] + ab[2] * ap[2];
    let d2 = ac[0] * ap[0] + ac[1] * ap[1] + ac[2] * ap[2];
    if d1 <= 0.0 && d2 <= 0.0 {
        let dx = p[0] - a[0];
        let dy = p[1] - a[1];
        let dz = p[2] - a[2];
        return dx * dx + dy * dy + dz * dz;
    }
    let bp = [p[0] - b[0], p[1] - b[1], p[2] - b[2]];
    let d3 = ab[0] * bp[0] + ab[1] * bp[1] + ab[2] * bp[2];
    let d4 = ac[0] * bp[0] + ac[1] * bp[1] + ac[2] * bp[2];
    if d3 >= 0.0 && d4 <= d3 {
        let dx = p[0] - b[0];
        let dy = p[1] - b[1];
        let dz = p[2] - b[2];
        return dx * dx + dy * dy + dz * dz;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        let q = [a[0] + v * ab[0], a[1] + v * ab[1], a[2] + v * ab[2]];
        let dx = p[0] - q[0];
        let dy = p[1] - q[1];
        let dz = p[2] - q[2];
        return dx * dx + dy * dy + dz * dz;
    }
    let cp = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
    let d5 = ab[0] * cp[0] + ab[1] * cp[1] + ab[2] * cp[2];
    let d6 = ac[0] * cp[0] + ac[1] * cp[1] + ac[2] * cp[2];
    if d6 >= 0.0 && d5 <= d6 {
        let dx = p[0] - c[0];
        let dy = p[1] - c[1];
        let dz = p[2] - c[2];
        return dx * dx + dy * dy + dz * dz;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        let q = [a[0] + w * ac[0], a[1] + w * ac[1], a[2] + w * ac[2]];
        let dx = p[0] - q[0];
        let dy = p[1] - q[1];
        let dz = p[2] - q[2];
        return dx * dx + dy * dy + dz * dz;
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        let q = [
            b[0] + w * (c[0] - b[0]),
            b[1] + w * (c[1] - b[1]),
            b[2] + w * (c[2] - b[2]),
        ];
        let dx = p[0] - q[0];
        let dy = p[1] - q[1];
        let dz = p[2] - q[2];
        return dx * dx + dy * dy + dz * dz;
    }
    // Inside face region: distance to plane.
    let n = [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ];
    let nl2 = n[0] * n[0] + n[1] * n[1] + n[2] * n[2];
    if nl2 < 1e-24 {
        // Degenerate triangle: fall back to vertex A.
        let dx = p[0] - a[0];
        let dy = p[1] - a[1];
        let dz = p[2] - a[2];
        return dx * dx + dy * dy + dz * dz;
    }
    let dist = (ap[0] * n[0] + ap[1] * n[1] + ap[2] * n[2]) / nl2.sqrt();
    dist * dist
}

/// Nearest mesh-surface distance (unsigned) via expanding cube shells.
/// Stops once the best distance beats the next shell's inner radius, so
/// typical near-surface queries touch only a handful of cells.
fn mesh_dist(tris: &[TriProj], grid: &Grid3, p: [f64; 3]) -> f64 {
    let c = grid.cell_of(p);
    let mut seen = vec![false; tris.len()];
    let mut best2 = f64::INFINITY;
    let max_shell = grid.n[0].max(grid.n[1]).max(grid.n[2]) as isize + 1;
    for s in 0..=max_shell {
        for dz in -s..=s {
            for dy in -s..=s {
                for dx in -s..=s {
                    if dx.abs().max(dy.abs()).max(dz.abs()) != s {
                        continue;
                    }
                    let (ix, iy, iz) = (c[0] + dx, c[1] + dy, c[2] + dz);
                    if ix < 0
                        || iy < 0
                        || iz < 0
                        || ix >= grid.n[0] as isize
                        || iy >= grid.n[1] as isize
                        || iz >= grid.n[2] as isize
                    {
                        continue;
                    }
                    for &ti in &grid.cells
                        [(iz as usize * grid.n[1] + iy as usize) * grid.n[0] + ix as usize]
                    {
                        if seen[ti as usize] {
                            continue;
                        }
                        seen[ti as usize] = true;
                        let t = &tris[ti as usize];
                        let d2 = point_tri_dist2(p, t.v[0], t.v[1], t.v[2]);
                        if d2 < best2 {
                            best2 = d2;
                        }
                    }
                }
            }
        }
        if best2 <= (s as f64) * (s as f64) * CELL_MM * CELL_MM {
            break;
        }
    }
    best2.sqrt()
}

fn usage() -> &'static str {
    "usage: ray_probe <stl> [--dir +x|-x|+y|-y|+z|-z] [--column] [--dist] [queries...]\n       queries: `x,y,z` (parity) or `x,y` with --column; `--dist` prints signed mesh distance; else stdin lines"
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut positional: Vec<String> = Vec::new();
    let mut dir = RayDir {
        axis: Axis::Z,
        sign: 1.0,
    };
    let mut column = false;
    let mut dist = false;
    let mut dir_given = false;
    let mut stl_path: Option<String> = None;
    let mut pending_dir = false;
    for a in args.by_ref() {
        if pending_dir {
            dir = RayDir::parse(&a).unwrap_or_else(|| {
                eprintln!("{}", usage());
                std::process::exit(2);
            });
            dir_given = true;
            pending_dir = false;
        } else if a == "--column" {
            column = true;
        } else if a == "--dist" {
            dist = true;
        } else if a.starts_with("--dir=") {
            dir = RayDir::parse(&a[6..]).unwrap_or_else(|| {
                eprintln!("{}", usage());
                std::process::exit(2);
            });
            dir_given = true;
        } else if a == "--dir" {
            pending_dir = true;
        } else if a == "--help" || a == "-h" {
            eprintln!("{}", usage());
            return Ok(());
        } else if stl_path.is_none() && !a.starts_with('-') {
            stl_path = Some(a);
        } else {
            positional.push(a);
        }
    }
    let stl_path = match stl_path {
        Some(p) => p,
        None => {
            eprintln!("{}", usage());
            std::process::exit(2);
        }
    };
    if pending_dir {
        eprintln!("--dir needs a value");
        std::process::exit(2);
    }
    if column && dir_given {
        eprintln!("--column implies -z; drop --dir");
        std::process::exit(2);
    }
    if dist && dir_given {
        eprintln!("--dist implies +z; drop --dir");
        std::process::exit(2);
    }
    if dist && column {
        eprintln!("--dist and --column are exclusive");
        std::process::exit(2);
    }
    if column {
        dir = RayDir {
            axis: Axis::Z,
            sign: -1.0,
        };
    }

    let stl_bytes = std::fs::read(&stl_path)?;
    // SAME ingest the slice job uses, so the autocentering offset baked into
    // these triangles matches sliced/bead coordinates.
    let (triangles, _offset) = vectra_cli::ingest_and_autocenter_mesh(&stl_bytes)?;
    let tris: Vec<TriProj> = triangles
        .iter()
        .map(|t| TriProj::from_quantized(t, dir.axis))
        .collect();
    let mut bb_min = [f64::INFINITY; 3];
    let mut bb_max = [f64::NEG_INFINITY; 3];
    for t in &tris {
        for p in &t.v {
            for i in 0..3 {
                bb_min[i] = bb_min[i].min(p[i]);
                bb_max[i] = bb_max[i].max(p[i]);
            }
        }
    }
    let (_, pmin) = dir.split(bb_min);
    let (_, pmax) = dir.split(bb_max);
    let grid = ProjGrid::build(&tris, pmin, pmax);
    eprintln!(
        "mesh: {} tris bbox x=[{:.1},{:.1}] y=[{:.1},{:.1}] z=[{:.1},{:.1}]",
        tris.len(),
        bb_min[0],
        bb_max[0],
        bb_min[1],
        bb_max[1],
        bb_min[2],
        bb_max[2]
    );

    // Queries: argv first, else stdin.
    let mut lines: Vec<String> = positional;
    if lines.is_empty() {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            let mut line = line?;
            let trimmed_start = line.len() - line.trim_start().len();
            if trimmed_start > 0 {
                line.drain(..trimmed_start);
            }
            let trimmed_len = line.trim_end().len();
            line.truncate(trimmed_len);
            if !line.is_empty() && !line.starts_with('#') {
                lines.push(line);
            }
        }
    }
    if lines.is_empty() {
        eprintln!("{}", usage());
        std::process::exit(2);
    }

    let top_clear = bb_max[2] + 1.0;
    // 3D grid for --dist mode (built lazily: benchy-scale memory).
    let grid3 = if dist {
        Some(Grid3::build(&tris))
    } else {
        None
    };
    for line in &lines {
        let nums: Vec<f64> = line
            .split([',', ' ', '\t'])
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.parse::<f64>().unwrap_or_else(|_| {
                    eprintln!("bad number in query {line:?}");
                    std::process::exit(2);
                })
            })
            .collect();
        if column {
            if nums.len() != 2 {
                eprintln!("--column wants `x,y` per query, got {line:?}");
                std::process::exit(2);
            }
            let hits = ray_hits(&tris, &grid, &dir, [nums[0], nums[1], top_clear]);
            // Crossing z values, top-down.
            let mut zs: Vec<f64> = hits.iter().map(|t| top_clear - t).collect();
            zs.sort_by(|a, b| b.partial_cmp(a).unwrap_or(core::cmp::Ordering::Equal));
            print!("{:.3} {:.3} {}", nums[0], nums[1], zs.len());
            for z in &zs {
                print!(" {z:.3}");
            }
            println!();
        } else if dist {
            if nums.len() != 3 {
                eprintln!("--dist wants `x,y,z` per query, got {line:?}");
                std::process::exit(2);
            }
            let p = [nums[0], nums[1], nums[2]];
            let Some(g3) = grid3.as_ref() else { continue; };
            let d = mesh_dist(&tris, g3, p);
            let inside = ray_hits(&tris, &grid, &dir, p).len() % 2 == 1;
            println!(
                "{:.3} {:.3} {:.3} {:.4}",
                nums[0],
                nums[1],
                nums[2],
                if inside { -d } else { d }
            );
        } else {
            if nums.len() != 3 {
                eprintln!("want `x,y,z` per query, got {line:?}");
                std::process::exit(2);
            }
            let hits = ray_hits(&tris, &grid, &dir, [nums[0], nums[1], nums[2]]);
            let inside = hits.len() % 2 == 1;
            println!(
                "{:.3} {:.3} {:.3} {} {} {}",
                nums[0],
                nums[1],
                nums[2],
                dir.name(),
                hits.len(),
                if inside { "inside" } else { "outside" }
            );
        }
    }
    Ok(())
}
