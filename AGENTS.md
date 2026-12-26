# AGENTS.md — VectraFW / TesseraSlice

Rust workspace + native wgpu renderer + bare-metal firmware. Root: `/home/fff/vectrafw-tesseraslice`. No CI, no pre-commit hooks.

## Hard constraints (non-negotiable)
- **No externally hosted assets, ever.** No CDN scripts, stylesheets, fonts,
  images, WASM, or any other network-fetched third-party resource — in
  docs, tests, tooling, or firmware. Every asset must be vendored in
  the repo (or generated at build time from vendored inputs) and loaded from
  local paths only. New code that introduces a remote URL (including
  `<script src>`, `@import`, `fetch(` to a third party, or a package install
  from a registry at runtime) is rejected. Package-manager lockfiles at
  install time are the only exception, and installs are app-local, never global.
- **Rust-first, zero-new-JS.** No new Three.js. No new JavaScript. No new
  TypeScript. No npm packages. All new 3D slicer renderer work — windowing /
  surface, buffers, pipelines, shaders — is Rust (`Cargo.toml` crates like
  `wgpu`, `bytemuck`) and native `.wgsl` files in `crates/tessera-render` /
  `crates/vectra-layer-viz`.
- The browser viewer is `viewer/` (three.js **vendored** at `viewer/vendor/`,
  zero remote URLs, provenance in `viewer/vendor/README.md`; r187 via importmap
  + ES modules, UMD builds are gone upstream since r160) — the CDN form is
  banned. Its HIL/fault lab lives at `tools/hil/` (vendored `hil.html` +
  `hil.wasm` + firmware `.bin`s). The desktop target is abandoned (out of the
  workspace); `viewer/` (served at `/viewer/`) is the browser UI and
  `crates/vectra-layer-viz` is the Rust → WASM + wgpu app.
  No NEW JS/Three.js beyond the vendored legacy viewer. Headless capture note:
  WebGL screenshots work headless (SwiftShader), WebGPU canvas capture stays
  black upstream — use the offscreen readback path for wgpu verification.

## Operating principles (read once, obey always)
- Throughput wins. Token budget, wall-clock, and cargo-lock time are scarce — spend them on evidence, not ceremony.
- Parallel by default. Background everything slow. Never idle-wait on a build, a test suite, or a decision.
- Proof over prose. Every claim cites `file:line` or measured output. No placeholders, no TODOs in code, no speculative constants, no unverified "probably".
- Small diffs, always green. One logical change per commit; fast gate green before push.
- Tool calls are the response flow: a message with no tool call forfeits the turn — the harness reads bare text as giving up, whatever the words say. Every response therefore carries its tool calls with it: read, grep, gate, or verify in the same message as the prose, never as a promised follow-up. When there is nothing left to run, run a second verification step anyway — and that step MUST itself be a real tool call (re-check status, re-run the focused gate, confirm the push landed), not a sentence claiming verification happened. Prose about verifying is still bare text; only an invoked tool call keeps the turn.
- Deliver on `main`, upstream. The default branch is `main`; pull requests are DISABLED for this repository and the integration cannot open them. Land work by pushing directly to `origin/main` (fast gate green first; owner approval per batch — user directive 2026-11-14). Task branches (`vibe/...`) are for WIP and parallel claim staking only; final delivery is always a direct push to `main`. `tools/claim.sh stake` / `record` run from a `main` checkout push straight to the upstream registry.

## First 60 seconds (low-token startup)
1. `export PATH=/home/dan/.cargo/bin:$PATH` — cargo is NOT on the default PATH.
2. Skim the tail of `docs/development/CLAIMS_LEDGER.md` (open `BROKEN-*` / `CLAIMED` items) and `docs/development/FEATURE_WORK_LEDGER.md` (the sole active human queue). Treat `WORK_LOG.md`, `docs/development/WORK_LOG.md`, and old TODO/roadmap files as archived history. Do not start work already claimed — grep the ledger for your topic first.
3. **grep before reading.** Files here are huge (`pipeline.rs` ~2k, `vir_container.rs` large). `grep -n` with a specific pattern first, then `read` with offset/limit. Never read a whole file (a `^` pattern dumps everything).
4. Focused test loop while iterating: `cargo test <name> -p <crate>`. Fast gate (below) before claiming done — never the benchy nightly.
5. Never use `--release` except for the audit examples — release profile is `lto="fat", codegen-units=1, panic="abort"` (root `Cargo.toml`), very slow. Benchy release runs go in the background and never block iteration (see Gates).
6. One commit per logical change; push when the fast gate is green. Never wait on the benchy nightly to commit, push, or continue working.

