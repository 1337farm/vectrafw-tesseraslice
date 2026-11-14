# PLAN — CLAIM-298: SlicerVariableWidth bridge round 6 (thin-region gate, residual gap, full modulate call)

**Date**: 2026-11-13 · **Author**: AUTO · **Status**: CLAIMED
**Depends**: CLAIM-288 (bridge), CLAIM-290 (clamp-envelope precedent), CLAIM-297 (round 5)

## Survey findings (round-6 target: SlicerVariableWidth ↔ `variable_width.rs`)

1. **Ground truth** (`crates/tessera-slicer/src/variable_width.rs`): defaults
   `w_min = 0.25`, `w_max = 0.65`, `w_nom = 0.45` mm. Seams:
   - `is_thin_region(T)` = `T ∈ [2·w_min, 2·w_max] = [0.5, 1.3]`;
   - `residual_gap_width(T)` = `Some(T − 2·w_nom)` iff the gap lies in
     `[w_min, w_max]`, else `None`;
   - `compute_local_thickness(pt, contour, None)` = **min distance from `pt`
     to any contour edge**;
   - `modulate_bead_widths(bead, contour)`: per vertex, if
     `is_thin_region(min_dist)` then `width = (min_dist·0.5).clamp(w_min, w_max)`
     — otherwise the width is left untouched.
2. **Correspondence to the Lean model**: the Lean corridor
   `{width, wMin, wMax}` maps to a thin slot whose `min_dist = 2·width`
   (in mm): the modulated bead width is `(min_dist·0.5).clamp(...)`, i.e. the
   corridor width clamped into `[wMin, wMax]` — exactly `modulate c`. A slot
   of total width `S` gives `min_dist = S/2` (point at slot center), so a
   slot of width `2.4` mm reproduces the existing `corridor_pin` value 600 µm.
3. The clamp-envelope mirror (CLAIM-290) pinned only the final `.clamp(...)`
   expression with the real fields; round 6 upgrades to the **full real call**
   `modulate_bead_widths` (gate + scaling + clamp together) and adds the two
   unbridged seams (`is_thin_region`, `residual_gap_width`) as real calls.

## Restatement (Lean side, `lean/SlicerVariableWidth.lean`)

- Add `thinRegion (wMin wMax t : Int) : Bool := decide (2·wMin ≤ t ∧ t ≤ 2·wMax)`
  and `residualGap (wNom wMin wMax t : Int) : Option Int` (gap in range ⇔ `some g`).
- Theorem: `residualGap_some_in_bounds` — `residualGap wNom wMin wMax t = some g →
  wMin ≤ g ∧ g ≤ wMax`.
- Concrete pin theorems (µm, defaults 250/650/450): thin gate at 500/499/1300/1301/1500;
  residual gap at T=1150→some 250, 1000→none, 1750→none, 1400→some 500;
  `modulate {width 300/500/600, wMin 250, wMax 650}` = 300/500/600;
  `clampBead {wMin 250, wMax 650}` at 100/800/400 → 250/650/400.

## Bridge stitches (Rust side, `crates/vectra-cli/tests/lean_contract_bridge.rs`)

- New stitch fn `variable_width_pins(&pins)`:
  1. **Real calls** `is_thin_region(0.5 / 0.499 / 1.3 / 1.301 / 1.5)` on
     `VariableWidthWallPass::new_default()` ↔ the five `thinRegion_*` pins.
  2. **Real calls** `residual_gap_width(1.15 / 1.0 / 1.75 / 1.4)` formatted as
     `some <µm>` / `none` ↔ the four `residualGap_*` pins.
  3. **Full real call** `modulate_bead_widths` on a single-vertex bead
     (anomalous width 999) at the center of a slot contour
     `rect(0, 0, S, 100)` for S = 1.2 / 2.0 / 2.4 mm → min_dist = S/2 →
     modulated widths 300 / 500 / 600 µm ↔ `variableMod_slot*` pins; plus
     S = 3.0 mm (not thin) → width **stays 999** (gate pin `thinRegion_250_650_1500=false`).
  4. Clamp envelope with the real pass fields:
     `desired.clamp(pass.min_width_mm, pass.max_width_mm)` at 100/800/400 µm
     ↔ `clampBead_*` pins.

## Verification gates

1. `lake build` exit 0; golden regenerated; diff = only new pin lines (111 → 126).
2. `cargo test -p vectra-cli --test lean_contract_bridge` debug + release green.
3. `cargo test -p tessera-slicer --test lean_formal_verification` 5/5;
   `cargo test -p tessera-slicer --lib` 384/384.
4. Ledger VERIFIED addendum + WORK_LOG; commit `lean+test: CLAIM-298 …`; push; PR #45 body updated.
