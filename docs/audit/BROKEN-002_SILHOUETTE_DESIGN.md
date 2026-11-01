# BROKEN-002 — Skirt Silhouette Fix: Union-Hull Design

> **DESIGN ONLY.** No code was modified and no slices were run to produce this
> document. All line citations are from reads of the current tree. This is the
> detailed fix design for the triage in `docs/audit/BROKEN-001_SKIRT_TRIAGE.md`
> (section 3); BROKEN-001's `signed_area_mm2 <= 0.0` guard + pipeline depth-0
> pre-filter are the *interim* containment, this document is the *proper* fix.

## 1. Current code (as read)

- `crates/tessera-slicer/src/adhesion.rs:72-118` — `generate_skirt` loops
  **per contour × per loop**: for every contour with
  `signed_area_mm2 > 0.0`, it emits `skirt_loops` beads, each via
  `offset_polygon_contour(contour, skirt_distance + (loop_idx + 0.5) * width, 2.0)`.
  The `signed_area_mm2 <= 0.0` skip (lines 97-99) is the BROKEN-001 interim
  guard; the pipeline call site (`pipeline.rs:1319-1328`) additionally
  pre-filters to `depths[idx] == 0` contours only.
- `crates/tessera-slicer/src/adhesion.rs:204-225` (`generate_brim`; hole
  exclusion at lines 219-225, same sign-guard pattern the skirt guard mirrors)
  — brim skips `signed_area_mm2 <= 0.0` contours so internal channels/cavities
  get no offset ghosts. Any fix must keep this behavior identical.
- `crates/tessera-slicer/src/polygon_clipper.rs` — grep for
  `union|outer_hull|depth` returns **no union / outer-hull helper**. The only
  offset primitive is `offset_polygon_contour` (line 64): a per-contour
  vertex-bisector miter offset (spike clamp via `miter_limit_ratio`, collapse
  prune at `|A| < 0.01 mm²`). It operates on **one contour at a time** and
  knows nothing about sibling contours. There is deliberately no boolean-union
  machinery today (crate is `#![no_std]`, `alloc`-only).
- `crates/tessera-slicer/src/pipeline.rs:67-126` — `classify_contour_nesting`
  assigns even = solid island / odd = void depths (outer hull = depth 0,
  engraved void = depth 1, letter-counter island = depth 2). The skirt call
  site consumes `depths[idx] == 0` only (`pipeline.rs:1319-1328`).

## 2. Why per-contour offset creates inner loops (the defect)

Three distinct ghost sources, all rooted in "offset each contour independently":

1. **Hole contours offset outward into air.** A hole is stored CW
   (negative signed area). `offset_polygon_contour` derives its normal sign
   from `orig_area` (`polygon_clipper.rs:103`), so a *positive* offset on a
   hole contour expands the hole boundary — i.e. it draws a loop **inside the
   void / channel**, floating in air where no part exists. The sign guard
   (`adhesion.rs:97-99`) plus the depth-0 pre-filter currently suppress this
   by skipping holes outright, but that is filtering, not geometry: any future
   caller or any positive-area nested island (depth 2, invisible to the sign
   check) re-opens the hole.
2. **Nested solid islands get their own loops.** A depth-2 contour (e.g. a
   letter counter: solid island inside an engraved void) has *positive* signed
   area, so the sign guard cannot see it. Per-contour offsetting gives it
   `skirt_loops` private loops **inside the parent part's void** — again
   extrusion over air, and a loop count of `(#outer + #nested) × skirt_loops`
   instead of `skirt_loops`. The pipeline depth-0 pre-filter closes this
   today, but only for the skirt path and only at that one call site.
3. **Multi-island layers multiply and collide loops.** With K disjoint depth-0
   islands, per-contour offsetting emits `K × skirt_loops` beads. When two
   islands sit closer than ~`2 × skirt_distance + loops × width`, their offset
   loops **overlap/cross in the gap** — double extrusion, travel through
   already-printed loops, and (at worst) a loop segment cutting across the
   neighboring island's interior. The correct silhouette is the **union hull**:
   offset once, merge, emit only the merged exterior.

