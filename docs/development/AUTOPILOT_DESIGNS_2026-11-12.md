# Autopilot Designs 2026-11-12

> *md5 note (CLAIM-965): the md5 quoted here was the pin on this document's date. CLAIM-924 (`0682718`) has since moved the canonical benchy slice, so the current pin is `5b1323c7…` — see docs/README.md. The measurements below stand; they were taken against the then-canonical slice.*
<!-- md5-note: benchy cube -->

Implementation-ready designs for the autopilot queue in `AUTOPILOT_PLAN_2026-11-12.md`, at owner decision level from CLAIM-280: the bridge scan is the picked target, deterministic parallelism is dropped (single-core deployment target), and Q1 (incremental CRC) is deprioritized. Every design here must be byte-identical unless explicitly marked as a documented output change, and every timing claim must come from `--release` builds only (CLAIM-278 addendum 4: dev-profile numbers overstate stages and can invert verdicts).

Reference state: HEAD `edf8a60eec5b` (2026-11-12). Release instrumented benchy total 524.5 ms: contour stitching 160.4 ms (30.6%), bridge spans the next largest stage, spline encoding 82.8 ms. Contour stitching is owned by CLAIM-278 (Buffy); this file does not re-specify it.

## D1 (P1): bridge chord parity-constant skip, exact and byte-identical

### Target

`collect_bridge_spans_indexed` in `crates/tessera-slicer/src/bridging.rs` (chord sample loop around lines 578..613): the per-sample call `prev_parity.point_in_solid_parity(pt)` costs ~1.3 M queries per benchy slice (roughly 506 probe chords x scanlines x ~17 samples) and is the bulk of the bridge stage (207.45 ms in the dev instrumented run, CLAIM-278 addendum 3; release share pending re-measure).

### Key fact that makes the skip exact

A returned span requires at least one parity flip along the chord, and a parity flip requires the chord segment to cross a previous-layer contour edge. Proof sketch: `point_in_solid_parity` computes the even-odd in/out parity of the point set bounded by the previous layer's contours. For points not on any edge, that parity is a well-defined function whose discontinuity set is exactly the union of the edges. So for two off-edge points, the parities differ only if the open segment between them crosses an edge an odd number of times. (Concern about a shared vertex strictly between the two sample points, off to one side: a consistent half-open endpoint rule toggles both incident edges together when the sweep y passes the vertex, so the ray count changes by 0 or 2, never 1. The property test below pins this.)

Consequence, stronger than the whole-island attempts already tried and reverted: if no previous-layer edge crosses the closed chord segment, then parity is constant along the whole closed chord, and a constant-parity chord emits zero spans in the existing state machine (constant `supported` never produces the `supported && in_void` transition; constant `!supported` enters void at the first sample and never exits). So the entire fine-sampling loop can be skipped, not just de-duplicated.

### Implementation

1. New method on `ContourParityIndex` (same file, struct at ~:35, fields `edges`, `band_min_y`, `band_h`, `bands`):

   ```rust
   /// Some(p) if the closed segment p0..p1 provably crosses no indexed edge
   /// (parity constant along it); None if any edge crosses or comes
   /// near-degenerately close (caller must fall back to full sampling).
   pub(crate) fn chord_parity_is_constant(&self, p0: [f64; 2], p1: [f64; 2]) -> Option<bool>
   ```

   Algorithm:
   - Candidate set: visit `bands` from `band(min(p0.y, p1.y))` through `band(max(...))` inclusive, same bucket arithmetic as `point_in_solid_parity` uses (`(((y - band_min_y) / band_h) as usize).min(bands.len() - 1)`), then keep edges whose closed y-span strictly or near overlaps the chord's y-range.
   - For each candidate edge, run a strict segment-segment test between the closed chord and the closed edge using orientation determinants. Outcomes:
     - proper transversal crossing: return `None` immediately (parity genuinely changes; the normal loop must run),
     - exact zero or near-zero orientation determinant, endpoint-on-segment, or minimum chord-to-edge distance below `EPS_BRIDGE_CHORD`: return `None` (near-degenerate contact with the contour: parity is usually still constant but is not provably so; bail),
     - clean separation: continue.
   - If every candidate is cleanly separated, return `Some(point_in_solid_parity(midpoint))` (value is only needed for logging; the caller skips regardless).
   - `EPS_BRIDGE_CHORD`: a named `const` (suggested `1e-9`, same magnitude class as the existing `1e-9` guards in this file). A too-large epsilon only wastes skips (bails); a too-small one risks misclassifying a real crossing as clean. The property test searches for exactly that failure.

