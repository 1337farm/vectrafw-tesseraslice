# Slicer benchmark: TesseraSlice (vectra-cli) vs PrusaSlicer 3.0.0-alpha12 — 3d_benchy.stl, 5 runs each

> **GENERATED FILE** — produced deterministically by `scripts/bench_vs_prusa.py` (run date 2026-11-09); no LLM/agent interpretation step in the pipeline. Regenerate with:
> `python3 scripts/bench_vs_prusa.py --from <results.json> --out <dir> --report-md <this file>`
> Ledger: CLAIM-173 (raw benchmark) / CLAIM-174 (tooling self-output) / CLAIM-238 (PrusaSlicer 3.0.0 upgrade).

## Headline (median of runs)

| Metric | vectra-cli (ours) | PrusaSlicer 3.0.0-alpha12 | ours / prusa |
|---|---|---|---|
| **Wall clock** | **6.182 s** | 16.918 s | **0.36×** (2.74× faster) |
| **CPU used, total** (user+sys) | **6.179 s** | 49.302 s | **0.12×** (7.98× less CPU) |
| CPU as % of wall (parallelism) | 100.0% (single-threaded) | 287.1% (~2.9 of 4 cores) | — |
| **Peak memory** (RSS, VmHWM) | **32.6 MB** | 861.6 MB | **0.04×** (26.43× less) |
| Layers | 211 | 211 | 1.00× |
| Filament | 4650.0 mm (13.87 g) | 4613.7 mm (Prusa comment) | 1.01× |
| Output file | 10029676 B `.vir` (75931 spline packets) | 3831440 B `.gcode` | different formats |
| Print-time estimate | 1423.0 s (23.7 min, kinodynamic) | 38m 34s (Prusa normal mode) | different estimators |

## Verdict (deterministic, computed from medians — lower wins on resource metrics)

| Metric | winner |
|---|---|
| Wall clock | **vectra-cli** |
| Total CPU used | **vectra-cli** |
| Peak memory | **vectra-cli** |
| Layers (match) | tie |
| Filament (lower wins) | PrusaSlicer 3.0.0-alpha12 |

## Environment

| | |
|---|---|
| uname | 6.18.50+rpt-rpi-v8 aarch64 |
| cpu | Raspberry Pi 4 Model B Rev 1.4 |
| cores | 4 |
| mem_total_gb | 7.6 |
| stl | /home/fff/vectrafw-tesseraslice/tests/fixtures/3d_benchy.stl (11285384 bytes) |
| intent | supportless, fast prototype, structural |
| vectra_bin | /home/fff/vectrafw-tesseraslice/target/release/vectra-cli (release, 2026-11-09 07:09) |
| prusa | /home/fff/vectrafw-tesseraslice/tools/prusaslicer/prusa-slicer-3x (PrusaSlicer-3.0.0-alpha12, repo-local aarch64) |
| prusa_ini | scripts/benchy_matched_prusa_3x.json |

## Exact commands (recorded from the run)

```bash
# ours (cwd = <repo>)
<repo>/target/release/vectra-cli slice <repo>/tests/fixtures/3d_benchy.stl <out>.vir supportless, fast prototype, structural
# prusa (cwd = <repo>)
<repo>/tools/prusaslicer/prusa-slicer-3x --export-gcode --load <repo>/scripts/benchy_matched_prusa_3x.json -o <out>.gcode <repo>/tests/fixtures/3d_benchy.stl
```

Repro harness: `scripts/bench_vs_prusa.py` (writes `results.json`/`results.csv`/`summary.json`/`report.md` + per-run logs into `--out`, default `/tmp/opencode/bench_vs_prusa` — never the repo root).

## Method

