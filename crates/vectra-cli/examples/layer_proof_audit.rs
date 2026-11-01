//! Q4+Q7 layer-proof audit: per-layer coverage certificates over the full print.
//!
//! Slices `<stl>` with `VECTRA_FULL_LAYER_BEADS=1` (full bead stream, no
//! bounded sampling), ingests the mesh, runs
//! `tessera_slicer::census::census_triangles` once for the census mode, then
//! audits every printable layer independently:
//!
//! * re-slices the mesh at the layer mid-plane (`z_top - h/2`) through one
//!   monotonic [`ActiveSweepPlaneHorizon`] (ascending z, never reset);
//! * builds a 0.10 mm probe grid over the cross-section bbox, capped at
//!   400 x 400 samples to bound CPU;
//! * classifies each sample as solid via even-odd contour parity;
//! * classifies each sample as covered when it falls inside a bead envelope
//!   ([`bead_envelope_covers`]) with `half_width = max endpoint width / 2`
//!   per segment (triage C2 half-max: covers tapered segments; quarter-sum
//!   undercovers the wider end). A sample covered by >= 2 envelopes counts
//!   as double-covered;
//! * reduces the three boolean masks with [`grid_audit`].
//!
//! Each layer emits a [`LayerProof`] (`repairs = 0`, census mode W = 0,
//! O = 1, S = 2) encoded with [`encode_proof_json`] to `<out.json>`.
//!
//! Solid-only scoring (Q4): bead `role_tag`s are censused per layer into
//! role-3 solid skin (`Skin::*`, `Infill::Solid*`, `Ironing::*`) vs role-4
//! sparse infill (`Infill::*` except `Infill::Solid*`), walls excluded,
//! mirroring the `audit_print` deck-solid (DS) rule. Sparse-only layers
//! (`n3 == 0`, no solid skin) emit `miss_frac = 0`, `double_frac = 0`
//! (`phantom_frac` retained as computed) and count as `n/a`
//! (`sparse_skipped`); summary means cover solid-skin layers only.
//! Slicing behaviour is untouched — this example only re-scores the audit.
//!
//! Q4 solid thresholds (`docs/audit/Q4_THRESHOLDS.md` §2, solid layers only):
//! miss mean < 0.12, double mean < 0.25, phantom mean == 0.0 (strict).
//! Cube control (CLAIM-094): miss 0.0896, double 0.2150, phantom 0.0 → PASS.
//! Gate runs after the JSON output is written (JSON always written,
//! unchanged); FAIL prints to stderr and exits 1, PASS prints to stdout.
//!
//! Usage: cargo run -p vectra-cli --example layer_proof_audit -- <stl> <out.json> [intent]
//!
//! Exit 0 on success; exit 2 on bad args, IO failure, or slice failure.

use std::process::ExitCode;

use tessera_export::layer_cert::{bead_envelope_covers, grid_audit};
use tessera_export::layer_proof::{encode_proof_json, LayerProof};
use tessera_slicer::census::{census_triangles, mode_for};
use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon,
};
use tessera_slicer::polygon_clipper::point_in_polygon_vertices;

/// Nominal probe grid step (mm).
const GRID_STEP_MM: f64 = 0.10;
/// Per-axis sample cap bounding CPU on large cross-sections.
const MAX_SAMPLES_PER_AXIS: usize = 400;
/// Skin width (mm) used for the census repair-mode verdict.
const SKIN_WIDTH_MM: f64 = 0.42;
/// Spatial-hash cell size (mm) for bead-segment lookup.
const SEG_CELL_MM: f64 = 2.0;

/// Role-3 solid-skin test for one bead `role_tag` (audit_print DS rule):
/// `Skin::*` solid skin, `Infill::Solid*` solid infill, `Ironing::*` passes.
/// Walls (`Perimeter::*`), sparse infill, bridges, and support are excluded.
fn is_solid_skin_role(role: &str) -> bool {
    role.starts_with("Skin::") || role.starts_with("Infill::Solid") || role.starts_with("Ironing")
}

/// Role-4 sparse-infill test: `Infill::*` except the solid `Infill::Solid*`
/// family (which scores as role 3 above).
fn is_sparse_infill_role(role: &str) -> bool {
    role.starts_with("Infill::") && !role.starts_with("Infill::Solid")
}

/// One bead centreline segment with its envelope half-width (mm).
struct SegEnv {
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    hw: f64,
}

/// Uniform spatial hash over [`SegEnv`]s so each probe sample only tests the
/// segments whose expanded bbox can reach it. Results are identical to brute
/// force; only the candidate set is narrowed.
struct SegGrid {
    min_x: f64,
    min_y: f64,
    cell: f64,
    nx: usize,
    ny: usize,
    cells: Vec<Vec<u32>>,
}

