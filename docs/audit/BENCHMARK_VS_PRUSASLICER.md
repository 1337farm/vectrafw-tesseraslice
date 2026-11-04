# Slicer benchmark: TesseraSlice (vectra-cli) vs PrusaSlicer 2.9.2 — 3D Benchy, 5 runs each

**Date**: 2026-11-04 · **Author**: AUTO · **Ledger**: CLAIM-173

Head-to-head resource benchmark of our slicer against PrusaSlicer on
`tests/fixtures/3d_benchy.stl` (11,285,384 bytes, 225,706 triangles). Each slicer
ran **5 counted times** (plus 1 uncounted warmup each for page cache), sequentially,
on an otherwise idle machine.

## Headline (median of 5 runs)

| Metric | vectra-cli (ours) | PrusaSlicer 2.9.2 | ours / prusa |
|---|---|---|---|
| **Wall clock** | **7.195 s** | 11.531 s | **0.62× (1.60× faster)** |
| **CPU used, total** (user+sys) | **7.193 s** | 32.615 s | **0.22× (4.54× less CPU)** |
| CPU as % of wall (parallelism) | 100% (single-threaded) | 282% (~2.8 of 4 cores) | — |
| **Peak memory** (RSS, VmHWM) | **35.6 MB** | 279.1 MB | **0.13× (7.8× less)** |
| Layers | 211 | 211 | 1.00× (identical, same 0.228 mm layer height) |
| Filament | 4,840 mm (14.44 g) | 4,605 mm (Prusa comment) | 1.05× |
| Output file | 10,766,236 B `.vir` (binary spline packets) | 2,844,197 B `.gcode` (text) | different formats |
| Print-time estimate | 1,467.3 s (24.5 min, kinodynamic) | 1 h 19 m 20 s (Prusa normal mode) | different estimators |

## Environment

| | |
|---|---|
| Host | Raspberry Pi 4 Model B Rev 1.4, 4× Cortex-A72 @ 1.8 GHz (aarch64) |
| RAM | 7.6 GiB (MemTotal 8,007,400 kB) |
| Kernel | 6.18.50+rpt-rpi-v8 |
| Model | `tests/fixtures/3d_benchy.stl`, 11,285,384 bytes, 225,706 triangles |
| Our slicer | `target/release/vectra-cli` (release build 2026-11-03 15:48; verified current — 0 `.rs` files in `tessera-slicer`/`vectra-cli`/`vectra-core`/`vectra-motion`/`tessera-export`/`vectra-host`/`vectra-safety`/`vectra-drivers` newer than the binary) |
| PrusaSlicer | `PrusaSlicer-2.9.2+UNKNOWN based on Slic3r`, repo-local aarch64 build via `tools/prusaslicer/prusa-slicer`. The 3.0.0-alpha12 flatpak wrapper (`prusa-slicer-3x`) is unusable in this container (`flatpak` not installed), so 2.9.2 is the reference. |

## Exact commands

```bash
# ours — intent-matched profile (0.228 mm layers, 4 perimeters, gyroid 20%, no support)
target/release/vectra-cli slice tests/fixtures/3d_benchy.stl <out.vir> "supportless, fast prototype, structural"

# prusa — matched profile, same parameters as tests/test_benchy_prusa_comparison.rs
tools/prusaslicer/prusa-slicer --export-gcode \
  --load scripts/benchy_matched_prusa.ini \
  -o <out.gcode> tests/fixtures/3d_benchy.stl
```

Repro harness: `scripts/bench_vs_prusa.py` (writes `results.json`/`results.csv` +
per-run logs to `--out`, default `/tmp/opencode/bench_vs_prusa` — never the repo
root). Raw per-run data: `docs/audit/benchmark_vs_prusa_2026-11-04.csv`.

## Method

- Per run: spawn child, `os.wait4` → per-child rusage: `ru_utime`/`ru_stime`
  (CPU used), `ru_maxrss` (peak RSS = VmHWM, KiB on Linux); wall = monotonic
  clock around the spawn. 1 warmup run per slicer (uncounted), then 5 counted
  runs, ours first, then Prusa, sequential, machine otherwise idle, no CPU
  affinity pinning.
- Our output metrics parsed from `vectra-cli slice` stdout + `.vir` size;
  Prusa metrics parsed from the exported G-code (absolute-E deltas, 3D move
  lengths, `;LAYER_CHANGE` count, Prusa's own `; filament used [mm]` and
  `; estimated printing time (normal mode)` comments).

