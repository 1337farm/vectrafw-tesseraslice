# PLAN — CLAIM-310: contour-stitching hash-grid + zero-distance early exit

> *md5 note (CLAIM-965): the md5 quoted here was the pin on this document's date. CLAIM-924 (`0682718`) has since moved the canonical benchy slice, so the current pin is `5b1323c7…` — see docs/README.md. The measurements below stand; they were taken against the then-canonical slice.*
<!-- md5-note: benchy -->

Date: 2026-11-14
Claim: CLAIM-310
Target: `contour stitching` — now the LARGEST instrumented pass
(128–132 ms, 32.5% share; `stitch_segments_topological_fixed_point`,
mesh_slicer.rs:367). Baseline wall 620–667 ms.

## Hot-spot analysis

Per layer, the stitcher:
1. Builds TWO `BTreeMap<(i64,i64), Vec<(usize,u8)>>` endpoint grids
   (20 µm primary + 100 µm fallback) — 4 inserts per segment, each a
   pointer-chasing tree walk PLUS a per-key `Vec` heap allocation.
2. Chain walk: per chain step, scans a 3×3 cell neighborhood in the primary
   grid (9 tree lookups) and, on miss, the fallback grid (9 more), computing
   `sqrt_f64` per candidate visit.

## Optimizations (both bit-exact by construction)

### 1. Zero-distance early exit (Lean-proven)

The candidate selection is a strict-`<` argmin over candidate distance. If a
candidate is found at `dist == 0.0` — the exact-endpoint case, common because
both endpoints of a stitched pair come from the same triangle-plane
intersection arithmetic — no later candidate in the remaining cells can beat
it (distance is non-negative; strict `<` fails at equality). Break out of the
cell scan immediately. Same winner, same output.

Lean artifact (new `lean/SlicerStitch.lean`, core-only, milli-µm² Int model
matching the CLAIM-300 distSq discipline):
- `distSq` (Int µm², non-negative theorem),
- `argminFirst` — first strict-minimum selection over `(idx, distSq)` lists
  (model of the Rust `best_candidate` update),
- THEOREM `argmin_zero_is_final : argminFirst xs = some (i, 0) →
  argminFirst (xs ++ ys) = some (i, 0)` — the early exit cannot change the
  winner (induction; every later candidate has distSq ≥ 0, strict < fails),
- executable pins.

### 2. BTreeMap → open-addressing chained endpoint grid (test-pinned)

`no_std` + alloc, no hash crates → a small deterministic open-addressing
grid with separate chaining and tail-insertion:

- power-of-two table of bucket heads (`i32`, −1 empty) sized ≈ 2× endpoints,
- per-entry parallel arrays: key `(i64,i64)`, value `(usize,u8)`, next link,
- per-bucket TAIL pointers so per-key traversal order is INSERTION order —
  exactly the per-key `Vec` order of the BTreeMap version,
- candidate SETS and per-cell visit order identical to the BTreeMap path →
  identical `best_candidate` selection → bit-identical contours.

Zero per-key allocations; one contiguous allocation per array.

The old BTreeMap path stays reachable via an internal
`legacy_maps: bool` flag (CLAIM-309 pattern); production passes `false`.

## Equivalence evidence

- Rust property test: randomized deterministic segment soups (shared
  endpoints, exact-touching chains, gaps at 20 µm/100 µm boundaries, degenerate
  zero-length segments) → contours from the new grid vs the legacy BTreeMap
  path must be bit-identical (every vertex `to_bits` + signed_area bits).
- Existing stitch tests (gap healing, spike rejection) stay green.
- Byte-identity gate: pinned-intent benchy md5 `ea0a39af…` unchanged.

## Measurement gate (CLAIM-304/309 lesson)

A/B via the `legacy_maps` flag on the benchy lean-profile audit. Keep only if
net-positive; otherwise document the kill with numbers.

## Gates

`lake build` (0 sorry) · golden diff (new SlicerStitch pins → regen) ·
bridge debug+release · `lean_formal_verification` 5/5 · lib tests ·
`verify_suite` 6/6 · LEAN-PERF-REGRESSION PASS · benchy md5 `ea0a39af…`
unchanged.

## Ledger

CLAIMED entry + WORK_LOG line pushed BEFORE implementation; VERIFIED addendum
with exit codes + A/B numbers after.
