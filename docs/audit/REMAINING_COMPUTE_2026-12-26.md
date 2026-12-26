# Remaining Compute Accounting — dragon_high_poly

Date: 2026-12-26. Benchmark fixture: `tests/fixtures/benchmark_models/dragon_high_poly.stl`
(738,644 triangles, 126 layers, 133.7 MB .vir). Standing rule: only this variant is benchmarked.

## Method

Exact per-stage **exclusive (self) time** was measured with temporary nesting-aware
tracking in `lean_profile` (a stage stack recording `self = inclusive − Σ children
inclusive` per stage; since reverted — the shipped ledger only reports inclusive times
and hardcodes parent buckets out of the totals). The probe example ran the in-memory
slice path (`run_stl_to_vectra_ir_slice_job`) on the lean-profile release build:
wall 3490 ms, Σ self 3288 ms. The remaining ~202 ms is time outside every `stage()`
wrapper (ingest ~67 ms, triangle radix sort ~34 ms, vectra-cli per-layer drive
overhead ~100 ms).

## Full self-time table (instrumented build, in-memory path)

| # | Stage | Self ms | Calls | µs/call | Location |
|---|-------|---------|-------|---------|----------|
| 1 | classified infill gen | 440.3 | 4,760 | 92.5 | `solid_layers.rs:2126` `generate_classified_infill_multilayer_with_holes_and_parity_into` |
| 2 | spline encoding | 414.9 | 80,908 | 5.1 | `mesh_slicer.rs:1925` `encode_bead_to_vectra_ir_splines_into` |
| 3 | bead clip + veto | 377.3 | 82,132 | 4.6 | `pipeline.rs:1433` `bead_inside_solid_styled`, `pipeline.rs:1830` `clip_bead_if_changed_into_styled` |
| 4 | bridge spans | 292.6 | 4,789 | 61.1 | `bridging.rs:1589` `generate_bridge_lines_with_holes_from_parity_pooled_into` |
| 5 | multi-wall offsetting | 291.5 | 5,089 | 57.3 | `polygon_clipper.rs` `generate_multiwall_perimeters` / `offset_inward` |
| 6 | layer pass (unwrapped inside) | 270.0 | 125 | 2,160 | gaps between stage wrappers: packet collision sanitizer, BROKEN-004 bbox clamp, plugin hook, sliding-window recycling, packet assembly |
| 7 | skin + sparse merge | 206.3 | 4,760 | 43.3 | `solid_layers.rs:1884` `combine_skin_and_sparse_infill` |
| 8 | wall ring loop (self) | 160.2 | 4,964 | 32.3 | `pipeline.rs:4216` per-island ring generation (`offset_inward`); hole collision gate measured ~0 ms by ablation |
| 9 | infill + solid skin | 140.5 | 4,844 | 29.0 | `Stage::Infill` leaf |
| 10 | contour stitching | 136.6 | 126 | 1,083 | `mesh_slicer.rs:528` `stitch_segments_into_slab` (EndpointGrid-hashed; scaling probed ~linear) |
| 11 | medial-axis walls | 91.0 | 4,867 | 18.7 | `Stage::MedialFill` leaf |
| 12 | travel NN + 2-opt | 70.6 | 14,250 | 5.0 | `Stage::Travel` leaf |
| 13 | skin + bead assembly (self) | 69.7 | 4,964 | 14.0 | `pipeline.rs:4603` per-island remainder |
| 14 | solid-region clip | 65.7 | 125 | 526 | `Stage::Clip` leaf, per layer |
| 15 | bridge parity index | 53.2 | 122 | 436 | `Stage::BridgeIndex` leaf, per layer |
| 16 | zwave observe | 45.7 | 125 | 366 | full-mesh overhang scan per layer |
| 17 | mesh plane slice | 45.2 | 126 | 359 | `ActiveSweepPlaneHorizon::advance_and_slice` |
| 18 | skin infill generation (self) | 28.4 | 4,841 | 5.9 | `Stage::SkinGen` per-island remainder |
| 19 | solid-region build | 25.0 | 125 | 200 | `SolidRegion::with_nesting` per layer |
| 20 | classifier build | 14.1 | 245 | 57 | `LayerCoverage::new` / `rebuild_from_slab` |
| 21 | brick/fins/scarf | 9.6 | 125 | 77 | `Stage::PostWall` leaf |
| 22 | zwave validate | 6.4 | 125 | 51 | per-layer packet horizon rasterize |
| 23 | contour nesting | 6.0 | 125 | 48 | `classify_contour_nesting` per layer |
| 24 | entity scan + DAG order | 3.3 | 125 | 26 | Kahn topological sort per layer |
| 25 | entity spawn | 3.2 | 80,910 | 0.04 | `world.spawn_perimeter` |
| 26 | infill end anchoring | 2.4 | 4,841 | 0.5 | `anchor_infill_ends` |
| 27 | coasting + anti-ooze | 1.2 | 125 | 10 | viscoelastic taper |
| 28 | support generation | 1.0 | 125 | 8 | organic tree supports |
| 29 | support seeds | 0.8 | 1 | — | whole-mesh overhang centroid precompute |
| 30 | hole outsetting | 0.4 | 4,841 | 0.08 | `expanded_holes` |
| 31 | adhesion skirt/brim | 0.3 | 1 | — | one-shot |
| 32 | roof anchor rings | 0.02 | 3 | — | top solid layers |
| 33 | solid pass ctor | 0.01 | 119 | — | `SolidLayersPass` construction |