Net: per-contour offset answers "a loop around each contour", but the skirt
spec is "loops around the **outer silhouette**". Those coincide only for a
single convex island with no holes — hence BROKEN-002.

## 3. Union-hull algorithm sketch

Goal: `generate_skirt` (and later `generate_brim` outer loops) consume a
**merged exterior polygon set**, then offset *that* — instead of offsetting
each contour and hoping the guards filtered correctly.

```text
inputs:  contours (L0 slice), skirt_distance D, loop count N, bead width W
output:  N closed-loop beads tracing the outer silhouette

1. FILTER  depths = classify_contour_nesting(contours)   // pipeline.rs:67-126
           outer  = { c | depths[c] == 0 }                // drops voids (odd)
                                                     // AND nested islands (depth >= 2)
           // NOTE: depth filter subsumes the signed-area guard: holes are
           // odd-depth by construction. Keep the sign guard as defense-in-depth.

2. OFFSET  for each c in outer:
             base_c = offset_polygon_contour(c, D + 0.5*W, 2.0)  // innermost loop footprint
           // One offset per island, at the *innermost* loop distance only.
           // Outer loops (loop_idx >= 1) are offsets OF THE MERGED HULL (step 4),
           // not re-offsets of each island — this bounds drift and guarantees nesting.

3. MERGE   hull = union_all(base_c)                       // the missing primitive ( §3.1 )
           // Postcondition: hull loops are pairwise non-overlapping exteriors.
           // Holes of the union (islands fully enclosing a gap) are discarded —
           // a skirt never traces an interior boundary.

4. EXPAND  for loop_idx in 0..N:
             bead[loop_idx] = offset_polygon_contour(hull, loop_idx * W, 2.0)
           // loop 0 IS the merged hull; each further loop is one bead-width out.
           // Offsetting an already-merged exterior cannot recreate inner loops.

5. EMIT   close each bead loop; tag `Adhesion::Skirt` (unchanged downstream).
```

### 3.1 `union_all` under `no_std` — two candidate implementations

No union helper exists today, and pulling in a clipping library violates the
`no_std` + `alloc`-only constraint. Two options, cheapest first:

- **Option A — bbox-chaining (recommended for the fix).** Compute each
  `base_c` bbox expanded by `W`; greedily chain overlapping boxes into groups;
  per group, emit the **convex/bbox hull expanded to cover members** as the
  merged loop. O(K²) bbox tests, zero new geometry code, all existing
  utilities (`offset_polygon_contour` for the final expand). Slightly
  conservative (extra skirt area inside concave notches between chained
  islands) — acceptable for a purge/leveling structure that never touches the
  part. Falls back to per-island loops automatically when no boxes overlap
  (the common multi-part plate case is unchanged).
- **Option B — segment-intersection union.** Reuse the bridge/infill segment
  sampling style: walk `base_c` edges, keep segments outside all other
  `base_d`, stitch survivors at intersection points into exterior loops
  (even-odd test via existing `point_in_polygon_vertices`). Exact silhouette,
  but genuinely new planar-graph code needing its own test battery
  (degenerate tangencies, shared edges). Defer unless Option A prints
  measurably wasteful skirts on the multi-island fixture.

Either way the primitive lives in `polygon_clipper.rs` next to
`offset_polygon_contour` (same `no_std` discipline, `f64` host math), takes
`&[PolygonContour2D] -> Vec<PolygonContour2D>`, and is unit-tested with the
three fixtures in §5 *before* `generate_skirt` is rewired to call it.

### 3.2 What stays untouched

- The `signed_area_mm2 <= 0.0` guards in `generate_skirt` / `generate_brim`
  remain as defense-in-depth (a hole passed directly must still yield nothing).
- `generate_brim` keeps raw contours until the skirt path proves the hull in
  production; brim's interior-cull (`adhesion.rs:236-239`) and mouse-ear
  deflection are orthogonal and unaffected.
- Raft (bbox path, `adhesion.rs:299-320`) already operates on the whole-layer
  bbox — no change needed.