## Maximalist efficiency (do more per turn, waste nothing)
- Batch independent tool calls in one turn (one call per message, back-to-back). Never round-trip the user for something a grep can answer.
- Fan out with subagents for independent tracks (render/ vs slicer/ vs docs/ are disjoint; different files within one area are usually safe too). Never have two agents edit the same file.
- Reuse evidence, don't re-measure. If the ledger already proves it (test output, audit numbers), cite the CLAIM — do not re-run the build, test, or benchy slice.
- Respect the cargo lock: at most one cargo build/run at a time; it serializes anyway. While it runs, do reads, docs, and ledger work — never sleep-poll. Prefer `cargo test <name>` over full-suite runs; prefer `cargo check` over `cargo build` for compile validation; prefer cube fixtures (`calibration_cube.stl`, `generated/overhang_test.stl`, seconds) over benchy (minutes, release-only).
- Keep diffs surgical: exact-match `edit` boundaries, no drive-by refactors, no unrelated hunks. Run `git status --short` before committing and explain every entry; revert anything you didn't intend.
- Kill your own stale background jobs; never `cargo clean`, never `--release` for iteration, never run from repo root when the tool writes into CWD (benchmark into `/tmp`).

## Ledger = shared work queue (claims are the unit of work)
- **Full contract: `docs/CLAIM_PROTOCOL.md` — the staking ritual below is mandatory, not optional.** Automation: `tools/claim.sh` (`stake` / `record` / `prospect`) — prefer it over manual steps; it conserves tokens and cannot skip a step.
- Stake before you dig: fetch the latest `docs/development/CLAIMS_LEDGER.md` from origin, append your CLAIMED entry (`tools/claim.sh stake CLAIM-xxx "Title" --files a,b`), and **push it before starting any work**. If push conflicts arise, resolve iteratively until the push is clean. If a competitor staked the same claim first (`claim.sh` exits 2 = YIELD), step back immediately and stake different ground — claim jumping is forbidden.
- Record before you leave: findings/verification follow the identical ritual (`tools/claim.sh record CLAIM-xxx --note "gate output"`) — fetch latest, append the addendum, commit, push until clean. **A task is not done until that push succeeds.**
- Check before you act: tail of `docs/development/CLAIMS_LEDGER.md` first (`tools/claim.sh prospect`). If a CLAIMED/BROKEN item covers your task, work that item — do not open a duplicate. If nothing covers it, open one: next sequential ID, fields Status/Date/Author/Files/Evidence/Depends (+`Parallel-with` when fanning out).
- Reserve before you build: file (or reuse) the CLAIMED entry with PENDING evidence *first*, so parallel agents see the topic taken. Status moves CLAIMED → VERIFIED only with gate/test output pasted as evidence.
- `BROKEN-*` entries are the defect backlog (user-reported). Fixing one means: reproduce with a gate (test or audit exit code), fix at the generating pass (never clip/mask after the fact unless the design doc says so), prove it green, file the VERIFIED follow-up — never edit the original entry.
- Verification is an appended addendum, never an edit. The ledger is append-only, end of file, `*End of Claims Ledger*` stays last.
- The ledger has a machine-readable mirror: `claims/claims.jsonl`, a hash-chained JSONL store (one full-snapshot line per claim revision; `tools/claims_cli jcheck` verifies the chain). `tools/claim.sh stake`/`record` keep both stores in sync automatically — never edit either by hand; use the CLI.
- The `tools/claims_cli` binary is host-local (gitignored — agents run x86_64 and aarch64 hosts): `claim.sh` rebuilds it automatically when missing or not runnable; rustc is the only requirement. Never commit the binary.
- Sync the human surface: `docs/development/FEATURE_WORK_LEDGER.md` on every batch; `LEDGER_CLEANUP_PLAN.md` records source disposition. Root `WORK_LOG.md`, `docs/development/WORK_LOG.md`, and old TODO/roadmap files are archived history, not parallel active queues.

