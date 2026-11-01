# Q5 Bleed Sweep — support_audit

Date: 2026-11-01
Repo: /home/fff/vectrafw-tesseraslice
Example: `crates/vectra-cli/examples/support_audit.rs`
Policy (from example header): each `Support::` bead midpoint at its layer-mid plane
must be OUTSIDE solid (even parity depth) and within `bleed_mm` of solid
(overhang shadow band). `inside_solid > 0` → FAIL; else `far_air > 0` → WARN;
else PASS (or PASS/no-support-beads when `total == 0`).
Code was NOT modified for this sweep.

## Method (exact commands)

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cd /home/fff/vectrafw-tesseraslice
cargo run -p vectra-cli --example support_audit -- tests/fixtures/calibration_cube.stl 0.6
cargo run -p vectra-cli --example support_audit -- tests/fixtures/calibration_cube.stl 1.0
cargo run -p vectra-cli --example support_audit -- tests/fixtures/calibration_cube.stl 1.5
cargo run -p vectra-cli --example support_audit -- tests/fixtures/generated/overhang_test.stl 1.0
```

Fixture check: `tests/fixtures/generated/overhang_test.stl` EXISTS (1284 bytes,
2026-10-31) so it was used for step 2. `tests/fixtures/generated/bridge_test.stl`
also present (1884 bytes) but not needed per instructions.

## Results

| Fixture | Bleed (mm) | total | ok | inside_solid | far_air | Verdict |
|---|---|---|---|---|---|---|
| tests/fixtures/calibration_cube.stl | 0.6 | 0 | 0 | 0 | 0 | PASS (no support beads — model may be support-free) |
| tests/fixtures/calibration_cube.stl | 1.0 | 0 | 0 | 0 | 0 | PASS (no support beads — model may be support-free) |
| tests/fixtures/calibration_cube.stl | 1.5 | 0 | 0 | 0 | 0 | PASS (no support beads — model may be support-free) |
| tests/fixtures/generated/overhang_test.stl | 1.0 | 760 | 93 | 0 | 667 | WARN (667 samples beyond shadow band; tune bleed) |

Raw lines:
- cube 0.6: `support audit: total=0 ok=0 inside_solid=0 far_air(>0.60mm)=0` → `SUPPORT-AUDIT: PASS (no support beads — model may be support-free)`
- cube 1.0: `support audit: total=0 ok=0 inside_solid=0 far_air(>1.00mm)=0` → `SUPPORT-AUDIT: PASS (no support beads — model may be support-free)`
- cube 1.5: `support audit: total=0 ok=0 inside_solid=0 far_air(>1.50mm)=0` → `SUPPORT-AUDIT: PASS (no support beads — model may be support-free)`
- overhang 1.0: `support audit: total=760 ok=93 inside_solid=0 far_air(>1.00mm)=667` → `SUPPORT-AUDIT: WARN (667 samples beyond shadow band; tune bleed)`

Notes:
- Calibration cube emits zero `Support::` beads at all three bleeds, so it is
  bleed-insensitive and cannot pin the bleed value — it only confirms no
  false-positive supports on a support-free model.
- Overhang fixture at bleed 1.0: 0 inside-solid defects (good — no supports
  buried in solid), but only 93/760 (12.2%) samples fall inside the 1.0 mm
  shadow band; 667/760 (87.8%) are far open air.

## Recommendation

- Keep bleed default at **1.0 mm** for now (do NOT loosen to 1.5+ just to turn
  the overhang WARN green). Rationale: `inside_solid == 0` on both fixtures, so
  the safety invariant holds; widening bleed would reclassify far-air samples
  as ok without evidence and weaken the shadow-band discipline.
- The overhang WARN is signal, not noise: supports extend well beyond a 1 mm
  band on that fixture. Before retuning bleed, run the planned **min-void-area**
  next step.

### Min-void-area next step (no code changes in this sweep)

1. Per `support_audit.rs` header, letter-size enclosed voids are reported
   separately with an area rule TBD by Q5 measurement. Measure enclosed-void
   areas on the calibration/overhang/bridge fixtures (e.g. add a read-only
   void-area dump or reuse the stitcher + polygon-area on `advance_and_slice`
   contours) and pick `min_void_area_mm2` so tiny letter voids don't force
   far-air supports.
2. Re-run this exact sweep (cube × 0.6/1.0/1.5 + overhang × 1.0) plus
   `bridge_test.stl × 1.0` after the void rule lands, and only then decide
   whether bleed stays at 1.0 or moves (e.g. 1.0 vs 1.5 A/B on overhang
   far_air fraction with inside_solid pinned at 0).