## 4. Multi-board / multi-island tight-outline rule

"Multi-board" = one L0 carrying several disjoint depth-0 islands (multi-part
plate, or one model with separated feet). The rule the fix implements:

- **Default: per-island loops** (today's visual behavior when islands are far
  apart). Each island's `base_c` becomes its own hull member; loop count per
  island is exactly `N`. No regression for normal plates.
- **Merge into a single hull iff** any two islands' innermost footprints
  (`base_c`, i.e. already at `D + 0.5W`) overlap or come within one bead width
  `W` of each other (bbox-chain link in Option A). Rationale: their skirt
  loops would otherwise print on top of each other or bridge the gap with
  crossing extrusions; a single enclosing loop uses less filament and cannot
  collide. The merged loop must still clear **every** island by ≥ `D`
  (guaranteed: merge inputs are already offset by `D + 0.5W`, and merge only
  ever grows the exterior).
- **Never merge across hole boundaries**: union holes are discarded, never
  traced — the single-hull case encloses islands, it does not thread through
  their voids.
- **Tight-outline corollary**: when merged, outer loops (`loop_idx ≥ 1`)
  expand from the merged hull, so inter-island notches fill from the inside
  out and the outermost loop stays a simple exterior. Per-island loops keep
  today's concentric-nesting property trivially.

## 5. Three-step verification (quoted — NOT run; no benchy)

Small fixtures only (`tests/fixtures/generated/`); no
`tests/fixtures/3d_benchy.stl` run was performed or is required. Expected
invariant at each step: exactly `skirt_loops` closed `Adhesion::Skirt` beads
on L0, zero skirt vertices inside any part contour or void, and identical
`audit_layer` parity before/after (part geometry untouched — only adhesion
loops move).

- **Step 1 — solid cube (baseline, no holes/islands):**
  `cargo run -p vectra-cli --example dump_layer -- tests/fixtures/generated/cube_20mm.stl 0`
  then
  `cargo run -p vectra-cli --example audit_layer -- tests/fixtures/generated/cube_20mm.stl 0`.
  Expect L0 skirt bead count `== skirt_loops`, all loops strictly outside the
  cube outline by `≥ skirt_distance_mm`; `audit_layer` parity clean. Guards
  against regressions on the trivial case the current code already handles.
- **Step 2 — holed part (inner-loop regression test):**
  `cargo run -p vectra-cli --example dump_layer -- tests/fixtures/generated/hole_test.stl 0`
  then
  `cargo run -p vectra-cli --example audit_layer -- tests/fixtures/generated/hole_test.stl 0`.
  Expect skirt bead count `== skirt_loops` (today: same via guards — the fix
  must not change the count), **zero** skirt vertices inside the hole void
  (point-in-polygon of each skirt vertex against the hole contour), and no
  loop whose bbox is contained in the part bbox minus margin (the ghost-loop
  signature). This is the test the depth-2 nested-island case extends: craft
  or reuse a counter-island fixture and repeat.
- **Step 3 — multi-island plate (merge-rule test):**
  `cargo run -p vectra-cli --example dump_layer -- tests/fixtures/generated/multi_island_test.stl 0`
  then
  `cargo run -p vectra-cli --example audit_layer -- tests/fixtures/generated/multi_island_test.stl 0`.
  Expect per-island loops when islands are far apart (`K × skirt_loops`
  beads, pairwise non-intersecting), collapsing toward fewer merged loops
  only when footprints come within `W` (Option A chaining). No skirt segment
  may intrude into any island interior (`polyline_intrudes_into` semantics,
  `pipeline.rs:128-...`); `audit_layer` parity clean.

Gate before claiming the fix (per `AGENTS.md`): full
`cargo test -p tessera-slicer -p vectra-cli -p vectra-core -p vectra-motion`
plus the three quoted fixture audits above. Benchy audits (`audit_print`,
`audit_segments_vs_mesh`) are unchanged in scope — part toolpaths are
untouched by this fix — but re-run them as the standing gate requires.
