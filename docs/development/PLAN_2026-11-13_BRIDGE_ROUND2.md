# PLAN — CLAIM-293: contract-bridge round 2 (SlicerLayers + SlicerSafety + SlicerFuzzySkin)

**Status**: CLAIMED
**Date**: 2026-11-13
**Author**: AUTO
**Branch**: `vibe/lean-bridge-round2-1d74d0` (off master `35826cf`, which now carries CLAIM-271/286–290 from the applied PRs #42/#43/#44)

## Goal

CLAIM-288/290 covered SlicerMotion, SlicerSupports, SlicerInfill, TesseraSliceSpec and
SlicerWallWinding. Round 2 extends the executable Lean↔Rust bridge to three more modules
whose Rust counterparts are clean calls (or exact production expressions):

## 1. SlicerLayers ↔ pipeline.rs layering (real seams)

- Lean `layerCount zMin zMax h = max 1 (ceil(max(zMax−zMin, h)/h))` is documented as the
  exact formula at `pipeline.rs:3674` (`ceil_f64((z_max−z_min).max(h)/h).max(1.0)`).
- Lean `layerZ zMin h i = zMin + (i+1)·h` is the exact expression at `pipeline.rs:3680`.
- **Seam extraction** (CLAIM-289 precedent, behavior-identical): `pub fn total_layers_for_span(z_min_mm, z_max_mm, h_mm) -> u32` and `pub fn layer_cut_plane_z(z_min_mm, h_mm, layer_idx) -> f64` in `pipeline.rs`; `execute_full_slicing_pipeline` calls them. Bridge test calls the real seams.
- Pins: `layerCount_0_4600_228=21`, `layerCount_0_100_400=1` (span < h → 1), `layerZ_0_228_0=228`, `layerZ_0_228_20=4788`.

## 2. SlicerSafety ↔ vectra-safety gatekeeper (real calls)

- Lean `ad5mEnvelope` (bed 220, hotend 280, bedC 110) ↔ `HardwareSafetyEnvelope::ad5m_stock()`.
- Lean `scalarOk`/`verifySegment` (FW-04 NaN rejection, envelope range checks) ↔
  `DeterministicSafetyGatekeeper::verify_segment` (gatekeeper.rs:219, real call):
  NaN vertex → `Rejected`, out-of-bounds 221 mm → `Rejected` (0x101), fully in-envelope
  segment → `Approved` (fresh horizon, params within velocity/accel/melt ceilings).
- Pins: `scalarOk_0_220_none=false`, `scalarOk_0_220_some220=true`, `scalarOk_0_220_some221=false`,
  `verifySegment_nan=false`, `verifySegment_oob221=false`, `verifySegment_ok=true`.
- Rust asserts the same verdicts on matching inputs.

## 3. SlicerFuzzySkin ↔ fuzzy_skin.rs:126 (exact production expression)

- Lean `subDivCount len dist = max 1 (min 64 ((len + dist/2)/dist))` ↔ the inline
  `(((l / point_distance).round_ties_even_or_floor() as usize).max(1)).min(64)` —
  formula mirror of the exact production line (a real call needs a full pass run on a
  mesh; the expression is inline in the vertex loop).
- Pins: `subDivCount_2000_500=4`, `subDivCount_100000_100=64` (SLC-08 cap),
  `subDivCount_400_500=1` (SLC-08 min). `subPoint` pinned by golden only (f64 lerp in Rust;
  integer model in Lean — exact for the pinned inputs).

## Findings (model-vs-code conventions, recorded not fixed)

- **SlicerIroning**: Rust places ironing lines at `min_c + 0.5·spacing + k·spacing`
  (half-spacing start, ironing.rs:128) while Lean models `ironingLinePos s i = i·s`
  (no half-spacing offset). Line counts differ by the offset convention — Lean model
  would need a `-s/2` shift to match; not a bug, a convention. Skipped in this round.
- **SlicerTravel**: Lean `dist` is Manhattan (`|dx|+|dy|`); Rust `travel_planner.rs:136`
  `dist_2d` is Euclidean. The 2-opt/nearest-neighbour *structure* matches but the metric
  differs — no value-level pins possible without a model change. Skipped.

## Verification gates

1. `lake build` — exit 0 (default target).
2. `lake env lean --run ContractDump.lean` — regenerated golden matches (diff empty).
3. `cargo test -p vectra-cli --test lean_contract_bridge` — debug + release green.
4. `cargo test -p tessera-slicer --test lean_formal_verification` — 5/5.

## Non-goals

- No shipped behavior changes beyond the two behavior-identical pipeline seams.
- `pillarPlacementOK` collision gate in `run_pass` still awaits owner sign-off.
