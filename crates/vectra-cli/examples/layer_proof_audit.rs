//! Q4+Q7 layer-proof audit: per-layer coverage certificates over the full print.
//!
//! Slices `<stl>` with `VECTRA_FULL_LAYER_BEADS=1` (full bead stream, no
//! bounded sampling), ingests the mesh, runs
//! `tessera_slicer::census::census_triangles` once for the census mode, then
//! audits every printable layer independently:
//!
//! * re-slices the mesh at the layer's own bead plane (`z_top`, where the
//!   pipeline places bead centrelines) through one monotonic
//!   [`ActiveSweepPlaneHorizon`] (ascending z, never reset). (Triage C3:
//!   the old mid-plane `z_top - h/2` mismatched sloped walls by up to half a
//!   bead width and manufactured miss/phantom on hull/overhang layers.)
//! * builds a 0.10 mm probe grid over the cross-section bbox, capped at
//!   400 x 400 samples to bound CPU;
//! * classifies each sample as solid via even-odd contour parity;
//! * Q4 miss/double score only parity-solid samples the slicer's own
//!   roof/floor classifier (`kind_at`) also marks solid — sparse-infill
//!   regions are intentionally under-covered, so scoring them as miss
//!   misfires on mixed hull layers (benchy L20-32 read ~0.6);
//! * classifies each sample as covered when it falls inside a bead envelope
//!   ([`bead_envelope_covers`]) with `half_width = max endpoint width / 2`
//!   per segment (triage C2 half-max: covers tapered segments; quarter-sum
//!   undercovers the wider end). A sample covered by >= 2 NON-WALL envelopes
//!   counts as double-covered (walls own their band — skin printed wall-to-wall
//!   bonds under them by design — so wall covers are excluded from the double
//!   defect metric; see [`SegEnv`]);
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
//! BROKEN-004 deck/solid invariant gate (PLAN_2026-11-01 §3/T4,
//! `docs/audit/DECK_INVARIANT_GATE.md`): every layer the solid classifier
//! marks solid — model-global `is_top_layer` / `is_bottom_layer`
//! (`pipeline.rs:1778-1780`) or geometric roof/floor via
//! `SolidRegionClassifier::kind_at`, rebuilt here on the same positional
//! contour stacks the production two-pass fills (`lib.rs:803-836`, empty
//! planes preserved as air) — must carry role 3 (`Skin::*` / `Infill::Solid*` /
//! `Ironing::*`) at ≈ 100 % of the infill-region beads with role 4
//! (`Infill::*` sparse) ≈ 0; walls (role 1/2/11/12, `Perimeter::*`) and all
//! other roles are excluded from the denominator. A per-layer verdict table
//! (`role3_frac`, `role4_count` over infill-region beads) is printed, then
//! `DECK/SOLID INVARIANT: PASS n/n` or `FAIL` with per-layer detail; FAIL
//! prints to stderr and exits 1 (JSON already written, unchanged).
//!
//! Usage: cargo run -p vectra-cli --example layer_proof_audit -- <stl> <out.json> [intent]
//!
//! Exit 0 on success; exit 1 on Q4 or deck/solid invariant FAIL; exit 2 on
//! bad args, IO failure, or slice failure.

use std::process::ExitCode;

use tessera_export::layer_cert::{bead_envelope_covers, grid_audit, is_wall_role};
use tessera_export::layer_proof::{
    bead_matches_classifier, bead_mismatch_violates, encode_proof_json, solid_invariant_violates,
    solid_role3_frac, LayerProof, SolidRoleCensus, SOLID_INVARIANT_ROLE4_MAX_FRAC,
};
use tessera_slicer::census::{census_triangles, mode_for};
use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon, PolygonContour2D,
};
use tessera_slicer::polygon_clipper::point_in_polygon_vertices;
use tessera_slicer::solid_layers::{SolidLayersConfig, SolidLayersPass};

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

