# PLAN 2026-11-14 — CLAIM-304: verify + land the D1 bridge chord skip (PR #46) + Lean sufficiency pin

> *md5 note (CLAIM-965): the md5 quoted here was the pin on this document's date. CLAIM-924 (`0682718`) has since moved the canonical benchy slice, so the current pin is `5b1323c7…` — see docs/README.md. The measurements below stand; they were taken against the then-canonical slice.*
<!-- md5-note: benchy -->

## Context

The owner-picked perf target (CLAIM-278/280, Q5/D1): the bridge scan is
213.89 ms = 53.2% of instrumented benchy time — ~1.3 M
`point_in_solid_parity` queries per benchy slice (506 probe chords ×
scanlines × ~17 samples). PR #46 (`vibe/d1-chord-skip`, another agent)
implements the D1 design exactly: `ContourParityIndex::chord_parity_is_constant`
(Y-band candidate sweep + strict orientation tests; any crossing or
near-degenerate contact bails to the per-sample scan) plus the lattice skip in
`collect_bridge_spans_indexed` plus a `chord_skip_matches_brute_force` property
test. Its gates are PENDING (authoring session had no build environment).

This claim: adopt PR #46 — deep soundness review, run every pending gate,
add the project-mandated Lean artifact (the parity-constancy sufficiency
theorem is provable core-only), benchmark the release bridge-stage
improvement, and land per the owner's direct-push approval.

## Steps

1. Plan-first: this file + CLAIM-304 CLAIMED + WORK_LOG line → push to master.
2. Check out `vibe/d1-chord-skip`; full soundness review of the diff:
   - Y-band candidate superset argument (edges registered per Y-span);
   - orientation/degeneracy bail covers every way the half-open
     `(yi > py) != (yj > py)` rule can flip along the chord;
   - the state machine emits nothing for a constant chord;
   - skip chord endpoints match the real sample-lattice domain.
3. Gates on the PR branch:
   - `cargo test -p tessera-slicer --lib` (incl. `chord_skip_matches_brute_force`);
   - benchy slice `cmp`/md5 vs `24ca14d8638cfadb1bb98e6eb56f7b0b` (byte-identical);
   - `audit_lean_algorithms --features lean-profile` PASS on cube + benchy;
   - release-only bridge-stage timing before/after (dev overstates ~1.5×).
4. Lean artifact: `lean/SlicerBridging.lean` sufficiency pin — a chord with
   zero edge crossings has constant even-odd parity (state machine emits
   nothing), core-only proof + dump pin.
5. Land: push fixes/pin to the PR branch; attempt `gh pr merge` (may be
   blocked for this session); if blocked, apply the verified content to
   master directly per the owner's standing approval and note it on PR #46
   for the owner to close. Flip CLAIM-293(D1)/CLAIM-304 to VERIFIED with
   exit codes and the measured speedup.

## Guards

- Byte-identical `.vir` output (md5 gate) — any deviation aborts the landing.
- No edits to files under other agents' open claims (PR #46's branch is the
  only code surface; master gets the same diff).
- All timing claims from `--release` builds only (CLAIM-278 addendum 4).
