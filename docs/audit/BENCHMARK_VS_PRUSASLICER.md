# Slicer benchmark: TesseraSlice (vectra-cli) vs PrusaSlicer — 3d_benchy.stl, 5 runs each

> **GENERATED FILE** — produced deterministically by `scripts/bench_vs_prusa.py` (run date 2026-11-04); no LLM/agent interpretation step in the pipeline. Regenerate with:
> `python3 scripts/bench_vs_prusa.py --from <results.json> --out <dir> --report-md <this file>`
> Ledger: CLAIM-173 (raw benchmark) / CLAIM-174 (tooling self-output). Raw per-run CSV committed at `docs/audit/benchmark_vs_prusa_2026-11-04.csv`. Do not hand-edit; edit the generator instead.

## Headline (median of runs)

| Metric | vectra-cli (ours) | PrusaSlicer 2.9.2 | ours / prusa |
|---|---|---|---|
| **Wall clock** | **7.195 s** | 11.531 s | **0.62×** (1.60× faster) |
| **CPU used, total** (user+sys) | **7.193 s** | 32.615 s | **0.22×** (4.53× less CPU) |
| CPU as % of wall (parallelism) | 100.0% (single-threaded) | 282.2% (~2.8 of 4 cores) | — |
| **Peak memory** (RSS, VmHWM) | **35.6 MB** | 279.1 MB | **0.13×** (7.84× less) |
| Layers | 211 | 211 | 1.00× |
| Filament | 4840.0 mm (14.44 g) | 4605.09 mm (Prusa comment) | 1.05× |
| Output file | 10766236 B `.vir` (81511 spline packets) | 2844197 B `.gcode` | different formats |
| Print-time estimate | 1467.3 s (24.5 min, kinodynamic) | 1h 19m 20s (Prusa normal mode) | different estimators |

## Verdict (deterministic, computed from medians — lower wins on resource metrics)

| Metric | winner |
|---|---|
| Wall clock | **vectra-cli** |
| Total CPU used | **vectra-cli** |
| Peak memory | **vectra-cli** |
| Layers (match) | tie |
| Filament (lower wins) | PrusaSlicer 2.9.2 |

## Environment

| | |
|---|---|
| uname | 6.18.50+rpt-rpi-v8 aarch64 |
| cpu | Raspberry Pi 4 Model B Rev 1.4 |
| cores | 4 |
| mem_total_gb | 7.6 |
| stl | /home/fff/vectrafw-tesseraslice/tests/fixtures/3d_benchy.stl (11285384 bytes) |
| intent | supportless, fast prototype, structural |
| vectra_bin | /home/fff/vectrafw-tesseraslice/target/release/vectra-cli (release, 2026-11-03 15:48) |
| prusa | /home/fff/vectrafw-tesseraslice/tools/prusaslicer/prusa-slicer (PrusaSlicer-2.9.2+UNKNOWN, repo-local aarch64) |
| prusa_ini | /tmp/opencode/bench/benchy_prusa.ini |

## Exact commands (recorded from the run)

```bash
# ours (cwd = <repo>)
<repo>/target/release/vectra-cli slice <repo>/tests/fixtures/3d_benchy.stl <out>.vir supportless, fast prototype, structural
# prusa (cwd = <repo>)
<repo>/tools/prusaslicer/prusa-slicer --export-gcode --load <repo>/scripts/benchy_matched_prusa.ini -o <out>.gcode <repo>/tests/fixtures/3d_benchy.stl
```

Repro harness: `scripts/bench_vs_prusa.py` (writes `results.json`/`results.csv`/`summary.json`/`report.md` + per-run logs into `--out`, default `/tmp/opencode/bench_vs_prusa` — never the repo root).

## Method