Σ self = 3288 ms of 3490 ms wall (94%). Truly unwrapped: ~202 ms
(ingest 67, radix sort 34, CLI drive overhead ~100).

## What each top item does (optimization notes)

1. **Classified infill gen (440 ms)** — per call: ±45° scanline rasterization of one
   contour (alternating angle per layer), scanline edge-band construction, parity/holes
   masking across the multilayer lookahead stacks. Pure generation math; nothing nested
   (self == inclusive). Scales with contour perimeter × scanline count.
2. **Spline encoding (415 ms)** — bead → quintic packet conversion. Already has a
   zero-ULP fast path for 2-vertex open Span/Uniform beads (~85% of calls); the general
   path (multi-vertex walls/perimeters) does adaptive knot coalescing
   (`coalesce_bead_knots_adaptive_into`), tangent/curvature estimation, and quintic
   fitting. Byte-exactness required: knot survival changes packets.
3. **Bead clip + veto (377 ms)** — BROKEN-005 generating-pass veto: per segment, three
   `clearly_outside_solid` parity-index queries (endpoints + midpoint, with
   `last_checked` dedup) in `bead_inside_solid_styled`; `clip_bead_if_changed_into_styled`
   clips wall loops crossing voids to solid arcs. Banded parity index (CLAIM-319/326)
   already in place.
4. **Bridge spans (293 ms)** — per call: optimal span-direction selection via parity
   queries over candidate directions, thermal span ordering, bridge bead generation.
5. **Multi-wall offsetting (292 ms)** — concentric ring generation via `offset_inward`
   (miter offsets) per contour per ring.
6. **Layer-pass self (270 ms)** — unwrapped code between stage wrappers; measured
   components: packet collision sanitizer trim loop (~130 ms after the clean-cache
   optimization), BROKEN-004 bbox clamp loop (34 ms, Bernstein subdivision proofs),
   plugin hook + sliding-window recycling (~0), remaining packet assembly gaps.
7. **Skin + sparse merge (206 ms)** — merges classified solid-skin beads with sparse
   infill beads per island, parity-masking the sparse pattern.
8. **Wall ring loop self (160 ms)** — per-island ring offset/generation. The hole
   collision gate inside it was ablation-tested: disabling both gate loops changed the
   stage by <1% (470 ms vs 458 ms) — it is NOT a hotspot.

## CLI (streaming) path additions — release build, disk-backed output

Measured with temporary phase probes (since reverted), dragon_high_poly:

| Phase | Before | After `24edcfd` |
|-------|--------|------------------|
| .vslab build (passes 1–4) | 825–899 ms | 188–212 ms |
| — pass 3 scatter (random pwrites) | 747–782 ms | 96–101 ms |
| — pass 4 bucket sort | ~40 ms | ~33–51 ms |
| .vir file writes | ~300 ms | ~300 ms (unchanged) |
| Whole slice wall (median) | 4462 ms | 3810 ms |

Root cause fixed in `24edcfd`: pass 3 issued ~11.5K random-offset 1280 B pwrites
(64-triangle staging per Z-bucket); micro-benchmark showed random small pwrites are
30–300× slower than sequential writes on disk-backed filesystems. Now flushes are
large contiguous writes (256 KiB per bucket, 4 MiB total staging cap, fullest-bucket
flush); bytes land at identical offsets in arrival order, so .vslab/.vir content is
unchanged (verified `cmp` byte-identical).

Remaining I/O on disk-backed output: ~300 ms of .vir writes (already batched at ~1 MB
per layer; page-cache bound) and the slicing-phase .vslab Z-window reads.

## Ruled out (measured, not guessed)

- **Hole collision gate** (`pipeline.rs:4446` + fallback `:4545`): ablation — disabling
  both loops moved the wall-ring stage 458→470 ms (noise). 26.3M Domain2 work units are
  cheap early-break iterations. Not a hotspot.
