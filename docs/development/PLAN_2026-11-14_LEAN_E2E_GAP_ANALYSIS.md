# PLAN 2026-11-14 — Lean end-to-end gap analysis + span-bound proof completion (CLAIM-307)

> *md5 note (CLAIM-965): the md5 quoted here was the pin on this document's date. CLAIM-924 (`0682718`) has since moved the canonical benchy slice, so the current pin is `5b1323c7…` — see docs/README.md. The measurements below stand; they were taken against the then-canonical slice.*
<!-- md5-note: benchy -->

**Trigger**: owner asked "based on the honest answers, address the root reason
it is not fully implemented in Lean and write it."

## Problem

The Lean↔Rust contract is *model-level + bridge-pinned*, not an end-to-end
proved implementation. The honest-scope answer named five boundaries; this
claim (a) writes the root-cause analysis as a standing document, and (b)
closes the one gap that is closable in core Lean today: the composed
span-level bound was stated in prose ("overestimate ≤ 2·ds") but never proved
— and on careful restatement the prose bound is *loose and imprecise*: both
detected edges land within one cell to the RIGHT of the true boundaries, so
the detected length errs by ≤ ds upward and < ds downward (it is a rightward
SHIFT of the true void, not a pure overestimate).

## Steps

1. **Plan-first** (this commit): plan file + CLAIM-307 CLAIMED + WORK_LOG.
2. **Lean** (`lean/SlicerBridging.lean`):
   - `spanDetectedEdgesWithinOneCell`: detected span edges lie in
     `[bl, bl+ds)` ∩ right of `bl`, and `(br, br+ds]` right of `br` —
     both omega corollaries of the per-cell theorem's hypotheses.
   - `spanLengthErrorBounded`: `(detected − true) ≤ ds ∧ (true − detected) < ds`
     where detected `= sr − sl − ds`, true `= br − bl`.
   - Correct the module docstring: replace "overestimates by < 2·ds" with the
     precise shift/length statement + theorem references.
   - No new executable pins (theorems are quantified; golden unchanged).
3. **Docs**: `docs/development/LEAN_E2E_GAP_ANALYSIS.md` — root causes:
   (a) no Lean→Rust extraction path (hand-written no_std Rust is the deliverable),
   (b) core-only toolchain (no Mathlib → no real analysis / float semantics),
   (c) the f64 gap (IEEE-754 rounding + deterministic `cos_f32` quirk),
   (d) the epsilon/degeneracy gap (1e-9/1e-12 guards are extra-logical),
   (e) pipeline-composition gap (~30 stages, alloc-heavy),
   (f) why the bridge (drift alarm) is the tractable substitute, and its
   residual risk (identical mirrored drift) + mitigations (ground-truth rule,
   LEAN-ALGO-AUDIT, property tests).
4. **Gates**: `lake build` 0, zero sorry; suite 6/6 spot check.
5. **Land**: VERIFIED addendum + WORK_LOG; direct push to master (approved).

## Guards

- No Rust code changes → benchy md5 `ea0a39af…` (release `optimize`) unchanged
  by construction; golden byte-diff must be empty.
- Ledger collision check done: CLAIM-305/306 taken (lowmem, SlicerRowPadding);
  this claim is 307.
- Side observation to verify during gates: CLAIM-305's "md5 24ca14d8
  byte-identical on HEAD" was measured against a pre-CLAIM-304 baseline
  (`de58666` trial clone) — current master dev-profile slice should differ by
  the documented +132 B. Note in the gap doc if confirmed (stale baseline,
  not a regression).
