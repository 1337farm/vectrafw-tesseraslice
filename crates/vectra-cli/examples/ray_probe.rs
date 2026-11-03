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
            "+x" => Some(RayDir { axis: Axis::X, sign: 1.0 }),
            "-x" => Some(RayDir { axis: Axis::X, sign: -1.0 }),
            "+y" => Some(RayDir { axis: Axis::Y, sign: 1.0 }),
            "-y" => Some(RayDir { axis: Axis::Y, sign: -1.0 }),
            "+z" => Some(RayDir { axis: Axis::Z, sign: 1.0 }),
            "-z" => Some(RayDir { axis: Axis::Z, sign: -1.0 }),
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
        Self { v, area2, pmin, pmax }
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

fn usage() -> &'static str {
    "usage: ray_probe <stl> [--dir +x|-x|+y|-y|+z|-z] [--column] [queries...]\n       queries: `x,y,z` (parity) or `x,y` with --column; else stdin lines"
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut positional: Vec<String> = Vec::new();
    let mut dir = RayDir { axis: Axis::Z, sign: 1.0 };
    let mut column = false;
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
            return;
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
    if column {
        dir = RayDir { axis: Axis::Z, sign: -1.0 };
    }

    let stl_bytes = std::fs::read(&stl_path).expect("read STL");
    // SAME ingest the slice job uses, so the autocentering offset baked into
    // these triangles matches sliced/bead coordinates.
    let (triangles, _offset) = vectra_cli::ingest_and_autocenter_mesh(&stl_bytes).expect("ingest");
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
            let line = line.expect("stdin");
            let line = line.trim().to_string();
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
}