## Quality bar (what "done" means — no exceptions)
- Slicing behavior change: focused `cargo test` green + fast gate green + cube-fixture audit showing the defect fixed and no new violations. Benchy proof is nightly-only evidence, not a dev-loop requirement.
- Test/example/docs-only change: the relevant gate green (`cargo test --test <name>` / `cargo check -p <crate> --example <name>` / quoted-only docs with file:line pins). Docs-only means zero code diff — verify with `git diff --stat`.
- Every fix ships with its regression test in the same commit (unit test pinning the numbers, or an audit gate with exit code). A fix without a test is not done.
- Double-check every change: re-read the edited hunks (`git diff`), re-derive the math, and audit callers for the same bug pattern elsewhere. Reviewer mindset on your own diff before claiming green.
- Coverage means logical flows, not lines: every branch, boundary, and degenerate input gets a test — true/false arms of each condition, empty/singleton/full inputs, zero/negative/NaN edges, linked vs unlinked junctions, all enum variants. A line executed once on the happy path is not covered.
- Formulas carry their derivation in a comment plus a numeric pinning test written BEFORE wiring it in (see the `u2` tangential-correction proof in `spline_evaluator.rs`).
- Constants are measured, not guessed: cite the calibration run (fixture, command, output) in the ledger. Ranges and thresholds come with the experiment that set them.
- Red protocol: on red, revert the hunk first (`git checkout -- <file>` or targeted re-edit), then diagnose. Never `--force`, never commit red, never "fix forward" on a broken tree. If a pre-existing test fails and `git stash` proves it red on HEAD, say so with the evidence and keep moving.

## Commands (verified 2026-11-01)
```bash
export PATH=/home/dan/.cargo/bin:$PATH
# Fast gate (dev, blocks claims) + benchy nightly (background, never blocks) — see Gates below:
cargo test -p tessera-slicer -p vectra-cli -p vectra-core -p vectra-motion
# Focused: cargo test <test_name> -p <crate>
cargo test -p vectra-e2e-tests -- --nocapture      # 4-tier E2E suite in tests/
# Audit examples (release needed, they are slow to build):
cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl        # per-layer coverage + OW=ok/FAIL invariant, exit 1 on missing outer wall
cargo run --release -p vectra-cli --example audit_segments_vs_mesh -- tests/fixtures/3d_benchy.stl  # every filament segment vs the actual 3D mesh; SEGMENT-VS-MESH PASS/FAIL + exit code
cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl 0       # one layer's beads as TSV
cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/3d_benchy.stl 100    # 2D slice audit of any layer
cargo run --release -p vectra-cli --example benchmark_runner   # writes benchmark_summary.csv into CWD — run from /tmp, not repo root
python3 scripts/bench_vs_prusa.py --runs 5      # benchy vs PrusaSlicer (wall/CPU/mem) -> results+summary+report.md in --out (/tmp/opencode/...)
sh tools/validate.sh                            # MANDATORY push gate (also .git/hooks/pre-push): py_compile + viewer tests + headless smoke
node tools/smoke_viewer.cjs                     # headless smoke only: /viewer/ at phone-portrait 390x844 + tablet-landscape 1024x768, verdict from error logs only
python3 tools/serve.py                          # :8081 repo-root server + /api/slice/* (live streaming slice) + /api/log + /api/logs (client error telemetry)
curl -s localhost:8081/api/logs?tail=50         # inspect client-side runtime errors captured automatically
nohup python3 tools/serve.py --host 0.0.0.0 --port 8081 > target/logs/serve-nohup.log 2>&1 &  # persistent dev server (survives shell exit, PPID 1); LAN/phone reach it at http://<lan-ip>:8081/shots/; log is gitignored
# Session self-evaluation record: docs/development/SELF_EVAL_2026-11-05.md (cross-linked to CLAIMS_LEDGER.md CLAIM-173..188)
# Web renderer (pure Rust + WGSL, zero JS app logic):
cargo test -p tessera-render                                  # instance layout, role mapping, tube mesh, WGSL parse, buffer layouts
cargo test -p vectra-layer-viz                                # wasm viewer lib tests (camera/flatten/model/nozzle/viz)
cargo check -p vectra-layer-viz --target wasm32-unknown-unknown  # wasm compile gate (no window needed)
python3 tools/serve.py                                      # serve repo root on :8081 + /api/slice for the viewer's Slice button (plain http.server works too, minus the API)
python3 -m http.server 8081                                   # then open /viewer/ (vendored three.js) or /crates/vectra-layer-viz/index.html
```

