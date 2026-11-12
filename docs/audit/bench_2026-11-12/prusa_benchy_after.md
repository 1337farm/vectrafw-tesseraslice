# Slicer benchmark: TesseraSlice (vectra-cli) vs PrusaSlicer 2.7.2+UNKNOWN — 3d_benchy.stl, 5 runs each

> **GENERATED FILE** — produced deterministically by `scripts/bench_vs_prusa.py` (run date 2026-11-12); no LLM/agent interpretation step in the pipeline. Regenerate with:
> `python3 scripts/bench_vs_prusa.py --from <results.json> --out <dir> --report-md <this file>`
> Ledger: CLAIM-173 (raw benchmark) / CLAIM-174 (tooling self-output) / CLAIM-238 (PrusaSlicer 3.0.0 upgrade).

## Headline (median of runs)

| Metric | vectra-cli (ours) | PrusaSlicer 2.7.2+UNKNOWN | ours / prusa |
|---|---|---|---|
| **Wall clock** | **1.199 s** | 4.824 s | **0.25×** (4.02× faster) |
| **CPU used, total** (user+sys) | **1.198 s** | 8.596 s | **0.14×** (7.17× less CPU) |
| CPU as % of wall (parallelism) | 99.9% (single-threaded) | 177.8% (~1.8 of 2 cores) | — |
| **Peak memory** (RSS, VmHWM) | **15.2 MB** | 133.4 MB | **0.11×** (8.78× less) |
| Layers | 211 | 211 | 1.00× |
| Filament | 4690.0 mm (14.0 g) | 4604.73 mm (Prusa comment) | 1.02× |
| Output file | 10161808 B `.vir` (None spline packets) | 2906313 B `.gcode` | different formats |
| Print-time estimate | 1303.8 s (21.7 min, kinodynamic) | 1h 19m 9s (Prusa normal mode) | different estimators |

## Verdict (deterministic, computed from medians — lower wins on resource metrics)

| Metric | winner |
|---|---|
| Wall clock | **vectra-cli** |
| Total CPU used | **vectra-cli** |
| Peak memory | **vectra-cli** |
| Layers (match) | tie |
| Filament (lower wins) | PrusaSlicer 2.7.2+UNKNOWN |

## Environment

| | |
|---|---|
| uname | 6.1.102 x86_64 |
| cpu | n/a |
| cores | 2 |
| mem_total_gb | 3.8 |
| stl | /workspace/chats/d9514f637ccb8347fd6dbf83/tests/fixtures/3d_benchy.stl (11285384 bytes) |
| intent | supportless, fast prototype, structural |
| vectra_bin | /workspace/chats/d9514f637ccb8347fd6dbf83/target/release/vectra-cli (2026-11-12 03:04) |
| prusa | /workspace/chats/d9514f637ccb8347fd6dbf83/tools/prusaslicer/prusa-slicer (banner-detected 2.7.2+UNKNOWN) |
| prusa_ini | scripts/benchy_matched_prusa.ini |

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
| 1 | 1.204 | 0.95 | 0.253 | 1.203 | 99.9 | 15.2 | 0 |
| 2 | 1.195 | 0.923 | 0.272 | 1.194 | 99.9 | 15.2 | 0 |
| 3 | 1.198 | 0.957 | 0.24 | 1.198 | 100.0 | 15.2 | 0 |
| 4 | 1.199 | 0.942 | 0.256 | 1.198 | 99.9 | 15.2 | 0 |
| 5 | 1.201 | 0.956 | 0.244 | 1.2 | 100.0 | 15.2 | 0 |

### PrusaSlicer 2.7.2+UNKNOWN — `--export-gcode` → `.gcode` — per-run raw metrics

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|
| 1 | 4.93 | 8.468 | 0.26 | 8.728 | 177.0 | 136.8 | 0 |
| 2 | 4.809 | 8.33 | 0.218 | 8.548 | 177.7 | 130.5 | 0 |
| 3 | 4.755 | 8.27 | 0.197 | 8.467 | 178.1 | 133.4 | 0 |
| 4 | 4.824 | 8.398 | 0.197 | 8.596 | 178.2 | 124.4 | 0 |
| 5 | 4.888 | 8.508 | 0.183 | 8.691 | 177.8 | 137.7 | 0 |

### vectra-cli (ours) — summary stats (min–max, mean, median of 5 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|
| wall clock [s] | 1.195 | 1.204 | 1.199 | 1.199 |
| CPU user [s] | 0.923 | 0.957 | 0.946 | 0.95 |
| CPU sys [s] | 0.24 | 0.272 | 0.253 | 0.253 |
| CPU total (user+sys) [s] | 1.194 | 1.203 | 1.199 | 1.198 |
| CPU as % of wall | 99.9 | 100.0 | 99.94 | 99.9 |
| peak RSS [MB] | 15.2 | 15.2 | 15.2 | 15.2 |

### PrusaSlicer 2.7.2+UNKNOWN — summary stats (min–max, mean, median of 5 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|
| wall clock [s] | 4.755 | 4.93 | 4.841 | 4.824 |
| CPU user [s] | 8.27 | 8.508 | 8.395 | 8.398 |
| CPU sys [s] | 0.183 | 0.26 | 0.211 | 0.197 |
| CPU total (user+sys) [s] | 8.467 | 8.728 | 8.606 | 8.596 |
| CPU as % of wall | 177.0 | 178.2 | 177.76 | 177.8 |
| peak RSS [MB] | 124.4 | 137.7 | 132.56 | 133.4 |

## Output metrics (identical across runs unless marked varies)

| key | vectra-cli (ours) | PrusaSlicer 2.7.2+UNKNOWN |
|---|---|---|
| ext_filament_mm | — | 4604.7 |
| extrusion_path_mm | — | 114810.0 |
| filament_g | 14.0 | — |
| filament_m | 4.69 | — |
| filament_mm_comment | — | 4604.73 |
| gcode_bytes | — | 2906313 |
| layers | 211 | 211 |
| spline_packets | None | — |
| time_est_str | — | 1h 19m 9s |
| total_time_s | 1303.8 | — |
| travel_mm | — | 21341.9 |
| triangles | 225706 | — |
| vir_bytes | 10161808 | — |

## Caveats

- One host, sequential runs, no affinity pinning; run-to-run spread is small, so the deltas are far above noise.
- Memory is process peak RSS (`ru_maxrss`), not a cgroup limit.
- PrusaSlicer reference is PrusaSlicer 2.7.2+UNKNOWN; profile `scripts/benchy_matched_prusa.ini`, matched to our intent per `tests/test_benchy_prusa_comparison.rs`.
- `.vir` (binary spline container) vs `.gcode` (text) byte sizes are not directly comparable; print-time estimates come from different estimators/speed profiles — indicative only.
- Benchmark artifacts (per-run `.vir`/`.gcode`/logs, `results.json`) live in the `--out` dir (ephemeral).
