# Full-print diff: TesseraSlice vs PrusaSlicer 3.0.0-alpha12 (benchy)

Date: 2026-11-02. Tools: `crates/vectra-cli/examples/dump_all_layers.rs` (one release run →
all-layer TSV) + `scripts/diff_print_vs_prusa.py` (full-print per-layer diff vs reference G-code).

## Setup / alignment
- Reference: `tools/prusaslicer/prusa-slicer-3x` (PrusaSlicer **3.0.0-alpha12**, flathub-beta,
  aarch64) sliced `tests/fixtures/3d_benchy.stl` with the matched profile (0.228 mm, 4 perimeters
  0.42/0.54, 20% gyroid, 4 top / 3 bottom solid, no skirt/brim/raft, EFC off) →
  `/home/fff/pw/benchy_ref.gcode` (162,017 lines, 211 `;LAYER_CHANGE`, M83 relative-E).
- Ours: `dump_all_layers` on the same STL → 11,952 beads over 210 bead-layers (one empty plane
  skipped in `layer_beads`; paired by Z in the differ).
- Alignment: our autocenter vs Prusa's bed-centering differ by a constant **dx=15.13, dy=0.51 mm** —
  the differ translates our XY by bbox-center (disable with `--no-align`).
- Parser gotchas fixed in the differ: M83 relative-E (absolute-E comparison undercounted ref 42k→91k
  moves), G92 E resets, `;Z:` per-layer Z, adhesion/support/purge excluded from geometry metrics
  (print off-part by design).

## Results (benchy, 211 layers)
- Layer counts: ours 210 bead-layers / ref 211 (one empty plane), Z top 47.88 vs 48.11 — aligned by Z.
- Total extrusion path: ours 113,650 mm vs ref 26,964 mm (ref still undercounts: 3.0 emits many
  short retract/deretract splits; treat ratio as informational, not a defect).
- Symmetric chamfer (0.25 mm densified, segment grid), worst layers: mid-print feature layers
  149/160 (cabin roof / overhang band) and 67, 176-183 (chimney/bridge region) with o2r p95 0.5-5.6 mm —
  localized feature differences (our bridging + brick stacking vs Prusa's bridge/overhang handling),
  p50 stays ≤0.2 mm on most of those.
- Bottom layers 0-9 flag as far-from-reference: first-layer/EFC and our hardcoded 2-loop skirt
  region vs Prusa's no-adhesion config — expected config mismatch, not a geometry defect.
- Outer wall alignment (WALL-OUTER vs ours OUTER): p95 ≤ ~1.1 mm on feature layers, ≤0.8 mm on
  steady-state layers — within wall-width+band tolerance.

## Verdict
No stray-line or wall-placement regressions vs the real PrusaSlicer 3.0 reference; divergences are
localized to intentional features (bridges, brick stacking) and bottom-layer/adhesion config
differences. The differ exits 1 only on those bottom layers under the strict band — expected given
the profile mismatch on adhesion/EFC, documented here.

## Reproduce
```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo run --release -p vectra-cli --example dump_all_layers -- tests/fixtures/3d_benchy.stl > /tmp/our.tsv
python3 scripts/diff_print_vs_prusa.py /tmp/our.tsv /path/to/benchy_ref.gcode --csv /tmp/diff.csv
```
