# PLAN — CLAIM-296: SlicerGcode bridge round 4 (parser-invariant pins via real `load_gcode`)

**Date**: 2026-11-13 · **Author**: AUTO · **Status**: CLAIMED
**Depends**: CLAIM-288 (bridge), CLAIM-293/294/295 (bridge rounds 1–3 on `vibe/lean-bridge-round2-1d74d0`)

## Survey findings (round-4 target: SlicerGcode — the last unbridged module with a Rust counterpart)

1. **No `.gcode` writer exists anywhere in the workspace.** `SlicerGcode.lean`'s
   docstring claims it "models the `.gcode` writer in `vectra-cli`" — that
   component does not exist. The only gcode-handling Rust code is:
   - `vectra_layer_viz::model::load_gcode` (`crates/vectra-layer-viz/src/model.rs:118`)
     — a parser (text → `Model`), used by the viewer;
   - a Prusa-format reader in `crates/vectra-cli/examples/statistical_slice_analysis.rs`
     (example-only).
2. **Parser semantics** (ground truth read from source): `;LAYER_CHANGE` and
   `;Z:` marker lines are *ignored* by the parser (only `;TYPE:`, G90/M82/G91/M83,
   G28, G0/G1 are acted on). A new `Layer` is pushed when a G1/G0 move changes Z
   (`dz.abs() > 1e-6`); absolute mode is the default (G90/M82). `Seg` stores
   `a`, `b`, `extrude`, `dur`, `role` — **E values are not retained**, so the
   parser's output cannot be checked for E-monotonicity directly.
3. **The parser's own test fixture violates the Lean invariant**: `cube_gcode()`
   emits absolute E = `0.1·(layer+1) + x·0.01` over a closed square → per-layer
   E sequence `0.2, 0.2, 0.1, 0.1` — *decreasing*. The fixture is not a
   well-formed program per `eNonDecreasing`. (Not a parser bug — the parser
   tolerates malformed input by design; it is a fixture/documentation gap.)

## Restatement (Lean side, `lean/SlicerGcode.lean`)

- Fix the module docstring: model the **invariants of a well-formed `.gcode`
  program as consumed by the `vectra-layer-viz` `load_gcode` parser** (layers
  created on Z change, absolute extrusion G90/M82), not a writer.
- Keep `GLine`/`lineZ`/`lineE`, `zStrictlyIncreasing`, `eNonDecreasing` and the
  four existing theorems unchanged (sound as stated).
- Add concrete pins reproducible by the real parser:
  - `gcode_z_pin_cube : zStrictlyIncreasing [200, 400, 600] = true` (the bridge
    program's integer-scaled Z marks, µm);
  - `gcode_z_pin_dup : zStrictlyIncreasing [200, 400, 400] = false`
    (duplicate Z is malformed; the parser silently merges such layers —
    documented tolerance);
  - `gcode_e_pin_bridge : eNonDecreasing [50, 100, 150, 200, …] = true`
    (the bridge program's cumulative-E sequence, µm-scaled);
  - `gcode_e_pin_decreasing : eNonDecreasing [12, 5] = false`.
- Keep `gcode_layer_pin` (211 layers × 23) and `gcode_e_pin`.

## Bridge stitches (Rust side, `crates/vectra-cli/tests/lean_contract_bridge.rs`)

- Add `vectra-layer-viz` as a **dev-dependency** of `vectra-cli` (rlib target;
  wgpu already in the workspace build).
- New stitch fn `gcode_parser_invariant_pins(&pins)`:
  1. Generate a **well-formed** program: header `G90/M82/G28`, 3 layers
     `z = 0.2/0.4/0.6` with `;LAYER_CHANGE` + `;Z:` markers, 4 G1 moves per
     layer with cumulative E (+0.05 per move ⇒ non-decreasing across the whole
     program).
  2. **Real call** `load_gcode`: assert `layers.len() == 3` and per-layer
     `z×1000 == [200, 400, 600]` (µm) — matches the Lean Z pin; run the
     mirrored `zStrictlyIncreasing` predicate on the parsed Z list and compare
     to the Lean pin value.
  3. Layer-count parity (the `filterMap_lineZ_count` analog): number of
     `;LAYER_CHANGE` occurrences in the program text == `layers.len()`.
  4. Malformed-program tolerance: a duplicate-Z program (z = 0.2/0.4/0.4)
     parses to **2** layers — the parser merges, Lean's `zStrictlyIncreasing`
     flags the program malformed; both behaviors recorded as consistent.
  5. E-monotonicity: predicate mirrored on the generator's E sequence (the
     parser does not retain E — documented limitation; the pin is golden-pinned
     and mirrored).
- Add `SlicerGcode` to the `run_lean_dump` roots array.

## Verification gates

1. `lake build` exit 0; golden regenerated; diff = only new pin lines.
2. `cargo test -p vectra-cli --test lean_contract_bridge` debug + release green.
3. `cargo test -p tessera-slicer --test lean_formal_verification` 5/5.
4. `cargo test -p vectra-layer-viz --lib` green (parser untouched; regression only).
5. Ledger VERIFIED addendum + WORK_LOG; commit `lean+test: CLAIM-296 …`; push; PR #45 body updated.
