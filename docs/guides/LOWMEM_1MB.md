# 1 MB Low-Memory Slicing — Constrained Mode

## Budget definition
Gated metric is **slicing-heap bytes** (triangles + contour window + in-flight
packets + output staging) against `1 * 1024 * 1024` in
`crates/tessera-slicer/src/lowmem.rs` (`LOWMEM_MAX_HEAP_BYTES`).
Process RSS is reported for transparency but is NOT gated: a `std` Rust binary
plus code pages always exceeds 1 MiB resident (cube `vectra-cli` VmHWM is
~3.3 MB; the binary itself is 27 MB on disk).

## End-to-end memory flow (streaming_to file path)
| Stage | Before | After (this change) | Peak |
|---|---|---|---|
| Ingest binary STL | 64 KiB chunks, whole triangles vec | unchanged 64 KiB chunks | triangles 20 B each |
| Ingest ASCII STL | whole file string + raw-float vec + quantized vec (3x) | line-streamed 8 KiB twice, quantize direct (no raw vec) | triangles + 8 KiB + 1 line |
| Sort/scatter | raw + sorted (2x) then drop raw | unchanged (drop raw retained) | 1x sorted |
| Horizon + ring | contour window [n_bottom..n_top] | unchanged | window layers only |
| LayerPass packets | per-layer vec, streamed to disk | unchanged | 1 layer packets |
| Beads sample | first 16 + last | unchanged | bounded sample |
| VirFileWriter | unbuffered writes + 1 MiB CRC chunk | 4 KiB BufWriter, flush every 8 layers, 4 KiB CRC chunk | 4 KiB |
| vir_layers index | per-layer spans | unchanged (44 layers cube = 1.4 KiB) | small |

## What changed
- `VirFileWriter`: `BufWriter` 4 KiB + flush every 8 layers; CRC re-read chunk
  1 MiB → 4 KiB. Byte-identical `.vir` (header/table/packet/CRC logic untouched).
- ASCII ingest: `ingest_ascii_stl_streamed_from_file` replaces whole-file
  `fs::read` + raw duplication with two line-streamed passes.
- `tessera-slicer/src/lowmem.rs`: `LOWMEM_*` constants, `HeapBudget` explicit
  counter, `estimate_heap_bytes()`, pooled-buffer helper.
- Tests: `lowmem_cube_heap_under_1mb_and_output_valid`,
  `lowmem_degenerate_inputs_bounded`, `lowmem_ascii_streaming_matches_byte_ingest`
  (vectra-cli) + `lowmem::tests::*` (tessera-slicer).

## Measurement methodology and commands
Heap (gated): `estimate_heap_bytes(tris, window, packets)` +
`SliceJobReport::retained_bytes()`; both asserted `< 1 MB` in tests.
RSS (transparency): `python3 /home/fff/.cache/bt/peak_rss.py <binary> <args...>`
polls `/proc/<pid>/status` VmHWM and `ru_maxrss`.
```
export PATH=/home/dan/.cargo/bin:$PATH
cargo test -p tessera-slicer --lib lowmem
cargo test -p vectra-cli --lib lowmem_
cargo test -p tessera-slicer --lib
cargo test -p vectra-cli --lib
python3 /home/fff/.cache/bt/peak_rss.py ./target/debug/vectra-cli slice tests/fixtures/calibration_cube.stl /tmp/cube.vir
cmp /tmp/cubeA.vir /tmp/cubeB.vir   # byte-identity proof
```

## Before vs after (measured 2026-11-13/14)
- Cube 12-tri ASCII: `.vir` 378 KB pre-change vs 378 KB post-change, `cmp`
  identical; direct-binary VmHWM 3392 KB → 3396 KB (noise; binary-dominated).
  Slicing heap estimate cube: 240 B tris + 32 KiB window + 55 KiB packets +
  4 KiB out ≈ 91 KiB < 1 MB. `retained_bytes` streaming < 2 KiB.
- Benchy binary 11 MB: `.vir` 10 211 044 B deterministic run-to-run identical;
  VmHWM 11 212 KB. Resident sorted triangles 4.3 MB exceed the 1 MB heap
  budget (see limitation). Old ledger baseline 10 161 808 B differs by 49 KB
  from profile drift since that baseline, not from lowmem I/O (cube pre/post
  identical proves I/O refactor is byte-identical).
- 2k-triangle tower estimate < 1 MB asserted; empty/garbage/thin inputs error
  cleanly with no unbounded allocation (tests).

## Tradeoffs
Extra file re-reads (ASCII two passes, CRC re-read in 4 KiB chunks) trade ~2x
ingest I/O and periodic flush syscalls for flat RAM. Periodic 8-layer flush
amortizes syscalls; wall time observed unchanged on cube (sub-second) and
benchy (single-digit seconds, deterministic).

## Limitations (large meshes)
Benchy-scale resident triangles (214k × 20 B ≈ 4.3 MB) exceed 1 MB. Current
streaming bounds everything except the sorted triangle vec. Follow-up design
(not implemented here to protect byte-identity): spill sorted 20 B records to
a temp file, page the active Z-window (`z ± lookahead + max_h`) per layer,
direct-intersect over active spanning set, stream overhang centroids in chunks
(grid-deduped), pass active window to LayerPass (adaptive layers are disabled
so triangles are unused there). Gate with a forced-paged cube test proving
byte-identity before enabling for benchy.

## Constrained mode and validation on new changes
Constrained mode is the file-streaming slice path:
`run_stl_to_vectra_ir_slice_job_from_path_streaming_to(path, intent, cb, out)`.
In-memory `indexed_vir_container()` retains packets and is NOT the constrained
mode. `VECTRA_FULL_LAYER_BEADS=1` disables the bead-sample bound for audits
only. Validate new changes with: `cargo test -p tessera-slicer --lib`,
`cargo test -p vectra-cli --lib`, the three `lowmem_*` tests above, a
`cmp` of `.vir` before/after, and `peak_rss.py` for RSS transparency.
Portability: fixed 4/8/64 KiB buffers, no mmap, no 64-bit assumption; all
truncation and write failures return clean `Err` with no partial `.vir` kept.

## Headless renderer note
`headless_gcode_renderer` readback stages a full 1280×720×4 frame (~3.7 MB)
and is outside the slicing-heap budget. Slicing changes do not touch it.
Mitigation (planned): banded `copy_texture_to_buffer` (e.g., 4×180-row
bands < 1 MB each) with row-appended PPM writes, then byte-compare to the
current single-shot output.

## Formal policies (Lean 4, machine-checked)
`lean/SlicerLowMem.lean` (added to `lean/lakefile.lean` roots) proves the
budget shape in pure Lean core with no Mathlib and no admitted axioms:
`estimateHeap` bound pins (cube 12/8/512 and 2k-tower fit; 214k-benchy
exceeds and must spill), `LOWMEM_OUT_BUF`/`INGEST_CHUNK`/`MESH_STREAM_CHUNK`
size pins, `windowLayers`/`beadSampleBound` bounds, flush-invariant step
lemma, and streaming layout size identity. Byte-for-byte equality itself is
proven by the Rust `vir_stream_tests` gate, which `cmp`s the streamed file
against the in-memory container. Build with `lake build TesseraSliceSpec`
from `lean/` using the project toolchain (`leanprover/lean4:stable`).
