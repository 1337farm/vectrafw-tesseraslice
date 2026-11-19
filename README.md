# vectrafw-tesseraslice — VectraFW firmware stack + TesseraSlice slicer

One git repository (remote `origin`: `github.com/1337farm/vectrafw-tesseraslice`,
delivery branch **`main`**) containing two related halves of a 3D-printer
control stack for the Flashforge Adventurer 5M-class target:

- **VectraFW** — bare-metal multi-core Rust firmware/control stack
  (`crates/vectra-host`, `vectra-mcu-main`, `vectra-mcu-tool`, `vectra-motion`,
  `vectra-safety`, `vectra-core`, `vectra-drivers`, `vectra-ui`, and the
  `firmware/` trees).
- **TesseraSlice** — the host-side slicing pipeline
  (`crates/tessera-slicer`, `tessera-export`, `tessera-render`,
  `crates/vectra-layer-viz`, `crates/vectra-cli`, e2e `tests/`).

`AGENTS.md` at this repo root is **authoritative** for rules, gates, and the
claims protocol — read it first. This README is the orientation/overview
document; it changes only when the repo layout changes (docs-only commits,
zero code diff).

For the layout of the whole `/home/fff` host workspace (which other projects
live next to this repo, which of them are git repos, and the terminology that
must not be conflated), see [docs/WORKSPACE_LAYOUT.md](docs/WORKSPACE_LAYOUT.md).

## Directory map

| Path | Contents |
|---|---|
| `crates/` | 14 workspace crates (see component table below) |
| `tests/` | `vectra-e2e-tests` package: 4-tier e2e suite, `fixtures/` (incl. `3d_benchy.stl`), `common/`, `perf_baselines/` |
| `firmware/` | bare-metal targets `host/`, `mainboard/`, `toolhead/` (own Cargo.toml/lock, built via `scripts/build-bare-metal.sh`) |
| `viewer/` | browser UI, three.js **vendored** at `viewer/vendor/` (zero remote assets — hard constraint) |
| `lean/`, `slicer_verify/` | Lean 4 specs/proofs of slicer passes |
| `tools/` | dev tooling: `serve.py` (:8081), `validate.sh` (push gate), `claim.sh`/`claims_cli`, `smoke_viewer.cjs`, `prusaslicer/` (PrusaSlicer 2.9.2 + 3.0.0-alpha12 ARM64 reference binaries — acquisition/placement/verify: [tools/prusaslicer/README.md](tools/prusaslicer/README.md)), `hil/` fault lab, misc `.rs` utilities |
| `scripts/` | Python benchmark/audit scripts (e.g. `bench_vs_prusa.py`) |
| `docs/` | documentation index at `docs/README.md`; development ledgers in `docs/development/` |
| `work_intake/` | intake/queue/LLM-agent tooling (needs a local Ollama endpoint) |
| `xtask/` | workspace automation crate |

## Components (crate → responsibility)

| Crate | Responsibility |
|---|---|
| `vectra-core` | bare-metal primitives, audited AD5M silicon/pinout maps, VectraIR quintic spline protocol, HList lifecycle extensions |
| `vectra-host` | Allwinner T113-S3 bare-metal multi-core AMP executive (ARMv7-A boot/MMU, DMA carve-out, SPSC trajectory queue, REST/M-code API, 480x272 touchscreen UI) |
| `vectra-mcu-main` | mainboard MCU firmware (Nations N32G455VEL7): 40 kHz TIM1/DMA step engine, TMC2209 UART drivers, strain-gauge leveling |
| `vectra-mcu-tool` | toolhead E-board firmware: extruder driver, hotend PWM + power gate, endstop interrupts, LIS2DW12TR accelerometer stream |
| `vectra-motion` | zero-phase FIR filtering, LPV belt-stiffness modal map, CoreXY differential-flatness motion engine |
| `vectra-safety` | hard real-time SafetyKernel: clearance-cone rasterizer, thermal/kinodynamic clamping, Luenberger thermal observer |
| `vectra-drivers` | device drivers |
| `vectra-ui` | UI layer |
| `vectra-cli` | standalone CLI, closed-loop HIL simulator, firmware packager; audit examples (`audit_print`, `audit_segments_vs_mesh`, `dump_layer`, `audit_layer`, `benchmark_runner`) |
| `vectra-emulator-wasm` | no_std HIL plant emulator (builds to wasm32 for the browser viewer) |
| `tessera-slicer` | out-of-core Z-slab streaming JIT slicer, spatial ECS pass DAG, brick-stacking, aero-thermal engine, two-stage SO(3) Pareto intent solver |
| `tessera-export` | trapezoidal time/filament estimator + indexed native `.vir` quintic-spline container |
| `tessera-render` | native wgpu renderer (instanced swept-tube extrusion preview; Rust-only, zero JS) |
| `vectra-layer-viz` | layer print viewer (2D top-down nozzle preview panels) + `layer-viz-headless` bin; Rust/wgpu, wasm32 target |

Host-vs-MCU boundary: `firmware/` + `vectra-mcu-*` run **on the printer**;
`crates/` + `viewer/` + `tools/` run **on the host** — never mix host-only
deps into firmware crates.

## Technology stack

- Rust (edition 2021), cargo workspace, resolver 2; wgpu for rendering,
  native `.wgsl` shaders; `no_std` for MCU/firmware paths (hand-rolled math in
  `vectra-core/src/math.rs`).
