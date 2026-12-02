# PLAN — CLAIM-309: angle-0 sorted-crossing fast path for the bridge parity scan

> *md5 note (CLAIM-965): the md5 quoted here was the pin on this document's date. CLAIM-924 (`0682718`) has since moved the canonical benchy slice, so the current pin is `5b1323c7…` — see docs/README.md. The measurements below stand; they were taken against the then-canonical slice.*
<!-- md5-note: benchy -->

Date: 2026-11-14
Claim: CLAIM-309
Branch: direct to master (owner-approved) or `vibe/angle0-sorted-crossings-1d74d0` if master moves.
Recorded candidate (CLAIM-304 close-out): "sorted-crossing fast path for angle-0
horizontal bridge chords (~25% of samples, est. ~12% stage gain)".

## Problem

`collect_bridge_spans_indexed` samples each chord at lattice points and asks
`prev_parity.point_in_solid_parity(pt)` per sample. Every query is a full band-edge
scan: fetch the Y-band's edge list, evaluate the toggle predicate + intersection
arithmetic per edge, count. With the CLAIM-304 doubled step the benchy still runs
~4.5M parity queries across the 4-angle sweep; the angle-0 quarter (~1.1M queries)
re-scans the SAME edge set once per sample, because along an angle-0 chord the
query height `py` is constant.

## Key observation (exactness)

For angle 0.0: `ux = cos_f32(0.0) = 1.0`, `uy = sin_f32(0.0) = 0.0` (both exact),
so the sample point is `pt = [c*nx + s*ux, c*ny + s*uy] = [s, c]` **bit-exactly**
(`c*1.0 + s*0.0 = c`; `s*1.0 + c*(-0.0) = s`). Therefore along one chord:

- the Y-band index entry is the same for every sample (`band(c)`), and
- the toggle predicate `((yi > py) != (yj > py))` is the same for every sample, and
- the crossing abscissa `x_at = (xj - xi) * (py - yi) / (yj - yi + 1e-12) + xi`
  is a per-edge constant.

The original query counts edges with `toggle && (px < x_at)`; since the toggle set
is px-independent, `inside(s) = #{x_at > s} mod 2` over the chord's crossing list.
Sort the crossings once per chord; then a monotone pointer walk answers each sample
in O(1) amortized: advance `ptr` while `xs[ptr] <= s`, `inside = (m - ptr) % 2 == 1`.
Parity is order-independent, so sorting cannot change the answer — the fast path is
**bit-exact equivalent by construction**, not approximately equal.

Scope guard: only chords with `uy == 0.0` (exactly the angle-0.0 candidate; the
other three candidates have `uy` ≈ 0.707/1.0/0.707). Holes are unaffected (hole
subtraction operates on base intervals, not on parity). Span output must stay
**byte-identical** — no md5 re-pin.

## Lean artifact (proof first, per project instruction)

Extend `lean/SlicerBridging.lean` (sorry-free, core-only):

1. `parityGt (xs : List Int) (s : Int) : Bool` — model of the even-odd inside test:
   `(xs.filter (· > s)).length % 2 == 1`.
2. `walkLe` — model of the Rust pointer walk: count of leading elements `≤ s`.
3. `Asc` — self-contained inductive ascending-list predicate (core `List.Sorted`
   API is awkward for this induction).
4. Theorem `walkLe_le_length` (walk never over-runs; needed for Nat subtraction).
5. Theorem `walkLe_count_gt` : for `Asc xs`, `xs.length - walkLe xs s =
   (xs.filter (· > s)).length` — the pointer walk computes the strict-greater
   count on sorted input (induction on `Asc`; the `x > s` case uses the ascending
   hypothesis to show every tail element is `> s`).
6. Corollary `walk_parity_correct : Asc xs → parityGt xs s =
   ((xs.length - walkLe xs s) % 2 == 1)` — the Rust `(m - ptr) % 2` decision.
7. Theorem `parityGt_perm` : parity is permutation-invariant
   (`List.Perm.filter` + `length_eq`, verified available in core 4.35) — sorting
   the crossing list is sound.
8. Contract pins in `ContractDump.lean` + golden regen (e.g. `parityGt [5,1,4] 2 =
   true`, sorted-vs-unsorted agreement, walk pins).

## Rust artifact

1. `ContourParityIndex::sorted_crossings_at_y(&self, py: f64) -> Vec<f64>` — pub
   seam: iterate `band(py)` edges, push `x_at` for every toggling edge using the
   EXACT expression from `point_in_solid_parity` (same op order), sort ascending.
2. Hot path: in `collect_bridge_spans_indexed`, when `uy == 0.0`, build the
   crossing list once per chord (lazily, only when the chord has base intervals)
   and answer samples via the pointer walk (`ptr` reset per interval — intervals
   are disjoint ascending, so per-interval reset is O(m) and trivially correct).
   Internal `fast: bool` parameter on the inner implementation so tests can force
   the parity path.
3. Property test: randomized deterministic polygon pairs (multiple seeds/shapes,
   including samples that land exactly on crossings and degenerate near-vertical
   edges) — spans from `fast = true` and `fast = false` must be **bit-identical**
   (assert on the raw `f64` fields of `BridgeSpanSegment`).

## Measurement gate (CLAIM-304 lesson: measure, kill if net-negative)

- Baseline: current master benchy stage timings (bridge spans ~96–112 ms).
- A/B: fast path on/off (the `fast` flag makes this a one-line toggle).
- Keep only if net-positive on the benchy AND all gates pass; otherwise document
  the kill with numbers (CLAIM-304 precedent) and record the finding.

## Gates

`lake build` (0 sorry) · golden diff · bridge debug+release ·
`lean_formal_verification` 5/5 · lib tests · `verify_suite` 6/6 ·
LEAN-PERF-REGRESSION PASS · benchy `.vir` md5 **unchanged**
(`ea0a39af6b1a737944a750fa61df4703`) — byte-identity is the equivalence headline.

## Ledger

CLAIMED entry + WORK_LOG line pushed BEFORE implementation; VERIFIED addendum with
exit codes + A/B numbers after.
