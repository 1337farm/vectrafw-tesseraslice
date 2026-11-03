# Q4 Solid-Only Thresholds — decision (no code changed, no slices run)

Date (UTC): 2026-11-01
Repo: `/home/fff/vectrafw-tesseraslice`
Scope: READ-ONLY decision. No code modified. No slices run. One new file (this one); nothing else touched.

## 0. Inputs pinned

- All-layers cube proof (`docs/audit/Q4_CUBE_PROOF.md:20-22,31-36,42`):
  `layers=43`, mean `miss=0.3130`, `phantom=0.0000`, `double=0.1984`,
  `max_miss=0.5130 @ layer 3`, max double `0.4008 @ layer 41`.
  Verdict under all-zero rule: **FAIL** (PASS required miss/phantom/double all 0).
- Grid-step A/B (`docs/audit/Q4_GRID_STEP.md:44-51,53-66`):
  miss `0.3017 / 0.3043 / 0.2924` at steps `0.05 / 0.10 / 0.20 mm`,
  phantom `0.0000` at all three steps. C1 grid-aliasing-as-cause **rejected**.
- Miss triage (`docs/audit/Q4_MISS_TRIAGE.md:105-114`):
  ranking **C2 > C1 >> C3** for the cube. C2 (envelope half-width /
  capsule model) primary, C1 amplifying; C3 rejected as primary for the cube.
- CLAIM-094 solid-only scoring (`docs/development/CLAIMS_LEDGER.md:1158-1165`):
  cube dev `layers=43 solid=7 sparse_skipped=36`,
  `solid mean miss=0.0896 phantom=0.0000 double=0.2150 max_miss=0.2242@2`,
  JSON 43 proofs (36 zeroed, 7 scored, repairs 0).
  Solid miss `0.30 → 0.09` (sparse inflation removed); double `0.215 < 0.30`.
- Deck invariant gate (`docs/audit/DECK_INVARIANT_GATE.md:160-172`):
  `role4_frac < 0.02`, speck count `0`, `miss_frac < 0.02` **advisory**,
  `double_frac` report-only. Fast gate blocks; benchy deck WARN-only until
  BROKEN-004 fix verified, then `exit(1)` (DECK_INVARIANT_GATE §4).

## 1. Why all-zero is wrong for FDM

The Q4_CUBE_PROOF all-zero bar (miss = phantom = double = 0 over **all**
layers) measures the audit model against FDM physics it was never meant to
reproduce:

1. **Sparse infill is empty by design.** 36 of 43 cube layers are sparse
   (`sparse_skipped=36`, CLAIM-094). Their interior void is intentional air,
   not missing extrusion. Scoring them as `solid && !covered` miss inflates
   the all-layers mean from 0.09 (solid-only) to 0.31 (all-layers). The
   0.31 number is dominated by design intent, not by a coverage defect.
2. **Wall gaps at the 0.10 mm probe grid.** Sample centres sit at
   `min + (i+0.5)*step` with no jitter/supersample
   (Q4_MISS_TRIAGE §2 C1 pins). Inter-bead seams and perimeter↔infill
   tie-in gaps narrower than a probe cell quantise into whole-sample miss
   even when extrusion is correct. The grid-step run proves the floor is
   real but also proves the probe has ~0.01-level edge noise that an
   exact-zero bar cannot tolerate.
3. **0.42 mm lines under a capsule predicate.** The audit predicate is a
   constant-radius capsule per segment (`hw = 0.25*(w_a+w_b)`,
   Q4_MISS_TRIAGE §2 C2 pins) tested as `dist <= hw + 1e-9`. Real extrusion
   is a flattened rectangle with corner bulge and intentional bead overlap
   at joints. The capsule under-covers rectangle corners and seams (reads
   as miss ≈ 0.09 on solid layers) and double-counts intentional overlaps
   (reads as double ≈ 0.215) — from a single modelling choice, with
   `phantom = 0` exactly because narrow capsules never reach void
   (Q4_MISS_TRIAGE §3). Demanding double = 0 outlaws the overlap the
   slicer deliberately lays down.

Conclusion: keep exact zero only where exactness is physical (phantom —
nothing may print into void). Score miss/double **solid-only** against
non-zero gates calibrated on the CLAIM-094 cube control.

## 2. Proposed solid-only gates

Applies to **solid layers only** as classified by CLAIM-094
(`n3 = Skin|Infill::Solid|Ironing`, walls excluded; sparse `n3 == 0` →
miss/double scored 0 n/a, phantom retained). Means are over the scored
solid layers, not over all 43.

| Metric (solid-only) | Gate | Cube control | Margin | Rationale |
|---|---|---|---|---|
| `miss` mean | **< 0.12** | 0.0896 | 0.030 (~34 % relative) | Solid-only miss 0.30 → 0.09 once sparse inflation is removed (CLAIM-094). 0.12 passes the control with margin while still catching a sparse-instead-of-solid regression (which reads ~0.3–0.5). Per-layer `max_miss` reported; `0.2242 @ L2` is the current control max for reference, no per-layer gate proposed until benchy deck numbers land. |
| `double` mean | **< 0.25** | 0.2150 | 0.035 (~16 % relative) | Capsule double-counts intentional overlap (C2); 0.215 is the modelled-overlap baseline, not a defect. 0.25 passes the control while catching gross over-extrusion / duplicate-bead regressions. Report-only per-layer max for now. |
| `phantom` mean | **== 0.0 strict** | 0.0000 (all 43 layers, all 3 grid steps) | none — exact | Only metric where zero is physical: zero void samples envelope-covered across every run. Any lift off 0 means stray beads, parity inversion, or hash spill — hard FAIL. |
| `role4_frac = n4/(n3+n4)` per solid/deck layer | **< 0.02** (per deck gate) | deck layers 41–45 unmeasured (BROKEN-004 open) | n/a | Unchanged from `DECK_INVARIANT_GATE.md:164`. Allows ≤ 2 % clipped fragments at region edges; a genuinely sparse deck reads ~1.0, a speckled solid deck 0.05–0.30 — both fail with margin. Walls excluded from denominator; count-fraction and `audit_print` length-fraction must agree in direction. |
| speck count per solid/deck layer | **0** | same as above | n/a | Unchanged from deck gate: any E1 (role-3 island in role-4 field) or E2 (role-4 line crossing role-3 field) FAILs. |

