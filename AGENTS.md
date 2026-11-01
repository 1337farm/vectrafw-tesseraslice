# AGENTS.md — VectraFW / TesseraSlice

Rust workspace + static Three.js viewer + bare-metal firmware, all in this repo
(`/home/fff/vectrafw-tesseraslice`). No CI, no pre-commit hooks.

## First 60 seconds (workflow — keeps token usage low)
1. `export PATH=/home/dan/.cargo/bin:$PATH` — cargo is NOT on the default PATH.
2. Skim the tail of `docs/development/CLAIMS_LEDGER.md` (open `BROKEN-*` / `CLAIMED` items) and `docs/development/TODO.md` before starting work.
3. **grep before reading.** Files here are huge (`viewer/index.html` ~7.7k lines, `pipeline.rs` ~2k). Use a specific `grep -n` pattern to locate, then `read` with offset/limit. Never read a whole file (a `^` pattern dumps everything).
4. Focused test loop while iterating: `cargo test <name> -p <crate>`. Run the full gate (below) only before claiming done.
5. Never use `--release` except for the audit examples — release profile is `lto="fat", codegen-units=1, panic="abort"` (root `Cargo.toml`), very slow.
6. One commit per logical change; push when the gate is green.

## Commands (verified 2026-11-01)
```bash
export PATH=/home/dan/.cargo/bin:$PATH
# Full gate (387 tests) — run before claiming anything:
cargo test -p tessera-slicer -p vectra-cli -p vectra-core -p vectra-motion
# Focused: cargo test <test_name> -p <crate>
cargo test -p vectra-e2e-tests -- --nocapture      # 4-tier E2E suite in tests/
# Audit examples (release needed, they are slow to build):
cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl        # per-layer coverage + OW=ok/FAIL invariant, exit 1 on missing outer wall
cargo run --release -p vectra-cli --example audit_segments_vs_mesh -- tests/fixtures/3d_benchy.stl  # every filament segment vs the actual 3D mesh; SEGMENT-VS-MESH PASS/FAIL + exit code
cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl 0       # one layer's beads as TSV
cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/3d_benchy.stl 100    # 2D slice audit of any layer
cargo run --release -p vectra-cli --example benchmark_runner   # writes benchmark_summary.csv into CWD — run from /tmp, not repo root
# Viewer tests (plain node, zero deps):
node viewer/tests/comparison_ui_test.js   # 30 wiring checks for comparison/diff UI
node viewer/tests/bead_physics_test.js    # plus tessellation_bench.js, mesh_bench.js
# Serve viewer: python3 viewer/server.py  -> http://localhost:8080
# Reference diff: python3 scripts/diff_layer_toolpaths.py ref.gcode layer.tsv (needs external Cura/Prusa G-code)
```

## Packet / IR math (verified in crates/vectra-core/src/vectra_ir.rs)
- `VectraIrQuinticSplinePacket.poly_x/y/z` are **power-basis quintic coefficients** (mm), `p(u)=Σ cᵢuⁱ`. Start = `poly[0]`; endpoint `p(1)` = **sum of all 6 coefficients** — NOT `poly[5]`. Evaluate with `eval_position(u)` (never hand-roll Horner).
- `area_poly` = bead cross-section area polynomial in mm² (`[a0, a1-a0, 0, 0]` today) → bead width = area / layer_height.
- `reserved_pad` = role code (table in `crates/tessera-export/src/vir_container.rs`): 0 unknown, 1 outer wall, 2 inner wall, 3 skin/solid/ironing, 4 infill, 5 bridge, 6 support, 7 overhang walls, 8 brim, 9 skirt/raft, 10 aero/fin, 11 hole walls, 12 brick.
- `.vir` stores **no travel moves** — audits derive travel from packet-to-packet jumps (includes the inter-layer Z hop).
- `SliceJobReport.layer_beads` is a bounded sample (first 16 + last layer) unless `VECTRA_FULL_LAYER_BEADS=1` is set — `audit_layer`/`dump_layer` set it themselves.
- Analyzer packet lengths are arc length (8× `eval_position` samples), not chords.

