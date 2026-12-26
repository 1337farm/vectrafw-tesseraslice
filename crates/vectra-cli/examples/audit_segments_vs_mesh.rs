//! 3D mesh-level audit: verify every filament line segment of the slice against
//! the ACTUAL 3D mesh (the STL triangles), not just the 2D slice plane.
//!
//! This is the 3D-level check that catches stray lines sticking out of the model
//! (BROKEN-005) and beads intruding into voids: for every bead vertex pair in
//! every layer, the segment is sampled at u = 0, 0.25, 0.5, 0.75, 1 and each
//! sample must either lie inside the solid (odd-parity vertical ray cast against
//! the mesh triangles) or sit within `tol` of the surface, where
//! `tol = max(outer_wall_width_mm, inner_wall_width_mm)/2 + 0.05 + 1.5*layer_height`
//! (walls sit ON the surface; the extra layer-height term is slope slack, since on
//! a sloped face the slice plane can be up to ~1 layer height from the surface).
//!
//! Verdict: only MODEL material (Perimeter::*/Skin::*/Infill::*) fails the gate.
//! Adhesion::*/Support::*/Bridge::*/Fin::* beads are printed in air by design and
//! are reported but exempt — `exit(1)` iff any model-role violation exists.
//!
//! Both the slice job and this audit ingest through
//! `vectra_cli::ingest_and_autocenter_mesh`, which bakes the same auto-centering
//! offset into the quantized triangle coordinates, so bead coordinates and
//! triangle coordinates live in the same world frame (verified empirically: the
//! layer-0 in-solid sample fraction printed below must be ~1.0).
//!
//! A uniform XY grid (~2 mm cells) buckets triangle indices by XY-bbox overlap so
//! each sample only tests the triangles near it; perf stays in the seconds range
//! on the ~226k-triangle Benchy. If the projected runtime exceeds ~40 s, the
//! audit subsamples every k-th segment per layer and says so in the output.
//!
//! Usage: cargo run --release -p vectra-cli --example audit_segments_vs_mesh -- <stl> [intent]

use std::collections::BTreeMap;
use std::time::Instant;

use tessera_slicer::ingest_vault::QuantizedTriangleMicron;

/// `QuantizedTriangleMicron` stores coordinates in 4-micron fixed-point units.
const MM_PER_UNIT: f64 = 0.004;
/// Uniform XY grid cell size (mm).
const CELL_MM: f64 = 2.0;
/// Grid margin (mm) around the mesh XY bbox so near-boundary queries still find
/// their closest triangles inside the grid.
const GRID_MARGIN_MM: f64 = 2.0 * CELL_MM;
/// The parity ray origin is nudged off the exact query point: mesh coords are
/// 4 um quantized and bead vertices derive from them, so a sample can land
/// exactly on a projected triangle edge/vertex (e.g. on the y=x diagonal of a
/// triangulated horizontal face) and would otherwise be rejected by BOTH
/// adjacent triangles. The nudge is asymmetric so it is not parallel to any
/// axis-aligned or 45-degree edge. ~1 nm is far below the 4 um quantization step.
const RAY_EPS_X: f64 = 1.0e-6;
const RAY_EPS_Y: f64 = 7.31e-7;
/// Z epsilon for the strict `z_int > z` crossing test (mm).
const Z_EPS: f64 = 1.0e-9;
/// Projected runtime budget (s) before subsampling kicks in.
const TIME_BUDGET_S: f64 = 40.0;
/// Number of segments probed to estimate per-segment cost.
const PROBE_SEGMENTS: usize = 3000;

/// Triangle in mm with precomputed XY projection data. Orientation is normalized
/// so the XY signed area is positive (v1/v2 swapped when the source winding was
/// clockwise).
struct TriAccel {
    v: [[f64; 3]; 3],
    /// 2x signed area of the XY projection (> 0); ~0 for vertical triangles.
    area2: f64,
    xy_min: [f64; 2],
    xy_max: [f64; 2],
}

