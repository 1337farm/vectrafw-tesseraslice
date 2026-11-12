# Slicer benchmark: TesseraSlice (vectra-cli) vs PrusaSlicer (not run) — dragon.stl, 5 runs each

> **GENERATED FILE** — produced deterministically by `scripts/bench_vs_prusa.py` (run date 2026-11-12); no LLM/agent interpretation step in the pipeline. Regenerate with:
> `python3 scripts/bench_vs_prusa.py --from <results.json> --out <dir> --report-md <this file>`
> Ledger: CLAIM-173 (raw benchmark) / CLAIM-174 (tooling self-output) / CLAIM-238 (PrusaSlicer 3.0.0 upgrade).

## Headline (median of runs)

| Metric | vectra-cli (ours) | PrusaSlicer (not run) | ours / prusa |
|---|---|---|---|
| **Wall clock** | **3.682 s** | None s | **n/a** (n/a faster) |
| **CPU used, total** (user+sys) | **3.652 s** | None s | **n/a** (n/a less CPU) |
| CPU as % of wall (parallelism) | 99.2% (single-threaded) | n/a (not run) | — |
| **Peak memory** (RSS, VmHWM) | **21.3 MB** | None MB | **n/a** (n/a less) |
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
| vectra_bin | /tmp/vectra-release-after (ours-only, 2026-11-12 03:03) |
| prusa | not run (--ours-only: A/B of our own builds with identical rusage methodology) |
| prusa_ini | n/a (--ours-only) |

## Exact commands (recorded from the run)

```bash
# ours (cwd = <repo>)
/tmp/vectra-release-after slice <repo>/tests/fixtures/benchmark_models/dragon.stl <out>.vir supportless, fast prototype, structural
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
| 1 | 3.791 | 2.692 | 1.033 | 3.725 | 98.3 | 21.3 | 0 |
| 2 | 3.654 | 2.609 | 1.016 | 3.625 | 99.2 | 21.3 | 0 |
| 3 | 3.698 | 2.665 | 0.998 | 3.663 | 99.0 | 21.3 | 0 |
| 4 | 3.682 | 2.66 | 0.992 | 3.652 | 99.2 | 21.4 | 0 |
| 5 | 3.658 | 2.627 | 1.0 | 3.627 | 99.2 | 21.3 | 0 |

### PrusaSlicer (not run) — `--export-gcode` → `.gcode` — per-run raw metrics

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|

### vectra-cli (ours) — summary stats (min–max, mean, median of 5 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|
| wall clock [s] | 3.654 | 3.791 | 3.697 | 3.682 |
| CPU user [s] | 2.609 | 2.692 | 2.651 | 2.66 |
| CPU sys [s] | 0.992 | 1.033 | 1.008 | 1.0 |
| CPU total (user+sys) [s] | 3.625 | 3.725 | 3.658 | 3.652 |
| CPU as % of wall | 98.3 | 99.2 | 98.98 | 99.2 |
| peak RSS [MB] | 21.3 | 21.4 | 21.32 | 21.3 |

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
