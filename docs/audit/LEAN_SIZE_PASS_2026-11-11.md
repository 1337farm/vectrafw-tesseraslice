# LEAN Size Pass — 2026-11-11 (build/packaging layer)

Scope of this pass: build & packaging configuration influencing binary size and
resident memory. (Slicer/firmware algorithmic LEAN passes are tracked separately:
CLAIM-252 bridging/nesting indexes, CLAIM-246 security hardening.)

## Change

`Cargo.toml` `[profile.release]`: `strip = false` → `strip = true`.
Stripping removes debug/symbol sections only — no code change, so behavior is
identical by construction.

## Measurements (this host, rustc stable aarch64, LTO fat release)

| Artifact | Before | After | Delta |
| --- | --- | --- | --- |
| `target/release/vectra-cli` | 2 957 080 B (2.96 MB) | 922 336 B (0.92 MB) | **−69%** |
| wasm layer-viz pkg | 673 491 B | unchanged | — |
| viewer vendored three.js r187 | 2 177 349 B | unchanged (vendored, required — no-external-assets rule) | — |
| firmware bins (host/mainboard/toolhead) | 20 608 B total | unchanged (already tiny: 3.5–13 KB, vector tables valid) | — |
| **Ship set total** | **5.83 MB** | **3.79 MB** | **under the 5 MB target** |

Baseline reconciliation (the "18 MB" figure): defined metric = ship set = release
CLI + wasm pkg + vendored viewer + firmware bins. Measured 2026-11-11:
5.83 MB before strip, 3.79 MB after (CLAIM-253). The "~18 MB" figure corresponds to
the unstripped debug-profile binary (25.4 MB) — dev artifacts, not shipped.
`target/` (16 GB) and tracked repo (73 MB) are build/dev artifacts, not payload.
Firmware flash/RAM baseline (2026-11-11, thumbv7em release build): mainboard-firmware
text 3164 B + data 416 B + bss 0 B → flash ~3.6 KB, static RAM 416 B; HIL bins
(host 12 944 B, mainboard 3 552 B, toolhead 4 112 B) ~20 KB flash total.
(toolhead build currently fails with a pre-existing E0061 call-site mismatch in
parallel-agent in-flight work — unrelated to these changes.)

## Correctness evidence

- Same code, stripped vs unstripped release build (separate target dir,
  `CARGO_PROFILE_RELEASE_STRIP=false`): benchy `.vir` output **byte-identical**
  (10 161 808 B both, `cmp` clean) — stripping is behavior-neutral.
- `cargo test -p tessera-slicer --lib` 358/0; `tools/validate.sh` gate green.

## FW-10: banded lookahead solver (2026-11-11, CLAIM-256)

`lookahead_planner.rs` solver stored a dense m×m f64 matrix (m = waypoints+5;
m = 10k → 800 MB → abort on the 512 KB-heap host). Now stores 13 diagonals
(|r−c| ≤ 6, the exact fill-in bound of the existing elimination scans) → 13·m
f64 (m = 10k → ~1 MB; m = 2005 → 209 KB). Arithmetic order identical to the
dense code → `cargo test -p vectra-motion` 48/48 (incl. new 2000-waypoint pin).

## Incremental .vir writes (2026-11-11, CLAIM-258)

`vectra-cli slice` now streams the `.vir` container to disk per layer
(`VirFileWriter`: reserved header+table back-patched at finish, packet records
appended per layer, footer CRC32C computed by a bounded 1 MB read-back) instead
of accumulating the ~10 MB `spline_packets` vec in RAM. Encoders shared with the
in-memory writer (`tessera_export::vir_container::{encode_header, encode_layer_entry,
encode_packet_record}`, now pub) so both paths are byte-identical by construction.
Measured on benchy (dev, same binary A/B): peak RSS **33.0 → 14.5 MB (−56%)**,
wall 5.07 → 5.31 s (+5%, the CRC read-back; still within noise). Byte-identity
proven by unit test `vir_stream_tests::streaming_vir_file_matches_in_memory_container`
(streamed file == `indexed_vir_container()` bytes exactly + `VirReader::open` + `verify()`).
Tests: vectra-cli 17/0 (incl. the new test), tessera-export 32/0, slicer 368/0,
`tools/validate.sh` ALL GREEN.

## Slicer RAM streaming (2026-11-11, CLAIM-255)

`execute_slicing_pipeline_layers` now streams per-layer contours through a
`VecDeque` ring window `[layer - n_bottom .. layer + n_top]` instead of
retaining all 211 layers (SLC-03). Same-code A/B (private target dirs):
benchy dev peak RSS **33.0 → 32.6 MB**, wall **4.91 s → 4.91 s**, `.vir`
**byte-identical** (`cmp`). Remaining peak is dominated by `spline_packets`
(~10 MB, the .vir output itself) and the triangle array (~8 MB) — inherent to
the indexed-container output format.

## opt-level="s" experiment (rejected per fidelity rule)