impl SegGrid {
    fn build(segs: &[SegEnv], min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Self {
        let cell = SEG_CELL_MM;
        let nx = (((max_x - min_x) / cell).ceil() as usize).max(1);
        let ny = (((max_y - min_y) / cell).ceil() as usize).max(1);
        let mut cells: Vec<Vec<u32>> = (0..nx * ny).map(|_| Vec::new()).collect();
        for (i, s) in segs.iter().enumerate() {
            let pad = s.hw.max(0.0) + 1e-9;
            let x0 = (s.ax.min(s.bx) - pad).min(min_x);
            let x1 = (s.ax.max(s.bx) + pad).max(min_x);
            let y0 = (s.ay.min(s.by) - pad).min(min_y);
            let y1 = (s.ay.max(s.by) + pad).max(min_y);
            let cx0 = (((x0 - min_x) / cell).floor() as isize).clamp(0, nx as isize - 1);
            let cx1 = (((x1 - min_x) / cell).floor() as isize).clamp(0, nx as isize - 1);
            let cy0 = (((y0 - min_y) / cell).floor() as isize).clamp(0, ny as isize - 1);
            let cy1 = (((y1 - min_y) / cell).floor() as isize).clamp(0, ny as isize - 1);
            for cy in cy0..=cy1 {
                for cx in cx0..=cx1 {
                    cells[(cy as usize) * nx + (cx as usize)].push(i as u32);
                }
            }
        }
        Self { min_x, min_y, cell, nx, ny, cells }
    }

    /// Number of envelopes covering `(px, py)`, saturating at 2 (all the
    /// audit needs is covered >= 1 and double >= 2).
    fn cover_count(&self, segs: &[SegEnv], px: f64, py: f64) -> usize {
        let cx = (((px - self.min_x) / self.cell).floor() as isize).clamp(0, self.nx as isize - 1);
        let cy = (((py - self.min_y) / self.cell).floor() as isize).clamp(0, self.ny as isize - 1);
        let mut count = 0usize;
        for &si in &self.cells[(cy as usize) * self.nx + (cx as usize)] {
            let s = &segs[si as usize];
            if bead_envelope_covers(px, py, s.ax, s.ay, s.bx, s.by, s.hw) {
                count += 1;
                if count >= 2 {
                    break;
                }
            }
        }
        count
    }
}

fn main() -> ExitCode {
    // Full bead stream: every layer's beads, not the bounded 16-layer sample.
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");

    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: layer_proof_audit <stl> <out.json> [intent]");
        return ExitCode::from(2);
    }
    let stl_path = &args[1];
    let out_path = &args[2];
    let intent = args.get(3).map(|s| s.as_str()).unwrap_or("fast prototype, structural");

    let stl_bytes = std::fs::read(stl_path).unwrap_or_else(|e| {
        eprintln!("error: cannot read {stl_path}: {e}");
        std::process::exit(2);
    });

    let report = vectra_cli::run_stl_to_vectra_ir_slice_job(&stl_bytes, intent).unwrap_or_else(|e| {
        eprintln!("error: slice job failed for {stl_path}: {e}");
        std::process::exit(2);
    });

    let (mut triangles, _offset) =
        vectra_cli::ingest_and_autocenter_mesh(&stl_bytes).unwrap_or_else(|e| {
            eprintln!("error: ingest failed for {stl_path}: {e}");
            std::process::exit(2);
        });
    triangles.sort_unstable_by_key(|t| t.z_min_um());

    // Census runs exactly once; the mode is shared by every layer proof.
    let census = census_triangles(&triangles);
    let census_mode: u8 = match mode_for(&census, SKIN_WIDTH_MM) {
        "W" => 0,
        "O" => 1,
        _ => 2,
    };

    // Layer height from the same intent profile the slice job used, so the
    // mid-plane sits at z_top - h/2 exactly as the slicer layered it.
    let gbnf = vectra_cli::SlmGbnfCompiler::compile_natural_language_to_json(intent);
    let (_iv, profile) = vectra_cli::TwoStageIntentSolver::solve(&gbnf).unwrap_or_else(|e| {
        eprintln!("error: intent profile failed: {e}");
        std::process::exit(2);
    });
    let h_mm = (profile.layer_height_mm as f64).max(0.1);