- Per run: spawn child, `os.wait4` → per-child rusage: `ru_utime`/`ru_stime` (CPU used), `ru_maxrss` (peak RSS = VmHWM, KiB on Linux); wall = monotonic clock around the spawn. 1 warmup run per slicer (uncounted), then 5 counted runs, ours first, then Prusa, sequential, machine otherwise idle, no CPU affinity pinning.
- Our output metrics parsed from `vectra-cli slice` stdout + `.vir` size; Prusa metrics parsed from the exported G-code (absolute-E deltas, 3D move lengths, `;LAYER_CHANGE` count, Prusa's own `; filament used [mm]` and `; estimated printing time (normal mode)` comments).
- All runs exit 0: **True**.

### vectra-cli (ours) — `slice` → `.vir` — per-run raw metrics

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|
| 1 | 7.189 | 7.103 | 0.084 | 7.187 | 100.0 | 35.5 | 0 |
| 2 | 7.2 | 7.135 | 0.064 | 7.199 | 100.0 | 35.6 | 0 |
| 3 | 7.211 | 7.106 | 0.096 | 7.202 | 99.9 | 35.6 | 0 |
| 4 | 7.195 | 7.141 | 0.052 | 7.193 | 100.0 | 35.6 | 0 |
| 5 | 7.182 | 7.096 | 0.084 | 7.18 | 100.0 | 35.6 | 0 |

### PrusaSlicer 2.9.2 — `--export-gcode` → `.gcode` — per-run raw metrics

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|
| 1 | 11.531 | 31.214 | 1.43 | 32.643 | 283.1 | 279.5 | 0 |
| 2 | 11.491 | 30.935 | 1.418 | 32.353 | 281.6 | 276.7 | 0 |
| 3 | 11.414 | 30.979 | 1.41 | 32.389 | 283.8 | 280.7 | 0 |
| 4 | 11.728 | 31.122 | 1.493 | 32.615 | 278.1 | 279.1 | 0 |
| 5 | 11.564 | 31.209 | 1.43 | 32.638 | 282.2 | 277.7 | 0 |

### vectra-cli (ours) — summary stats (min–max, mean, median of 5 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|
| wall clock [s] | 7.182 | 7.211 | 7.195 | 7.195 |
| CPU user [s] | 7.096 | 7.141 | 7.116 | 7.106 |
| CPU sys [s] | 0.052 | 0.096 | 0.076 | 0.084 |
| CPU total (user+sys) [s] | 7.18 | 7.202 | 7.192 | 7.193 |
| CPU as % of wall | 99.9 | 100.0 | 99.98 | 100.0 |
| peak RSS [MB] | 35.5 | 35.6 | 35.58 | 35.6 |

### PrusaSlicer 2.9.2 — summary stats (min–max, mean, median of 5 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|
| wall clock [s] | 11.414 | 11.728 | 11.546 | 11.531 |
| CPU user [s] | 30.935 | 31.214 | 31.092 | 31.122 |
| CPU sys [s] | 1.41 | 1.493 | 1.436 | 1.43 |
| CPU total (user+sys) [s] | 32.353 | 32.643 | 32.528 | 32.615 |
| CPU as % of wall | 278.1 | 283.8 | 281.76 | 282.2 |
| peak RSS [MB] | 276.7 | 280.7 | 278.74 | 279.1 |

## Output metrics (identical across runs unless marked varies)

| key | vectra-cli (ours) | PrusaSlicer 2.9.2 |
|---|---|---|
| ext_filament_mm | — | 4484.8 |
| extrusion_path_mm | — | 112087.2 |
| filament_g | 14.44 | — |
| filament_m | 4.84 | — |
| filament_mm_comment | — | 4605.09 |
| gcode_bytes | — | 2844197 |
| layers | 211 | 211 |
| spline_packets | 81511 | — |
| time_est_str | — | 1h 19m 20s |
| total_time_s | 1467.3 | — |
| travel_mm | — | 24174.3 |
| triangles | 225706 | — |
| vir_bytes | 10766236 | — |

## Caveats

- One host, sequential runs, no affinity pinning; run-to-run spread is small, so the deltas are far above noise.
- Memory is process peak RSS (`ru_maxrss`), not a cgroup limit.
- PrusaSlicer reference is 2.9.2 (3.0.0-alpha12 flatpak unavailable in this container); profile `scripts/benchy_matched_prusa.ini`, matched to our intent per `tests/test_benchy_prusa_comparison.rs`.
- `.vir` (binary spline container) vs `.gcode` (text) byte sizes are not directly comparable; print-time estimates come from different estimators/speed profiles — indicative only.
- Benchmark artifacts (per-run `.vir`/`.gcode`/logs, `results.json`) live in the `--out` dir (ephemeral); the committed raw data is `docs/audit/benchmark_vs_prusa_2026-11-04.csv`.
