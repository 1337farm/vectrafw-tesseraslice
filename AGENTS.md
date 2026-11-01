# AGENTS.md — VectraFW / TesseraSlice

Rust workspace + static web viewer + bare-metal firmware, all in this repo
(`/home/fff/vectrafw-tesseraslice`). No CI, no pre-commit hooks.

## Toolchain (easy to get wrong)
- cargo is NOT on the default PATH: `export PATH=/home/dan/.cargo/bin:$PATH`
  (or call `/home/dan/.cargo/bin/cargo` directly).
- Release profile is `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`
  (root `Cargo.toml`) — release builds are very slow. Iterate in dev;
  use `--release` only for the audit examples below.
- Firmware targets (`thumbv7em-none-eabihf`) need `RUSTC_BOOTSTRAP=1`;
  use `scripts/build-bare-metal.sh` or the aliases `cargo build-mainboard` /
  `cargo build-toolhead` from `.cargo/config.toml`. Slicer work never needs these.

## Layout
- `crates/tessera-slicer` — slicing pipeline: mesh → contours → perimeters/infill/bridges → beads.
- `crates/tessera-export` — `.vir` container writer; the role-code table is documented in `src/vir_container.rs`.
- `crates/vectra-cli` — CLI; `examples/` are the audit/diagnostic tools
  (`audit_print`, `audit_layer`, `dump_layer`, `benchmark_runner`,
  `statistical_slice_analysis`, `diag_holes`, `probe_offset`, ...).
- `crates/vectra-core` — `VectraIrQuinticSplinePacket` IR (see packet math below).
- `tests/` — `vectra-e2e-tests` crate (4-tier E2E suite) + fixtures:
  `tests/fixtures/3d_benchy.stl`, `calibration_cube.stl`, `generated/`.
- `viewer/` — static Three.js HIL visualizer (`index.html`), no build step, no
  package.json. Serve with `python3 viewer/server.py` → http://localhost:8080
  (CORS on; auto-regenerates stale `.gz`; client errors land in `viewer/viewer_errors.log`).
- `work_intake/` — LLM claim-intake service (needs local Ollama, writes to the
  claims ledger). Do not run casually.
- `docs/` — process/audit docs; `docs/README.md` is the index. Beware:
  `docs/testing/TEST_*.md` still reference `/root/code/...` paths — stale.

## Commands
```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo build -p tessera-slicer -p vectra-cli
cargo test -p tessera-slicer -p vectra-cli            # single test: cargo test <name> -p tessera-slicer
cargo test -p vectra-e2e-tests                        # focused: cargo test --test e2e_requirements_test -- --nocapture
cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl   # optional 2nd arg: intent string, default "fast prototype, structural"
cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl 0 > /tmp/l0.tsv
cargo run --release -p vectra-cli --example benchmark_runner   # reads tests/fixtures/generated, writes benchmark_summary.csv in CWD
node viewer/tests/bead_physics_test.js                # also: tessellation_bench.js, mesh_bench.js — plain node, zero deps
python3 scripts/diff_layer_toolpaths.py ref.gcode /tmp/l0.tsv # needs external CuraEngine/PrusaSlicer G-code
```

## Packet / IR math (verified in vectra-core/src/vectra_ir.rs)
- `poly_x/y/z` are **power-basis quintic coefficients** (mm), `p(u) = Σ cᵢ·uⁱ`.
  Start = `poly[0]`; endpoint `p(1)` = **sum of all 6 coefficients** — not `poly[5]`.
- `area_poly` is bead cross-section area in mm² (`[a0, a1-a0, 0, 0]` today), so
  bead width = area / layer_height.
- `reserved_pad` = role code: 1 outer wall, 2 inner wall, 3 skin, 4 infill,
  5 bridge, 6 support, 8 brim, 9 skirt/raft, 10 aero/fin. Known flaw (open fix
  tasks in the ledger): overhang walls also map to 1 and unknown roles fall
  through to 2, while the viewer maps overhang→7 via `feedforward_flags` —
  audit tools reading `reserved_pad` disagree with the viewer legend.
- `.vir` stores **no travel moves**; audits derive travel from packet-to-packet
  jumps (this includes the inter-layer Z hop).
- `SliceJobReport.layer_beads` is a **bounded sample: first 16 layers + the last
  printable layer only** (`crates/vectra-cli/src/lib.rs` ~line 908).
  `audit_layer`/`dump_layer` panic on any other layer.
- Audit coverage = Σ(len·width) / true mesh cross-section area at that Z;
  packet lengths are chords p(0)→p(1), not arc length.

## Reference-slicer diff gotcha (scripts/diff_layer_toolpaths.py)
Our slicer slices at the STL's **own min-Z**; Cura/PrusaSlicer drop the model onto
the bed. Keep test models resting at z=0, or every layer shifts ~half a layer and
the comparison looks broken. Match profile settings (layer height, wall count and
widths, top/bottom solid layers) between our profile and the reference slicer —
an unmatched reference is only a smoke test.

## Process rules (standing requirements)
- Run tests before claiming anything done: `cargo test -p tessera-slicer -p vectra-cli`,
  the relevant `node viewer/tests/*.js`, and the example audit on
  `tests/fixtures/3d_benchy.stl`.
- Every piece of work gets an **append-only** entry in
  `docs/development/CLAIMS_LEDGER.md`: sequential CLAIM IDs, fields
  Status/Date/Author/Files/Evidence/Depends; mark `VERIFIED` only with test
  output as evidence; never edit existing entries. Coordinate in root
  `WORK_LOG.md`; detailed implementation notes in `docs/development/WORK_LOG.md`.
- Mark parallelizable work explicitly in ledgers/docs (e.g. `[P]` tags) — this
  repo is worked on by multiple parallel agents; viewer/, crates/, and docs/
  changes are independent and safe to parallelize.

## Quirks
- `benchmark_runner` / `statistical_slice_analysis` write CSV/JSON into the
  **current working directory** (`benchmark_summary.csv` is committed at repo
  root — regenerate it, never hand-edit).
- `viewer/*.gz`, `*.vir`, `*.log` are gitignored but several are force-committed;
  the dev server re-gzips stale assets automatically, so editing viewer sources is enough.
- OpenCode provider config is at `/home/fff/opencode.jsonc` (`nvidia-custom`,
  model `mistralai/mistral-large-4-1t-a52b`, requires `NVIDIA_API_KEY`).
- `.agents/agents/*` reference `/root/code` paths and an `nvidia-nim` MCP server —
  stale paths; treat their output as advisory only.
