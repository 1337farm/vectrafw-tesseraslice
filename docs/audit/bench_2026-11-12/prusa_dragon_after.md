# Slicer benchmark: TesseraSlice (vectra-cli) vs PrusaSlicer 2.7.2+UNKNOWN — dragon.stl, 3 runs each

> **GENERATED FILE** — produced deterministically by `scripts/bench_vs_prusa.py` (run date 2026-11-12); no LLM/agent interpretation step in the pipeline. Regenerate with:
> `python3 scripts/bench_vs_prusa.py --from <results.json> --out <dir> --report-md <this file>`
> Ledger: CLAIM-173 (raw benchmark) / CLAIM-174 (tooling self-output) / CLAIM-238 (PrusaSlicer 3.0.0 upgrade).

## Headline (median of runs)

| Metric | vectra-cli (ours) | PrusaSlicer 2.7.2+UNKNOWN | ours / prusa |
|---|---|---|---|
| **Wall clock** | **3.562 s** | 6.607 s | **0.54×** (1.85× faster) |
| **CPU used, total** (user+sys) | **3.561 s** | 12.228 s | **0.29×** (3.43× less CPU) |
| CPU as % of wall (parallelism) | 100.0% (single-threaded) | 185.3% (~1.9 of 2 cores) | — |
| **Peak memory** (RSS, VmHWM) | **21.4 MB** | 174.4 MB | **0.12×** (8.15× less) |
| Layers | 213 | 212 | 1.00× |
| Filament | 5710.0 mm (17.03 g) | 4943.77 mm (Prusa comment) | 1.16× |
| Output file | 38593748 B `.vir` (None spline packets) | 8459850 B `.gcode` | different formats |
| Print-time estimate | 2108.1 s (35.1 min, kinodynamic) | 1h 35m 29s (Prusa normal mode) | different estimators |

## Verdict (deterministic, computed from medians — lower wins on resource metrics)

| Metric | winner |
|---|---|
| Wall clock | **vectra-cli** |
| Total CPU used | **vectra-cli** |
| Peak memory | **vectra-cli** |
| Layers (match) | PrusaSlicer 2.7.2+UNKNOWN |
| Filament (lower wins) | PrusaSlicer 2.7.2+UNKNOWN |

## Environment

| | |
|---|---|
| uname | 6.1.102 x86_64 |
| cpu | n/a |
| cores | 2 |
| mem_total_gb | 3.8 |
| stl | /workspace/chats/d9514f637ccb8347fd6dbf83/tests/fixtures/benchmark_models/dragon.stl (15923084 bytes) |
| intent | supportless, fast prototype, structural |
| vectra_bin | /workspace/chats/d9514f637ccb8347fd6dbf83/target/release/vectra-cli (2026-11-12 03:04) |
| prusa | /workspace/chats/d9514f637ccb8347fd6dbf83/tools/prusaslicer/prusa-slicer (banner-detected 2.7.2+UNKNOWN) |
| prusa_ini | scripts/benchy_matched_prusa.ini |

## Exact commands (recorded from the run)

```bash
# ours (cwd = <repo>)
<repo>/target/release/vectra-cli slice <repo>/tests/fixtures/benchmark_models/dragon.stl <out>.vir supportless, fast prototype, structural
# prusa (cwd = <repo>)
<repo>/tools/prusaslicer/prusa-slicer --export-gcode --load <repo>/scripts/benchy_matched_prusa.ini -o <out>.gcode <repo>/tests/fixtures/benchmark_models/dragon.stl
```

Repro harness: `scripts/bench_vs_prusa.py` (writes `results.json`/`results.csv`/`summary.json`/`report.md` + per-run logs into `--out`, default `/tmp/opencode/bench_vs_prusa` — never the repo root).

## Method

