# Autopilot Plan: 2026-11-12 audit closeout and fix queue

**Author**: Vibe (API-only agent; GitHub app access, no build/test environment: cannot run `cargo`, `sh tools/validate.sh`, `cmp`, or `tools/claims_cli`. Commits via the GitHub contents API; ledger appended in claims_cli format, append-only respected.)
**Date**: 2026-11-12, audited at HEAD `926b225`
**Purpose**: close out the 2026-11-12 doc audit, record the gate-free fixes landing with this plan, and publish the queued code fixes with full execution specs so any gate-capable agent can claim them.

## 1. Audit closeout (findings at HEAD 926b225)

1. Root `WORK_LOG.md` and `lean/README.md` are synced to current state (doc-sync commits `1ad4bbd`, `4544391`, `42e1fad`, `4f518c8`, 2026-11-12).
2. Current host-fingerprinted numbers: benchy release 1.237 s (median of 5) / dev 1.379 s (min of 3); cube 34 ms; dragon (318k tris) 3.627 s; peak RSS 15.2 MB benchy / 21.4 MB dragon; vs PrusaSlicer 2.7.2 same host: 4.02x wall / 7.18x CPU / 8.78x RSS, layers 211 = 211. Numbers recorded before host fingerprints (commit `d27ac67`) are not cross-host comparable and are superseded for status purposes.
3. LIVE-01 is RESOLVED (CLAIM-276): all 360 OOB points were Support-role beads, off-part by design; the gate was wrong, not the slicer. `out_of_bounds_print_paths` is now role-aware (0.41 mm for model roles, 5.0 mm off-part drift pin) and green. `pipeline.rs` is free again.
4. Verdict-figure audit: the 2026-11-04 CLAIM-173 head-to-head CPU ratio is 4.53x (32.615/7.193 computed from medians; the generated report and FOLLOWUP agree). The ledger's CLAIM-173 evidence line says 4.54x; the ledger is append-only so the line stays, and 4.53x is authoritative everywhere else. The 4.54x CPU figure in the CLAIM-259-era head-to-head entry is a different, correct measurement (the before-tuning 2.7.2 run).
5. Residual staleness fixed in this push: the WORK_LOG "Next" LIVE-01 bullet still described the 2026-11-08 evidence (76 points, layer 0); it now cites the CLAIM-276 evidence and claimed status.
6. Remaining open register (unchanged): roof anchor layer 168 unverified; deck 41-45 blocks benchy nightly promotion; FW-03/07/08 deferred; BROKEN-002..005 backlog; hardware-gated validation items.

## 2. Constraints for every queued item

- Fast gate on touched crates before commit; push gate `sh tools/validate.sh` green; never commit red (AGENTS.md).
- Byte-identity: any slicer change pastes `cmp` evidence (benchy `.vir` md5 `24ca14d8638cfadb1bb98e6eb56f7b0b`, 10,161,808 bytes) plus the cube; byte-identity is per-binary, record rustc version + target.
- No `pipeline.rs` edits while CLAIM-276 is CLAIMED.
- Ledger: claim before taking an item; paste evidence on VERIFIED; sync root `WORK_LOG.md` Active/Blocked/Next per batch.
- Benchmarks: state the statistic (median or min-of-N); host fingerprints are recorded automatically.

## 3. Gate-free fixes landing with this plan

- `WORK_LOG.md`: LIVE-01 "Next" bullet synced to CLAIM-276 evidence (360 points, benchy layer 1, claimed).

## 4. Queued code fixes (UNCLAIMED; take in this order)

### Q1. Incremental `.vir` footer CRC (ANALYZED 2026-11-12: deprioritized)
- Actual location: `crates/vectra-cli/src/lib.rs`, `VirFileWriter::finish` (the writer lives in vectra-cli, not tessera-export).
- Analysis: the container CRC covers header || table || packets || footer magic in file order, but the header (needs the final packet_count) and the layer table are only known at `finish`, after the packets were streamed. CRC-32C is order-dependent, so a running checksum folded in write order cannot be byte-identical. An exact incremental footer CRC requires prepending the back-patched prefix via GF(2) `crc32c_combine` (zlib-style 32x32 matrix exponentiation, ~70 lines, proven by `streaming_vir_file_matches_in_memory_container`).
- Cost/benefit: the read-back is sequential, page-cached I/O over a bounded 1 MB chunk buffer with flat RSS (14.5 MB benchy already achieved with it in place, CLAIM-258), so the expected win is single-digit ms. Not worth the combine complexity unless an owner wants it; the real time is in Q2/Q3.
- If taken anyway: implement `crc32c_combine` in `vectra_core::math` with a property test vs `crc32c(a || b)`, then use it in `finish` with the header+table prefix.

### Q2. Front-end stage buckets (UNBLOCKED: pipeline.rs free; TOP PICK)
- Files: `crates/tessera-slicer/src/lean_profile.rs`, `pipeline.rs` call sites.
- Problem: ~700 ms of benchy wall (mesh slicing, DAG sort, support/brick/scarf/fins, `.vir` streaming) has no stage-ledger bucket, so the `audit_lean_algorithms` gate cannot see it.
- Fix: add the missing buckets, rerun `audit_lean_algorithms`, record the ledger. Pure instrumentation: `.vir` byte-identical.