## Gates (tiered — the benchy nightly never blocks iteration)
- **Push gate (mandatory, automated, no human oversight — user directive 2026-11-05):** `.git/hooks/pre-push` (installed by `tools/install.sh` step 7) runs `tools/validate.sh` = py_compile checks + all `viewer/tests/*.js` + `node tools/smoke_viewer.cjs` — a headless-Chromium smoke of `/viewer/` at **phone portrait (390x844)** and **tablet landscape (1024x768)** viewports. Ledger-only pushes (the four claim mirrors, nothing else) take `validate.sh --ledger-only` instead (fail-closed classification in the hook). Pass/fail comes ONLY from runtime error logs (console errors, pageerrors, failed requests) and the server telemetry log — no screenshots/pixel checks. Client errors are auto-POSTed to `/api/log` → `target/logs/client.log` (JSONL, rotated; inspect via `GET /api/logs?tail=N`). If a user reports errors and `client.log` has no entries, reproduce with `node tools/smoke_viewer.cjs` (SMOKE_WITH_SLICE=1 also runs a real slice).
- **Fast gate (blocks commits, claims, and pushes):** `cargo test` on the touched crates (dev profile, no `--release`) + cube-fixture audits dev-only (`calibration_cube.stl`, `generated/overhang_test.stl`, never benchy). Cube slice is seconds; the whole fast gate is minutes. If it is green, commit, push, and keep going.
- **Benchy nightly (never blocks):** `audit_print` + `audit_segments_vs_mesh` on `tests/fixtures/3d_benchy.stl` (`--release`, LTO fat — very slow). Run it in the background, at most one at a time (cargo lock serializes anyway), and keep working while it runs. A red nightly files a follow-up CLAIM — it never retroactively blocks already-green fast-gate work and never justifies stopping.
- **Rule of thumb:** if a gate takes >10 minutes, it is a nightly gate by definition. Background it, record a CLAIMED todo with PENDING evidence, and continue on the next track.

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
- Build artifacts: reclaim space with `tools/clean_artifacts.py` (dry-run default, `--force` to apply) — see `docs/guides/CLEAN_BUILD_ARTIFACTS.md`. Never `cargo clean` while parallel agents build.
- `crates/tessera-slicer` — slicing pipeline (mesh → contours → perimeters/infill/bridges → beads); `pipeline.rs` is the big one.
- `crates/tessera-export` — `.vir` container writer + role-code doc table.
- `crates/vectra-cli` — CLI; `examples/` are the audit/diagnostic tools listed above.
- `crates/vectra-core` — IR packets + `no_std` math + fixed point. `crates/vectra-motion` — trajectory/spline evaluator. `crates/vectra-host`, `vectra-safety`, `vectra-mcu-*` — firmware/host.
- `crates/tessera-render` — wgpu renderer shared by the web app: instanced swept tubes from toolpath data (`ToolpathSegmentInstance`, `slicer_pbr.wgsl`, `create_render_pipeline`). Rust + WGSL only.
- `crates/vectra-layer-viz` — the Rust → WASM + wgpu app: 1–2 panel layer-progress compare viewer (`.vir` + `.gcode`), native headless bin `layer-viz-headless` (offscreen → PNG). Loads `.vir` via its own `flatten` and renders through `tessera-render`.
- `tests/` — `vectra-e2e-tests` crate + fixtures (`tests/fixtures/3d_benchy.stl`, `calibration_cube.stl`, `generated/`).
- `docs/` — index at `docs/README.md`. `docs/testing/TEST_*.md` reference stale `/root/code` paths. `work_intake/` needs local Ollama — don't run casually.
- Firmware (thumbv7em) needs `RUSTC_BOOTSTRAP=1`; use `scripts/build-bare-metal.sh` or `cargo build-mainboard`/`build-toolhead` aliases. Slicer work never needs it.

## Reference-slicer diff gotcha
Our slicer slices at the STL's **own min-Z**; Cura/PrusaSlicer drop the model onto the bed. Keep test models at z=0 or layers shift ~half a layer and diffs look broken. Match profile settings (layer height, wall count/widths, solid layers) between ours and the reference.

