# CLAIM-289 — Call-level pillar stitch: public `support_max_layer` seam + bridge contract upgrade

**Status**: CLAIMED
**Date**: 2026-11-12
**Author**: AUTO
**Branch**: `vibe/lean-proof-strength-1d74d0` (PR #43)
**Depends**: CLAIM-288 (contract bridge), CLAIM-286 (pillar theorems)

## Problem

CLAIM-288 stitched the Lean `supportMaxLayer`/`pillarOnLayer`/`pillarPlacementOK` pins against a
**formula mirror** written inside the test (`((z_min / h) as u32).saturating_sub(1)`), because the real
expression is inline in `OverhangSupportPass::run_pass` (`crates/tessera-slicer/src/overhang_support.rs:142`).
A formula mirror tests that the *Lean model* is self-consistent with a copy of the expression — if someone
edits `run_pass`, the bridge stays green. A call-level stitch is required.

Reading `run_pass` for the seam produced two model/code findings to record:

1. **Layer-indexing convention (equivalent, document it)**: Rust loops `for l in 0..max_layer` with pillar
   z-level `z_layer = (l + 1) * layer_height_mm` — pillars occupy z-levels `{h, 2h, …, (N−1)·h}` where
   `N = floor(z_min/h)`. Lean's `l` is the z-level index itself (`pillarOnLayer l ⇔ l ≤ N−1`), so the two
   agree on every z > 0 level; Lean's `l = 0` (bed, z = 0) has no Rust counterpart because the bed layer is
   solid by definition. Not a bug — a convention, to be pinned in the ledger.
2. **Collision gate is spec-only**: `pillarPlacementOK`'s `!isSolid(l·h)` conjunct (CLAIM-286) has **no
   Rust implementation** — `run_pass` spawns pillars on every layer below the overhang without consulting
   previous-layer solidity. Implementing the gate would change `.vir` output and needs owner sign-off;
   recorded as a follow-up, not done here.

## Deliverables

- `crates/tessera-slicer/src/overhang_support.rs`: new `pub fn support_max_layer(z_min_mm, layer_height_mm) -> u32`
  containing the exact current expression; `run_pass` calls it (behavior-identical by construction — same
  expression, same saturation, same SLC-04 guard upstream).
- `crates/vectra-cli/tests/lean_contract_bridge.rs`: `support_pillar_layers` drops the formula mirror and
  calls `tessera_slicer::overhang_support::support_max_layer` for both pins; the `pillarOnLayer`/
  `pillarPlacementOK` comparisons keep using the (now call-derived) max layer.
- Ledger CLAIM-289 VERIFIED addendum with the two findings above; WORK_LOG sync.

## Gates

- `cargo test -p vectra-cli --test lean_contract_bridge` green (debug + release)
- `cargo test -p tessera-slicer` overhang/support-related tests green (no behavior change)
- `cargo build -p tessera-slicer` clean

## Out of scope (follow-ups)

- Implementing the `pillarPlacementOK` solid-collision gate in `run_pass` (output change; owner sign-off)
- SlicerWallWinding pins in the ContractDump (blocked on PR #42 merging; both merge paths are
  policy-blocked for this session — owner must merge)