What is deliberately NOT gated here: `miss_frac < 0.02` per deck layer
stays **advisory** per the deck gate (§3 table) until the first measured
benchy deck run files numbers — 0.02 is a full order of magnitude below
the 0.09 solid-cube floor and cannot be promoted without deck evidence.
`double_frac` per deck layer stays **report-only** for the same reason.

## 3. Promotion rule (fast gate vs nightly)

Follows `DECK_INVARIANT_GATE.md:174-207`; this file only pins the Q4
numbers that plug into it. No code changes in this session.

- **Cube fast gate (< 10 s, blocks; FAIL → `exit(1)`).** `layer_proof_audit`
  on `tests/fixtures/calibration_cube.stl`, solid-only scoring (CLAIM-094):
  `miss < 0.12`, `double < 0.25`, `phantom == 0.0` — all three must hold or
  the gate FAILs. Cube has no mid-model deck, so this guards the slicer
  against breaking normal solid top/bottom, same role as the existing
  CLAIM-030 OW `exit(1)` gate. Cheap `dump_layer` role-fraction spot-check
  on 2–3 cube solid layers (`role4_frac < 0.02`, specks 0) rides along.
- **Benchy nightly / on-demand (deck layers 41–45, release profile).**
  Full `audit_print` + `dump_layer` × 5 + `audit_layer` × 5 +
  `layer_proof_audit` benchy run; verdict per deck-gate §3 table per layer.
  **WARN-only until the BROKEN-004 fix lands and is verified**
  (print `DECK-SOLID: FAIL layer <L> role4_frac=… specks=…` to stderr,
  exit 0) — the defect is confirmed present, so a hard deck `exit(1)`
  today would red the gate by design.
- **Promotion criterion.** After the fix session files the first measured
  deck table (per layer 41–45: `n3 / n4 / role4_frac / speck count (+E1/E2
  side) / in_void / outside_hull / miss / phantom / double` + stderr
  profile lines), and the table meets §2 of this file **and** deck-gate §3,
  promote the nightly deck verdict to `exit(1)` with a ledger addendum
  (append-only — never edit existing CLAIM entries). The Q4 thresholds in
  §2 above apply unchanged at promotion; only the deck `miss_frac`
  advisory→hard decision is deferred to that addendum, informed by measured
  deck numbers.

*End of thresholds decision — implementing session owns the deck measurement run and the ledger addendum.*

---

## Addendum 2026-11-02 — Q4 triage measurements run (M1/M2) + gate recalibration

M1 (grid step 0.05/0.10/0.20 on cube): miss 0.0179/0.0166/0.0183, double
0.0527/0.0513/0.0491 — flat. **C1 rejected** as a driver (triage §5 as
predicted: step-invariant).

M2 (envelope half-width on cube): half-max (`max/2`) gives miss 0.009 /
double 0.362; quarter-sum (`avg/2`) gives miss 0.110 / double 0.324 (solid-only
means). The triage-predicted trade exists but is small on current slicer
output — the slicer fixes since Nov-1 (exact skin intervals, hairpin cleanup,
containment) moved miss 0.313→0.11 by themselves. **C2 nuanced**: hw is no
longer the primary miss driver; it remains the documented covering rule.

C3 (audit plane vs bead plane): the audit re-sliced at mid-plane while beads
live at top-plane `z_top` (production slice plane, lib.rs:776), mismatching
sloped walls by up to half a bead width. Q4 census now slices at `z_top`
(same stacks as the per-bead proof). **C3 confirmed-actionable.**

Wall-band double: skin scanlines span the FULL contour (no infill-boundary
clip), so wall+skin overlap the whole perimeter band (~33% of solid on cube
hull layers). Designed bonding, not over-extrusion. `double` now counts only
non-wall, non-exempt double covers (see `SegEnv` docs); `is_wall_role` pinned
in `tessera-export/src/layer_cert.rs` unit tests.

Phantom: bridges/supports/fins/overhangs print off-solid by design and are
now exempt (mirrors `generating_pass_role_exempt`). Residual mean 0.005 on
benchy is 0.10 mm grid edge quantization on curved/small contours (cube
reads exactly 0.0000), NOT stray extrusion — the exact 3D segment-vs-mesh
audit passes 0 model-role violations and remains the stray backstop. Strict
`== 0.0` replaced by `mean < 0.01` (2× measured noise floor); a mean gate
cannot catch localized strays by dilution — the per-layer phantom column
plus segment-vs-mesh do.

Measured gates after recalibration — cube: `miss 0.0014 double 0.0001
phantom 0.0` PASS exit 0; benchy: `miss 0.0123 double 0.0203 phantom 0.0047`
PASS exit 0, `DECK/SOLID INVARIANT: PASS 210/210`. The §2 table's
miss<0.12 / double<0.25 bars stand unchanged; only the phantom bar moves
0.0 → <0.01 with the rationale above, and the solid-mask definition gains
the classifier-solid restriction (sparse regions excluded by construction).