    // Monotonic horizon: layers visited in ascending z, never reset.
    let mut layers: Vec<&tessera_export::LayerBeads> = report.layer_beads.iter().collect();
    layers.sort_by(|a, b| {
        a.z_mm
            .partial_cmp(&b.z_mm)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut horizon = ActiveSweepPlaneHorizon::new();

    let mut proofs: Vec<LayerProof> = Vec::with_capacity(layers.len());
    let mut skipped_empty = 0usize;
    // Solid-only scoring: sparse-only layers (no role-3 solid skin) are
    // emitted with miss/double zeroed (n/a) and excluded from the means.
    let mut sparse_skipped = 0usize;
    let mut solid_count = 0usize;
    let (mut solid_miss, mut solid_phantom, mut solid_double) = (0.0f64, 0.0f64, 0.0f64);

    for layer in layers {
        if layer.beads.is_empty() {
            // Empty plane (no contours intersected): not a printable layer.
            skipped_empty += 1;
            continue;
        }
        // Walls-excluded role census (audit_print DS rule): n3 counts
        // solid-skin beads (Skin::*, Infill::Solid*, Ironing::*), n4 counts
        // sparse-infill beads (Infill::* except Infill::Solid*). Bead counts
        // suffice here: only the n3 == 0 test gates scoring, and zero beads
        // means zero length. n4 is tallied for parity with the DS n3/n4
        // rule but does not gate anything.
        let mut n3 = 0usize;
        let mut n4 = 0usize;
        for bead in &layer.beads {
            if is_solid_skin_role(bead.role_tag) {
                n3 += 1;
            } else if is_sparse_infill_role(bead.role_tag) {
                n4 += 1;
            }
        }
        let sparse_only = n3 == 0;
        let _ = n4;
        let z_top = layer.z_mm;
        let z_mid = z_top - 0.5 * h_mm;

        let segments = horizon.advance_and_slice(&triangles, z_mid);
        let contours = stitch_segments_topological_fixed_point(&segments);

        // Probe bbox: cross-section contours when present, else bead extents
        // (phantom-only audit over void).
        let (mut min_x, mut min_y, mut max_x, mut max_y) =
            (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        if !contours.is_empty() {
            for c in &contours {
                for v in &c.vertices {
                    if v[0] < min_x {
                        min_x = v[0];
                    }
                    if v[0] > max_x {
                        max_x = v[0];
                    }
                    if v[1] < min_y {
                        min_y = v[1];
                    }
                    if v[1] > max_y {
                        max_y = v[1];
                    }
                }
            }
        } else {
            for bead in &layer.beads {
                for v in &bead.vertices {
                    if v.x < min_x {
                        min_x = v.x;
                    }
                    if v.x > max_x {
                        max_x = v.x;
                    }
                    if v.y < min_y {
                        min_y = v.y;
                    }
                    if v.y > max_y {
                        max_y = v.y;
                    }
                }
            }
        }
        if !min_x.is_finite() {
            // No geometry at all on this layer: vacuous zero proof (already
            // all-zero, so nothing to override for sparse-only layers).
            proofs.push(LayerProof {
                layer_index: layer.layer_index,
                z_top_mm: z_top,
                h_mm,
                miss_frac: 0.0,
                phantom_frac: 0.0,
                double_frac: 0.0,
                repairs: 0,
                census_mode,
            });
            if sparse_only {
                sparse_skipped += 1;
            } else {
                solid_count += 1;
            }
            continue;
        }

        // 0.10 mm grid, capped at 400 x 400 samples.
        let mut step = GRID_STEP_MM;
        let mut nx = (((max_x - min_x) / step).ceil() as usize).max(1);
        let mut ny = (((max_y - min_y) / step).ceil() as usize).max(1);
        if nx > MAX_SAMPLES_PER_AXIS || ny > MAX_SAMPLES_PER_AXIS {
            step = ((max_x - min_x) / MAX_SAMPLES_PER_AXIS as f64)
                .max((max_y - min_y) / MAX_SAMPLES_PER_AXIS as f64)
                .max(GRID_STEP_MM);
            nx = (((max_x - min_x) / step).ceil() as usize).max(1).min(MAX_SAMPLES_PER_AXIS);
            ny = (((max_y - min_y) / step).ceil() as usize).max(1).min(MAX_SAMPLES_PER_AXIS);
        }

        // Contour bboxes to skip the ray cast when the sample is outside.
        let contour_bboxes: Vec<(f64, f64, f64, f64)> = contours
            .iter()
            .map(|c| {
                let (mut x0, mut y0, mut x1, mut y1) =
                    (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
                for v in &c.vertices {
                    x0 = x0.min(v[0]);
                    x1 = x1.max(v[0]);
                    y0 = y0.min(v[1]);
                    y1 = y1.max(v[1]);
                }
                (x0, y0, x1, y1)
            })
            .collect();

        // Bead centreline segments; half_width = max endpoint width / 2
        // (triage C2: quarter-sum (w_a+w_b)/4 undercovers tapered segments,
        // half-max covers the wider end).
        let mut segs: Vec<SegEnv> = Vec::new();
        for bead in &layer.beads {
            let n = bead.vertices.len();
            if n < 2 {
                continue;
            }
            let seg_count = if bead.is_closed_loop { n } else { n - 1 };
            for i in 0..seg_count {
                let a = &bead.vertices[i];
                let b = &bead.vertices[(i + 1) % n];
                segs.push(SegEnv {
                    ax: a.x,
                    ay: a.y,
                    bx: b.x,
                    by: b.y,
                    hw: a.width_mm.max(b.width_mm) / 2.0,
                });
            }
        }
        let seg_grid = SegGrid::build(&segs, min_x, min_y, max_x, max_y);

        let mut solid = Vec::with_capacity(nx * ny);
        let mut covered = Vec::with_capacity(nx * ny);
        let mut double = Vec::with_capacity(nx * ny);
        for iy in 0..ny {
            let py = min_y + (iy as f64 + 0.5) * step;
            for ix in 0..nx {
                let px = min_x + (ix as f64 + 0.5) * step;
                // Even-odd parity over all contours at this z.
                let mut depth = 0usize;
                for (c, bb) in contours.iter().zip(contour_bboxes.iter()) {
                    if c.vertices.len() < 3 {
                        continue;
                    }
                    if px < bb.0 || px > bb.2 || py < bb.1 || py > bb.3 {
                        continue;
                    }
                    if point_in_polygon_vertices(px, py, &c.vertices) {
                        depth += 1;
                    }
                }
                let is_solid = depth % 2 == 1;
                let n_cover = if segs.is_empty() {
                    0
                } else {
                    seg_grid.cover_count(&segs, px, py)
                };
                solid.push(is_solid);
                covered.push(n_cover >= 1);
                double.push(n_cover >= 2);
            }
        }

        let (miss_frac, phantom_frac, double_frac) = grid_audit(&solid, &covered, &double);
        // Solid-only scoring: sparse-only layers (n3 == 0) carry no solid
        // skin, so miss/double coverage fractions are n/a there (sparse
        // infill intentionally under-covers the solid area) and are zeroed,
        // matching the audit_print DS n/a rule (n3 == 0). phantom_frac is
        // retained as computed (extrusion in void stays meaningful for
        // sparse layers). repairs / census_mode unchanged.
        let (miss_frac, double_frac) = if sparse_only {
            (0.0, 0.0)
        } else {
            (miss_frac, double_frac)
        };
        if sparse_only {
            sparse_skipped += 1;
        } else {
            solid_count += 1;
            solid_miss += miss_frac;
            solid_phantom += phantom_frac;
            solid_double += double_frac;
        }
        proofs.push(LayerProof {
            layer_index: layer.layer_index,
            z_top_mm: z_top,
            h_mm,
            miss_frac,
            phantom_frac,
            double_frac,
            repairs: 0,
            census_mode,
        });
    }

    let json = encode_proof_json(&proofs);
    std::fs::write(out_path, &json).unwrap_or_else(|e| {
        eprintln!("error: cannot write {out_path}: {e}");
        std::process::exit(2);
    });

    // Summary totals: means over solid-skin layers only (sparse-only layers
    // contribute zeroed miss/double as n/a and are counted separately).
    let (mut max_miss, mut max_miss_layer) = (0.0f64, 0u32);
    for p in &proofs {
        if p.miss_frac > max_miss {
            max_miss = p.miss_frac;
            max_miss_layer = p.layer_index;
        }
    }
    println!(
        "layers={} solid_layers={} sparse_skipped={} skipped_empty={} census_mode={} out={}",
        proofs.len(),
        solid_count,
        sparse_skipped,
        skipped_empty,
        census_mode,
        out_path
    );
    if solid_count > 0 {
        let n = solid_count as f64;
        let mean_miss = solid_miss / n;
        let mean_phantom = solid_phantom / n;
        let mean_double = solid_double / n;
        println!(
            "solid mean miss={:.4} phantom={:.4} double={:.4} max_miss={:.4} at layer {}",
            mean_miss, mean_phantom, mean_double, max_miss, max_miss_layer
        );
        // Q4 solid gate (docs/audit/Q4_THRESHOLDS.md §2, solid layers only):
        // miss mean < 0.12, double mean < 0.25, phantom mean == 0.0 strict.
        // JSON above is always written unchanged; this gate only sets the
        // exit code / verdict line.
        if mean_miss >= 0.12 || mean_double >= 0.25 || mean_phantom != 0.0 {
            eprintln!(
                "Q4-GATE: FAIL miss={:.4} phantom={:.4} double={:.4} (gates miss<0.12 double<0.25 phantom==0.0)",
                mean_miss, mean_phantom, mean_double
            );
            std::process::exit(1);
        } else {
            println!("Q4-GATE: PASS");
        }
    }
    ExitCode::SUCCESS
}
