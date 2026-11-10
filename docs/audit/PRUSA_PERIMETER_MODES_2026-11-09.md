# PrusaSlicer perimeter-mode comparison — 2026-11-09 23:54:08

Model: `tests/fixtures/3d_benchy.stl` · Slicer: PrusaSlicer 2.9.2 repo-local · Profile: matched benchy ini · Runs/config: 5 (+1 warmup) · Same host/material/params except listed overrides

| Config | Overrides | ok runs | wall min (s) | wall median (s) | maxrss MB | errors | gcode bytes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| arachne | perimeter_generator=arachne | 5/5 | 20.508 | 20.904 | 283.5 | 0 | 3389348 |
| classic | perimeter_generator=classic | 5/5 | 19.91 | 22.741 | 277.4 | 0 | 2844197 |
| classic+speed | perimeter_generator=classic, layer_height=0.30, first_layer_height=0.30, travel_speed=300, travel_acceleration=8000, perimeter_acceleration=4000, external_perimeter_acceleration=4000, infill_acceleration=4000, first_layer_acceleration=2000, avoid_crossing_perimeters=1 | 5/5 | 22.557 | 24.44 | 264.4 | 0 | 2473172 |

**Best: `classic` at 19.91 s (min).**
classic/arachne min ratio: 0.971 ( <1 means classic faster)
classic+speed vs classic: -13.3% faster (min-of-N)

Errors/crashes: none

## Notes

- All runs on the same host, same benchy STL, same matched profile (0.228 mm, 215 °C PLA, bed 60, 4 perimeters, 20% gyroid) — only the listed keys differ per config.
- classic+speed used 0.30 mm layers → 160 layers vs 211 (fewer layers, less gcode: 2.47 MB vs 2.84 MB, est. print time 1h02m vs 1h19m) but slicing itself was SLOWER (avoid_crossing_perimeters adds path-planning cost that outweighs the layer reduction at this model size).
- Wall times are min-of-5 (host shared with parallel agents; load ~5-10 during the run). No errors or crashes in any run (exit 0, 5/5 per config).
- Harness: `scripts/bench_prusa_perimeter_modes.py` (self-contained, emits results.json/csv + report.md).
