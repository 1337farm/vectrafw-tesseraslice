# Benchy layer-42 role census — per-role beads + vertex-lengths (release, read-only)

Date (UTC): 2026-11-01
Repo: `/home/fff/vectrafw-tesseraslice` (dirty tree — other work in flight; this probe changed no code)
Purpose: decisive probe for `docs/audit/DECK_SKIN_VS_PATTERN.md` §3 (CLAIM-111/C4):
separate bead-split count inflation (C3a) from true length growth (C4) on deck layer 42.

## Method (exact, read-only run, no code changes)

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cd /home/fff/vectrafw-tesseraslice
VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl 42 > /tmp/benchy_L42.tsv 2>/tmp/benchy_L42.stderr; echo EXIT:$?
```

Result: `EXIT:0`.

Step-2 verify (exact output):

```text
-rw-r--r-- 1 dan dan 20K Nov  1 18:08 /tmp/benchy_L42.tsv
185 /tmp/benchy_L42.tsv
185 (grep -c .)
```

185 TSV lines = 185 beads on layer 42. TSV columns (from
`crates/vectra-cli/examples/dump_layer.rs:36-44`): idx, role_tag,
is_closed_loop, nverts, `x,y x,y ...` points. Lengths below are chord sums
over consecutive stored vertices (python3 `math.hypot`), i.e. vertex-length,
not analyzer arc-length — expect ~1 mm under `audit_print` arc lengths
(`VectraIrQuinticSplinePacket` arc = 8× `eval_position` samples, not chords).

Stderr role census for layer 42 (verbatim):

```text
profile: layer_h=0.228 outer_w=0.42 inner_w=0.42 perimeters=4 brick=true solid_top=4 solid_bottom=3
layer 42 z=9.80: {"Bridge::Line": 2, "Infill::Gyroid": 37, "Perimeter::BrickStaggeredFull": 4, "Perimeter::HoleOuter": 2, "Perimeter::Inner": 2, "Perimeter::Outer": 2, "Skin::SolidBottom": 10, "Skin::SolidTop": 123, "Skin::TopSurface": 3}
```

Bead-count cross-check: 2+37+4+2+2+2+10+123+3 = 185 = `wc -l`. ✓

## Per-role beads × vertex-length (layer 42, z=9.80)

| role | beads | total_mm | mean_mm/bead |
|------|------:|---------:|-------------:|
| Bridge::Line | 2 | 9.26 | 4.63 |
| Infill::Gyroid (sparse) | 37 | 98.04 | 2.65 |
| Perimeter::BrickStaggeredFull | 4 | 408.49 | 102.12 |
| Perimeter::HoleOuter | 2 | 42.58 | 21.29 |
| Perimeter::Inner | 2 | 202.79 | 101.39 |
| Perimeter::Outer | 2 | 205.91 | 102.95 |
| Skin::SolidBottom | 10 | 4.47 | 0.45 |
| Skin::SolidTop | 123 | 85.67 | 0.70 |
| Skin::TopSurface | 3 | 2.67 | 0.89 |
| **TOTAL** | **185** | **1059.87** | — |

Aggregates: skin (Bottom+Top+TopSurface) = **136 beads / 92.80 mm**;
sparse (Gyroid) = **37 beads / 98.04 mm**; bridge = 2 / 9.26 mm.

## Cross-check vs CLAIM-110 `audit_print` layer-42 lengths

CLAIM-110 (`docs/audit/BENCHY_DECK_AFTER_FIX.md`): L42 `n3=93 / n4=99`
(role codes 3 = skin/solid, 4 = infill; code 5 = bridge = 9 mm).

This census: skin 92.80 ≈ 93 ✓, gyroid 98.04 ≈ 99 ✓ (chord-vs-arc ~1 mm),
bridge 9.26 ≈ 9 ✓; perimeters/brick/hole map to codes 1/2/11/12
(Outer 205.91≈206, Inner 202.79≈203, HoleOuter 42.58≈43, Brick 408.49≈409). ✓
Dump-vertex mm and audit arc-mm agree → the dump census is a faithful
per-role decomposition of the CLAIM-110 numbers.

## Verdict: which C4 sub-case holds

Pre-fix baseline (CLAIM-107, `docs/audit/BENCHY_DECK_ROLES.md`): L42 `n3=11 / n4=74`.
Post-fix (CLAIM-110 + this census): L42 `n3=93 / n4=99`.

On the **same single layer 42**, skin mm went 11 → 93 (up) **and** sparse mm
went 74 → 99 (up). Per the `DECK_SKIN_VS_PATTERN.md` §3 verdict rule:

- **C4(i) layer-set/count inflation and C3a bead-split-only are RULED OUT as
  the length explanation.** A layer-set/sum effect cannot raise both roles'
  mm on one fixed layer, and bead splitting (37 gyroid fragments from mask
  cuts at `solid_layers.rs:604-612`) raises bead *counts*, not mm — yet mm
  genuinely grew 74 → 99.
- **both-mm-up holds → C4(ii)/(iii): previously-gapped sparse now filling,
  and/or profile/density moving both lengths.** The run profile is identical
  pre/post (`layer_h=0.228 outer_w=0.42 inner_w=0.42 perimeters=4 brick=true
  top=4 bottom=3`), so no external profile knob changed between the runs —
  (iii) as a run-setting change is out. Best fit is **C4(ii)**: the CLAIM-109
  `kind_at` gate fix expanded solid classification (skin 11→93 mm) while
  true-sparse regions previously left gapped now fill with pattern where the
  hardened mask (`solid_layers.rs:618-621`) says sparse (74→99 mm).

Follow-up per C4(ii): check L42 for C2 phantoms (skin-gap xy with neither
skin nor sparse) vs newly-filled sparse runs via `layer_proof_audit`; if
solid-classified xy carries sparse beads, reopen C1 with the producing branch.
Deck gate still FAILs (L42 role4_frac 0.5156 ≫ 0.02) — consistent with
CLAIM-110 STILL-FAILING.