impl TriAccel {
    fn from_quantized(t: &QuantizedTriangleMicron) -> Self {
        let mut v = [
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
        let area2 =
            (v[1][0] - v[0][0]) * (v[2][1] - v[0][1]) - (v[2][0] - v[0][0]) * (v[1][1] - v[0][1]);
        if area2 < 0.0 {
            v.swap(1, 2);
        }
        let area2 = area2.abs();
        let mut xy_min = [f64::INFINITY; 2];
        let mut xy_max = [f64::NEG_INFINITY; 2];
        for p in &v {
            xy_min[0] = xy_min[0].min(p[0]);
            xy_min[1] = xy_min[1].min(p[1]);
            xy_max[0] = xy_max[0].max(p[0]);
            xy_max[1] = xy_max[1].max(p[1]);
        }
        Self {
            v,
            area2,
            xy_min,
            xy_max,
        }
    }
}

/// Uniform XY grid; each cell holds indices of triangles whose XY bbox overlaps it.
struct XyGrid {
    min: [f64; 2],
    nx: usize,
    ny: usize,
    cells: Vec<Vec<u32>>,
}

impl XyGrid {
    fn build(tris: &[TriAccel], bbox_min: [f64; 2], bbox_max: [f64; 2]) -> Self {
        let min = [bbox_min[0] - GRID_MARGIN_MM, bbox_min[1] - GRID_MARGIN_MM];
        let max = [bbox_max[0] + GRID_MARGIN_MM, bbox_max[1] + GRID_MARGIN_MM];
        let nx = (((max[0] - min[0]) / CELL_MM).ceil() as usize).max(1);
        let ny = (((max[1] - min[1]) / CELL_MM).ceil() as usize).max(1);
        let mut cells: Vec<Vec<u32>> = (0..nx * ny).map(|_| Vec::new()).collect();
        for (i, t) in tris.iter().enumerate() {
            let cx0 =
                (((t.xy_min[0] - min[0]) / CELL_MM).floor() as isize).clamp(0, nx as isize - 1);
            let cx1 =
                (((t.xy_max[0] - min[0]) / CELL_MM).floor() as isize).clamp(0, nx as isize - 1);
            let cy0 =
                (((t.xy_min[1] - min[1]) / CELL_MM).floor() as isize).clamp(0, ny as isize - 1);
            let cy1 =
                (((t.xy_max[1] - min[1]) / CELL_MM).floor() as isize).clamp(0, ny as isize - 1);
            for cy in cy0..=cy1 {
                for cx in cx0..=cx1 {
                    cells[cy as usize * nx + cx as usize].push(i as u32);
                }
            }
        }
        Self { min, nx, ny, cells }
    }

