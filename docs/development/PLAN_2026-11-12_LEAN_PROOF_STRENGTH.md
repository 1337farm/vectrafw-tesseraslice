# PLAN 2026-11-12 — Lean Proof-Strength Audit & Remediation (CLAIM-287; renumbered twice — CLAIM-276 collided with the OOB-gate claim, CLAIM-279 with the Q1 CRC claim)

**Status**: CLAIMED → executed in this branch
**Owner**: AUTO (this session)
**Scope**: `lean/*.lean` only (no Rust behavior changes; `crates/tessera-slicer/tests/lean_formal_verification.rs` name pins are respected)
**Toolchain**: Lean 4.35.0 bootstrapped from GitHub releases (see `lean/README.md` § "Toolchain bootstrap from GitHub releases"); `lean` exit 0 + `lake build` green are the per-commit gates.

## 1. Audit method

1. **Axiom audit** — `#print axioms` appended for every theorem in all 16 modules, compiled with lean 4.35.0. Result: **zero `sorryAx` anywhere**; all theorems depend only on `propext`, `Quot.sound`, and occasionally `Classical.choice` (all benign Lean standard axioms). No proof is un sound.
2. **Tautology sweep** — every theorem whose proof body is a single `exact h…` / restatement of a hypothesis was flagged and manually re-derived.
3. **Statement-strength review** — each module read against the Rust source it claims to model; defs whose conclusion unfolds to exactly the hypotheses were flagged as reverse-engineered.

## 2. Findings

### F1 (P0, vacuous — hypothesis ≡ conclusion)
| Location | Theorem | Evidence |
|---|---|---|
| `lean/TesseraSliceSpec.lean:565` | `curvature_bounded_feedrate_prevents_centripetal_overshoot` | statement `P → P`, proof `exact h_bound`; no feedrate/overshoot content |
| `lean/TesseraSliceSpec.lean:524` | `scanline_even_odd_parity_inside_segment` | `(2*idx+1)%2=1 → (2*idx+1)%2=1`, proof `exact h_odd` |
| `lean/TesseraSliceSpec.lean:540` | `medial_axis_variable_width_coverage_exact` | `beadCoversCorridor` unfolds to exactly the two hypotheses (reverse-engineered def) |
| `lean/SlicerMotion.lean` | `exit_speed_bounded` | hypothesis `v1² ≤ v0²+2as` ⊢ `v1² ≤ speedSqAfter v0 a s` — identical after `unfold`, proof `exact hfeas` |

### F2 (P0, semantically broken model)
| Location | Def | Problem |
|---|---|---|
| `lean/SlicerMotion.lean` | `peakSpeed := min vMax (v0*v0 + 2*a*s)` | `min` of a speed with a speed² term (dimensional bug); `peakSpeed_le_vMax` trivially true |

### F3 (P1, missing geometric link)
- No theorem connects ring **vertex order** to sign: the real `ensure_winding` operation reverses vertex order, but the spec models it as flipping a stored scalar (`ContourAreaModel.signedArea`, `TesseraSliceSpec.lean:281`).
- `SlicerWallWinding.lean` proves `outer_not_hole` but not the converse `hole_not_outer`.

### F4 (P2, weak-but-real — deferred)
- `SlicerSupports.lean` `no_support_under_solid`: definitional gate (`supportAllowed := isOverhang`); needs a pillar-vs-solid collision model to become substantive.
- `SlicerInfill.lean` `no_bridge_when_fully_supported` / `all_bridge_when_air`: maximally strong hypotheses; `bridge_monotone_in_support` in the same file is the real content.
- `stopDist := (v*v)/(2*a)` floor division: deceleration budgets should round up; rounding-direction lemma missing.
- **No Lean↔Rust executable bridge** beyond textual checks + a few contract tests (`wall_solid_bond.rs:666` pattern); Rust-side work is blocked in this sandbox (no crates.io network) — deferred with explicit note.

### Non-findings (verified clean)
- Axiom audit (above); `three_point_shortcut_unsound` is an honest counterexample pin, not vacuous; `pairIntervals_length`, `countP_const_between`, `layerZ_strict_mono`, `clampOffset_bounds`, `nesting_depth_flips`, `stopDist_monotone`, `bridge_monotone_in_support`, `two_opt_gain` are genuine general theorems.

## 3. Fix plan (this branch, in order)

- **X1** `TesseraSliceSpec.lean` `scanline_even_odd_parity_inside_segment` — restate (name pinned by `lean_formal_verification.rs:105`, must keep): drop the useless hypothesis; prove the real pairing fact `(2*idx) % 2 = 0 ∧ (2*idx+1) % 2 = 1` (paired crossings have opposite parity ⇒ the interval between pair `idx` is an inside interval), hypothesis-free and strictly stronger.
- **X2** `TesseraSliceSpec.lean` `medial_axis_variable_width_coverage_exact` — redefine `beadCoversCorridor` as pointwise medial-axis coverage (`∀ p ∈ [0, width], |2p − width| ≤ bead_w`) and prove the **iff**: coverage ↔ `width ≤ bead_w` (narrow beads provably leave uncovered corridor ends). Old `h_match`/`h_bounds` hypotheses eliminated.
- **X3** `TesseraSliceSpec.lean` `curvature_bounded_feedrate_prevents_centripetal_overshoot` — restate as the real deceleration guarantee: `centripetalAcc v κ ≤ a_max → v' ≤ v → centripetalAcc v' κ ≤ a_max` (bound at the apex bounds every slower speed on the arc), plus a numeric pin.
- **X4** `SlicerMotion.lean` — replace `peakSpeed` with `peakSpeedSq := min (vMax*vMax) (v0*v0 + 2*a*s)` (dimensional fix) + `peakSpeedSq_le_vMax_sq`; replace `exit_speed_bounded` with the lookahead **chain lemma** `lookahead_chain_feasible`: `v1² ≤ v0²+2as → v2² ≤ v1²+2at → v2² ≤ v0²+2a(s+t)` (energy feasibility composes across segments — the actual lookahead invariant).
- **X5** `SlicerWallWinding.lean` — add `lastOf`/`chainSum` machinery and prove `signedArea2 ring.reverse = -signedArea2 ring` (the vertex-reversal ↔ sign-flip link that grounds `ensureWinding`), plus the converse `hole_not_outer`.
- **X6** Gates: `lean <all 16 modules>` exit 0, `lake build` green from clean; `sh tools/validate.sh` (offline steps); ledger CLAIM-287 addendum VERIFIED; WORK_LOG sync; PR updated.

## 4. Explicit non-goals (this round)
- No Rust source changes (offline sandbox: no crates.io). Executable contract-test bridge (F4) is the next round, on a networked host.
- No Mathlib: all proofs stay in the established pure-core subset (`Int`/`Nat`, `omega`, `decide`, `simp`, structural/well-founded recursion).

## Delivery note (2026-11-12, post-execution)

- X1-X4 landed on `vibe/lean-proof-strength-1d74d0` (this PR).
- X5 targets `lean/SlicerWallWinding.lean`, which lives on the CLAIM-271 branch `vibe/lean-wall-winding-1d74d0` (PR #42, not yet merged); it was therefore delivered in place on that branch (commit `106fada`) to avoid a conflicting duplicate when both PRs merge. Ledger: CLAIM-287 addendum.
- X6 gates all green: 16/16 modules `lean` exit 0, `lake build` green, `validate.sh` exit 0 (headless smoke env-blocked offline, pre-existing).