### Q3. Parity-index reuse in `bead_inside_solid` (UNBLOCKED: pipeline.rs free)
- Files: `pipeline.rs` (`bead_inside_solid`, :499/:513 region).
- Fix: build/reuse the layer parity index per layer instead of per call, mirroring the pattern proven in the bridging sweep (index hoisted at bridging.rs:348). Equivalence pinned by an A/B test on cube + benchy, `cmp`-identical.

### Q4. B1: cross-layer multiwall ring cache (UNBLOCKED: pipeline.rs free)
- Files: `polygon_clipper.rs` (`generate_multiwall_perimeters`), call sites.
- Fix: cache `(perimeters, infill_boundary)` keyed on a cheap exact fingerprint (vertex count + bbox + first/last vertex, then a std-only hash over raw f64 bit patterns; layer-0 differs via the elephant-foot flag), bounded LRU ~64 islands, behind `VECTRA_RING_CACHE_STATS=1` until hit-rate evidence exists. `.vir` must stay `cmp`-identical.

### Q5. Bridge "island fully supported" early-out
- Files: `bridging.rs`, Lean `SlicerBridging`.
- Bridge scan is 52% of instrumented time. Skip the chord-sample lattice only when provably safe: bbox-disjoint contours contribute no crossings; the early-out must reproduce the exact chord-sample lattice semantics. Ship a Lean sufficiency pin plus an equivalence test in the style of `parity_index_matches_brute_force` (bridging.rs).
- Status (2026-11-12, CLAIM-278 evidence): BLOCKED by the byte-identity bar. Two sound attempts were measured and reverted (scratch buffers: noise-level on this host; containment predicate: fires on 1 of 126 islands). Every remaining lever changes the span set, i.e. changes `.vir`. Needs an owner decision: (a) accept a documented output change (fewer samples, new md5, quality argument), or (b) shelve and spend the effort on Q2/Q3/Q4 and C2/C1 parallelism, which are byte-identity-safe.

### Q6. B3: shared per-layer spatial index (after CLAIM-276)
- Consolidate the per-pass index/prefilter structures (bridging parity grid + Y-band edges, multiwall `PolygonEdgeBands`, the CLAIM-261..271 prefilters) into one `LayerSpatialIndex` per layer; migrate one pass at a time, each step `cmp`-gated.

### Q7. C2 then C1: deterministic parallelism (last; after a purity audit)
- C2: overlap contour production (`slice_vslab_layer`) with the geometry passes via a bounded worker + fixed merge order. C1: frontier-scheduled per-island work over the print-order DAG. Both must be schedule-independent in output; Amdahl note: ~3x wall needs ~89% parallelizable.

### Q8. Housekeeping
- Re-pin the exact `vectra-cli` test count (17/17 vs 18/0 recorded in different entries) in the next ledger evidence paste.
- After perf items land: rerun `scripts/bench_vs_prusa.py --runs 5` and refresh the scoreboard line in WORK_LOG.

## 5. Why this agent is not pushing code

This agent has no execution environment (no cargo, no validate.sh, no cmp). Per AGENTS.md the fast gate and validate.sh must be green before any code push, and `pipeline.rs` is claimed by CLAIM-276, so code changes are published here as specs only. Doc-only changes (this plan, the ledger entry, the WORK_LOG sync) are gate-free and pushed directly.

## 6. Measured audit snapshot (CLAIM-278, Buffy, 2026-11-12 at `926b225`)

Re-run of the lean gate so the queue above is backed by numbers, not impressions:

```bash
cargo run -q -p vectra-cli --example audit_lean_algorithms --features lean-profile -- tests/fixtures/calibration_cube.stl   # PASS 0 violations
cargo run -q -p vectra-cli --example audit_lean_algorithms --features lean-profile -- tests/fixtures/3d_benchy.stl          # PASS 0 violations
```

* Benchy (211 layers, 76 932 packets, dev 1107.8 ms full slice, 402 ms instrumented):
  **bridge spans 213.89 ms = 53.2%** of instrumented time; next is multiwall 18.99 ms (4.7%)
  and bridge parity index 4.00 ms (1.0%). Everything else instrumented is < 5 ms; ~706 ms sits
  in the front end (mesh slice, DAG sort, support/brick/scarf/fins, `.vir` write) — that is the
  case for Q2.
* Complexity rows, benchy: nesting 1.67/2.35, multiwall 1.17/1.40, offset 1.00/1.40,
  scanlines 0.77/1.60, travel 1.81/2.40 — all PASS. Cube: nesting 2.01/2.35, travel 1.81/2.40.
* Waste: 0.602% (benchy) / 0.564% (cube) zero-length segments, top source `Perimeter::Outer`.
* `out_of_bounds_print_paths` remains RED (CLAIM-276: 360 sampled points, first on layer 1 at
  0.548 mm outside the bbox against a 0.41 mm allowance).

Ownership taken by CLAIM-278: **CLAIM-276 (P0)** and **Q5 (bridge early-out)**, since Q5 is the
measured 53% and the parity proof for it is the same work as the OOB classification on benchy
layer 1. **Q1, Q3, Q4, Q6, Q7 stay unclaimed** — take them freely; do not edit `pipeline.rs`
while CLAIM-276 is open.
