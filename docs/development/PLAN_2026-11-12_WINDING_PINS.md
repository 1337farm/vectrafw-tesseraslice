# PLAN — CLAIM-290: SlicerWallWinding executable contract pins (winding/nesting/clamp stitch)

**Status**: CLAIMED
**Date**: 2026-11-12
**Author**: AUTO
**Branch**: `vibe/lean-winding-pins-1d74d0` (stacked: base `vibe/lean-proof-strength-1d74d0` = PR #43, merged with PR #42 head `origin/vibe/lean-wall-winding-1d74d0` because #42/#43 merges are policy-blocked for this session)

## Goal

PR #42 delivered 18 SlicerWallWinding theorems (shoelace orientation, nesting-depth
parity, offset clamp, vertex-reversal sign flip) but CLAIM-288's contract bridge
(`lean/ContractDump.lean` + `crates/vectra-cli/tests/lean_contract_bridge.rs`) predates
that module — none of the winding facts are executable pins yet. This claim extends the
bridge so Lean evaluates the real `signedArea2`/`isOuterContour`/`isHoleContour`/
`isHoleDepth`/`clampOffset` definitions and Rust must reproduce them.

## Pins to add (Lean side, all from the real imported `SlicerWallWinding`)

| key | expression | expected |
|---|---|---|
| `winding_ccwRect_area2` | `signedArea2 [(0,0),(4,0),(4,4),(0,4)]` | 32 |
| `winding_cwRect_area2` | `signedArea2 [(0,0),(0,4),(4,4),(4,0)]` | −32 |
| `winding_ccwTri_area2` | `signedArea2 [(0,0),(2,0),(0,2)]` | 4 |
| `winding_ccwRect_isOuter` / `_isHole` | `isOuterContour` / `isHoleContour` CCW rect | true / false |
| `winding_cwRect_isOuter` / `_isHole` | same, CW rect | false / true |
| `winding_depth0_isHole` / `_depth1` / `_depth2` | `isHoleDepth 0/1/2` | false / true / false |
| `winding_clampOffset_7` / `_neg2` / `_3` | `clampOffset d 1 4` | 4 / 1 / 3 |
| `winding_reverseCcwRect_area2` | `signedArea2 ring.reverse` of the CCW rect | −32 |

Golden file regenerated with `lake env lean --run ContractDump.lean > contract_pins.golden.txt`.

## Rust stitches (bridge test extension)

- **W1 area pins**: `polygon_signed_area_mm2` (`polygon_clipper.rs:21`) on the same
  rectangles/triangle → 16.0 / −16.0 / 2.0. Relation: Rust area = Lean `signedArea2` / 2
  (Lean works in doubled integer coordinates).
- **W2 reversal**: `ensure_winding_orientation` (`polygon_clipper.rs:47`) on the CW rect
  with `counter_clockwise = true` → vertices reversed, area +16.0 (grounds
  `signedArea2_reverse_flips`).
- **W3 degenerate**: `polygon_signed_area_mm2` on a 2-vertex contour → 0.0
  (grounds `signedArea2_pair_zero` / `degenerate_pair_classifies_neither`).
- **W4 nesting**: `classify_contour_nesting` (`pipeline.rs:72`) on a 3-level nest
  (outer hull / letter / counter) → depths `[0, 1, 2]`; parity mapping
  `depth % 2 == 1` matches `isHoleDepth` (depth 1 = hole, 0/2 = solid).
- **W5 clamp**: bead-width clamp envelope — `target.clamp(pass.min_width_mm, pass.max_width_mm)`
  with `VariableWidthWallPass::new(1.0, 4.0, 2.0)` fields, the exact production
  expression at `variable_width.rs:178` (formula mirror of the production line with the
  real pass fields; a full `modulate_bead_widths` call cannot reach target 7 because
  `is_thin_region` gates modulation to `[2·w_min, 2·w_max]`).

## Verification gates

1. `lake build` (default target now present via PR #42's lakefile) — exit 0.
2. `lake env lean --run ContractDump.lean` matches regenerated golden — diff empty.
3. `cargo test -p vectra-cli --test lean_contract_bridge` — all pins green (debug + release).
4. `cargo test -p tessera-slicer --test lean_formal_verification` — 5/5 (pinned names untouched).

## Non-goals

- No shipped Rust behavior changes; test/doc-only.
- No `pillarPlacementOK` collision-gate implementation in `run_pass` (owner sign-off still pending).
