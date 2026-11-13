# PLAN 2026-11-12 — Lean P2 Proof-Strength Round (CLAIM-286)

Follow-up to CLAIM-287 (proof-strength audit, PR #43): executes the three P2
items deferred from that plan (§ F4/P2 list). Same constraints: pure Lean 4
core, no Mathlib, `Int`/`Nat` + `omega`/`decide`/`simp`, small diffs, one
commit per logical change.

## Findings being addressed (from the CLAIM-287 audit)

- **F5** `lean/SlicerMotion.lean`: `stopDist v a = (v*v)/(2*a)` uses floor
  division. A deceleration budget must round **up** — a floored budget
  claims less stopping distance than physically needed is the safe direction
  for *distance available*, but as a *required* budget the floor can
  under-cover the kinetic energy `v*v` by up to `2*a - 1`. No lemma states
  either direction.
- **F6** `lean/SlicerInfill.lean`: `no_bridge_when_fully_supported` /
  `all_bridge_when_air` assume global (`∀ s`) support/air. The useful form is
  the **local** interval hypothesis.
- **F7** `lean/SlicerSupports.lean`: `no_support_under_solid` is a
  definitional gate; the module lacks the real geometric invariant that
  pillar layers are strictly below the overhang's own layer, and a
  pillar-vs-solid collision gate.

## Fix plan

- **Y1** `SlicerMotion.lean`: add `stopDistCeil v a := (v*v + 2*a - 1)/(2*a)`
  with `stopDistCeil_covers_energy` (`v*v ≤ stopDistCeil v a * (2*a)`, the
  safety direction), `stopDist_le_stopDistCeil`, and a pin showing the floor
  losing a unit (`stopDist 3 2 = 2` vs `stopDistCeil 3 2 = 3`).
- **Y2** `SlicerInfill.lean`: add `no_bridge_when_supported_on_interval`
  (hypothesis only on `[a, b)`); restate `no_bridge_when_fully_supported` as
  its corollary.
- **Y3** `SlicerSupports.lean`: add `pillar_below_overhang_layer` (for
  `h ≤ zMin`, every pillar layer `l` satisfies `(l : Int) < zMin / h` —
  generalizes the `no_pillar_on_overhang_layer` pin), plus a
  `pillarPlacementOK` collision gate with `pillar_ok_never_solid`.

## Gates

All modules `lean` exit 0, zero new warnings; `lake build` green;
`#print axioms` on new theorems shows no `sorryAx`; `validate.sh` offline
steps. Rust gate names untouched (none of the Y-targets are pinned by
`lean_formal_verification.rs`).

## Non-goals

- No Rust source changes (offline sandbox, no crates.io).
- No executable Lean↔Rust contract bridge (F4) — still blocked on network.