- Per run: spawn child, `os.wait4` → per-child rusage: `ru_utime`/`ru_stime` (CPU used), `ru_maxrss` (peak RSS = VmHWM, KiB on Linux); wall = monotonic clock around the spawn. 1 warmup run per slicer (uncounted), then 5 counted runs, ours first, then Prusa, sequential, machine otherwise idle, no CPU affinity pinning.
- Our output metrics parsed from `vectra-cli slice` stdout + `.vir` size; Prusa metrics parsed from the exported G-code (absolute-E deltas, 3D move lengths, `;LAYER_CHANGE` count, Prusa's own `; filament used [mm]` and `; estimated printing time (normal mode)` comments).
- All runs exit 0: **True**.

### vectra-cli (ours) — `slice` → `.vir` — per-run raw metrics

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|
| 1 | 6.182 | 6.115 | 0.064 | 6.179 | 100.0 | 32.6 | 0 |
| 2 | 6.169 | 6.087 | 0.08 | 6.167 | 100.0 | 32.6 | 0 |
| 3 | 6.175 | 6.117 | 0.056 | 6.173 | 100.0 | 32.6 | 0 |
| 4 | 6.202 | 6.153 | 0.048 | 6.201 | 100.0 | 32.6 | 0 |
| 5 | 6.192 | 6.099 | 0.092 | 6.191 | 100.0 | 32.6 | 0 |

### PrusaSlicer 3.0.0-alpha12 — `--export-gcode` → `.gcode` — per-run raw metrics

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|
| 1 | 16.632 | 44.779 | 2.71 | 47.49 | 285.5 | 861.6 | 0 |
| 2 | 16.731 | 45.788 | 2.551 | 48.339 | 288.9 | 868.0 | 0 |
| 3 | 17.171 | 46.855 | 2.448 | 49.302 | 287.1 | 859.3 | 0 |
| 4 | 16.918 | 47.085 | 2.431 | 49.516 | 292.7 | 861.6 | 0 |
| 5 | 17.841 | 47.969 | 2.544 | 50.513 | 283.1 | 864.3 | 0 |

### vectra-cli (ours) — summary stats (min–max, mean, median of 5 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|
| wall clock [s] | 6.169 | 6.202 | 6.184 | 6.182 |
| CPU user [s] | 6.087 | 6.153 | 6.114 | 6.115 |
| CPU sys [s] | 0.048 | 0.092 | 0.068 | 0.064 |
| CPU total (user+sys) [s] | 6.167 | 6.201 | 6.182 | 6.179 |
| CPU as % of wall | 100.0 | 100.0 | 100.0 | 100.0 |
| peak RSS [MB] | 32.6 | 32.6 | 32.6 | 32.6 |

### PrusaSlicer 3.0.0-alpha12 — summary stats (min–max, mean, median of 5 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|
| wall clock [s] | 16.632 | 17.841 | 17.059 | 16.918 |
| CPU user [s] | 44.779 | 47.969 | 46.495 | 46.855 |
| CPU sys [s] | 2.431 | 2.71 | 2.537 | 2.544 |
| CPU total (user+sys) [s] | 47.49 | 50.513 | 49.032 | 49.302 |
| CPU as % of wall | 283.1 | 292.7 | 287.46 | 287.1 |
| peak RSS [MB] | 859.3 | 868.0 | 862.96 | 861.6 |

## Output metrics (identical across runs unless marked varies)

| key | vectra-cli (ours) | PrusaSlicer 3.0.0-alpha12 |
|---|---|---|
| ext_filament_mm | — | 4615.6 |
| extrusion_path_mm | — | 115055.3 |
| filament_g | 13.87 | — |
| filament_m | 4.65 | — |
| filament_mm_comment | — | 4613.7 |
| gcode_bytes | — | 3831440 |
| layers | 211 | 211 |
| spline_packets | 75931 | — |
| time_est_str | — | 38m 34s |
| total_time_s | 1423.0 | — |
| travel_mm | — | 23469.9 |
| triangles | 225706 | — |
| vir_bytes | 10029676 | — |

## Caveats

- One host, sequential runs, no affinity pinning; run-to-run spread is small, so the deltas are far above noise.
- Memory is process peak RSS (`ru_maxrss`), not a cgroup limit.
- PrusaSlicer reference is PrusaSlicer 3.0.0-alpha12; profile `scripts/benchy_matched_prusa_3x.json`, matched to our intent per `tests/test_benchy_prusa_comparison.rs`.
- `.vir` (binary spline container) vs `.gcode` (text) byte sizes are not directly comparable; print-time estimates come from different estimators/speed profiles — indicative only.
- Benchmark artifacts (per-run `.vir`/`.gcode`/logs, `results.json`) live in the `--out` dir (ephemeral).