    /// Clamped cell coords of a point (points outside the grid clamp to the border).
    fn cell_coords(&self, x: f64, y: f64) -> (usize, usize) {
        let cx = (((x - self.min[0]) / CELL_MM).floor() as isize).clamp(0, self.nx as isize - 1);
        let cy = (((y - self.min[1]) / CELL_MM).floor() as isize).clamp(0, self.ny as isize - 1);
        (cx as usize, cy as usize)
    }
}

/// Odd-parity vertical ray cast (+Z) from `(x, y, z)`: counts intersections with
/// triangles whose XY projection contains the (epsilon-nudged) point and whose
/// hit z is strictly above `z`. Odd count = inside the solid.
fn point_in_solid(tris: &[TriAccel], grid: &XyGrid, x: f64, y: f64, z: f64) -> bool {
    let (cx, cy) = grid.cell_coords(x, y);
    let px = x + RAY_EPS_X;
    let py = y + RAY_EPS_Y;
    let mut crossings = 0usize;
    for &ti in &grid.cells[cy * grid.nx + cx] {
        let t = &tris[ti as usize];
        if t.area2 <= 0.0 {
            continue; // vertical triangle: zero-area XY projection
        }
        let [a, b, c] = t.v;
        // Barycentric weights via edge functions (orientation normalized CCW).
        let w0 = (c[0] - b[0]) * (py - b[1]) - (c[1] - b[1]) * (px - b[0]);
        if w0 <= 0.0 {
            continue;
        }
        let w1 = (a[0] - c[0]) * (py - c[1]) - (a[1] - c[1]) * (px - c[0]);
        if w1 <= 0.0 {
            continue;
        }
        let w2 = (b[0] - a[0]) * (py - a[1]) - (b[1] - a[1]) * (px - a[0]);
        if w2 <= 0.0 {
            continue;
        }
        let z_int = (w0 * a[2] + w1 * b[2] + w2 * c[2]) / t.area2;
        if z_int > z + Z_EPS {
            crossings += 1;
        }
    }
    crossings % 2 == 1
}

/// Squared distance from point `p` to triangle `abc` (Ericson, Real-Time Collision
/// Detection 5.1.5, closest point on triangle).
fn dist_sq_point_triangle(p: [f64; 3], a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
    let d1 = ab[0] * ap[0] + ab[1] * ap[1] + ab[2] * ap[2];
    let d2 = ac[0] * ap[0] + ac[1] * ap[1] + ac[2] * ap[2];
    if d1 <= 0.0 && d2 <= 0.0 {
        return ap[0] * ap[0] + ap[1] * ap[1] + ap[2] * ap[2]; // vertex a
    }
    let bp = [p[0] - b[0], p[1] - b[1], p[2] - b[2]];
    let d3 = ab[0] * bp[0] + ab[1] * bp[1] + ab[2] * bp[2];
    let d4 = ac[0] * bp[0] + ac[1] * bp[1] + ac[2] * bp[2];
    if d3 >= 0.0 && d4 <= d3 {
        return bp[0] * bp[0] + bp[1] * bp[1] + bp[2] * bp[2]; // vertex b
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        let q = [
            a[0] + v * ab[0] - p[0],
            a[1] + v * ab[1] - p[1],
            a[2] + v * ab[2] - p[2],
        ];
        return q[0] * q[0] + q[1] * q[1] + q[2] * q[2]; // edge ab
    }
    let cp = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
    let d5 = ab[0] * cp[0] + ab[1] * cp[1] + ab[2] * cp[2];
    let d6 = ac[0] * cp[0] + ac[1] * cp[1] + ac[2] * cp[2];
    if d6 >= 0.0 && d5 <= d6 {
        return cp[0] * cp[0] + cp[1] * cp[1] + cp[2] * cp[2]; // vertex c
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        let q = [
            a[0] + w * ac[0] - p[0],
            a[1] + w * ac[1] - p[1],
            a[2] + w * ac[2] - p[2],
        ];
        return q[0] * q[0] + q[1] * q[1] + q[2] * q[2]; // edge ac
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        let q = [
            b[0] + w * (c[0] - b[0]) - p[0],
            b[1] + w * (c[1] - b[1]) - p[1],
            b[2] + w * (c[2] - b[2]) - p[2],
        ];
        return q[0] * q[0] + q[1] * q[1] + q[2] * q[2]; // edge bc
    }
    // Interior: barycentric projection onto the triangle plane.
    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    let q = [
        a[0] + ab[0] * v + ac[0] * w - p[0],
        a[1] + ab[1] * v + ac[1] * w - p[1],
        a[2] + ab[2] * v + ac[2] * w - p[2],
    ];
    q[0] * q[0] + q[1] * q[1] + q[2] * q[2]
}

/// Minimum distance from `(x, y, z)` to the mesh surface, searching the 3x3 cell
/// block around the point (a triangle just across a cell border must count).
/// Falls back to a brute-force scan for points beyond the grid margin.
fn dist_to_surface(tris: &[TriAccel], grid: &XyGrid, x: f64, y: f64, z: f64) -> f64 {
    let p = [x, y, z];
    let (cx, cy) = grid.cell_coords(x, y);
    let mut best = f64::INFINITY;
    for dy in -1i64..=1 {
        for dx in -1i64..=1 {
            let xx = cx as i64 + dx;
            let yy = cy as i64 + dy;
            if xx < 0 || yy < 0 || xx >= grid.nx as i64 || yy >= grid.ny as i64 {
                continue;
            }
            for &ti in &grid.cells[yy as usize * grid.nx + xx as usize] {
                let t = &tris[ti as usize];
                let d = dist_sq_point_triangle(p, t.v[0], t.v[1], t.v[2]);
                if d < best {
                    best = d;
                }
            }
        }
    }
    if best.is_infinite() {
        // Point sits in the empty margin ring around the mesh: brute force.
        for t in tris {
            let d = dist_sq_point_triangle(p, t.v[0], t.v[1], t.v[2]);
            if d < best {
                best = d;
            }
        }
    }
    best.sqrt()
}

/// One recorded violation: a segment sample that is neither inside the solid nor
/// within `tol` of the surface.
struct Violation {
    layer: u32,
    role: &'static str,
    seg: usize,
    point: [f64; 3],
    dist: f64,
}

/// Model-material roles: perimeters, skin, infill. Adhesion (skirt/brim),
/// support, bridge and fin beads are deliberately printed outside the solid
/// (around it, in air under overhangs, or spanning voids), so they are not
/// expected to be inside the mesh.
fn is_model_role(role: &str) -> bool {
    !(role.starts_with("Adhesion::")
        || role.starts_with("Support::")
        || role.starts_with("Bridge::")
        || role.starts_with("Fin::"))
}

/// Number of consecutive vertex pairs (segments) of a bead; closed loops wrap.
fn segment_count(bead: &tessera_slicer::ecs_world::ExtrusionBeadComponent) -> usize {
    let n = bead.vertices.len();
    if n == 0 {
        0
    } else if bead.is_closed_loop {
        n
    } else {
        n - 1
    }
}

/// Checks one segment (5 samples). Returns the worst violating sample, if any.
fn check_segment(
    tris: &[TriAccel],
    grid: &XyGrid,
    a: &tessera_slicer::ecs_world::BeadVertex,
    b: &tessera_slicer::ecs_world::BeadVertex,
    tol: f64,
) -> Option<([f64; 3], f64)> {
    let mut worst: Option<([f64; 3], f64)> = None;
    for u in [0.0, 0.25, 0.5, 0.75, 1.0] {
        let p = [
            a.x + u * (b.x - a.x),
            a.y + u * (b.y - a.y),
            a.z + u * (b.z - a.z),
        ];
        if point_in_solid(tris, grid, p[0], p[1], p[2]) {
            continue;
        }
        let d = dist_to_surface(tris, grid, p[0], p[1], p[2]);
        if d > tol && worst.map(|(_, wd)| d > wd).unwrap_or(true) {
            worst = Some((p, d));
        }
    }
    worst
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Return ALL layers' beads in report.layer_beads (not just the bounded sample).
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let wall_start = Instant::now();

    let mut args = std::env::args().skip(1);
    let Some(stl_path) = args.next() else {
        eprintln!("usage: audit_segments_vs_mesh <stl> [intent]");
        std::process::exit(2);
    };
    let intent = args
        .next()
        .unwrap_or_else(|| "fast prototype, structural".to_string());

    let stl_bytes = std::fs::read(&stl_path)?;
    let report =
        vectra_cli::run_stl_to_vectra_ir_slice_job(&stl_bytes, &intent)?;
    // SAME ingest entry point the slice job uses internally, so the auto-centering
    // offset baked into these quantized triangles matches the sliced world frame.
    let (triangles, offset) = vectra_cli::ingest_and_autocenter_mesh(&stl_bytes)?;

    let gbnf = vectra_cli::SlmGbnfCompiler::compile_natural_language_to_json(&intent);
    let (_iv, profile) = vectra_cli::TwoStageIntentSolver::solve(&gbnf).map_err(|e| format!("intent: {e:?}"))?;
    // Walls sit ON the surface (half a wall width of slack), plus slope slack:
    // on a sloped face the slice plane z can be up to ~1 layer height away from
    // the surface at the bead's (x,y), and the 3D distance scales by ~sqrt(2) on
    // a 45° slope, so allow 1.5 * layer_height extra.
    let tol = (profile.outer_wall_width_mm.max(profile.inner_wall_width_mm) as f64) / 2.0
        + 0.05
        + 1.5 * profile.layer_height_mm as f64;

    eprintln!(
        "profile: layer_h={:.3} outer_w={:.2} inner_w={:.2} perimeters={} top={} bottom={}",
        profile.layer_height_mm,
        profile.outer_wall_width_mm,
        profile.inner_wall_width_mm,
        profile.perimeter_count,
        profile.solid_layers_top,
        profile.solid_layers_bottom
    );

    // Mesh in mm (autocentered frame, same as the bead coordinates).
    let tris: Vec<TriAccel> = triangles.iter().map(TriAccel::from_quantized).collect();
    let mut bbox_min = [f64::INFINITY; 3];
    let mut bbox_max = [f64::NEG_INFINITY; 3];
    for t in &tris {
        for p in &t.v {
            for i in 0..3 {
                bbox_min[i] = bbox_min[i].min(p[i]);
                bbox_max[i] = bbox_max[i].max(p[i]);
            }
        }
    }
    let grid = XyGrid::build(
        &tris,
        [bbox_min[0], bbox_min[1]],
        [bbox_max[0], bbox_max[1]],
    );

    let bead_total: usize = report.layer_beads.iter().map(|l| l.beads.len()).sum();
    let seg_total: usize = report
        .layer_beads
        .iter()
        .flat_map(|l| l.beads.iter())
        .map(segment_count)
        .sum();

    println!("=== audit_segments_vs_mesh ===");
    println!("stl: {}", stl_path);
    println!("intent: {:?}", intent);
    println!(
        "mesh: {} triangles, autocenter offset [{:.3}, {:.3}, {:.3}] mm",
        tris.len(),
        offset[0],
        offset[1],
        offset[2]
    );
    println!(
        "mesh bbox mm: x [{:.3}, {:.3}] y [{:.3}, {:.3}] z [{:.3}, {:.3}]",
        bbox_min[0], bbox_max[0], bbox_min[1], bbox_max[1], bbox_min[2], bbox_max[2]
    );
    println!(
        "grid: {} x {} cells @ {:.1} mm ({} cell-triangle entries)",
        grid.nx,
        grid.ny,
        CELL_MM,
        grid.cells.iter().map(|c| c.len()).sum::<usize>()
    );
    println!(
        "slice: {} layers, {} layer_beads entries, {} beads, {} segments (VECTRA_FULL_LAYER_BEADS=1)",
        report.layer_count,
        report.layer_beads.len(),
        bead_total,
        seg_total
    );
    println!("tol: {:.3} mm (max wall width / 2 + 0.05)", tol);

    // Perf probe: estimate per-segment cost on a bounded prefix, then pick a
    // stride k so the full pass fits the time budget.
    let probe_start = Instant::now();
    let mut probed = 0usize;
    'probe: for layer in &report.layer_beads {
        for bead in &layer.beads {
            let n = bead.vertices.len();
            if n == 0 {
                continue;
            }
            let vertices = vectra_cli::materialize_bead_vertices(bead);
            let pairs = segment_count(bead);
            for s in 0..pairs {
                let a = &vertices[s];
                let b = &vertices[if s + 1 == n { 0 } else { s + 1 }];
                let _ = check_segment(&tris, &grid, a, b, tol);
                probed += 1;
                if probed >= PROBE_SEGMENTS {
                    break 'probe;
                }
            }
        }
    }
    let per_seg = probe_start.elapsed().as_secs_f64() / probed.max(1) as f64;
    let est_total_s = per_seg * seg_total as f64;
    let stride = if est_total_s > TIME_BUDGET_S {
        ((est_total_s / TIME_BUDGET_S).ceil() as usize).max(1)
    } else {
        1
    };
    if stride > 1 {
        println!(
            "SUBSAMPLE: projected {:.0} s > {:.0} s budget -> checking every {}-th segment per layer (est {:.0} s)",
            est_total_s, TIME_BUDGET_S, stride, est_total_s / stride as f64
        );
    } else {
        println!("check: all segments (projected {:.1} s)", est_total_s);
    }