## Math & numerics conventions (this is where correctness is won or lost)
- `crates/vectra-core/src/math.rs` is **hand-rolled `no_std` math** (sqrt/ln/exp/pow/cbrt/inv_sqrt/floor/ceil/round/sin/cos/atan2/hypot/asin/acos, f32+f64). It has NO std float methods — `f32::fract()` etc. do not exist in core; use `%`, `as` casts, or the provided fns. A mid-session `exp.fract()` edit broke the whole build once — don't repeat it.
- **Edge-case contracts are pinned by tests** in `crates/vectra-core/src/lib.rs` — e.g. `inv_sqrt_f32(0.0) == 0.0` (NOT inf), `pow_f32` negative-base only for integral exponents. Never change an edge case without reading the pinning test first and updating it with evidence.
- `CrossPacketSplineEvaluator` (vectra-motion/src/spline_evaluator.rs): a packet of `dur` ticks emits **dur+1** ticks (inclusive endpoints, boundary tick shared) — pinned by `test_cross_packet_fractional_tick_continuity`. A `<`/`>=` "fix" here broke it once; revert on red.
- `fixed_point.rs` saturates on overflow **by design**.
- Host/audit code: use `f64`. MCU/firmware paths: `f32` / Q16.16 fixed point.
- When adding a formula: write the derivation in a comment (see the `u2` tangential-correction proof in `spline_evaluator.rs` as the style), and add a unit test that pins it numerically BEFORE wiring it in.

## Layout
- `crates/tessera-slicer` — slicing pipeline (mesh → contours → perimeters/infill/bridges → beads); `pipeline.rs` is the big one.
- `crates/tessera-export` — `.vir` container writer + role-code doc table.
- `crates/vectra-cli` — CLI; `examples/` are the audit/diagnostic tools listed above.
- `crates/vectra-core` — IR packets + `no_std` math + fixed point. `crates/vectra-motion` — trajectory/spline evaluator. `crates/vectra-host`, `vectra-safety`, `vectra-mcu-*` — firmware/host.
- `tests/` — `vectra-e2e-tests` crate + fixtures (`tests/fixtures/3d_benchy.stl`, `calibration_cube.stl`, `generated/`).
- `viewer/` — static viewer (`index.html`), no build step. `server.py` auto-regenerates stale `.gz`; client errors → `viewer/viewer_errors.log`.
- `docs/` — index at `docs/README.md`. `docs/testing/TEST_*.md` reference stale `/root/code` paths. `work_intake/` needs local Ollama — don't run casually.
- Firmware (thumbv7em) needs `RUSTC_BOOTSTRAP=1`; use `scripts/build-bare-metal.sh` or `cargo build-mainboard`/`build-toolhead` aliases. Slicer work never needs it.

## Reference-slicer diff gotcha
Our slicer slices at the STL's **own min-Z**; Cura/PrusaSlicer drop the model onto the bed. Keep test models at z=0 or layers shift ~half a layer and diffs look broken. Match profile settings (layer height, wall count/widths, solid layers) between ours and the reference.

## Process rules (standing requirements)
- Gate before claiming: full `cargo test` above + relevant `node viewer/tests/*.js` + `audit_print`/`audit_segments_vs_mesh` on `tests/fixtures/3d_benchy.stl` (both must exit 0).
- `docs/development/CLAIMS_LEDGER.md` is **append-only**: sequential IDs, fields Status/Date/Author/Files/Evidence/Depends; `VERIFIED` only with gate output as evidence. Record verification as an appended addendum — never edit existing entries. `BROKEN-*` entries in the "Known Broken Defects" section track user-reported defects.
- Coordinate in root `WORK_LOG.md`; details in `docs/development/WORK_LOG.md`; tasks in `docs/development/TODO.md`. Mark parallelizable work with `[P]` — viewer/, crates/, docs/ are disjoint and safe to parallelize.

## Quirks
- `benchmark_runner` / `statistical_slice_analysis` write CSV/JSON into the **CWD** (`benchmark_summary.csv` is committed at repo root — regenerate from /tmp, never hand-edit).
- `viewer/*.gz`, `*.vir`, `*.log` are gitignored but some are force-committed; the dev server re-gzips stale assets, so editing viewer sources is enough.
- OpenCode provider config: `/home/fff/opencode.jsonc` (needs `NVIDIA_API_KEY`).
