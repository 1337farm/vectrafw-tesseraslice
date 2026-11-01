# BROKEN-005 Triage — Random extrusions outside part silhouette

- **Ledger claim**: `docs/development/CLAIMS_LEDGER.md:591-598` — BROKEN-005 (CLAIMED, broken — pending fix).
  > "stray line segments protrude outside the part silhouette. Quantify with `audit_layer`
  > (`outside_hull` / `in_void` per role, all layers via VECTRA_FULL_LAYER_BEADS=1 — CLAIM-033/034):
  > any extrusion midpoint outside all depth-0 contours, or in an even-depth void, is a defect.
  > Fix at the generating pass, not by clipping after the fact."
- **Scope of this file**: read-only triage. No slicing code was modified. No heavy benchy slice was run
  (commands below are quoted for a future session; release-profile benchy is slow — root `Cargo.toml`
  uses `lto="fat", codegen-units=1, panic="abort"`).
- **Status context**: per the 2026-11-01 Verification Addendum (`CLAIMS_LEDGER.md:622,639`),
  `audit_segments_vs_mesh` on benchy reports `SEGMENT-VS-MESH: PASS (116193 segments checked,
  0 model-role violations, 763 non-model segments in air by design)`. So any current strays are
  below detection thresholds or model-specific; the generating-pass fix is still pending.

## 1. Exact code quotes

### 1a. `audit_layer.rs` — 2D parity detector (`outside_hull` vs depth-0, 0.05 boundary guard)

File: `crates/vectra-cli/examples/audit_layer.rs:101-147`:

```rust
// Depth-0 contours are the outermost material outline of every island
// (same depth logic as the print loop above). A bead midpoint counts as
// "outside the hull" only if it is inside NO depth-0 contour — testing
// against the single largest contour gives false positives on
// multi-island models.
let outer_contours: Vec<_> = (0..contours.len())
    .filter(|&i| {
        contours
            .iter()
            .enumerate()
            .filter(|(j, other)| {
                *j != i
                    && contours[i]
                        .vertices
                        .iter()
                        .all(|v| point_in_polygon_vertices(v[0], v[1], &other.vertices))
            })
            .count()
            == 0
    })
    .map(|&i| &contours[i])
    .collect();
```

```rust
// Ignore points on a contour boundary: even-odd parity is undefined there.
let boundary_dist_sq = contours
    .iter()
    .map(|c| min_dist_sq_to_polygon_boundary(mx, my, &c.vertices))
    .fold(f64::MAX, f64::min);
if boundary_dist_sq < 0.05 * 0.05 {
    continue;
}
```

File: `crates/vectra-cli/examples/audit_layer.rs:149-168` (the two counters):

```rust
let depth = contours
    .iter()
    .filter(|c| point_in_polygon_vertices(mx, my, &c.vertices))
    .count();
if depth % 2 == 0 {
    *in_void.entry(bead.role_tag).or_default() += 1;
    // ... example string ...
}

if !outer_contours
    .iter()
    .any(|c| point_in_polygon_vertices(mx, my, &c.vertices))
{
    *outside_hull.entry(bead.role_tag).or_default() += 1;
}
```

Output keys (`audit_layer.rs:185-189`): `extrusion midpoints in expected void` (`in_void`,
even depth) and `extrusion midpoints outside all depth-0 contours` (`outside_hull`).
Per-bead-segment midpoint only (`mx = 0.5*(a.x+b.x)`, `my = 0.5*(a.y+b.y)`), one sample per segment.

### 1b. `audit_segments_vs_mesh.rs` — 3D segment-vs-mesh detector (5-pt, tol, role gate)

File: `crates/vectra-cli/examples/audit_segments_vs_mesh.rs:1-15` (header contract):

```rust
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
```

File: `crates/vectra-cli/examples/audit_segments_vs_mesh.rs:310-334` (5-point sampler):

```rust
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
```

File: `crates/vectra-cli/examples/audit_segments_vs_mesh.rs:287-296` (role gate):

```rust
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
```

File: `crates/vectra-cli/examples/audit_segments_vs_mesh.rs:613-624` (verdict — 0 model-role claim):

```rust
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
```

Supporting constants: `tol` built at lines 362-364
(`(max(outer_w, inner_w))/2 + 0.05 + 1.5*layer_height`); `TIME_BUDGET_S = 40.0` with
stride subsampling (`audit_segments_vs_mesh.rs:53, 452-464` — every k-th segment when
projected runtime exceeds budget); `RAY_EPS_X/Y` nudge (`1e-6 / 7.31e-7`) and `Z_EPS`
(`1e-9`) for the parity ray (`audit_segments_vs_mesh.rs:48-51`).