- **BROKEN-004 bbox clamp loop** (`pipeline.rs:5974`): 34 ms total (wrapped probe).
- **Layer-pass tail** (plugin hook + recycling + clamp + sanitizer + zwave validate):
  165 ms total (wrapped probe).
- **xy_styled hoisting in the hole gate**: neutral-to-slower (medians 4541 vs 4462 ms);
  reverted. Per-pair cost is not styled lookups.
- **Contour stitching superlinearity**: scaling probe exponents 1.07–1.49 for
  n=256→16384 — roughly linear; EndpointGrid hashing already in place.
- **Ingest (in-memory path)**: 67 ms for the 15.9 MB STL — small.

## Priority order for further optimization

1. Classified infill gen (440 ms) — scanline rasterization; check per-scanline band
   query cost vs contour size (scaling probe recommended).
2. Spline encoding (415 ms) — general multi-vertex path; byte-exactness constrains
   changes (fast path already covers 85% of calls).
3. Bead clip + veto (377 ms) — per-segment triple parity queries; possible hoisting of
   vertex materialization (unlike the hole gate, no early-break dominance here —
   measure first).
4. Bridge spans (293 ms) + multi-wall offsetting (292 ms).
5. Layer-pass unwrapped self (270 ms) — sanitizer (~130 ms) is the largest piece.
6. Skin + sparse merge (206 ms).

---

## Wave 2 — dueling-agent debate (2026-12-26, outcome)

Three analyst personas debated the top-3 candidates (classified infill gen /
spline encoding / bead clip+veto) with cross-critiques; all consensus points were
adjudicated with temporary nesting-aware self-time probes (since reverted).

**Evidence gathered:**

| Probe | Finding |
|-------|---------|
| Nesting-aware self-time ledger | Exact per-stage self times for all 33 stages (Σ self 3288/3490 ms) |
| Encoder general-path wrap | 389.7 ms of 399.9 ms Encode (97.5%); fast path ~10 ms — already near-free |
| Coalesce wrap | 130-134 ms — only 33% of the general path; the other ~260 ms is byte-critical quintic fitting/emission |
| clip_bead whole-body wrap | 354 ms of BeadClip's ~372-442 ms |
| bead_inside_solid_styled wrap | 127 ms total, but only ~4 ms runs inside the BeadClip stage (rest hides in caller parent self-times) |
| Classified infill scanline-loop wrap | 398 ms of 440 ms (90%) |
| Chord-classification section wrap | **400.8 ms = 94.5% of the scanline loop** — `classifier.solid_intervals_with_kind` per chord, NOT hole masking as originally guessed |
| Boundary-query hit-rate counters | **1,695,829 calls → only 2,421 hits (0.14%)** |

**Consensus verdict:** Agent C's prefilter won (#1, implemented); Agent A's real
target is the chord classification (#2, 400 ms); Agent B's fast-path idea was
rejected (fast path already near-free; general path is byte-critical).

**Implemented (`515216a`):** per-Y-band X-bin CSR sub-index on `ParityIndex` —
each edge is inserted into every X-bin its closed X interval overlaps, so
`boundary_parameters_into_checked` examines only the bins covering the segment's
X range (~1-3 edges vs ~70-100). Exactness: examined set is a superset of the
plain scan's candidates under the identical per-edge test; duplicate visits are
safe (every `ts` consumer sorts+dedups; `clean` is order-independent).
Lookahead `prev_parity_index` builds band-only (`rebuild_bands_only`); queries
fall back to the plain band scan when the sub-index is absent.

**Measured:** bead clip + veto 372-380 → 226.6 ms (−140 ms); solid-region build
25.0 → 56.7 ms (+32 ms xbin build cost); release wall 3810 → ~3735 ms; .vir
byte-identical. All gates green (0 warnings, 45/45 tests, memory audits PASS,
antt exit 0).

**Revised priority list (post-wave-2):**

1. **Classified infill chord classification — 400 ms** (`classifier.solid_intervals_with_kind`
   per surviving chord, 111K calls; inside `generate_classified_infill_..._into`,
   `solid_layers.rs` scanline loop). Largest remaining single item; needs an
   internal split (breakpoint collection vs interval classification vs emission)
   before choosing an approach.
2. Spline encoding general path fitting/emission — ~260 ms, byte-critical
   arithmetic; coalesce 130 ms has knot-survival divergence risk.
3. Bead clip remainder — ~226 ms (contains/midpoint queries, exact clip splits,
   emission); `clearly_outside_solid` (127 ms) could take the same x-bin
   treatment for its near-boundary part (point query, bins over
   [px−clearance, px+clearance]).
4. Bridge spans (293 ms) + multi-wall offsetting (292 ms).
5. Layer-pass unwrapped self (~270 ms) — sanitizer (~130 ms) largest piece.
6. Skin + sparse merge (206 ms).
