# PLAN — CLAIM-299: SlicerIroning bridge round 7 (half-spacing restatement, top-layer gate, serpentine, time budget)

**Date**: 2026-11-13 · **Author**: AUTO · **Status**: CLAIMED
**Depends**: CLAIM-288 (bridge), CLAIM-297 (round 5, offset-restatement precedent), CLAIM-298 (round 6)

## Survey findings (round-7 target: SlicerIroning ↔ `ironing.rs`)

CLAIM-293 recorded "ironing half-spacing line offset (convention, skipped)".
This survey resolves that item — it is **not** a mere convention: the Lean
model disagrees with the real generator on both line positions and line
counts.

1. **Ground truth** (`crates/tessera-slicer/src/ironing.rs`,
   `generate_ironing_passes`): lines are laid in the raster-normal direction
   `n` at normal coordinates
   `c = min_c + 0.5·spacing + i·spacing` while `c < max_c` (strict).
   - Bead width = `spacing` (0.10 mm default), bead height =
     `layer_height · flow_ratio` (0.10), bead z = `z_mm` (no z change).
   - Serpentine: each line's from/to endpoints swap (`flip` toggles per line).
   - Per-line segment pairs shorter than 0.05 mm are skipped; the segment
     midpoint must satisfy `point_in_polygon`.
   - `IroningPass::is_top_layer(layer, total) = total > 0 && layer + 1 >= total`
     (only the terminal top layer irons; pipeline gates on
     `profile.enable_ironing` too).
   - `apply_time_budget`: keeps the raster-order prefix whose cumulative
     length fits `L_budget = v · cap · A` (v = 20 mm/s, cap = 0.15 s/mm²).
     `estimate_time_s(A) = A / 2`.
2. **Lean model bugs** (`lean/SlicerIroning.lean`):
   - `ironingLinePos s i = i·s` — WRONG offset: real lines start at
     `s/2` (relative to `min_c`), not 0.
   - `ironingLineCount w s = ceil(w/s)` — WRONG at half-multiple widths:
     the real count is `#{i : s/2 + i·s < w}`. Example `w = 150 µm, s = 100 µm`:
     real count 1 (line at 50 µm; next at 150 µm is excluded by strict `<`),
     old model `ceil(1.5) = 2`.
   - Missing entirely: the top-layer gate (`is_top_layer`), the serpentine
     direction alternation, the flow-ratio bead height, and the time-budget
     truncation — all real, callable seams.

## Restatement (Lean side, `lean/SlicerIroning.lean`)

- `ironingLinePos (s half : Int) (i : Nat) : Int := (i : Int) * s + half`
  with the model invariant `0 < half ∧ 2 * half ≤ s` (µm integers; the
  generator uses `half = s/2`).
- `ironingLineCount (w s half : Int) : Nat := Int.toNat (if 0 < w - half then
  (w - half + s - 1) / s else 0)` — the count of `i` with `half + i·s < w`.
- Theorems: `ironing_lines_strictly_increasing` (restated signature);
  `ironing_lines_within_region` (`half ≤ pos < w`); **new**
  `ironing_count_multiple_widths`: for `k ≥ 1`, `half ≥ 1`,
  `ironingLineCount (2*half*k) (2*half) half = k` (a width of exactly `k`
  spacings yields `k` lines — the old `ceil` model also satisfies this, but
  only coincidentally at multiples);
  **new** discrepancy pin `ironing_count_half_multiple_pin :
  ironingLineCount 150 100 50 = 1` (old model said 2).
- **New** §2: `isTopLayer (layer total : Nat) : Bool := decide (total > 0 ∧
  layer + 1 ≥ total)` with pins matching the Rust unit test
  (0,10)=false / (8,10)=false / (9,10)=true / (0,1)=true / (0,0)=false;
  `no_ironing_below_top` restated over `isTopLayer`.
- **New** §3: `serpentineDir (i : Nat) : Int := if i % 2 = 0 then 1 else -1`
  + alternation theorem; `ironingBeadHeight (h r : Int) : Int := h * r / 100`
  (flow ratio as integer percent) with pin `200·10 → 20`.
- **New** §4: time budget — `budgetLen (v capA : Int) := v * capA` and
  `keptCount (budget seg : Int) : Int := budget / seg` with the coverage
  theorem `keptCount budget seg * seg ≤ budget` and pins
  `budgetLen 20 15 = 300`, `keptCount 300 10 = 30` (the exact bridge values:
  10×10 mm face, 100 full lines of 10 mm, budget 300 mm → 30 beads kept).
- Preserved old pin: `ironing_count_pin : ironingLineCount 40000 100 50 = 400`
  (40 mm roof at 0.1 mm spacing → 400 lines; unchanged value, restated
  signature).

## Bridge (Rust side, `crates/vectra-cli/tests/lean_contract_bridge.rs`)

New stitch function `ironing_pins(&mut pins)` + `SlicerIroning` added to the
`roots` array. Real calls only:

1. `IroningPass::generate_ironing_passes` on the 10×10 mm square
   [(100,100),(110,100),(110,110),(100,110)] with
   `raster_angle_rad = 0.0` (normal = +y, isolating the 1-D lattice),
   spacing 0.1, flow 0.10, z = 10.0, h = 0.20:
   - count == 100 (the `ironing_count_pin` value);
   - line i y-position ≈ `100 + (0.5+i)·0.1` within 2e-3 mm — the absolute
     error bound is dominated by the recorded deterministic
     `cos_f32(0) = 1.0000036` scale applied twice (`~0.8 µm` at the far
     edge); the half-offset lattice itself is pinned to ±1 µm;
   - serpentine: bead 0 runs +x, bead 1 runs −x;
   - `width_mm == 0.10`, `height_mm ≈ 0.02`, `z == 10.0`, role
     `Ironing::Pass`.
2. `apply_time_budget(full, 100.0)`: budget `20 · 0.15 · 100 = 300 mm`,
   full raster 100 × 10 mm = 1000 mm → exactly 30 beads kept, cumulative
   kept length == 300 mm, `kept.len() < full.len()`.
3. `is_top_layer` real calls ×5 (the Rust unit-test values).
4. `estimate_time_s(400.0) == 200.0`, `exceeds_time_budget(400.0) == true`,
   `exceeds_time_budget(0.0) == false`.

## Verification gates

`lake build` exit 0; golden diff = only new pin lines (126 → ~140);
`cargo test -p vectra-cli --test lean_contract_bridge` debug + release 1/1;
`cargo test -p tessera-slicer --test lean_formal_verification` 5/5;
`cargo test -p tessera-slicer --lib` 384/384. VERIFIED addendum + WORK_LOG +
PR #45 body update afterwards.
