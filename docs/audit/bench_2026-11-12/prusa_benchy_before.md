# Slicer benchmark: TesseraSlice (vectra-cli) vs PrusaSlicer 2.7.2+UNKNOWN — 3d_benchy.stl, 5 runs each

> **GENERATED FILE** — produced deterministically by `scripts/bench_vs_prusa.py` (run date 2026-11-12); no LLM/agent interpretation step in the pipeline. Regenerate with:
> `python3 scripts/bench_vs_prusa.py --from <results.json> --out <dir> --report-md <this file>`
> Ledger: CLAIM-173 (raw benchmark) / CLAIM-174 (tooling self-output) / CLAIM-238 (PrusaSlicer 3.0.0 upgrade).

## Headline (median of runs)

| Metric | vectra-cli (ours) | PrusaSlicer 2.7.2+UNKNOWN | ours / prusa |
|---|---|---|---|
| **Wall clock** | **1.86 s** | 4.723 s | **0.39×** (2.54× faster) |
| **CPU used, total** (user+sys) | **1.859 s** | 8.445 s | **0.22×** (4.54× less CPU) |
| CPU as % of wall (parallelism) | 100.0% (single-threaded) | 179.0% (~1.8 of 2 cores) | — |
| **Peak memory** (RSS, VmHWM) | **15.3 MB** | 131.3 MB | **0.12×** (8.58× less) |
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
| vectra_bin | /tmp/vectra-release-before (2026-11-12 03:03) |
| prusa | /workspace/chats/d9514f637ccb8347fd6dbf83/tools/prusaslicer/prusa-slicer (banner-detected 2.7.2+UNKNOWN) |
| prusa_ini | scripts/benchy_matched_prusa.ini |

## Exact commands (recorded from the run)

```bash
# ours (cwd = <repo>)
/tmp/vectra-release-before slice <repo>/tests/fixtures/3d_benchy.stl <out>.vir supportless, fast prototype, structural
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
| 1 | 1.863 | 1.603 | 0.26 | 1.862 | 100.0 | 15.3 | 0 |
| 2 | 1.858 | 1.598 | 0.26 | 1.858 | 100.0 | 15.3 | 0 |
| 3 | 1.86 | 1.643 | 0.216 | 1.859 | 99.9 | 15.3 | 0 |
| 4 | 1.858 | 1.646 | 0.212 | 1.858 | 100.0 | 15.3 | 0 |
| 5 | 1.88 | 1.631 | 0.248 | 1.879 | 99.9 | 15.3 | 0 |

### PrusaSlicer 2.7.2+UNKNOWN — `--export-gcode` → `.gcode` — per-run raw metrics

| run | wall_s | user_s | sys_s | cpu_s (total) | cpu % of wall | maxrss MB | exit |
|---|---|---|---|---|---|---|---|
| 1 | 4.835 | 8.446 | 0.205 | 8.652 | 178.9 | 128.6 | 0 |
| 2 | 4.723 | 8.278 | 0.18 | 8.458 | 179.1 | 131.3 | 0 |
| 3 | 4.726 | 8.268 | 0.177 | 8.445 | 178.7 | 132.6 | 0 |
| 4 | 4.701 | 8.291 | 0.132 | 8.423 | 179.2 | 130.6 | 0 |
| 5 | 4.704 | 8.229 | 0.19 | 8.418 | 179.0 | 132.4 | 0 |

### vectra-cli (ours) — summary stats (min–max, mean, median of 5 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|
| wall clock [s] | 1.858 | 1.88 | 1.864 | 1.86 |
| CPU user [s] | 1.598 | 1.646 | 1.624 | 1.631 |
| CPU sys [s] | 0.212 | 0.26 | 0.239 | 0.248 |
| CPU total (user+sys) [s] | 1.858 | 1.879 | 1.863 | 1.859 |
| CPU as % of wall | 99.9 | 100.0 | 99.96 | 100.0 |
| peak RSS [MB] | 15.3 | 15.3 | 15.3 | 15.3 |

### PrusaSlicer 2.7.2+UNKNOWN — summary stats (min–max, mean, median of 5 runs)

| metric | min | max | mean | median |
|---|---|---|---|---|
| wall clock [s] | 4.701 | 4.835 | 4.738 | 4.723 |
| CPU user [s] | 8.229 | 8.446 | 8.302 | 8.278 |
| CPU sys [s] | 0.132 | 0.205 | 0.177 | 0.18 |
| CPU total (user+sys) [s] | 8.418 | 8.652 | 8.479 | 8.445 |
| CPU as % of wall | 178.7 | 179.2 | 178.98 | 179.0 |
| peak RSS [MB] | 128.6 | 132.6 | 131.1 | 131.3 |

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
