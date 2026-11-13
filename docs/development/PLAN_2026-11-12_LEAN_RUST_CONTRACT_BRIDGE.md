# CLAIM-288 — Executable Lean↔Rust Contract Bridge (verbatim code-stitching)

**Status**: CLAIMED
**Date**: 2026-11-12
**Author**: AUTO
**Branch**: `vibe/lean-proof-strength-1d74d0` (PR #43)
**Depends**: CLAIM-271 (toolchain bootstrap — Lean 4.35.0 now installed on this host), CLAIM-287 (proof-strength audit), CLAIM-286 (P2 round)

## Problem

The proof-strength audit (CLAIM-287) deferred one item: *executable Lean↔Rust contract tests*. The existing
`crates/tessera-slicer/tests/lean_formal_verification.rs` pins Lean **theorem names** as text and runs
`lean TesseraSliceSpec.lean` for exit-code evidence, but nothing executes the Lean **definitions** and compares
their evaluated values against what the Rust code actually computes. A Lean model can silently drift from the
Rust implementation it models (the CLAIM-287 `peakSpeed` dimensional bug was exactly such a drift, caught only
by reading). The bridge closes this: Lean evaluates its pinned definitions at build time; Rust must reproduce
the same values on the same inputs, or the gate fails.

## Why this shape (design reasoning)

1. **Imports, not copies.** The bridge dump must `import` the real modules (`SlicerMotion`, `SlicerSupports`,
   `SlicerInfill` — all standalone, shared `TesseraSliceSpec` namespace, no def-name clashes verified). Copying
   definitions into the dump would test the copy, not the model. All three modules are roots of the
   `lean/lakefile.lean` lib, so `lake build` produces the `.olean`s and `lake env lean --run ContractDump.lean`
   executes against them.
2. **Line-format pins, no JSON dependency.** The dump prints `key=value` lines (Lean `IO.println`, `toString`).
   The Rust test parses with `split('=')`. No new crate dependencies, matching the repo's no-new-deps rule.
3. **Rust side calls the real functions** (`polygon_signed_area_mm2`, `classify_contour_nesting`,
   `point_in_solid_parity`/`ContourParityIndex`, `compute_junction_speed`), never a re-implementation, so the
   test detects drift in either direction. Where the Lean model is a pure-Int fixed-point abstraction of an
   f32 Rust path (motion), the test asserts the exact integer identity the Rust formula computes on the pinned
   inputs (documented inline), which is the same verbatim-stitching contract at the model's granularity.
4. **Toolchain discovery** mirrors the existing suite: `lean` on `PATH`, `$LEAN_BIN`, `~/.elan/bin/lean`, plus
   the bootstrap path used by CLAIM-271 (`$HOME/lean-4.35.0-linux/bin`). When no toolchain exists the test
   skips with a loud message (eprint + early return), keeping gate-less hosts green — same convention as
   `lean_formal_verification.rs`.
5. **Skew protection**: the dump output is compared against a checked-in golden file
   (`lean/contract_pins.golden.txt`) *and* re-evaluated live. If someone edits a Lean definition, the live
   values change and the Rust comparison fails — the intended drift alarm.

## Deliverables

- `lean/ContractDump.lean` — `--run` executable; prints every evaluable pin:
  - motion: `speedSqAfter(0,4000,2000)`, `stopDist(4000,4000)`, `stopDistCeil` samples including the
    under-cover case (`v² mod 2a ≠ 0`), `peakSpeedSq` cap/reachability samples, `junctionFeasible` rows
  - supports: `supportMaxLayer(5000,228)`, `pillarOnLayer` boundary rows, `pillarPlacementOK` rows
  - infill/bridge: `insideByParity` pins, parity-flip rows, `isBridgeSpan` rows
- `lean/contract_pins.golden.txt` — checked-in golden dump (regenerate: `lake env lean --run ContractDump.lean`)
- `crates/tessera-slicer/tests/lean_contract_bridge.rs` — the executable contract (see above)
- `tools/verify_suite.rs` — register the new test beside `lean_formal_verification`
- Ledger CLAIM-288 entry flipped to VERIFIED with exit codes; WORK_LOG Active line

## Gates

- `lake build` (all roots) exit 0; `lake env lean --run ContractDump.lean` exit 0
- `cargo test -p tessera-slicer --test lean_contract_bridge` green on toolchain host; skip-with-message otherwise
- `cargo test -p tessera-slicer --test lean_formal_verification` still green (no regression)
- No Rust behavior change: this is a test/documentation-only claim (`verify_suite.rs` registration included);
  `.vir` outputs untouched by construction.

## Out of scope (follow-ups)

- SlicerWallWinding pins (PR #42 adds the module; extend the dump after merge)
- Rust-side support-pillar layer computation (deep in `overhang_support.rs`; needs a public seam first)
- f32 motion-path statistical contract (needs a tolerance policy decision)
