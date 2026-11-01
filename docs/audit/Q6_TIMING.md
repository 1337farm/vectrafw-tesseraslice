# Q6 Timing Evidence — Fast Gate (<10s) + Benchmark Anchors

Date (UTC): 2026-11-01 (timing runs `2026-11-01T17:29:25Z` – `2026-11-01T17:29:35Z`)
Repo: `/home/fff/vectrafw-tesseraslice`
Slicing behavior: NOT modified (read-only timing runs + one new docs file).

## Method (exact commands)

All runs used:

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cd /home/fff/vectrafw-tesseraslice
```

Wall-clock timed with `date +%s` before/after (integer seconds). Timeout budget 600 s; no run came close.

Command 1 — census unit tests (lib, nocapture):

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cd /home/fff/vectrafw-tesseraslice
S=$(date +%s); cargo test -p tessera-slicer --lib census -- --nocapture 2>&1; EC=$?; E=$(date +%s); echo "EXIT_CODE=$EC"; echo "START_S=$S END_S=$E ELAPSED_S=$((E-S))"
```

Command 2 — layer_cert tests:

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cd /home/fff/vectrafw-tesseraslice
S=$(date +%s); cargo test -p tessera-export layer_cert 2>&1; EC=$?; E=$(date +%s); echo "EXIT_CODE=$EC"; echo "START_S=$S END_S=$E ELAPSED_S=$((E-S))"
```

Command 3 — census_audit on calibration cube (dev profile, `date`-timed; bare `time` binary is absent in this shell so `date +%s` is the timer):

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cd /home/fff/vectrafw-tesseraslice
S=$(date +%s); cargo run -p vectra-cli --example census_audit -- tests/fixtures/calibration_cube.stl 2>&1; EC=$?; E=$(date +%s); echo "EXIT_CODE=$EC"; echo "START_S=$S END_S=$E ELAPSED_S=$((E-S))"
```

Note: an initial attempt without `cd` ran in `/home/dan/code` and failed with `package ID specification 'tessera-slicer' did not match any packages` (exit 101, 0 s). That run is discarded as wrong-directory; all evidence below is from the correct repo directory.

## Results table

| # | Command | Wall-clock (s) | Exit code | Key output |
|---|---------|----------------|-----------|------------|
| 1 | `cargo test -p tessera-slicer --lib census -- --nocapture` | 1 (`START_S=1793554165 END_S=1793554166 ELAPSED_S=1`) | 0 | `7 passed; 0 failed; 297 filtered out` (census::tests: mode_thresholds, single_triangle, tetrahedron, edge_orientation, degenerate_tri, three_tris_nonmanifold, two_tris_sharing_edge) |
| 2 | `cargo test -p tessera-export layer_cert` | 1 (`START_S=1793554168 END_S=1793554169 ELAPSED_S=1`) | 0 | lib: `11 passed; 0 failed; 9 filtered out`; `extrusion_math_test`: `0 passed; 6 filtered out` (filter match only) |
| 3 | `cargo run -p vectra-cli --example census_audit -- tests/fixtures/calibration_cube.stl` | 3 (`START_S=1793554172 END_S=1793554175 ELAPSED_S=3`) | 0 | `triangles=12 undirected_edges=18 open_edges=0 nonmanifold_edges=0 degenerate_tris=0 mode=W` (includes ~2.42 s dev-profile compile of `vectra-cli`; cached slicer deps) |

Total wall-clock for all three: ~5 s. All runs exit 0.

## Benchmark anchors (cited, NOT re-run)

Full `benchmark_runner` was NOT re-run for this evidence. Values below are cited from the committed `benchmark_summary.csv` (`slice_ms` / `total_slice_ms` columns):

| Model | `benchmark_summary.csv:line` | `total_slice_ms` | `slice_ms` | Approx |
|-------|------------------------------|------------------|------------|--------|
| cube_10mm | `benchmark_summary.csv:4` | 44.543769 | 44.468566 | 44 ms |
| cylinder_20mm | `benchmark_summary.csv:7` | 877.429568 | 877.345476 | 877 ms |
| spiral_vase | `benchmark_summary.csv:12` | 9580.173862 | 9578.086038 | 9.6 s |
| stress_test | `benchmark_summary.csv:13` | 11578.429262 | 11578.119507 | 11.6 s |

Header is `benchmark_summary.csv:1` (`model,triangles,layers,packets,total_slice_ms,slice_ms,...`).

## Gate recommendation

- **Fast gate (blocks, <10 s):** synthetics from commands 1–2 (`census` lib tests + `layer_cert` tests) plus the cube proof from command 3 (`census_audit` on `tests/fixtures/calibration_cube.stl`). Measured here at ~5 s total wall-clock on warm cache. Any non-zero exit blocks.
- **Benchy / nightly (does NOT block):** full `benchmark_runner` (spiral ~9.6 s + stress ~11.6 s slice time alone, plus benchy audit examples which need `--release` with `lto="fat"`). Run nightly / on-demand from `/tmp` (it writes `benchmark_summary.csv` into CWD — never from repo root), and compare against the anchors above.

## Statement on benchmark_runner

The full `cargo run -p vectra-cli --example benchmark_runner` was NOT re-run for Q6 timing evidence. Re-running it would exceed the fast-gate budget (stress + spiral alone are ~21 s of slice time, plus cold build and all other models). Timing claims for cube_10mm (44 ms), cylinder (877 ms), spiral (9.6 s), and stress (11.6 s) cite the existing committed `benchmark_summary.csv` lines listed above.
