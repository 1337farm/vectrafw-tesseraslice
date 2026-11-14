# PLAN — CLAIM-300: SlicerTravel bridge round 8 (squared-Euclidean metric restatement, order-lock, real planner pins)

**Date**: 2026-11-13 · **Author**: AUTO · **Status**: CLAIMED
**Depends**: CLAIM-288 (bridge), CLAIM-297/299 (offset-restatement precedent)

## Survey findings (round-8 target: SlicerTravel ↔ `travel_planner.rs`)

Resolves the last recorded CLAIM-293 item: "travel Manhattan-vs-Euclidean
metric (convention, skipped)".

1. **Ground truth** (`crates/tessera-slicer/src/travel_planner.rs`):
   - `dist_2d` = **Euclidean** (`sqrt_f64(dx² + dy²)`) — the Lean model's
     `dist = |Δx| + |Δy|` (Manhattan) is the wrong metric.
   - Nearest-neighbour over traversal units with key `(dist, idx, flip)`
     lexicographic min (SLC-10 grid buckets, byte-identical to the old O(n²)
     scan); reversible units may be entered from either end (`entry_if`).
   - Orientation-aware 2-opt (`two_opt_units`): reversing units `i+1..=j`
     flips each; swap when `d(exit_i, exit_j) + d(entry_{i+1}, entry_{j+1}) <
     d(exit_i, entry_{i+1}) + d(exit_j, entry_{j+1}) − 1e-4`; skipped for
     non-reversible runs; `n ≤ 3` early-out.
   - Order lock: `is_order_locked(role)` = role starts with `Skin::`,
     `Perimeter::`, or `Bridge::`; consecutive same-family beads form ONE
     chain unit traversed whole (Perimeter/Bridge chains are never
     reversible). `bead_reversible` = open polyline with ≥ 2 vertices.
   - `plan_layer_travel_from` → `TravelPlanReport { initial/optimized travel,
     reduction %, retractions, zhops, ordered_beads, travel_moves }`; a gap
     longer than `retract_threshold_mm = 1.5` emits a wipe move + a retract
     move; Z-hop only on perimeter crossings (none with empty perimeters).
2. **Restatement decision**: Lean has no `Real`/`sqrt` (no Mathlib), so the
   exact model uses the **squared Euclidean metric** `distSq` in µm²:
   - every argmin decision (nearest-neighbour choice, ring lower bounds) is
     invariant under squaring (strictly monotone on ℝ≥0), so the integer
     squared metric pins exactly the same decisions;
   - the 2-opt **sum** comparison is the one construct where squaring is NOT
     equivalent (the squared metric is conservative — it can miss swaps the
     Euclidean sum accepts), recorded as a model convention;
   - the structural theorems (`pathLen`, 2-opt gain, nearest-is-min) are
     metric-generic and restate verbatim over `distSq`.

## Restatement (Lean side, `lean/SlicerTravel.lean`)

- `distSq (a b : Int × Int) : Int := (a.1−b.1)² + (a.2−b.2)²` replaces the
  Manhattan `dist` (+ `absI` removed; no downstream users). `distSq_comm`
  via `Int.neg_mul_neg`.
- `pathLen` unchanged; `two_opt_gain` restated over `distSq` (metric-generic
  proof: normalize `(c.1−b.1)² = (b.1−c.1)²` then omega); `nearest_is_min`
  restated.
- New NN decision pin: from (0,0), candidates (3,4)/(1,7)/(5,0) have
  `distSq` 25/50/25 — the squared metric selects the same nearest set as the
  planner's Euclidean compare (tie → lower index).
- §4 order lock restated to the real prefix semantics: `orderLocked role`
  (`take 6 = "Skin::" ∨ take 11 = "Perimeter::" ∨ take 8 = "Bridge::"`),
  `sharesOrderLock` (same-family conjunction), theorem
  `shares_lock_implies_locked`, pins (Skin::/Perimeter::/Bridge:: locked;
  Infill:: free; cross-family shares = false). `twoOptAllowed` +
  `locked_order_never_reversed` kept.
- `path_len_pin` restated to squared values: collinear path 0→10→20→30 =
  300; reversed-head order = 1400.

## Bridge (Rust side, `crates/vectra-cli/tests/lean_contract_bridge.rs`)

New stitch `travel_planner_pins(&pins)` + `SlicerTravel` in `roots`. Real
`TravelPlanner::plan_layer_travel_from` calls:

1. **NN + serpentine + retraction accounting** (4 open `Infill::Grid` beads
   on a vertical ladder 40 mm apart, start (5, −10)): exact expected order
   with orientations as-is/flipped/as-is/flipped (nearest-endpoint entry,
   exact f64 ties broken by (dist, idx, flip)); `optimized_travel = 120 mm`
   (3 gaps × 40), `initial_travel = 120`, `reduction = 0`, `retractions = 3`
   (every gap > 1.5 mm), `zhops = 0` (no perimeter crossings),
   `travel_moves = 6` (3 wipe + 3 main); the tour is 2-opt stable (all swap
   candidates strictly worse) — pinned implicitly by the final order.
2. **Locked chain traversed whole** (3 consecutive `Skin::Monotonic` beads +
   one far `Infill::Grid` bead, start (0, −1)): the chain is ONE unit —
   output preserves bead order 1,2,3 with internal vertex orientation
   intact, then the infill bead.
3. Metric pins: the Lean `distSq` values 25/50/25 asserted against the dump.

## Verification gates

`lake build` exit 0; golden diff = only new pin lines (145 → ~155);
bridge debug + release 1/1; `lean_formal_verification` 5/5;
`cargo test -p tessera-slicer --lib`. VERIFIED addendum + WORK_LOG + PR #45
body update afterwards.
