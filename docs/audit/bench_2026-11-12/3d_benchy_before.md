# Slicer benchmark: TesseraSlice (vectra-cli) vs PrusaSlicer (not run) — 3d_benchy.stl, 5 runs each

> **GENERATED FILE** — produced deterministically by `scripts/bench_vs_prusa.py` (run date 2026-11-12); no LLM/agent interpretation step in the pipeline. Regenerate with:
> `python3 scripts/bench_vs_prusa.py --from <results.json> --out <dir> --report-md <this file>`
> Ledger: CLAIM-173 (raw benchmark) / CLAIM-174 (tooling self-output) / CLAIM-238 (PrusaSlicer 3.0.0 upgrade).

## Headline (median of runs)

| Metric | vectra-cli (ours) | PrusaSlicer (not run) | ours / prusa |
|---|---|---|---|
| **Wall clock** | **1.897 s** | None s | **n/a** (n/a faster) |
| **CPU used, total** (user+sys) | **1.892 s** | None s | **n/a** (n/a less CPU) |
| CPU as % of wall (parallelism) | 99.8% (single-threaded) | n/a (not run) | — |
| **Peak memory** (RSS, VmHWM) | **15.2 MB** | None MB | **n/a** (n/a less) |
| Layers | 211 | n/a | n/a |
| Filament | 4690.0 mm (14.0 g) | n/a mm (Prusa comment) | n/a |
| Output file | 10161808 B `.vir` (None spline packets) | n/a B `.gcode` | different formats |
| Print-time estimate | 1303.8 s (21.7 min, kinodynamic) | n/a (Prusa normal mode) | different estimators |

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
| stl | /workspace/chats/d9514f637ccb8347fd6dbf83/tests/fixtures/3d_benchy.stl (11285384 bytes) |
| intent | supportless, fast prototype, structural |
| vectra_bin | /tmp/vectra-release-before (ours-only, 2026-11-12 03:03) |
| prusa | not run (--ours-only: A/B of our own builds with identical rusage methodology) |
| prusa_ini | n/a (--ours-only) |

## Exact commands (recorded from the run)

```bash
# ours (cwd = <repo>)
/tmp/vectra-release-before slice <repo>/tests/fixtures/3d_benchy.stl <out>.vir supportless, fast prototype, structural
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
| 1 | 1.881 | 1.624 | 0.256 | 1.88 | 100.0 | 15.2 | 0 |
| 2 | 1.9 | 1.625 | 0.267 | 1.892 | 99.6 | 15.2 | 0 |
| 3 | 1.897 | 1.603 | 0.292 | 1.894 | 99.8 | 15.2 | 0 |
| 4 | 1.884 | 1.654 | 0.228 | 1.882 | 99.9 | 15.2 | 0 |
| 5 | 1.983 | 1.627 | 0.284 | 1.911 | 96.4 | 15.2 | 0 |

### PrusaSlicer (not run) — `--export-gcode` → `.gcode` — per-run raw metrics

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|

### vectra-cli (ours) — summary stats (min–max, mean, median of 5 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|
| wall clock [s] | 1.881 | 1.983 | 1.909 | 1.897 |
| CPU user [s] | 1.603 | 1.654 | 1.627 | 1.625 |
| CPU sys [s] | 0.228 | 0.292 | 0.265 | 0.267 |
| CPU total (user+sys) [s] | 1.88 | 1.911 | 1.892 | 1.892 |
| CPU as % of wall | 96.4 | 100.0 | 99.14 | 99.8 |
| peak RSS [MB] | 15.2 | 15.2 | 15.2 | 15.2 |

### PrusaSlicer (not run) — summary stats (min–max, mean, median of 5 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|

## Output metrics (identical across runs unless marked varies)

| key | vectra-cli (ours) | PrusaSlicer (not run) |
|---|---|---|
| ext_filament_mm | — | {'varies': []} |
| extrusion_path_mm | — | {'varies': []} |
| filament_g | 14.0 | — |
| filament_m | 4.69 | — |
| filament_mm_comment | — | {'varies': []} |
| gcode_bytes | — | {'varies': []} |
| layers | 211 | {'varies': []} |
| spline_packets | None | — |
| time_est_str | — | {'varies': []} |
| total_time_s | 1303.8 | — |
| travel_mm | — | {'varies': []} |
| triangles | 225706 | — |
| vir_bytes | 10161808 | — |

## Caveats

- One host, sequential runs, no affinity pinning; run-to-run spread is small, so the deltas are far above noise.
- Memory is process peak RSS (`ru_maxrss`), not a cgroup limit.
- PrusaSlicer reference is PrusaSlicer (not run); profile `n/a (--ours-only)`, matched to our intent per `tests/test_benchy_prusa_comparison.rs`.
- `.vir` (binary spline container) vs `.gcode` (text) byte sizes are not directly comparable; print-time estimates come from different estimators/speed profiles — indicative only.
- Benchmark artifacts (per-run `.vir`/`.gcode`/logs, `results.json`) live in the `--out` dir (ephemeral).