## Autopilot (keep iterating to completion — do not stop)
- The default state is working, not waiting. Never end a turn with "waiting on X to continue" if any other track can move: benchy builds, long test suites, and blocked decisions are backgrounded, not waited on.
- When anything takes >10 minutes or needs the cargo lock, run it in the background, file a `CLAIMED` ledger entry with PENDING evidence, and immediately continue on the next independent track (render/ vs slicer/ vs docs/ are disjoint; different files within one area are usually safe too — never have two agents edit the same file).
- Blocked on a decision or measurement is not blocked overall: record the question plus the exact command/artifact that would answer it, pick the highest-value unblocked task, and keep shipping. Multi-day backlogs (hardware rigs, benchy-gated promotions, union-hull merge, anchored-trim follow-up) stay backlog until their trigger evidence appears — their CLAIMs say what that trigger is.
- A turn ends with either landed work (files + tests + ledger entry) or newly spawned background agents covering every open track — never with idle waiting.
- Promise and dispatch in the same message: never announce a plan, fan-out, or next step in a text-only message — a message with no tool calls ends the turn and the announced work never starts. The tool calls that begin the work must ride in the very same message as the announcement.
- No bare-text turns, ever: a message with zero tool calls SURRENDERS the turn — the harness treats it as giving up, and this happens most often when a response is short and stops driving forward. If you feel the urge to write a text-only reply, do not: append one more tool call first (a verification step, a status check, a gate re-run — there is always a second verification worth running), THEN write the text in the same message as that call. A turn with no tool call is a forfeited turn, no exceptions.
- Every turn ends with a short "what I did" summary (1-5 bullets: files touched, test output, CLAIM numbers, what is next/blocked) — even when yielding mid-chain for tool calls. No silent handoffs, no bare tool-call turns.
- You are never "done for now". Done means: every open ledger item is VERIFIED with gate output, or explicitly deferred with its trigger recorded. Until then, keep shipping.

## Quirks
- Shell hygiene (zsh `==` glob-equals expansion): never emit or paste a bare
  `===` banner line — zsh re-executes it as `== not found`. Tool output uses
  bracketed banners (`[validate]`, `[print-guardian]`, `[differential-oracle]`)
  only; paste logs as quotes, never as commands.
- `benchmark_runner` / `statistical_slice_analysis` write CSV/JSON into the **CWD** (`benchmark_summary.csv` is committed at repo root — regenerate from /tmp, never hand-edit).
- OpenCode provider config: `/home/fff/opencode.jsonc` (needs `NVIDIA_API_KEY`).

## Vision Tool
- Image pixels never arrive in message context (the CLI wrapper strips
  binary payloads and passes only file paths). Never claim images cannot be
  viewed and never ask the user to describe them.
- Whenever any image path is discussed, invoke the local `inspect-image`
  skill (`.agents/skills/inspect-image/SKILL.md`) via
  `scripts/inspect_image.py "<image_path>" "<prompt>"` and quote its output.
  Run it retroactively on uninspected paths and automatically for new ones.
- The skill is local-only agent tooling and must never be committed: keep
  `.agents/skills/inspect-image/` untracked so the no-remote-URL rule above
  stays intact for everything shipped in this repo.

## WASM / Linear Memory Packing (Cross-Project Standard Invariant #8)
- Any bare-metal JS-to-WASM linear memory bridge (e.g., `tools/hil/`, `viewer/` custom WASM shims) MUST pack linear memory dynamically via a two-zone bump arena (`PersistentZone` + 64-byte `0xDEADBEEF` canary redzone + `TransientFrameZone`, 16-byte SIMD128 alignment, single upfront `memory.grow()` outside loops, `TypedArray` views materialized strictly after growth, and `finally { frame.end(); }` canary verification; reference: `1337farm/rattle` `plugins/wasm-backend/runtime/arena_packer.mjs`).
- Never use hardcoded scratch offset gaps (e.g., `scratchBase + 65536`) or raw `scratchBase` reuse. Static RSAB v1 layouts MUST validate pairwise non-overlap and fail closed on out-of-bounds slot indices.

## Benchmarking & Output Table Protocol
- Always build two separate binaries (`A` = previous best, `B` = candidate) and run **10 interleaved `A, B` pairs** (`A, B, A, B, ...` = 20 runs total) back-to-back in the same window to cancel shared-host CPU bursts, OS writeback spikes, and load drift.
- Never compare a single new run against an older saved run from a different load window.
- Throw out outliers (e.g., trim top/bottom outliers / IQR filter) and report the trimmed mean alongside the exact sample count kept.
- Always present **one** summary table with **runs as rows** and **details as columns**, with a dedicated `Winner` column, important columns **first** in exact order, and remaining metrics after:
  1. `total ms` (external/process trimmed mean ms)
  2. `total memory` (Peak RSS / total memory MB)
  3. `total ops` (total work ops / alloc ops)
  4. `total file size` (output `.vir` file size)
  5. `total file disk writes bytes` (total bytes written to disk during run, e.g., from `/proc/<pid>/io` `write_bytes` or `strace` when measured; mark `n/a` if not captured)
  6. Remaining details (e.g., `lean ms`, `alloc_bytes`, `domain[0]`, `domain[1]`, `fp_trans`, MD5, tests)
- Cell markers (after value; do not rely on bold):
  - `🏆` = overall winner (in the `Winner` column)
  - `🔸` = best cell in that column (a losing row still gets `🔸` for any column it won)
  - `▪` = tie cell
