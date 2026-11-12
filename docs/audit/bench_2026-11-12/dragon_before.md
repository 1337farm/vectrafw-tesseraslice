# Slicer benchmark: TesseraSlice (vectra-cli) vs PrusaSlicer (not run) — dragon.stl, 5 runs each

> **GENERATED FILE** — produced deterministically by `scripts/bench_vs_prusa.py` (run date 2026-11-12); no LLM/agent interpretation step in the pipeline. Regenerate with:
> `python3 scripts/bench_vs_prusa.py --from <results.json> --out <dir> --report-md <this file>`
> Ledger: CLAIM-173 (raw benchmark) / CLAIM-174 (tooling self-output) / CLAIM-238 (PrusaSlicer 3.0.0 upgrade).

## Headline (median of runs)

| Metric | vectra-cli (ours) | PrusaSlicer (not run) | ours / prusa |
|---|---|---|---|
| **Wall clock** | **5.282 s** | None s | **n/a** (n/a faster) |
| **CPU used, total** (user+sys) | **5.247 s** | None s | **n/a** (n/a less CPU) |
| CPU as % of wall (parallelism) | 99.4% (single-threaded) | n/a (not run) | — |
| **Peak memory** (RSS, VmHWM) | **20.8 MB** | None MB | **n/a** (n/a less) |
| Layers | 213 | n/a | n/a |
| Filament | 5710.0 mm (17.03 g) | n/a mm (Prusa comment) | n/a |
| Output file | 38593748 B `.vir` (None spline packets) | n/a B `.gcode` | different formats |
| Print-time estimate | 2108.1 s (35.1 min, kinodynamic) | n/a (Prusa normal mode) | different estimators |

## Verdict (deterministic, computed from medians — lower wins on resource metrics)

| Metric | winner |
|---|---|
| Wall clock | n/a |
| Total CPU used | n/a |
| Peak memory | n/a |
| Layers (match) | n/a |
| Filament (lower wins) | n/a |

## Environment

| | |
|---|---|
| uname | 6.1.102 x86_64 |
| cpu | n/a |
| cores | 2 |
| mem_total_gb | 3.8 |
| stl | /workspace/chats/d9514f637ccb8347fd6dbf83/tests/fixtures/benchmark_models/dragon.stl (15923084 bytes) |
| intent | supportless, fast prototype, structural |
| vectra_bin | /tmp/vectra-release-before (ours-only, 2026-11-12 03:03) |
| prusa | not run (--ours-only: A/B of our own builds with identical rusage methodology) |
| prusa_ini | n/a (--ours-only) |

## Exact commands (recorded from the run)

```bash
# ours (cwd = <repo>)
/tmp/vectra-release-before slice <repo>/tests/fixtures/benchmark_models/dragon.stl <out>.vir supportless, fast prototype, structural
# prusa (cwd = <repo>)
n/a
```

Repro harness: `scripts/bench_vs_prusa.py` (writes `results.json`/`results.csv`/`summary.json`/`report.md` + per-run logs into `--out`, default `/tmp/opencode/bench_vs_prusa` — never the repo root).

## Method

- Per run: spawn child, `os.wait4` → per-child rusage: `ru_utime`/`ru_stime` (CPU used), `ru_maxrss` (peak RSS = VmHWM, KiB on Linux); wall = monotonic clock around the spawn. 1 warmup run per slicer (uncounted), then 5 counted runs, ours first, then Prusa, sequential, machine otherwise idle, no CPU affinity pinning.
- Our output metrics parsed from `vectra-cli slice` stdout + `.vir` size; Prusa metrics parsed from the exported G-code (absolute-E deltas, 3D move lengths, `;LAYER_CHANGE` count, Prusa's own `; filament used [mm]` and `; estimated printing time (normal mode)` comments).
- All runs exit 0: **True**.

### vectra-cli (ours) — `slice` → `.vir` — per-run raw metrics

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|
| 1 | 5.284 | 4.236 | 1.011 | 5.247 | 99.3 | 20.9 | 0 |
| 2 | 5.269 | 4.24 | 0.996 | 5.236 | 99.4 | 20.8 | 0 |
| 3 | 5.282 | 4.251 | 1.0 | 5.25 | 99.4 | 20.8 | 0 |
| 4 | 5.262 | 4.206 | 1.024 | 5.23 | 99.4 | 20.8 | 0 |
| 5 | 5.331 | 4.281 | 1.015 | 5.297 | 99.3 | 20.9 | 0 |

### PrusaSlicer (not run) — `--export-gcode` → `.gcode` — per-run raw metrics

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|

### vectra-cli (ours) — summary stats (min–max, mean, median of 5 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|
| wall clock [s] | 5.262 | 5.331 | 5.286 | 5.282 |
| CPU user [s] | 4.206 | 4.281 | 4.243 | 4.24 |
| CPU sys [s] | 0.996 | 1.024 | 1.009 | 1.011 |
| CPU total (user+sys) [s] | 5.23 | 5.297 | 5.252 | 5.247 |
| CPU as % of wall | 99.3 | 99.4 | 99.36 | 99.4 |
| peak RSS [MB] | 20.8 | 20.9 | 20.84 | 20.8 |

### PrusaSlicer (not run) — summary stats (min–max, mean, median of 5 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|

## Output metrics (identical across runs unless marked varies)

| key | vectra-cli (ours) | PrusaSlicer (not run) |
|---|---|---|
| ext_filament_mm | — | {'varies': []} |
| extrusion_path_mm | — | {'varies': []} |
| filament_g | 17.03 | — |
| filament_m | 5.71 | — |
| filament_mm_comment | — | {'varies': []} |
| gcode_bytes | — | {'varies': []} |
| layers | 213 | {'varies': []} |
| spline_packets | None | — |
| time_est_str | — | {'varies': []} |
| total_time_s | 2108.1 | — |
| travel_mm | — | {'varies': []} |
| triangles | 318460 | — |
| vir_bytes | 38593748 | — |

## Caveats

- One host, sequential runs, no affinity pinning; run-to-run spread is small, so the deltas are far above noise.
- Memory is process peak RSS (`ru_maxrss`), not a cgroup limit.
- PrusaSlicer reference is PrusaSlicer (not run); profile `n/a (--ours-only)`, matched to our intent per `tests/test_benchy_prusa_comparison.rs`.
- `.vir` (binary spline container) vs `.gcode` (text) byte sizes are not directly comparable; print-time estimates come from different estimators/speed profiles — indicative only.
- Benchmark artifacts (per-run `.vir`/`.gcode`/logs, `results.json`) live in the `--out` dir (ephemeral).
