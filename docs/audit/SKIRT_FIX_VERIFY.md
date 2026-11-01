# SKIRT_FIX_VERIFY — CLAIM-087 (BROKEN-001/002) fast-fixture verification

Date: 2026-11-01 (UTC)
Scope: verify skirt fix on fast fixtures WITHOUT modifying code. No benchy run.
Claim under test: CLAIM-087 — `generate_skirt` skips `signed_area<=0`,
pipeline depth-0 pre-filter at adhesion call site, global phase-1 drain before
island-major emission (`adhesion.rs`, `pipeline.rs`).

## Method (exact commands)

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cd /home/fff/vectrafw-tesseraslice
cargo run -p vectra-cli --example dump_layer -- tests/fixtures/calibration_cube.stl 0
cargo run -p vectra-cli --example dump_layer -- tests/fixtures/generated/hole_test.stl 0
cargo run -p vectra-cli --example dump_layer -- tests/fixtures/generated/multi_island_test.stl 0
```

Notes:
- Dev profile (NOT `--release`), per task constraint (timeout 300 s, dev only, no benchy).
- `VECTRA_FULL_LAYER_BEADS=1` NOT passed explicitly; `dump_layer` sets it itself
  (`dump_layer.rs:7`, per BROKEN-001 triage §4).
- All three fixtures exist (`ls tests/fixtures/generated/` confirms
  `hole_test.stl`, `multi_island_test.stl`); no fixture skipped.
- stdout = TSV bead list for layer 0 (`index<TAB>role<TAB>closed<TAB>npts<TAB>coords…`).
- stderr = `profile:` line + `layers=`/`layer_beads=` + per-layer role-count map.
- First-5 bead role lines captured via `head`, L0 counts via the stderr
  `layer 0 …` JSON line, skirt-bead counts via `grep -c Adhesion::Skirt`.

Default `skirt_loops`: stderr `profile:` line does NOT print `skirt_loops`.
Default is `skirt_loops = 2` from `intent_solver.rs:461-462`
(`adhesion_kind: AdhesionKind::Skirt, skirt_loops: 2`, also `adhesion.rs:52`
`skirt_loops: 2`). All "count == skirt_loops" assertions below are against 2.

## Per-fixture results

### 1. `tests/fixtures/calibration_cube.stl` layer 0

stderr:
- `profile: layer_h=0.228 outer_w=0.42 inner_w=0.42 perimeters=4 brick=true solid_top=4 solid_bottom=3`
- `layers=44 layer_beads=43`
- `layer 0 z=0.23: {"Adhesion::Skirt": 2, "Fin::AntiWarpMouseEar": 3, "Perimeter::BrickBaseHalf": 1, "Perimeter::Outer": 1, "Skin::SolidBottom": 28}`
- Total L0 bead rows in TSV: 35.

First 5 bead role lines (stdout):
- `0  Adhesion::Skirt`
- `1  Adhesion::Skirt`
- `2  Fin::AntiWarpMouseEar`
- `3  Fin::AntiWarpMouseEar`
- `4  Fin::AntiWarpMouseEar`

Skirt-bead count: **2** (`grep -c`).

### 2. `tests/fixtures/generated/hole_test.stl` layer 0

stderr:
- `profile: layer_h=0.228 outer_w=0.42 inner_w=0.42 perimeters=4 brick=true solid_top=4 solid_bottom=3`
- `layers=88 layer_beads=87`
- `layer 0 z=0.23: {"Adhesion::Skirt": 2, "Fin::AntiWarpMouseEar": 4, "Perimeter::BrickBaseHalf": 3, "Perimeter::HoleOuter": 1, "Perimeter::Inner": 1, "Perimeter::Outer": 2, "Skin::SolidBottom": 40}`
- Total L0 bead rows in TSV: 53.

First 5 bead role lines (stdout):
- `0  Adhesion::Skirt`
- `1  Adhesion::Skirt`
- `2  Fin::AntiWarpMouseEar`
- `3  Fin::AntiWarpMouseEar`
- `4  Fin::AntiWarpMouseEar`

Skirt-bead count: **2** (`grep -c`).

Key point: only 2 skirt beads despite the layer containing a hole contour
(`Perimeter::HoleOuter: 1` present). A per-contour-unfiltered skirt would emit
`(outers + holes) × skirt_loops ≥ 4`. Count == 2 confirms hole contours are
excluded (sign guard + depth-0 pre-filter).

### 3. `tests/fixtures/generated/multi_island_test.stl` layer 0

stderr:
- `profile: layer_h=0.228 outer_w=0.42 inner_w=0.42 perimeters=4 brick=true solid_top=4 solid_bottom=3`
- `layers=66 layer_beads=65`
- `layer 0 z=2.73: {"Adhesion::Skirt": 8, "Fin::AntiWarpMouseEar": 16, "Perimeter::BrickBaseHalf": 12, "Perimeter::Inner": 4, "Perimeter::Outer": 8, "Skin::SolidBottom": 172}`
- Total L0 bead rows in TSV: 220.

First 9 bead role lines (stdout):
- `0  Adhesion::Skirt`
- `1  Adhesion::Skirt`
- `2  Adhesion::Skirt`
- `3  Adhesion::Skirt`
- `4  Adhesion::Skirt`
- `5  Adhesion::Skirt`
- `6  Adhesion::Skirt`
- `7  Adhesion::Skirt`
- `8  Fin::AntiWarpMouseEar`

Skirt-bead count: **8** (`grep -c`).

Key point: 8 = 4 islands × `skirt_loops` (2). Vertex ranges confirm per-island
pairs (island footprints ≈ x/y 78–102 vs 117–142 quadrants). This is the
documented CLAIM-087 interim behavior (per-island outer loops when islands are
far apart); the single-merged-hull collapse is the deferred full union-hull
design (`BROKEN-002_SILHOUETTE_DESIGN.md` §3–4, Option A bbox-chaining), not
part of CLAIM-087.

## Verdict (per CLAIM-087)

| Check | calibration_cube | hole_test | multi_island_test |
|---|---|---|---|
| Skirt present on L0 | yes (2) | yes (2) | yes (8) |
| Count == `skirt_loops` (2)? | **yes, 2 == 2** | **yes, 2 == 2** | 8 = 4 islands × 2 (per-island, expected interim; NOT a single hull) |
| Order first? (skirt at indices 0..N-1, before fins/walls/skin) | **yes** (0,1 skirt) | **yes** (0,1 skirt) | **yes** (0–7 skirt, first fin at 8) |
| Outer-only? (no inner-feature loops) | yes (single solid island) | **yes** (hole gets zero skirt loops; only outer 2) | yes per-island outers; no hole/void loops |

- **BROKEN-001 (order): FIXED on all three fixtures.** Skirt beads occupy the
  first N emission slots on L0 in every run, consistent with the CLAIM-087
  global phase-1 drain before the island-major loop. No `Perimeter::*`,
  `Skin::*`, or `Fin::*` row precedes the first `Adhesion::Skirt` row.
- **BROKEN-002 (silhouette) interim containment: HOLDS on these fixtures.**
  `hole_test` shows exactly `skirt_loops` beads (hole excluded), i.e. no
  inner-feature outlines. `multi_island_test` shows `K × skirt_loops` per-island
  outer loops for far-apart islands, which matches the CLAIM-087 scope and the
  `BROKEN-002_SILHOUETTE_DESIGN.md` §4 default rule (merge into one hull only
  when footprints overlap/come within one bead width — not the case here).
  Full union-hull merge remains future work per that design doc, not a CLAIM-087
  regression.
- No code modified; no benchy sliced. Raw outputs were captured to
  `/tmp/cube_stdout.txt|/tmp/cube_stderr.txt`,
  `/tmp/hole_stdout.txt|/tmp/hole_stderr.txt`,
  `/tmp/multi_stdout.txt|/tmp/multi_stderr.txt` during this session.