### 1c. `pipeline.rs` — `clip_layer_beads_to_solid` safety net

File: `crates/tessera-slicer/src/pipeline.rs:1088-1096`:

```rust
/// Clips generated extrusion toolpaths to the solid cross-section after every pass.
/// This is the geometric safety net for narrow engravings and wall offsets that
/// fold into a void or cross an enclosing boundary: only solid material is printed.
fn clip_layer_beads_to_solid(
    &mut self,
    layer_index: u32,
    contours: &[PolygonContour2D],
    depths: &[usize],
) {
```

File: `crates/tessera-slicer/src/pipeline.rs:1115-1124` (role filter + dispatch):

```rust
let tag = bead.role_tag;
let clip = tag.starts_with("Perimeter::")
    || tag.starts_with("Infill::")
    || tag.starts_with("Skin::")
    || tag.starts_with("Ironing::");
if !clip {
    continue;
}

let pieces = clip_bead_with_region(&bead, &region);
```

File: `crates/tessera-slicer/src/pipeline.rs:2033-2035` (call site — after ALL generating passes):

```rust
// Clamp every extrusion path to the actual solid cross-section before DAG
// ordering and spline encoding.
self.clip_layer_beads_to_solid(layer_index, contours, &depths);
```

This sits after the ironing pass (step 9b, lines 2015-2031) and before DAG sort / spline
encoding (step 10, lines 2037+). It clips what the passes already generated; it does not
change what the passes generate.

Supporting mechanism — exact vs sampled split (`pipeline.rs:507-527`):

```rust
/// Ordinary beads use the exact intersection-based split: the boundary crossings
/// give the solid intervals directly, so a short segment costs a handful of probes
/// instead of a full 2^7 subdivision tree. Void-boundary walls keep the sampled
/// walk because their centreline may sit exactly on the contour, where the
/// boundary band needs to resolve the ambiguity.
fn clip_segment_to_solid(
    ...
) {
    if honour_band {
        clip_segment_to_solid_sampled(a, b, region, honour_band, depth, out);
    } else {
        clip_segment_exact(a, b, region, out);
    }
}
```

with `honour_band = bead.role_tag.starts_with("Perimeter::Hole")` only
(`pipeline.rs:574`), and the boundary band itself (`pipeline.rs:188-190, 386-400`):

```rust
/// Boundary band treated as solid during layer clipping, so wall centerlines that sit
/// within a nozzle half-width of a contour survive.
const SOLID_BOUNDARY_EPS_MM: f64 = 0.02;
```

`near_void_boundary` keeps a point within 0.02 mm of a void contour as solid (band
restricted to odd-depth contours via `with_nesting`, `pipeline.rs:359-373`).

## 2. Detector chain

1. **2D parity (`audit_layer`)** — re-slices the raw mesh at the layer's `z_mm`
   (`advance_and_slice` + `stitch_segments_topological_fixed_point`, lines 37-42) and tests
   each bead-segment **midpoint** against even-odd contour parity: even depth → `in_void`,
   inside no depth-0 contour → `outside_hull`. Independent of wall classification; catches
   toolpaths in letter voids or outside the hull. Single-layer, cheap.
2. **3D segment (`audit_segments_vs_mesh`)** — checks every filament segment against the
   **actual STL solid**: 5 samples per segment, each must be inside the mesh (odd-parity
   +Z ray cast on the XY grid) or within `tol` of the surface. Only `Perimeter/Skin/Infill`
   (incl. `Ironing`) fail the gate; adhesion/support/bridge/fin are reported but exempt.
   Whole-model, expensive (release build; ~116k segments on benchy; subsamples past 40 s).
3. **Clip net (`clip_layer_beads_to_solid`)** — not a detector but the in-pipeline safety net:
   after every generating pass, each `Perimeter/Infill/Skin/Ironing` bead is split at contour
   crossings and only solid intervals survive (`clip_bead_with_region` → `clip_segment_exact`
   for ordinary beads, sampled depth-7 walk for `Perimeter::Hole`). Runs before DAG ordering.

Intended flow: clip net removes strays at slice time → 2D audit confirms per-layer parity →
3D audit confirms against the true solid.

## 3. Why each can miss

