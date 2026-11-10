# Lean Slicer Performance Run — 2026-11-09

## Goal

Lean version of the slicing module (`tessera-slicer`) with drastically reduced
execution time, behavior identical (byte-identical `.vir`), public interface
unchanged, full test suite green, low memory.

## What changed (all in `crates/tessera-slicer/src/`)

| Change | File | Algorithm | Rationale |
| --- | --- | --- | --- |
| Uniform-grid contour parity index | `bridging.rs` `ContourParityIndex` | 32×32 grid over union bbox; per-point ray cast only on cell's contours (bbox-filtered) | replaces O(all contours × verts) per sample point; a point outside a contour bbox is outside it, so parity result is unchanged | Notes |
| c-band edge index for chord scanlines | `bridging.rs` `collect_bridge_spans` | edges registered in c-bands of width=spacing; each scanline tests only covering edges | replaces O(verts) per scanline with O(crossings); same hit set, same dedup, same pairing | Notes |
| Sort + sliding-window dedup | `bridging.rs` s_hits/hole_s_hits | O(k log k) instead of O(k²) `iter().any` | exact same keep-set semantics (sorted order ⇒ only kept hits in (s−1e-4, s) matter), dedup still before the parity check | Notes |
| Span caching across angle selection | `bridging.rs` `select_optimal_with_spans` | winning angle's spans reused by `generate_bridge_lines_with_holes` | removes 1 of 5 full chord-sampling passes per layer; public `select_optimal_*` signatures unchanged | Notes |
| Bbox prefilter in nesting/outermost | `pipeline.rs` `classify_contour_nesting`, `polygon_clipper.rs` `outermost_contours` | per-contour bboxes computed once; non-overlapping candidate pairs skip ray casts | containment implies bbox overlap ⇒ identical parent/depth results | Notes |

All changes preserve the public API (`point_in_solid_parity`, `BridgingPass`
methods, `classify_contour_nesting`, `outermost_contours` signatures unchanged);
new items are additive (`ContourParityIndex`, private `select_optimal_with_spans`).

## Measurements (4-core ARM64 Pi, this host; min-of-N to filter parallel-agent load noise)

| Model | Profile | Before (min) | After (min) | Speedup | Memory (maxrss) | Output |
| --- | --- | --- | --- | --- | --- | --- |
| benchy 225 706 tris / 211 layers | dev | 6.561 s | 5.71 s | **1.15×** | 33 MB | byte-identical (`cmp`) | Notes |
| benchy | release (LTO) | 5.985 s | 5.452 s | **1.10×** | 33 MB | byte-identical | Notes |
| calibration cube 12 tris / 44 layers | dev | 0.070 s | 0.092 s | startup-dominated; noise | 8 MB | identical | Notes |

Repro: `time ./target/debug/vectra-cli slice tests/fixtures/3d_benchy.stl out.vir "supportless, fast prototype, structural"`
(6 runs, min reported; release before = pre-change `target/release` binary,
after = rebuilt 23:16 build).

## Why not 10× on benchy (honest assessment)

Per-layer wall time is uniform (~23 ms × 211 layers ≈ all of the 5.5 s), i.e. no
single quadratic dominates after these fixes; gdb sampling (inlined frames)
pointed at bridging/clipper ray casts, which the grid/band indexes now cut, but
the residual is spread across multiwall offsetting, infill sampling, veto
clipping and packet encoding. Reaching 10× on a 225 k-triangle model needs
structural work (per-layer pass parallelism, cached offset rings, fewer bridging
angle probes), which risks behavior changes and is out of scope for a
behavior-identical lean pass. Memory stays low (33 MB benchy / 8 MB cube).

## Verification

- `cargo test -p tessera-slicer --lib`: **358/358 PASS** (incl. new
  `parity_index_matches_brute_force` grid-vs-brute-force equivalence test)
- `.vir` output **byte-identical** before/after on benchy (dev + release)
- `tools/validate.sh` ALL GREEN (viewer unit tests + headless smoke
  phone-portrait 390×844 + tablet-landscape 1024×768, 0 errors)

## Next steps for the remaining speedup

| Idea | Expected effect | Risk |
| --- | --- | --- |
| Cache `offset_polygon_contour` rings across layers with identical contour hashes | cuts multiwall cost on flat regions | medium — needs hash keying evidence | Notes |
| Probe 2 bridge angles instead of 4 when spans agree | ~25% of bridging | low | Notes |
| Parallelize independent per-layer passes across cores | up to ~4× on 4 cores | medium — ordering/DAG semantics | Notes |