## Per-run results (raw)

### vectra-cli (ours) — `slice` → `.vir`

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|
| 1 | 7.189 | 7.103 | 0.084 | 7.187 | 100.0 | 35.5 | 0 |
| 2 | 7.200 | 7.135 | 0.064 | 7.199 | 100.0 | 35.6 | 0 |
| 3 | 7.211 | 7.106 | 0.096 | 7.202 | 99.9 | 35.6 | 0 |
| 4 | 7.195 | 7.141 | 0.052 | 7.193 | 100.0 | 35.6 | 0 |
| 5 | 7.182 | 7.096 | 0.084 | 7.180 | 100.0 | 35.6 | 0 |
| **median** | **7.195** | 7.106 | 0.084 | **7.193** | **100.0** | **35.6** | |
| mean (min–max) | 7.195 (7.182–7.211) | 7.116 | 0.076 | 7.192 (7.180–7.202) | 100.0 | 35.58 (35.5–35.6) | |

Output, identical on all 5 runs: 225,706 triangles → **211 layers**, **81,511
spline packets**, `.vir` = 10,766,236 B, filament **4.84 m / 14.44 g**, kinodynamic
print estimate **1,467.3 s**.

### PrusaSlicer 2.9.2 — `--export-gcode` → `.gcode`

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|
| 1 | 11.531 | 31.214 | 1.430 | 32.643 | 283.1 | 279.5 | 0 |
| 2 | 11.491 | 30.935 | 1.418 | 32.353 | 281.6 | 276.7 | 0 |
| 3 | 11.414 | 30.979 | 1.410 | 32.389 | 283.8 | 280.7 | 0 |
| 4 | 11.728 | 31.122 | 1.493 | 32.615 | 278.1 | 279.1 | 0 |
| 5 | 11.564 | 31.209 | 1.430 | 32.638 | 282.2 | 277.7 | 0 |
| **median** | **11.531** | 31.122 | 1.430 | **32.615** | **282.2** | **279.1** | |
| mean (min–max) | 11.546 (11.414–11.728) | 31.092 | 1.436 | 32.528 (32.353–32.643) | 281.8 | 278.7 (276.7–280.7) | |

Output, identical on all 5 runs: **211 layers**, `.gcode` = 2,844,197 B,
extrusion path 112,087.2 mm, travel 24,174.3 mm, filament **4,605.09 mm**
(Prusa comment; sum of positive absolute-E deltas 4,484.8 mm), Prusa time
estimate **1 h 19 m 20 s** (normal mode).

## Reading

- **Wall clock**: ours 7.20 s vs Prusa 11.55 s on the same 4-core Pi — **1.60×
  faster end-to-end**, despite being single-threaded (100% of one core) while
  PrusaSlicer spreads over ~2.8 cores (282% of wall).
- **Total CPU used**: 7.19 s vs 32.53 s — we burn **4.5× less total CPU**.
  On a CPU-constrained budget (e.g. slicing on the printer itself) the gap is
  even wider than the wall-clock gap.
- **Memory**: peak RSS 35.6 MB vs 278.7 MB — **7.8× less**. Our 16 MiB
  retained-toolpath budget (`slice-benchy`, `report.retained_bytes() <=
  16 MiB`) is consistent with the 35.6 MB process peak (mesh + IR + output).
- **Output parity**: identical layer count (211 @ 0.228 mm) and filament
  within 5.1% (4,840 vs 4,605 mm). `.vir` (binary spline container, 10.8 MB) is
  not comparable byte-for-byte with text `.gcode` (2.8 MB).
- **Print-time estimates** (24.5 min vs 79.3 min) come from different
  estimators/speed profiles — indicative only, not a measured print.

## Caveats

- One host (Pi 4B, 4 cores), sequential runs, no affinity pinning; run-to-run
  spread was small (wall ±0.4% ours, ±2.7% Prusa), so the deltas are far above
  noise.
- Memory is process peak RSS (`ru_maxrss`), not a cgroup limit.
- PrusaSlicer reference is 2.9.2 (3.0.0-alpha12 flatpak unavailable here);
  profile `scripts/benchy_matched_prusa.ini`, matched to our intent per
  `tests/test_benchy_prusa_comparison.rs`.
- Benchmark artifacts (per-run `.vir`/`.gcode`/logs, `results.json`) live in
  `/tmp/opencode/bench/` (ephemeral); the committed raw data is
  `docs/audit/benchmark_vs_prusa_2026-11-04.csv`.
