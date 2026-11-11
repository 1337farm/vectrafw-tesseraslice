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

Note: `target/` build dir is 16 GB of dev artifacts — not shipped; `du` of the
tracked repo is 73 MB (mostly fixtures); neither counts toward the ship set.

## Correctness evidence

- Same code, stripped vs unstripped release build (separate target dir,
  `CARGO_PROFILE_RELEASE_STRIP=false`): benchy `.vir` output **byte-identical**
  (10 161 808 B both, `cmp` clean) — stripping is behavior-neutral.
- `cargo test -p tessera-slicer --lib` 358/0; `tools/validate.sh` gate green.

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
