# Q4 Grid-Step A/B — calibration_cube.stl (0.05 / 0.10 / 0.20 mm)

Date (UTC): 2026-11-01
Repo: `/home/fff/vectrafw-tesseraslice`
Profile: dev (fast, no `--release`). No benchy run.
Scope: example-only runs. The ONLY file touched temporarily was
`crates/vectra-cli/examples/layer_proof_audit.rs` (`GRID_STEP_MM` constant);
it was restored to `0.10` afterwards (verified `0.10` by grep). No committed
behavior changed.

## Method (exact commands)

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cd /home/fff/vectrafw-tesseraslice
# 1. Temporarily set `const GRID_STEP_MM: f64 = 0.05;` in
#    crates/vectra-cli/examples/layer_proof_audit.rs (line 38), then:
cargo run -p vectra-cli --example layer_proof_audit -- tests/fixtures/calibration_cube.stl /tmp/cube_lp005.json
# 2. Temporarily set `const GRID_STEP_MM: f64 = 0.20;`, then:
cargo run -p vectra-cli --example layer_proof_audit -- tests/fixtures/calibration_cube.stl /tmp/cube_lp020.json
# 3. Restore `const GRID_STEP_MM: f64 = 0.10;` and verify:
grep -n "GRID_STEP_MM" crates/vectra-cli/examples/layer_proof_audit.rs
```

Both runs exited 0. Tool stdout (full, 2 lines each):

```
layers=43 skipped_empty=0 census_mode=0 out=/tmp/cube_lp005.json
mean miss=0.3017 phantom=0.0000 double=0.1884 max_miss=0.5163 at layer 3
```

```
layers=43 skipped_empty=0 census_mode=0 out=/tmp/cube_lp020.json
mean miss=0.2924 phantom=0.0000 double=0.1645 max_miss=0.5232 at layer 3
```

JSON cross-check (`miss`/`phantom`/`double` keys recomputed over all 43
proofs) matches the tool summaries exactly:
`/tmp/cube_lp005.json` → `0.3017/0.0000/0.1884 max 0.5163@3`;
`/tmp/cube_lp020.json` → `0.2924/0.0000/0.1645 max 0.5232@3`.

## Results table (mean over 43 layers)

| Grid step (mm) | miss   | phantom | double |
|----------------|--------|---------|--------|
| 0.05 (this run) | 0.3017 | 0.0000  | 0.1884 |
| 0.10 (prior baseline, half-max fix) | 0.3043 | 0.0000 | 0.1987 |
| 0.20 (this run) | 0.2924 | 0.0000  | 0.1645 |

Max-miss layer is 3 at all three steps (0.5163 / ~0.51 / 0.5232).
Phantom is exactly 0.0000 at all three steps.

## Verdict: finer grid does NOT reduce miss — C1-as-cause rejected

No. Halving the step 0.10 → 0.05 mm moves miss 0.3043 → 0.3017
(Δ = −0.0026, under 1% relative); quadrupling the step range 0.05 → 0.20 mm
moves miss only 0.3017 → 0.2924 (Δ = −0.0093). Miss is flat across a 4×
sampling-density range, and phantom stays exactly zero throughout.

Per `docs/audit/Q4_MISS_TRIAGE.md` §2 (C1), grid aliasing as the (sole or
amplifying) cause predicts miss↔step sensitivity with double roughly flat.
The observed step-insensitivity is the opposite: the ~0.30 miss level
persists independent of probe density, so it is a genuine coverage deficit
(envelopes systematically narrow / real gaps), not a sampling artifact.
C1 grid-aliasing is therefore rejected as the explanation for the cube miss;
it can at most contribute edge noise at the ~0.01 level.