    // Main pass.
    let mut checked = 0usize;
    let mut violations: Vec<Violation> = Vec::new();
    let mut per_layer_role: BTreeMap<(u32, &'static str), usize> = BTreeMap::new();
    // Sanity: layer-0 sample in-solid fraction (must be ~1.0 if the mesh and the
    // sliced world share the same autocenter frame).
    let mut l0_samples = 0usize;
    let mut l0_inside = 0usize;

    let audit_start = Instant::now();
    for layer in &report.layer_beads {
        for bead in &layer.beads {
            let n = bead.vertices.len();
            if n == 0 {
                continue;
            }
            let vertices = vectra_cli::materialize_bead_vertices(bead);
            let pairs = segment_count(bead);
            for s in (0..pairs).step_by(stride) {
                checked += 1;
                let a = &vertices[s];
                let b = &vertices[if s + 1 == n { 0 } else { s + 1 }];
                if let Some((p, d)) = check_segment(&tris, &grid, a, b, tol) {
                    *per_layer_role
                        .entry((layer.layer_index, bead.role_tag))
                        .or_insert(0) += 1;
                    violations.push(Violation {
                        layer: layer.layer_index,
                        role: bead.role_tag,
                        seg: s,
                        point: p,
                        dist: d,
                    });
                }
                // Sanity (model beads only; adhesion/support/bridge beads are in
                // air by design): layer-0 samples must be inside the mesh solid,
                // which empirically confirms the slice and the ingested mesh share
                // the same auto-centered frame.
                if layer.layer_index == 0 && is_model_role(bead.role_tag) {
                    for u in [0.0, 0.25, 0.5, 0.75, 1.0] {
                        let q = [
                            a.x + u * (b.x - a.x),
                            a.y + u * (b.y - a.y),
                            a.z + u * (b.z - a.z),
                        ];
                        l0_samples += 1;
                        if point_in_solid(&tris, &grid, q[0], q[1], q[2]) {
                            l0_inside += 1;
                        }
                    }
                }
            }
        }
    }
    let audit_elapsed = audit_start.elapsed();

    if l0_samples > 0 {
        println!(
            "sanity layer0 (model-role beads): {}/{} samples inside solid ({:.1}%)",
            l0_inside,
            l0_samples,
            100.0 * l0_inside as f64 / l0_samples as f64
        );
    }

    let v = violations.len();
    if !per_layer_role.is_empty() {
        println!("violations per layer / role:");
        let mut by_layer: BTreeMap<u32, Vec<(&'static str, usize)>> = BTreeMap::new();
        for ((layer, role), count) in &per_layer_role {
            by_layer.entry(*layer).or_default().push((role, *count));
        }
        for (layer, roles) in &by_layer {
            let z = report
                .layer_beads
                .iter()
                .find(|l| l.layer_index == *layer)
                .map(|l| l.z_mm)
                .unwrap_or(f64::NAN);
            print!("  layer {} (z={:.3}): ", layer, z);
            for (idx, (r, c)) in roles.iter().enumerate() {
                if idx > 0 {
                    print!(", ");
                }
                print!("{}={}", r, c);
            }
            println!();
        }
    }
    println!("total violating segments: {}", v);
    if v > 0 {
        // Per-role aggregate: count + dist stats.
        let mut by_role: BTreeMap<&'static str, (usize, f64, f64, f64)> = BTreeMap::new();
        for viol in &violations {
            let e = by_role
                .entry(viol.role)
                .or_insert((0, f64::INFINITY, 0.0, 0.0));
            e.0 += 1;
            e.1 = e.1.min(viol.dist);
            e.2 += viol.dist;
            e.3 = e.3.max(viol.dist);
        }
        println!("violations by role (count, min/mean/max dist mm):");
        let mut model_v = 0usize;
        for (role, (n, mn, sum, mx)) in &by_role {
            println!(
                "  {}: {} segs, dist {:.3}/{:.3}/{:.3}",
                role,
                n,
                mn,
                sum / *n as f64,
                mx
            );
            if is_model_role(role) {
                model_v += n;
            }
        }
        println!(
            "model-role violations (Perimeter/Skin/Infill, excl. adhesion/support/bridge/fin): {}",
            model_v
        );
        // Examples: up to 20, spread across roles (3 per role, round-robin).
        println!("examples (up to 20, up to 3 per role):");
        let mut per_role_count: BTreeMap<&'static str, usize> = BTreeMap::new();
        let mut shown = 0;
        for viol in &violations {
            if shown >= 20 {
                break;
            }
            let c = per_role_count.entry(viol.role).or_insert(0);
            if *c >= 3 {
                continue;
            }
            *c += 1;
            shown += 1;
            println!(
                "  layer {} [{}] seg {}: p=({:.3}, {:.3}, {:.3}) dist_to_surface={:.3} mm (tol {:.3})",
                viol.layer, viol.role, viol.seg, viol.point[0], viol.point[1], viol.point[2], viol.dist, tol
            );
        }
        if v > shown {
            println!("  ... and {} more", v - shown);
        }
    }
    println!(
        "audit pass: {:.2} s, total wall: {:.2} s",
        audit_elapsed.as_secs_f64(),
        wall_start.elapsed().as_secs_f64()
    );
    // Verdict: only MODEL material (perimeter/skin/infill) must lie inside or on
    // the mesh. Adhesion/support/bridge/fin beads are printed in air by design
    // (skirt sits ~3-6 mm from the hull, tree supports hang under overhangs), so
    // they are reported but do not fail the gate.
    let model_v = violations.iter().filter(|x| is_model_role(x.role)).count();
    if model_v > 0 {
        println!(
            "SEGMENT-VS-MESH: FAIL ({} segments checked, {} violations, {} model-role)",
            checked, v, model_v
        );
        std::process::exit(1);
    }
    println!(
        "SEGMENT-VS-MESH: PASS ({} segments checked, 0 model-role violations, {} non-model segments in air by design)",
        checked, v
    );
    Ok(())
}