- **2D boundary guard hides near-line strays.** Any midpoint within 0.05 mm of *any* contour
  boundary is `continue`d before either counter (`audit_layer.rs:141-147`; "even-odd parity
  is undefined there"). A wall loop offset outward by ~half a bead width, a skirt/hull-hugging
  stray, or a short overshoot that lands near the edge is therefore invisible to both
  `in_void` and `outside_hull`. The guard is per-midpoint (not per-segment), so a segment
  that straddles the boundary with its midpoint in the guard band is skipped even if one
  endpoint is clearly outside.
- **Clip net runs after the generating pass and preserves the band.** Per the ledger, the
  fix belongs "at the generating pass, not by clipping after the fact": the clip only trims
  already-generated geometry (call site 2033-2035, after ironing, before DAG). It cannot fix a
  pass that emits a wrong loop (e.g. wall offset folded into a void), it only hides the
  symptom — and only for the four clipped roles. `Adhesion/Support/Bridge/Fin` beads skip
  clipping entirely (the `clip` filter, 1c); `Perimeter::Hole` centerlines on the void contour
  are deliberately preserved by the 0.02 mm `near_void_boundary` band. A stray shorter than
  the band, or classified under an exempt role, passes through untouched. Split fragments also
  become open polylines (`is_closed_loop: false`, `pipeline.rs:623-631`), so clipping can
  convert a closed stray loop into open segments that downstream passes treat differently.
- **3D sampling step + tolerance slack.** Five samples per segment means a spike narrower than
  ~25% of a segment length can fall between samples (endpoints + quarter points only; no
  exact intersection solve like `clip_segment_exact`). `tol = max_wall/2 + 0.05 + 1.5*layer_h`
  (≈0.3–0.5 mm typically) forgives any stray within ~one wall width of the surface — correct
  for walls sitting ON the surface and slope slack, but it also forgives genuine short
  overshoots. Past the 40 s budget the audit checks only every k-th segment (stride), so most
  segments are never examined on large models. Non-model roles are exempt by design, so a
  mis-tagged stray (wrong `role_tag`) is reported but never fails the gate. The 1 nm ray nudge
  and strict `z_int > z` test additionally make grazing/horizontal-face samples parity-fragile
  near triangulated flats.

## 4. Concrete repro steps (no heavy benchy slice; quote for a future session)

All commands from repo root with `export PATH=/home/dan/.cargo/bin:$PATH`. None of these were
run in this triage session. Prefer `--release` only for the audit examples (root `Cargo.toml`
release profile is `lto="fat"`, slow to build — build once, reuse).

**Repro 1 — cube (cheap full-3D baseline; expect PASS, calibrates the chain).**
Small closed solid: 2D audit on a mid layer + full 3D audit (fast on a cube, unlike benchy).

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/calibration_cube.stl 10
cargo run --release -p vectra-cli --example audit_segments_vs_mesh -- tests/fixtures/calibration_cube.stl
```

Expect `outside_hull` / `in_void` empty and `SEGMENT-VS-MESH: PASS ... 0 model-role violations`.
Any violation here means a generating-pass bug on the simplest closed solid, not a tolerance artifact.

**Repro 2 — overhang slope (stresses the tol slope-slack + boundary band).**
`tests/fixtures/generated/overhang_test.stl` has sloped faces where slice-plane z can sit up to
~1 layer height off the surface — exactly what the `1.5*layer_height` slack forgives.

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/generated/overhang_test.stl 5
cargo run --release -p vectra-cli --example audit_segments_vs_mesh -- tests/fixtures/generated/overhang_test.stl
cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/generated/overhang_test.stl 5 > /tmp/opencode/overhang_l5.tsv
```

Look for: 2D `outside_hull` on sloped layers with 3D PASS (stray hidden inside `tol` slack), or
`Perimeter::Hole`-band survivors near the overhang edge. Vary the layer index across the slope.

**Repro 3 — benchy single layers (NO full benchy 3D audit; per-layer 2D only).**
Do NOT run `audit_segments_vs_mesh -- tests/fixtures/3d_benchy.stl` here (116k segments,
slow release build — already PASS per the addendum). Instead audit suspect single layers in 2D
and dump beads for inspection:

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/3d_benchy.stl 100
cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/3d_benchy.stl 42
cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl 100 > /tmp/opencode/benchy_l100.tsv
```

Layer 100 is the `audit_layer` doc example; layer 42 is the multi-island deck region per
`BROKEN-004_TRIAGE.md:12-14` (deck layers 41–45) where stray specks were reported alongside
the solid-layer defect. If `audit_layer` shows `outside_hull`/`in_void` entries on any benchy
layer while the full-3D gate stays PASS, the stray is in one of the blind spots above
(0.05 guard, `tol` slack, stride subsampling, or exempt role) — attach the layer's
`dump_layer` TSV and the exact `audit_layer` example line `(x, y, depth, role)` to the fix task.