- Per run: spawn child, `os.wait4` → per-child rusage: `ru_utime`/`ru_stime` (CPU used), `ru_maxrss` (peak RSS = VmHWM, KiB on Linux); wall = monotonic clock around the spawn. 1 warmup run per slicer (uncounted), then 3 counted runs, ours first, then Prusa, sequential, machine otherwise idle, no CPU affinity pinning.
- Our output metrics parsed from `vectra-cli slice` stdout + `.vir` size; Prusa metrics parsed from the exported G-code (absolute-E deltas, 3D move lengths, `;LAYER_CHANGE` count, Prusa's own `; filament used [mm]` and `; estimated printing time (normal mode)` comments).
- All runs exit 0: **True**.

### vectra-cli (ours) — `slice` → `.vir` — per-run raw metrics

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|
| 1 | 3.55 | 2.606 | 0.943 | 3.549 | 100.0 | 21.4 | 0 |
| 2 | 3.571 | 2.655 | 0.916 | 3.57 | 100.0 | 21.4 | 0 |
| 3 | 3.562 | 2.665 | 0.896 | 3.561 | 100.0 | 21.4 | 0 |

### PrusaSlicer 2.7.2+UNKNOWN — `--export-gcode` → `.gcode` — per-run raw metrics

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|
| 1 | 6.607 | 11.911 | 0.317 | 12.228 | 185.1 | 161.7 | 0 |
| 2 | 6.694 | 12.063 | 0.344 | 12.407 | 185.3 | 174.4 | 0 |
| 3 | 6.511 | 11.838 | 0.286 | 12.124 | 186.2 | 185.0 | 0 |

### vectra-cli (ours) — summary stats (min–max, mean, median of 3 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|
| wall clock [s] | 3.55 | 3.571 | 3.561 | 3.562 |
| CPU user [s] | 2.606 | 2.665 | 2.642 | 2.655 |
| CPU sys [s] | 0.896 | 0.943 | 0.918 | 0.916 |
| CPU total (user+sys) [s] | 3.549 | 3.57 | 3.56 | 3.561 |
| CPU as % of wall | 100.0 | 100.0 | 100.0 | 100.0 |
| peak RSS [MB] | 21.4 | 21.4 | 21.4 | 21.4 |

### PrusaSlicer 2.7.2+UNKNOWN — summary stats (min–max, mean, median of 3 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|
| wall clock [s] | 6.511 | 6.694 | 6.604 | 6.607 |
| CPU user [s] | 11.838 | 12.063 | 11.937 | 11.911 |
| CPU sys [s] | 0.286 | 0.344 | 0.316 | 0.317 |
| CPU total (user+sys) [s] | 12.124 | 12.407 | 12.253 | 12.228 |
| CPU as % of wall | 185.1 | 186.2 | 185.533 | 185.3 |
| peak RSS [MB] | 161.7 | 185.0 | 173.7 | 174.4 |

## Output metrics (identical across runs unless marked varies)

| key | vectra-cli (ours) | PrusaSlicer 2.7.2+UNKNOWN |
|---|---|---|
| ext_filament_mm | — | 4943.8 |
| extrusion_path_mm | — | 119486.4 |
| filament_g | 17.03 | — |
| filament_m | 5.71 | — |
| filament_mm_comment | — | 4943.77 |
| gcode_bytes | — | 8459850 |
| layers | 213 | 212 |
| spline_packets | None | — |
| time_est_str | — | 1h 35m 29s |
| total_time_s | 2108.1 | — |
| travel_mm | — | 30528.8 |
| triangles | 318460 | — |
| vir_bytes | 38593748 | — |

## Caveats

- One host, sequential runs, no affinity pinning; run-to-run spread is small, so the deltas are far above noise.
- Memory is process peak RSS (`ru_maxrss`), not a cgroup limit.
- PrusaSlicer reference is PrusaSlicer 2.7.2+UNKNOWN; profile `scripts/benchy_matched_prusa.ini`, matched to our intent per `tests/test_benchy_prusa_comparison.rs`.
- `.vir` (binary spline container) vs `.gcode` (text) byte sizes are not directly comparable; print-time estimates come from different estimators/speed profiles — indicative only.
- Benchmark artifacts (per-run `.vir`/`.gcode`/logs, `results.json`) live in the `--out` dir (ephemeral).