- Browser viewer: vendored three.js r187 (ES modules + importmap), vanilla
  JS only for legacy viewer; **no new JS/TS/npm packages** (hard constraint).
- Lean 4 for formal specs; Python (stdlib + scripts) for tooling/benchmarks;
  Node for viewer tests/smoke only.
- Toolchain: `export PATH=/home/dan/.cargo/bin:$PATH` (cargo is not on the
  default PATH).

## Build / run / test

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo check --workspace --all-targets     # compile gate (dev profile)
cargo test -p <crate>                      # focused tests; full: cargo test --workspace --no-fail-fast
cargo test -p vectra-e2e-tests -- --nocapture
sh tools/validate.sh                       # MANDATORY push gate (also runs as .githooks/pre-push — see Git hooks)
python3 tools/serve.py                     # repo root on :8081 + /api/slice/* + /viewer/
```

Rules: never `cargo clean`; never `--release` for iteration (release profile
is `lto="fat", panic="abort"` — slow; release only for audit examples/benchy,
in the background). One commit per logical change; push to `origin/main` only
when the gate is green. Never force-push.

## Set up a checkout

```bash
bash tools/install.sh      # repo-local tooling: Rust (when no system cargo), Playwright,
                           # Chromium libs, PrusaSlicer, wasm-bindgen, viewer bundle, hooks
```

`tools/install.sh` is idempotent and finishes by activating the tracked Git
hooks described below. To install only the hooks:

```bash
bash tools/install-git-hooks.sh
```

Outside a Git worktree (for example a Docker build from exported sources) that
step skips cleanly, so it is safe to call from any install lifecycle.

## Git hooks

Hooks are versioned in [.githooks/](.githooks/) and activated by setting
`core.hooksPath = .githooks`; nothing has to be copied into `.git/hooks`.
Run the command above once per clone or worktree.

`.githooks/pre-push` protects `main` (set `PROTECTED_BRANCH=<name>` to protect a
different branch in a fork) and rejects any push that:

1. **deletes the branch** — Git reports an all-zero local SHA;
2. **rewrites published history** — the remote SHA is not an ancestor of the
   local SHA, i.e. a force push, rebase or amend of commits already on `main`;
3. **introduces merge commits** — `git rev-list --merges` over the pushed range
   finds one. Rebase or squash instead of merging.

When the checks pass, the hook runs the mandatory validation gate,
`sh tools/validate.sh` (Python compile checks, viewer unit tests, and the
headless smoke at phone-portrait and tablet-landscape viewports).

## Configuration / environment

- `VECTRA_FULL_LAYER_BEADS=1` — unbounded `layer_beads` samples in reports
  (default: first 16 + last layer).
- Firmware crates: `scripts/build-bare-metal.sh` (sets `RUSTC_BOOTSTRAP=1`).
- `work_intake` LLM agent: expects a local Ollama endpoint.
- PrusaSlicer reference binaries for benchmarks/comparison tests:
  `tools/prusaslicer/prusa-slicer` (2.9.2 arm64) and
  `tools/prusaslicer/prusa-slicer-3x` (3.0.0-alpha12 arm64). The e2e tests
  resolve the binary via `$PRUSA_BIN`, else the repo-local
  `tools/prusaslicer/prusa-slicer`, else the legacy `/tmp/opencode/prusa`
  extraction (see `tests/common/mod.rs::prusa_slicer_bin`). How to download,
  verify, and place these binaries on a fresh clone:
  [tools/prusaslicer/README.md](tools/prusaslicer/README.md). Host context:
  [docs/WORKSPACE_LAYOUT.md](docs/WORKSPACE_LAYOUT.md).

## Failure modes and exit codes

- wgpu binaries (e.g. `layer-viz-headless`): **0** ok, **1** usage/IO/map
  error, **2** no GPU adapter (stderr hint, no panic). This host has no GPU
  stack, so 2 is the expected outcome here — an environment property, not a
  bug. The stderr message carries the full agent playbook (install
  `mesa-vulkan-drivers` / set `VK_ICD_FILENAMES` / move to a GPU host;
  checkpoint stays at `rendering` and auto-resumes); contract and live
  matrix: [crates/vectra-layer-viz/RECOVERY.md](crates/vectra-layer-viz/RECOVERY.md).
- `tools/validate.sh` red → push blocked; fix, or record pre-existing-red
  evidence in the claims ledger.
- `/tmp/opencode` wiped on reboot → Prusa-dependent e2e tests SKIP (justified,
  `SKIP:` on stderr) unless a Prusa binary path is provided.

## How this repo relates to the rest of /home/fff

It is one of three first-level efforts on the host (see
[docs/WORKSPACE_LAYOUT.md](docs/WORKSPACE_LAYOUT.md)). The others —
`headless_gcode_renderer` (standalone wgpu→PPM demo, not a repo) and
`prompt-expander` (OpenCode plugin, separate repo) — share no code with this
workspace; they are co-located only.

## Maintenance

- Rules/gates/claims protocol changes → `AGENTS.md` + `docs/CLAIM_PROTOCOL.md`
  (ledger stays append-only via `tools/claim.sh`).
- Layout changes → this README + `docs/WORKSPACE_LAYOUT.md` + `docs/README.md`
  index. Docs-only commits must have zero code diff — verify with
  `git diff --stat` before committing.