2. Call-site change in the `for &(s0, s1) in &base_intervals` body, right after the `chord_len < min_span_length_mm` continue:

   ```rust
   let p_start = [c * nx + s0 * ux, c * ny + s0 * uy];
   let p_end = [c * nx + s1 * ux, c * ny + s1 * uy];
   if prev_parity.chord_parity_is_constant(p_start, p_end).is_some() {
       skipped_chords += 1;   // behind lean-profile
       continue;
   }
   // existing lattice loop unchanged
   ```

   The lattice domain is exactly the closed `[s0, s1]` (`s_curr` is clamped to `s1` at the last step), so the two endpoint tests above cover every sample point.

3. Measurement first: before believing any win, land the skip behind `lean-profile` with per-slice counters (`chords_total`, `chords_skipped`) printed by `audit_lean_algorithms`, and record the skip rate on benchy, cube, dragon, and all_in_one_torture. If the skip rate is low (chords mostly do cross edges), stop and fall back to D1b rather than shipping a no-win change. Release-only timing, median of 5, host fingerprint recorded, per the benchmark protocol.

### Falsification and gates

- `debug_assert` re-run: in debug builds, when the skip fires, also run the original full lattice and assert the span set is identical.
- Property test `chord_skip_matches_brute_force` next to the existing `parity_index_matches_brute_force` (~:861): random contours (including degenerate: collinear runs, duplicate points, near-tangent chords through vertices) x random chords; whenever `chord_parity_is_constant` returns `Some`, assert every lattice point on the chord yields the same `point_in_solid_parity` value, and that the full loop emits no spans; whenever it returns `None`, assert nothing.
- Gates before push: fast gate green, `validate.sh` green, `cmp` byte-identical on benchy md5 `24ca14d8638cfadb1bb98e6eb56f7b0b`, cube `8ae1d47b...`, dragon unchanged, `LEAN-ALGO-AUDIT PASS (0 violations)`.

### D1b fallback (documented output change, only if D1's measured skip rate is poor)

Double `sample_step` (from `(spacing_mm * 0.5).max(0.10)` to `(spacing_mm).max(0.10)`), re-pin all md5s, and record the quality argument: span detection overestimates void intervals by at most one step on each side, bridge lines stay anchored in solid, and the sag penalty is proportional to `L^4` so it is bounded by the overestimate. This changes output and needs an explicit owner sign-off in the ledger before it ships.

## D3: B1 cross-layer multiwall ring cache

Target: `generate_multiwall_perimeters` in `crates/tessera-slicer/src/polygon_clipper.rs` (~:638), rebuilt per island per layer with identical inputs in slab-slicing runs.

- Cache `Arc<(perimeters, infill_boundary)>` keyed on an exact input fingerprint: vertex count, bbox (exact f64 equality), first and last vertex bits, then a `std`-only hash (DefaultHasher is fine: collisions only cost a recompute if the cached value is also validated, or use full equality on the two vertex vectors, memory-cheap) over the raw `f64::to_bits` of all vertices. Layer 0 must incorporate the elephant-foot flag into the key.
- Bounded LRU, ~64 islands (a layer's island count is far below this on all fixtures), eviction by recency.
- Byte-identity argument: the function is pure in its inputs; identical fingerprint implies identical output. `contain_ring_vertices` (:542) and the offset expression (:678) are inside the cached region and must stay untouched.
- Evidence: `cmp` md5s unchanged on all fixtures, plus a `VECTRA_RING_CACHE_STATS=1` counter reporting hit rate per slice; only promote from behind the env flag once the hit rate is high on all four fixtures. Fast gate, `validate.sh`, release-only timing as above.

## D4: B3 shared per-layer spatial index

Consolidate the per-pass band/grid indexes (current-contour c-band index and per-hole c-band indexes in `collect_bridge_spans_indexed`, `PolygonEdgeBands` in `polygon_clipper.rs` ~:554) into one shared per-layer `LayerSpatialIndex` built once and queried per pass. One pass at a time, cmp-gated at each step, because iteration order changes are the byte-identity risk; do not batch passes into a single commit. Same gates as D1.

## Dropped or deferred (for the record)

- Parallelism (C2/C1, plan Q7): dropped by owner decision, single-core target.
- Incremental .vir CRC (Q1): deprioritized, needs `crc32c_combine` for a single-digit-ms win (CLAIM-279).
- Contour stitching: owned by CLAIM-278 (Buffy). Per addendum 4, the only remaining sound lever is candidate-probe reduction, measured in release only; container swaps already measured slower.

## Execution order

1. D1 measurement (skip counters) then D1 skip, if the rate justifies it; D1b only with owner sign-off.
2. D3 ring cache behind the stats flag, promote on evidence.
3. D4 index consolidation, one cmp-gated pass at a time.
4. After D1 (or D1b) lands: release re-measure of every stage bucket, and refresh the scoreboard comparison against PrusaSlicer on the same host.
