# CLAIM-311 — General-angle sorted-crossing fast path for the bridge parity scan

Date: 2026-11-14
Status: CLAIMED (plan-first)
Author: autopilot (Lean 4 formal-verification workstream)
Prior art: CLAIM-304 (chord lattice + CSR band index), CLAIM-307 (span-bound
theorems), CLAIM-309 (angle-0 sorted-crossing fast path), CLAIM-310 (stitch
hash-grid + zero-distance early exit)

## Motivation (measured, post-CLAIM-310)

Benchy lean-profile audit (`supportless, fast prototype, structural`), 3-run
ranges, wall 530 ms:

| stage | ms | share of instrumented (~300 ms) |
|---|---|---|
| bridge spans | 82.3–83.9 | 28.0% (top stage) |
| spline encoding | 58.7 | 19.6% |
| contour stitching | 27.9–28.5 | 9.4% (was 32.6% before CLAIM-310) |

Control experiment (temporary, not committed): replacing the non-angle-0
per-sample `prev_parity.point_in_solid_parity(pt)` with a constant drops
**bridge spans 83.7 → 18.8 ms**. So ~65 ms (78% of the stage) is the
per-sample parity band scan for the three non-zero sweep angles.

The sweep evaluates `candidate_angles = [0.0, π/4, π/2, 3π/4]`
(bridging.rs:358). CLAIM-309's fast path covers only `uy == 0.0` — one of
four sweeps. A band-floor sweep (1.0 → 0.5/0.1/0.05/0.02 mm) measured only
83.7 → 79.5 ms: the cost is the query COUNT × small constant work, not band
crowding. An algorithmic change is required.

## Key insight — CLAIM-309 generalizes verbatim

CLAIM-309 exploited: for angle 0, the parity query height `py = c·ny + s·uy`
is bit-constant along the chord, so the crossing set is a per-chord constant
→ sort once, answer samples by a monotone pointer walk.

For a general angle the +X-ray crossing set is NOT per-chord constant (py
varies). But the even-odd inside test is ray-direction-invariant at generic
points: instead of casting a +X ray from each sample, cast the ray **along
the chord direction +u**. The crossings "to the right of the sample" are
then the crossings of the scanline `c` with the previous layer's edges,
parameterized by `s` — a per-scanline constant list, exactly the structure
CLAIM-309 proved sound:

- `supported(s) = (#{crossings > s}) % 2 == 1` — same `parityGt` shape.
- Sorted list + pointer walk = strict-greater count — same `walkLe` /
  `walk_parity_correct` theorems (REUSED verbatim, no new parity proof).
- Per scanline: collect crossing s-values from a **c-band CSR index over
  the parity index's edges** (each edge's endpoints rotated to (c, s);
  edge registered in every c-band its c-span overlaps), interpolate the
  crossing s with the same guarded linear form the current-contour scan
  already uses (`t = (c − c0)/denom`, `|denom| > 1e-9`, `t ∈ [0,1]`),
  sort ascending, then walk samples.

Cost model: per scanline O(band edges + K log K) instead of
O(samples × band edges); per sample O(1) amortized. Benchy samples per
scanline ≈ 5–30 → expected ~5–10× cut of the ~49 ms non-angle-0 parity
share (angle 0 keeps its dedicated bit-exact path — different crossing
arithmetic, already pinned).

## Lean deliverables (SlicerBridging.lean, extends CLAIM-309 section)

1. **Band-superset soundness lemma** (the new proof obligation): model the
   c-band registration with Int/Nat floor bands,
   `bandOf y = (y − minY) / h`; an edge with c-span `[lo, hi]` is registered
   in bands `[bandOf lo, bandOf hi]`; a scanline that toggles the edge
   satisfies `lo ≤ c < hi`, hence `bandOf lo ≤ bandOf c ≤ bandOf hi` — the
   scanline's band visit set is a superset of the edges it can toggle.
   (Floor monotonicity on non-negative Int division; core Lean, no omega on
   decide-goals — the CLAIM-309 `simp [h]` pattern.)
2. **Reuse**: `parityGt_perm`, `walkLe_le_length`, `walkLe_count_gt`,
   `walk_parity_correct` stand unchanged; the general-angle walk is the same
   function on the s-parameterized crossing list.
3. **Executable pins** (plain `decide`, axiom-free): band containment on a
   concrete lattice + a chord-parity walk pin distinct from the CLAIM-309
   ones (e.g. crossings at s ∈ [1, 4, 9], samples at s = 0/4/9 →
   inside/inside/outside pattern via strict-greater parity).

## Rust deliverables (bridging.rs)

1. `ContourParityIndex::c_band_crossings_at(...)` seam: given the angle's
   (nx, ny, ux, uy), build (per call — the index build is 2 ms total today)
   a c-band CSR over `self.edges` and expose a
   `push_crossings_on_scanline(c, out)` that interpolates crossing s-values
   with the guarded form above. CSR two-pass build, mirroring the existing
   y-band build (CLAIM-304).
2. `collect_bridge_spans_inner`: extend the fast-path branch — `angle0`
   keeps the existing path; otherwise `fast && !base_intervals.is_empty()`
   builds the per-scanline sorted crossing list once and the sample loop
   walks it with `s_curr` (pointer reset per interval, as CLAIM-309).
   `fast = false` (tests) keeps the legacy per-sample `point_in_solid_parity`
   verbatim.
3. Property test `general_angle_sorted_crossings_equivalence`: randomized
   contours, all four sweep angles, asserting span f64 fields bit-identical
   fast vs legacy (`to_bits`), plus on-crossing degenerate cases documented
   as the only licensed divergence (generic-point equivalence).

## Equivalence & gates

- Generic-point equivalence: both formulations compute the even-odd
  inside test; they can differ only when a sample lies exactly on a prev
  edge or a ray passes exactly through a vertex (measure-zero; benchy md5
  arbitrates). If md5 changes: document + re-pin per the CLAIM-304
  precedent (output remains inside the CLAIM-307 span error bound — in
  fact the chord-walk parity is the same even-odd rule, so any change is a
  tie-break change, not a systematic shift). If md5 unchanged: pure win.
- `lake build` 0 sorry; golden regen only if pins added; bridge
  debug+release; `lean_formal_verification` 5/5; lib tests;
  `./tools/verify_suite` 6/6.
- A/B: stash-verified legacy vs fast on the benchy audit, 3 runs each.
  Keep if net-positive; else document the kill (CLAIM-304 precedent) and
  leave the legacy path default.

## Expected outcome

bridge spans 83 ms → ~25–35 ms (−60–70%); wall 530 → ~480–495 ms. The
stage-share crown then passes to spline encoding (58.7 ms) — next loop
iteration.