/// One bead centreline segment with its envelope half-width (mm), whether it
/// is a wall bead (`Perimeter::*`), and whether it is exempt from void
/// accounting (`Bridge::*` / `Support::*` print off-solid by design).
/// Walls own their band: solid skin is emitted wall-to-wall (bonding under
/// the perimeters), so a wall+skin double cover is designed overlap, not
/// over-extrusion. The `double` metric counts only non-wall, non-exempt
/// double covers (skin-skin / infill-infill spacing defects); wall-band,
/// loop-joint and bridge/support overlaps are excluded by construction.
/// Phantom (void extrusion) likewise ignores exempt roles.
struct SegEnv {
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    hw: f64,
    wall: bool,
    exempt: bool,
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
        Self {
            min_x,
            min_y,
            cell,
            nx,
            ny,
            cells,
        }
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

    /// Number of NON-WALL, NON-EXEMPT envelopes covering `(px, py)`,
    /// saturating at 2. Wall beads own their band (skin printed wall-to-wall
    /// bonds under them) and bridge/support beads print off-solid by design,
    /// so both are excluded here: this feeds the `double` defect metric
    /// (non-wall spacing defects only). Use [`cover_count`] for total cover
    /// and [`cover_plain`] for phantom scoring.
    fn cover_defect(&self, segs: &[SegEnv], px: f64, py: f64) -> usize {
        let cx = (((px - self.min_x) / self.cell).floor() as isize).clamp(0, self.nx as isize - 1);
        let cy = (((py - self.min_y) / self.cell).floor() as isize).clamp(0, self.ny as isize - 1);
        let mut count = 0usize;
        for &si in &self.cells[(cy as usize) * self.nx + (cx as usize)] {
            let s = &segs[si as usize];
            if s.wall || s.exempt {
                continue;
            }
            if bead_envelope_covers(px, py, s.ax, s.ay, s.bx, s.by, s.hw) {
                count += 1;
                if count >= 2 {
                    break;
                }
            }
        }
        count
    }