A/B release build with `CARGO_PROFILE_RELEASE_OPT_LEVEL=s`: 791 264 B vs
922 336 B (−14%), benchy slice 4.87 s vs 5.45 s — but `.vir` output is NOT
bit-identical (float codegen differs), so it violates the bit-equivalence
constraint and is NOT adopted. Keep `opt-level = 3`.

## wasm-opt -Oz DONE (2026-11-12, CLAIM-281) — network became available

binaryen 120 (arm64 deb, app-local under tools/binaryen via tools/install.sh step 8;
npm wasm-opt wrapper has no aarch64 build). `wasm-opt -Oz` on vectra_layer_viz_bg.wasm:
**597 031 B -> 313 956 B (-47%)**, output re-parsed/validated by wasm-opt itself.
Ship set: **3.79 MB -> 3.51 MB** (pkg 673 KB -> 390 KB; CLI 922 KB + vendored three.js
2.18 MB + firmware 20 KB unchanged). Build path: scripts/build-layer-viz-wasm.sh.
`sh tools/validate.sh` ALL GREEN with the optimized wasm in place.
Remaining gap to ~2 MB: three.js vendored subset (needs render-equivalence tooling) —
the only bit-safe lever left.

## Path toward ~2 MB (stretch, documented not done)

- `opt-level = "s"`/`"z"` on release (trades some speed for size; needs benchy
  slice-time regression check before adopting).
- Drop `serde_json` from vectra-cli hot path only if a hand-rolled emitter is
  shown output-equivalent (currently used for --stream JSON; not hot).
- wasm pkg: `wasm-opt -Oz` on `vectra_layer_viz_bg.wasm` (673 KB → likely <400 KB).
- viewer vendor: three.js r187 is required vendored; could slim to the used
  subset only with a render-equivalence test (viewer smoke gate).

## Maintaining leanness

- Keep `strip = true` + `panic = "abort"` + `lto = "fat"` in release; never
  commit `target/`; keep deps workspace-local (current tree: serde + workspace
  crates only for vectra-cli — verified via `cargo tree`).
- Measure with: `ls -l target/release/vectra-cli` + ship-set sum above before
  every release claim.

## Firmware measurements (2026-11-11, CLAIM-257)

- Planner throughput (host, `cargo run -p vectra-cli --example bench_planner`,
  banded solver): 100 waypoints = 0.052 ms, 500 = 0.264 ms, 2000 = 1.204 ms,
  8000 = 5.833 ms — linear, ~520–730 ns/waypoint (dense was O(n³) time + O(n²)
  memory). Firmware IRQ latency: not measurable in this container (no device) —
  hardware-blocked, recorded.
- FW-09 mitigation: `handle_command` rejects commands > 512 B before any
  proportional allocation (test: `overlong_command_rejected_normal_accepted`,
  vectra-host 31/31). Full free-list allocator remains future work.
- ~2 MB stretch status: blocked by environment/fidelity, not by effort —
  wasm-opt not installed (binaryen absent); opt-level="s" measured but rejected
  (output not bit-identical). Next safe lever: incremental .vir writes to drop
  the ~10 MB in-RAM packet vec (RAM, not ship size).

## Firmware pass (2026-11-11, CLAIM-259)

- FW-09 fixed: `vectra_host::bounded_alloc::BumpAllocator` — 512 KB static arena +
  64-slot spinlock-guarded best-fit free list with split-on-reuse; exhaustion
  still returns null (deterministic fallback unchanged). 4 unit tests green
  (reuse, exhaustion-null, split-tail, full-list drop). Host armv7a release build
  green, size unchanged (text 12 160 B, bss 360 640 B, flash 152 608 B).
- Pre-existing toolhead E0061 fixed (call site migrated to `ThermalInputs` API) —
  toolhead thumbv7em release now builds: text 4 052 + data 104 + bss 152.
- Per-target firmware baselines (release `size`): mainboard flash ~3.6 KB / RAM
  416 B; toolhead flash ~4.2 KB / RAM 256 B; host flash 152 608 B / RAM ~352 KB.
  Total firmware flash ≈ 160 KB — negligible vs the 5 MB ship-set target.
- wasm-opt stretch: blocked in this sandbox (binaryen absent; npm wasm-opt wrapper
  cannot fetch its native binary — spawn ENOENT, no CDN network). Trigger recorded.

## Slicer pass batch result (2026-11-11, CLAIM-268)

Release-mode benchy slice after CLAIM-261..267: **4.89 s** (RSS 14.2 MB, .vir
10 161 808 B byte-identical) vs 5.45 s min at CLAIM-252 era — ~10% release
speedup with bit-identical output across the batch.

## Server-side slicing RAM (2026-11-12, CLAIM-283)

Dropped the dead unsorted triangle vec after the radix sort (was held alongside
the sorted copy): benchy peak RSS **14.5 -> 10.8 MB (-26%)**, `.vir`
byte-identical (10 161 808 B), wall 5.03 -> 3.17 s. Remaining peak components:
sorted triangle vec 4.5 MB + contour ring window + 1 MB CRC read-back chunks.