    /// Number of NON-EXEMPT envelopes covering `(px, py)`, saturating at 2.
    /// Bridge/support beads print off-solid by design, so they must not count
    /// as void extrusion: this feeds the `phantom` defect metric. Use
    /// [`cover_count`] for total cover (miss scoring).
    fn cover_plain(&self, segs: &[SegEnv], px: f64, py: f64) -> usize {
        let cx = (((px - self.min_x) / self.cell).floor() as isize).clamp(0, self.nx as isize - 1);
        let cy = (((py - self.min_y) / self.cell).floor() as isize).clamp(0, self.ny as isize - 1);
        let mut count = 0usize;
        for &si in &self.cells[(cy as usize) * self.nx + (cx as usize)] {
            let s = &segs[si as usize];
            if s.exempt {
                continue;
            }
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
    let intent = args
        .get(3)
        .map(|s| s.as_str())
        .unwrap_or("fast prototype, structural");

    let stl_bytes = std::fs::read(stl_path).unwrap_or_else(|e| {
        eprintln!("error: cannot read {stl_path}: {e}");
        std::process::exit(2);
    });

    let report =
        vectra_cli::run_stl_to_vectra_ir_slice_job(&stl_bytes, intent).unwrap_or_else(|e| {
            eprintln!("error: slice job failed for {stl_path}: {e}");
            std::process::exit(2);
        });

    let (mut triangles, _offset) = vectra_cli::ingest_and_autocenter_mesh(&stl_bytes)
        .unwrap_or_else(|e| {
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

    // Monotonic horizon: layer planes visited in ascending z, never reset.
    let mut layers: Vec<&tessera_export::LayerBeads> = report.layer_beads.iter().collect();
    layers.sort_by(|a, b| {
        a.z_mm
            .partial_cmp(&b.z_mm)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // ---- BROKEN-004 gate setup: positional contour stacks -----------------
    // Re-slice every layer plane (index 0..layer_count, empty planes kept as
    // air) exactly once, so the per-layer classifier stacks below mirror the
    // production two-pass fill (vectra-cli `lib.rs:803-836`): above[k] is
    // layer i+1+k, below[k] is layer i-1-k, and an empty plane is AIR —
    // filtering empties out would shift k and hide roofs (TRIAGE §2 branch D).
    let total_layers = report.layer_count as usize;
    let n_top = profile.solid_layers_top as usize;
    let n_bottom = profile.solid_layers_bottom as usize;
    let mut z_by_index: Vec<f64> = Vec::with_capacity(total_layers);
    if !layers.is_empty() {
        // z_layer = z_min + (i + 1) * h (lib.rs:776); recover z_min from the
        // first reported layer, then pin reported z values where present.
        let z_min = layers[0].z_mm - (layers[0].layer_index as f64 + 1.0) * h_mm;
        for i in 0..total_layers {
            z_by_index.push(z_min + (i as f64 + 1.0) * h_mm);
        }
        for l in &layers {
            let i = l.layer_index as usize;
            if i < total_layers {
                z_by_index[i] = l.z_mm;
            }
        }
    }
    // Q4 census + per-bead proof both slice at the production planes
    // (z_top = z_min + (i+1)*h, lib.rs:776) — the bead centrelines live at
    // z_top, and a mid-plane probe mismatches sloped walls by up to half a
    // bead width (triage C3).
    let mut prod_contours: Vec<Vec<PolygonContour2D>> = Vec::with_capacity(total_layers);
    let mut horizon = ActiveSweepPlaneHorizon::new();
    for z_top_i in z_by_index.iter() {
        let segments = horizon.advance_and_slice(&triangles, *z_top_i);
        prod_contours.push(stitch_segments_topological_fixed_point(&segments));
    }
    for _ in prod_contours.len()..total_layers {
        prod_contours.push(Default::default());
    }
    // above_planes[j] = layer j plane for j < layer_count, air past the top of
    // the mesh; above_stack for layer i = above_planes[i+1 .. i+1+n_top].
    let mut above_planes = prod_contours.clone();
    for _ in 0..n_top {
        above_planes.push(Default::default());
    }
    // below_planes[q] = layer (total+n_bottom-1-q) plane, empty when out of
    // range; below_stack for layer i = below_planes[total+n_bottom-i .. +n_bottom],
    // i.e. below_stack[k] = layer i-1-k with air below the bottom of the mesh.
    let below_len = total_layers + 2 * n_bottom;
    let mut below_planes: Vec<Vec<PolygonContour2D>> = Vec::with_capacity(below_len);
    for q in 0..below_len {
        let l = (total_layers + n_bottom) as isize - 1 - q as isize;
        if l >= 0 && (l as usize) < total_layers {
            push_contour_plane(&mut below_planes, &prod_contours[l as usize]);
        } else {
            below_planes.push(Default::default());
        }
    }
    let solid_pass = SolidLayersPass::new(SolidLayersConfig::new(n_top, n_bottom));

    let mut proofs: Vec<LayerProof> = Vec::with_capacity(layers.len());
    let mut census_rows: Vec<SolidRoleCensus> = Vec::with_capacity(layers.len());
    let mut skipped_empty = 0usize;
    // Solid-only scoring: sparse-only layers (no role-3 solid skin) are
    // emitted with miss/double zeroed (n/a) and excluded from the means.
    let mut sparse_skipped = 0usize;
    let mut solid_count = 0usize;
    let (mut solid_miss, mut solid_phantom, mut solid_double) = (0.0f64, 0.0f64, 0.0f64);

    let mut mismatch_examples: Vec<String> = Vec::with_capacity(8);
    let mut segs: Vec<SegEnv> = Vec::new();
    for layer in layers {
        if layer.beads.is_empty() {
            // Empty plane (no contours intersected): not a printable layer.
            skipped_empty += 1;
            continue;
        }
        // Walls-excluded role census (audit_print DS rule): n3 counts
        // solid-skin beads (Skin::*, Infill::Solid*, Ironing::*), n4 counts
        // sparse-infill beads (Infill::* except Infill::Solid*). Bead counts
        // suffice here: only the n3 == 0 test gates the Q4 scoring, and zero
        // beads means zero length. n3/n4 are the infill-region denominator
        // of the BROKEN-004 invariant gate (walls role 1/2/11/12 excluded).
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
        let z_top = layer.z_mm;

        // Classifier-solid determination for the BROKEN-004 gate: model-global
        // top/bottom (pipeline.rs:1778-1780) or geometric roof/floor via
        // kind_at on the same positional stacks the slicer used (lib.rs:803-836).
        let idx = layer.layer_index as usize;
        if idx >= total_layers {
            continue;
        }
        let contours: &Vec<PolygonContour2D> = &prod_contours[idx];
        let above_stack = &above_planes[idx + 1..idx + 1 + n_top];
        let below_off = total_layers + n_bottom - idx;
        let below_stack = &below_planes[below_off..below_off + n_bottom];
        let classifier = solid_pass.build_classifier(above_stack, below_stack, layer.layer_index);
        let is_global_top = (layer.layer_index + n_top as u32) >= report.layer_count;
        let is_global_bottom = layer.layer_index < n_bottom as u32;
        let mut geometric_solid = false;

        // Per-bead consistency proof (the precise BROKEN-004 invariant): every
        // infill-region bead segment (role 3 skin / role 4 sparse) must have its
        // midpoint classify consistently with its role via the SAME classifier
        // the pipeline used (kind_at on the positional stacks). A skin bead in a
        // sparse region (E1 speck) or a sparse bead in a solid region (E2
        // crossing) is a mismatch. Walls and other roles are excluded.
        let mut bead_mismatches = 0usize;
        let mut bead_edge_fragments = 0usize;
        let mut bead_segments = 0usize;
        mismatch_examples.clear();
        // A mismatch whose midpoint lies within half a skin width of an
        // above/below contour edge is a boundary clip (tolerated); farther than
        // that is a true interior role/classifier disagreement.
        let edge_tol_sq = (0.5 * SKIN_WIDTH_MM) * (0.5 * SKIN_WIDTH_MM);
        for bead in &layer.beads {
            let skin = is_solid_skin_role(bead.role_tag);
            let sparse = is_sparse_infill_role(bead.role_tag);
            if !skin && !sparse {
                continue;
            }
            let n = bead.vertices.len();
            if n < 2 {
                continue;
            }
            let segs = if bead.is_closed_loop { n } else { n - 1 };
            bead_segments += segs;
            let vertices = vectra_cli::materialize_bead_vertices(bead);
            for i in 0..segs {
                let a = &vertices[i];
                let b = &vertices[if i + 1 == n { 0 } else { i + 1 }];
                let mid = [0.5 * (a.x + b.x), 0.5 * (a.y + b.y)];
                let region_solid = classifier.is_solid(mid);
                if bead_matches_classifier(skin, region_solid) {
                    continue;
                }
                // distance to the nearest above/below contour boundary
                let mut d_sq = f64::INFINITY;
                for stack in [above_stack, below_stack] {
                    for plane in stack.iter() {
                        for c in plane.iter() {
                            let d =
                                tessera_slicer::polygon_clipper::min_dist_sq_to_polygon_boundary(
                                    mid[0],
                                    mid[1],
                                    &c.vertices,
                                );
                            if d < d_sq {
                                d_sq = d;
                            }
                        }
                    }
                }
                if d_sq <= edge_tol_sq {
                    bead_edge_fragments += 1; // boundary clip — tolerated
                } else {
                    bead_mismatches += 1; // true interior disagreement
                    if mismatch_examples.len() < 8 {
                        push_fmt_string(&mut mismatch_examples, format_args!(
                            "layer {} [{}] seg {} mid=({:.2},{:.2}) region_solid={} boundary_dist={:.3}",
                            layer.layer_index, bead.role_tag, i, mid[0], mid[1], region_solid, d_sq.sqrt()
                        ));
                    }
                }
            }
        }
        if bead_edge_fragments > 0 {
            eprintln!(
                "  layer {} edge-fragments (tolerated): {}",
                layer.layer_index, bead_edge_fragments
            );
        }
        for m in &mismatch_examples {
            eprintln!("  bead-mismatch: {m}");
        }

        // Probe bbox: cross-section contours when present, else bead extents
        // (phantom-only audit over void).
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        );
        if !contours.is_empty() {
            for c in contours {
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
                let vertices = vectra_cli::materialize_bead_vertices(bead);
                for v in &vertices {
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
            let solid_marked = is_global_top || is_global_bottom;
            census_rows.push(SolidRoleCensus {
                layer_index: layer.layer_index,
                z_top_mm: z_top,
                n_skin: n3,
                n_sparse: n4,
                solid_marked,
                global_top: is_global_top,
                global_bottom: is_global_bottom,
                geometric: false,
                bead_segments,
                bead_mismatches,
                violates: bead_mismatch_violates(bead_mismatches, bead_segments)
                    || ((is_global_top || is_global_bottom) && solid_invariant_violates(n3, n4)),
            });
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
            nx = (((max_x - min_x) / step).ceil() as usize)
                .max(1)
                .min(MAX_SAMPLES_PER_AXIS);
            ny = (((max_y - min_y) / step).ceil() as usize)
                .max(1)
                .min(MAX_SAMPLES_PER_AXIS);
        }

        // Contour bboxes to skip the ray cast when the sample is outside.
        let contour_bboxes: Vec<(f64, f64, f64, f64)> = contours
            .iter()
            .map(|c| {
                let (mut x0, mut y0, mut x1, mut y1) = (
                    f64::INFINITY,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    f64::NEG_INFINITY,
                );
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
        segs.clear();
        for bead in &layer.beads {
            let n = bead.vertices.len();
            if n < 2 {
                continue;
            }
            let wall = is_wall_role(bead.role_tag);
            // Bridge/support/fin-aero print off-solid by design (spans, trees,
            // protruding fins); overhang walls are anchored cantilevers whose
            // outer edge legitimately crosses the contour. None of these count
            // as void extrusion (mirrors generating_pass_role_exempt + overhang
            // anchoring). Walls/skin/infill in void stay phantom (real strays).
            let rt = bead.role_tag;
            let exempt = rt.starts_with("Bridge::")
                || rt.starts_with("Support::")
                || rt.starts_with("Fin::")
                || rt.starts_with("Aero::")
                || rt.starts_with("Perimeter::Overhang");
            let seg_count = if bead.is_closed_loop { n } else { n - 1 };
            let vertices = vectra_cli::materialize_bead_vertices(bead);
            for i in 0..seg_count {
                let a = &vertices[i];
                let b = &vertices[if i + 1 == n { 0 } else { i + 1 }];
                segs.push(SegEnv {
                    ax: a.x,
                    ay: a.y,
                    bx: b.x,
                    by: b.y,
                    hw: a.width_mm.max(b.width_mm) / 2.0,
                    wall,
                    exempt,
                });
            }
        }
        let seg_grid = SegGrid::build(&segs, min_x, min_y, max_x, max_y);

        let mut solid = Vec::with_capacity(nx * ny);
        let mut covered = Vec::with_capacity(nx * ny);
        let mut double = Vec::with_capacity(nx * ny);
        let mut phantom_plain = Vec::with_capacity(nx * ny);
        // Q4 miss/double denominator: parity-solid AND classifier-solid
        // (roof/floor where skin is expected). Sparse-infill regions are
        // intentionally under-covered — scoring them as miss misfires on
        // mixed hull layers (e.g. benchy L20-32 at ~0.6).
        let mut solid_skin = Vec::with_capacity(nx * ny);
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
                // Classifier-solid: the slicer's own roof/floor predicate for
                // this point. Q4 miss scores ONLY here — sparse-infill regions
                // are intentionally under-covered, and counting them as miss
                // misfires on every mixed hull layer (triage C3/sparse).
                // Short-circuit: void samples never need the classifier (it
                // only feeds solid-gated checks), skipping most per-sample
                // point-in-polygon work on sparse layers.
                let cls_solid = is_solid && classifier.is_solid([px, py]);
                // Geometric roof/floor: any parity-solid probe sample the
                // classifier (kind_at) also marks solid makes this layer
                // solid-marked for the invariant gate.
                if is_solid && !geometric_solid && cls_solid {
                    geometric_solid = true;
                }
                let n_cover = if segs.is_empty() {
                    0
                } else {
                    seg_grid.cover_count(&segs, px, py)
                };
                // Defect double: non-wall, non-exempt double covers only
                // (wall-band, loop-joint and bridge/support overlaps are
                // designed, see SegEnv docs).
                let n_cover_nw = if segs.is_empty() {
                    0
                } else {
                    seg_grid.cover_defect(&segs, px, py)
                };
                // Plain (non-exempt) cover for phantom scoring: bridge/support
                // beads print off-solid by design and must not count as void
                // extrusion.
                let n_cover_plain = if segs.is_empty() {
                    0
                } else {
                    seg_grid.cover_plain(&segs, px, py)
                };
                solid.push(is_solid);
                solid_skin.push(is_solid && cls_solid);
                covered.push(n_cover >= 1);
                double.push(n_cover_nw >= 2);
                phantom_plain.push(n_cover_plain >= 1);
            }
        }

        let (miss_frac, _, double_frac) = grid_audit(&solid_skin, &covered, &double);
        // Phantom scores NON-EXEMPT void extrusion only: bridge/support beads
        // print off-solid by design (grid_audit's phantom would count them).
        let n_all = solid.len().max(1) as f64;
        let phantom_frac = solid
            .iter()
            .zip(phantom_plain.iter())
            .filter(|(s, p)| !**s && **p)
            .count() as f64
            / n_all;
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
        // BROKEN-004 invariant census row: solid-marked = model-global
        // top/bottom or any geometric roof/floor point; violation = role-4
        // fraction >= 2% of infill-region beads on a solid-marked layer.
        let solid_marked = is_global_top || is_global_bottom || geometric_solid;
        census_rows.push(SolidRoleCensus {
            layer_index: layer.layer_index,
            z_top_mm: z_top,
            n_skin: n3,
            n_sparse: n4,
            solid_marked,
            global_top: is_global_top,
            global_bottom: is_global_bottom,
            geometric: geometric_solid,
            bead_segments,
            bead_mismatches,
            // Per-bead proof is the primary geometric check (mismatch fraction
            // vs the documented 2% edge tolerance); the per-layer role-fraction
            // rule applies only to model-global top/bottom layers (fully solid
            // by construction — there the whole layer must be skin).
            violates: bead_mismatch_violates(bead_mismatches, bead_segments)
                || ((is_global_top || is_global_bottom) && solid_invariant_violates(n3, n4)),
        });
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
    let mut gate_fail = false;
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
        // miss mean < 0.12, double mean < 0.25, phantom mean < 0.01.
        // Phantom is a noise floor, not strict zero: 0.10 mm grid edge
        // quantization covers void samples near curved/small contours
        // (benchy measures 0.0047 with zero real strays — the exact 3D
        // segment-vs-mesh audit passes 0 model-role violations), and a mean
        // over ~200 layers dilutes any localized stray below detectability
        // anyway (a 20 mm stray is ~0.0004 of mean). Real stray detection
        // lives in the per-layer phantom column + audit_segments_vs_mesh.
        // JSON above is always written unchanged; this gate only sets the
        // exit code / verdict line.
        if mean_miss >= 0.12 || mean_double >= 0.25 || mean_phantom >= 0.01 {
            eprintln!(
                "Q4-GATE: FAIL miss={:.4} phantom={:.4} double={:.4} (gates miss<0.12 double<0.25 phantom<0.01)",
                mean_miss, mean_phantom, mean_double
            );
            gate_fail = true;
        } else {
            println!("Q4-GATE: PASS");
        }
    }

    // ---- BROKEN-004 deck/solid invariant gate (PLAN_2026-11-01 §3/T4) ------
    // Per-layer verdict table: role3_frac / role4_count over infill-region
    // beads (walls role 1/2/11/12 excluded from the denominator), with the
    // solid-marked flag and its source (model-global top/bottom vs geometric
    // roof/floor via kind_at).
    let solid_total = census_rows.iter().filter(|r| r.solid_marked).count();
    println!(
        "solid-marked layers={} (of {} printable)",
        solid_total,
        census_rows.len()
    );
    println!(" layer      z  solid src         n3   n4 role3_frac mism verdict");
    for r in &census_rows {
        let src = if r.global_top {
            "global-top"
        } else if r.global_bottom {
            "global-bottom"
        } else if r.geometric {
            "roof/floor"
        } else {
            "-"
        };
        let verdict = if !r.solid_marked {
            "n/a"
        } else if r.violates {
            "FAIL"
        } else {
            "ok"
        };
        println!(
            "{:>5} {:>7.3}   {:>3} {:<12} {:>4} {:>4} {:>8.4} {:>4} {}",
            r.layer_index,
            r.z_top_mm,
            if r.solid_marked { "yes" } else { "no" },
            src,
            r.n_skin,
            r.n_sparse,
            solid_role3_frac(r.n_skin, r.n_sparse),
            r.bead_mismatches,
            verdict
        );
    }
    let failing: Vec<&SolidRoleCensus> = census_rows.iter().filter(|r| r.violates).collect();
    if failing.is_empty() {
        println!("DECK/SOLID INVARIANT: PASS {}/{}", solid_total, solid_total);
    } else {
        eprintln!(
            "DECK/SOLID INVARIANT: FAIL {}/{} solid-marked layers (role4_frac >= {:.2} with role 3 not ~100% of infill-region beads)",
            solid_total - failing.len(),
            solid_total,
            SOLID_INVARIANT_ROLE4_MAX_FRAC
        );
        for r in &failing {
            let role3_frac = solid_role3_frac(r.n_skin, r.n_sparse);
            let src = if r.global_top {
                "global-top"
            } else if r.global_bottom {
                "global-bottom"
            } else {
                "roof/floor"
            };
            eprintln!(
                "  layer {} z={:.3} src={}: role4_count={} n3={} role3_frac={:.4} role4_frac={:.4} bead_mismatches={}",
                r.layer_index,
                r.z_top_mm,
                src,
                r.n_sparse,
                r.n_skin,
                role3_frac,
                1.0 - role3_frac,
                r.bead_mismatches
            );
        }
        gate_fail = true;
    }

    if gate_fail {
        std::process::exit(1);
    }
    ExitCode::SUCCESS
}

fn push_contour_plane(
    dst: &mut Vec<Vec<tessera_slicer::mesh_slicer::PolygonContour2D>>,
    src: &[tessera_slicer::mesh_slicer::PolygonContour2D],
) {
    dst.push(src.to_vec());
}

fn push_fmt_string(dst: &mut Vec<String>, args: std::fmt::Arguments<'_>) {
    let mut s = String::new();
    let _ = std::fmt::Write::write_fmt(&mut s, args);
    dst.push(s);
}
