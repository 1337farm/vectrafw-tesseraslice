# Master Feature Burndown: VectraFW & TesseraSlice (Flashforge AD5M Non-Pro)

## 2026-11-04/05 session — user directives (all DONE; see docs/development/SELF_EVAL_2026-11-05.md)

- [x] Benchy benchmark vs PrusaSlicer 5× (mem/CPU/wall) — CLAIM-173; report `docs/audit/BENCHMARK_VS_PRUSASLICER.md` (tool-generated verdict: vectra-cli wins wall/CPU/memory)
- [x] Benchmark tooling self-outputs all datasets/reports (no LLM step) — CLAIM-174; `scripts/bench_vs_prusa.py --from`, `scripts/summarize_benchmark.py`
- [x] Layers added to the view bottom-to-top when rendered one at a time — CLAIM-175/176; `viewer/tests/layer_order_test.js`
- [x] Retired web app fully removed (tree + git history scrubbed; single-branch repo on GitHub) — `git filter-repo`, branch purge, leased force-push of master
- [x] PR triage: real perf work ported + pushed, PRs annotated & closed — CLAIM-178/179; 0 open PRs
- [x] Viewer Slice button (STL upload + server benchy), benchy default kept — CLAIM-180; `tools/serve.py`
- [x] Live-streamed slicing (start → SSE progress → result) — CLAIM-181
- [x] Exact pre-slice layer count from STL height — CLAIM-181 (benchy → 211 = actual)
- [x] Production packets streamed live; no geometry reload after slice — CLAIM-182/183
- [x] Centered loading overlay removed from the view — CLAIM-184
- [x] Layer slider drag hit area fixed (whole bar draggable) — CLAIM-185
- [x] Mandatory automated validation on every push (headless smoke, phone portrait + tablet landscape, logs-only verdict) — CLAIM-186; `.git/hooks/pre-push` → `tools/validate.sh`
- [x] Client→server automatic error telemetry — CLAIM-186; `POST /api/log` → `target/logs/client.log`
- [x] Smoke extended until it caught real defects (2× 404 fixed) — CLAIM-187; `viewer/tests/dom_refs_test.js`



- [x] **Phase 1 (`crates/vectra-core`)**: Audited hardware register map, memory carve-outs (126 MB Cached WBWA + 2 MB Uncached DMA), negative hardware constraints, `VectraIrQuinticSplinePacket`, `SplitMcuHomingInterruptFrame`, `UnderBedLoadCellCommand`, `VolatileRegister<T>` MMIO wrapper (`mmio.rs`), `HList` lifecycle trait, and pure `no_std` IEEE-754 math/CRC.
- [x] **Phase 2 (`crates/vectra-host`)**: Bare-metal linker script (`linker.ld`), AMP Core 0/Core 1 boot (`boot.rs`), `GicDistributorBlock` / `GicCpuInterfaceBlock` & `Gic400InterruptDispatcher` (`registers.rs`, `interrupts.rs`), `T113HardwareWatchdog` dual-core heartbeat supervisor (`watchdog.rs`), ARMv7-A VMSAv7 L1 page table & cache ops (`mmu.rs`), 64-byte aligned SPSC trajectory ring (`ipc.rs`), APB2 150 MHz UART baud fix (`ccu_uart.rs`), Cadence HiFi4 DSP `MSGBOX` + Goertzel STFT spectral peak analyzer + RLS resonance tracker (`dsp_msgbox.rs`), Split-MCU homing coordinator (`homing_coordinator.rs`), and bare-metal `SMHC2` eMMC / `USB_EHCI` (`CBW`, `CSW`, `EhciOperationalRegisters`) / `EMAC` MDIO / `SMHC1` SDIO Wi-Fi WPA2-PSK / `PortDRegisterBlock` `PD0..PD25` LCD AF2 / `DE2.0` + `TCON_LCD` VBLANK swap / `PWM_CH0` / `GT911` / **350W 24V PSU Power Budget Governor** (`peripherals.rs`).
- [x] **Phase 3 (`crates/vectra-motion`)**: 64-bit nanostep (`Vec2i64`) Proactive Kinodynamic Controller, `BresenhamNanostepAccumulator` (zero cumulative microstep drift), normalized 62-tap Blackman-Harris zero-phase FIR (`1.0000` DC gain), 4-wide SIMD vectorized FIR convolution, non-dimensionalized 5-point central finite differences (`eval_derivatives_dimensionless` with $\tau = \Delta t \cdot \omega_n$), 2D Spatial LPV Modal Map, Differential Flatness inversion, Dynamic Pressure Advance, and 129-sample non-causal spline evaluator with cubic flow integration (`eval_spline_tick_with_cubic_flow`).
- [x] **Phase 4 (`crates/vectra-mcu-main` & `crates/vectra-mcu-tool`)**: Strongly typed `#[repr(C)]` MMIO register blocks (`GPIO`, `TIM1`, `DMA1`, `ADC1`, `SPI1`, `USART1`, `IWDG`, `PWR`), `MainboardIsrDispatcher` & `ToolheadIsrDispatcher`, $20\text{ ms}$ `IwdgSafetyManager` / `ToolheadWatchdog` & 2.9V `PvdBrownoutDetector`, `TIM1` @ 40 kHz dual-channel `DMA1_CH2`/`DMA1_CH3` `PBSC` step generator + $1.0\ \mu\text{s}$ delayed clear, TMC2209 single-wire UART (`PC2/PA4/PC5/eboard:PB10`, `IFCNT` & `DRV_STATUS`), Under-Bed Strain Gauge (`H1` tare, `!PB4` 200g–216g trigger, `H7` 100 Hz active-print snag monitor, $5\times 5$ bilinear Z mesh), heated bed (`PB9` $110^\circ\text{C}$ max), 50W ceramic hotend (`PA8` + `PB7` gate, $280^\circ\text{C}$ max), auto heatbreak fan (`PB4`), 10 kHz endstops (`!PA15/!PB11`), and 3.2 kHz `LIS2DW12TR` `SPI1` (`PA4..PA7`).
- [x] **Phase 5 (`crates/tessera-slicer`)**: Chunk-agnostic `BinaryStlStreamParser` (`stl_parser.rs`), streaming `ThreeMfXmlStreamParser` (`threemf_parser.rs`), Zero-USB-Dependency Two-Pass $O(N)$ Radix Sorter (`IngestVault`), Spatial ECS (`SliceWorld`) in 16 MB sliding window with `StaticSlabArenaTracker` & Kahn's DAG topological sort, `BrickStackPerimeterPass`, `ScarfJointSeamPass`, `AeroThermalWindbreakPass`, `FirstLayerRheologyPass`, 3D TPMS `GyroidLatticeInfillPass` (`gyroid_infill.rs`), `OverhangSupportPass` (`overhang_support.rs`), Two-Stage $SO(3)$ Rodrigues Pareto Intent Solver, GBNF SLM Compiler, and `TesseraStreamingPipeline`.
- [x] **Phase 6 (`crates/vectra-safety` & `crates/vectra-host`)**: `DeterministicSafetyGatekeeper` ($220^3\text{ mm}$ bounds, $280^\circ\text{C}/110^\circ\text{C}$ ceilings, watertight 3D nozzle cone $1.85\text{ mm}/52^\circ$ check, `clamp_viscosity_aware_feedrate`), fan-compensated `LuenbergerThermalObserver` (`step_observer_with_fan`), $480 \times 272$ ARGB8888 Touchscreen UI (`EmbeddedTouchUi` with `8x8` ASCII bitmap font & oscilloscope trace plotter), and Network HTTP/JSON REST + Legacy Flashforge TCP `:8899` M-code API Server.
- [x] **Phase 7 (`crates/vectra-host/tests/full_stack_integration.rs`)**: End-to-end multi-crate integration & unit test suite (**57/57 tests passing**, **0 warnings** in debug and `--release` builds).

---

## 2026-11-01 — Comparison/Diff Viewer + Audit-Tooling Overhaul Task List

`[P]` = parallel-safe (viewer/, crates/, docs/ are disjoint). CLAIM-0xx references are
entries in `docs/development/CLAIMS_LEDGER.md` (2026-11-01, CLAIM-022..CLAIM-035).

### A — viewer/ (`viewer/index.html`, `viewer/RENDERING_IMPROVEMENTS.md`) [P]
- [x] **A1** `btn-vp-diff` overlapped diff-mode button — CLAIM-022 / CLAIM-024 [P]
- [x] **A2** diff-mode CSS (accent vs neutral, swap toggle, contrast) — CLAIM-024 [P]
- [x] **A3** `setViewportHeightMode` bugfix (`fullLabel`/`fullIcon` ReferenceError + duplicate classList lines) — CLAIM-022 [P]
- [x] **A4** comparison toggle + lazy `renderer2`/`scene2`/`camera2` on `webgl-canvas-secondary` (`btn-comparison-mode`) — CLAIM-022 [P]
- [x] **A5** reference loading (`btn-load-reference`, `.vir` via global snapshot/restore + `.gcode` parser) — CLAIM-023 [P]
- [x] **A6** camera sync (`btn-sync-views`: primary camera → `camera2`, per-frame while synced) — CLAIM-023 [P]
- [x] **A7** shared layer sliders driving both scenes (normalized-fraction mapping, per-layer label) — CLAIM-023 [P]
- [x] **A8** diff render pass (`vp-diff`: reference group overlaid into primary scene; Swap = draw-order/highlight toggle; Contrast = wireframe) — CLAIM-024 [P]
- [x] **A9** animate/resize handling for both renderers (+ ResizeObserver on secondary pane) — CLAIM-024 [P]
- [x] **A10** viewer wiring tests (`viewer/tests/comparison_ui_test.js` — 30/30 PASS; also covers TDZ guard + BROKEN-003 topbar overflow) — CLAIM-022 [P]
- [x] **A11** topbar overflow fix: `#topbar-controls` horizontal scroll + edge fade + measured "⋯" menu (`layoutTopbar()`) — BROKEN-003 [P]
- [x] **A12** TDZ fix: comparison state declared at top of script (was `Cannot access 'comparisonActive' before initialization` on load) [P]

### B — crates/ audit tooling [P]
- [x] **B1** role-code split in `mesh_slicer.rs` (both sites): overhang→7, hole→11, brick→12, unknown→0; doc table in `vir_container.rs` — CLAIM-029 [P] (`cargo check` green)
- [x] **B2** `audit_print` per-layer outer-wall invariant `OW=ok/FAIL` + `exit(1)` on FAIL + arc length + outer-wall proximity-to-contour and skin-anchoring assertions — CLAIM-030 [P] (verified: benchy OW PASS 6/6 exit 0, CLAIM-117/G3; cube 6/6)
- [x] **B3** `VECTRA_FULL_LAYER_BEADS=1` full `layer_beads` — lib.rs side DONE; `audit_layer`/`dump_layer`/`dump_all_layers` set the env var — CLAIM-033/126 [P]
- [x] **B4** `benchmark_runner` fixes: real coverage vs `true_area`, path-based `travel_ratio`, VmHWM `peak_memory_mb`, no duplicate CSV, production-path slicing, arc length — CLAIM-028 [P] (verified: over-extrusion counters now live, 16/16 models)
- [x] **B5** real G-code adapter in `statistical_slice_analysis` + SkinGap guard fix (zero skin flagged, top layers too) — CLAIM-031 [P] (code-verified 2026-11-03: `GcodeAdapter` parses `;LAYER_CHANGE/;TYPE/;Z:/LAYER_HEIGHT` + modal G0/G1; SkinGap flags bottom+top at skin_ratio<0.3)
- [x] **B6** remove false-positive improvement detectors (ScarfSeam/BetterWallOrdering/ReducedTravel; brick keyed to 12; drop code-11 variable-width) — CLAIM-032 [P] (code-verified 2026-11-03: only PrintableOverhang/BrickStacking/SupportFin/CoolingOptimization emitted; dead variants retained, harmless)
- [x] **B7** `audit_layer` `outside_hull` vs all depth-0 contours (multi-island) — CLAIM-034 [P] (code-verified 2026-11-03: every containing-0-others contour tested, single-largest explicitly rejected)
- [x] **B8** arc length via `eval_position` in all three analyzers — CLAIM-035 [P] (code-verified 2026-11-03: 8-sample loop in audit_print/benchmark_runner/statistical_slice_analysis; audit_layer measures no lengths by construction)
- [x] **B9** top/bottom outer-wall regression test (`crates/tessera-slicer/tests/outer_wall_top_bottom.rs` — in tree); fix itself in `308becc`; verify `infill_poly` is the full island contour — CLAIM-025 [P]
- [x] **B10** `crates/vectra-cli/examples/audit_segments_vs_mesh.rs` (in tree): every filament segment vs the actual 3D mesh, tolerance max_wall_width/2 + 0.05, per-layer/per-role violations, `exit(1)` on any — CLAIM-036 [P] (verified: benchy SEGMENT-VS-MESH PASS, 0 model-role violations)

### C — docs/ [P]
- [x] **C1** `docs/audit/AUDIT_TOOLING_FLAWS.md` — CLAIM-027 [P]
- [x] **C2** `docs/audit/ROOT_CAUSE_TOP_BOTTOM_WALLS.md` — CLAIM-027 [P]
- [x] **C3** F11 addendum in `docs/audit/LAYER_AUDIT_VS_SLICERS.md` — CLAIM-027 [P]
- [x] **C4** comparison/diff section in `viewer/RENDERING_IMPROVEMENTS.md` — CLAIM-022 [P]
- [x] **C5** CLAIMS_LEDGER.md entries CLAIM-022..CLAIM-036 + BROKEN-001..005 + WORK_LOG.md entries — CLAIM-027 [P]

### BROKEN — user-reported defects (tracked in CLAIMS_LEDGER.md "Known Broken Defects", 2026-11-01)
- [x] **BROKEN-001** skirt printed first on bottom layer — layer-0 phase drain (purge→adhesion→pads before walls, `pipeline.rs:2264`) — CLAIM-118 [P]
- [x] **BROKEN-002** skirt = outer silhouette of ALL models only (`outermost_contours` + `union_outer_hull_bbox_chain`, `adhesion.rs:19-20,84`) + `skirt_silhouette.rs` — CLAIM-118 [P]
- [x] **BROKEN-003** topbar buttons flow off page → scroll+fade + ⋯ overflow menu (A11) [P]
- [x] **BROKEN-004** deck solid layers — `kind_at` empty-plane fix + exact breakpoint-split `solid_intervals`; per-bead proof PASS 210/210 benchy — CLAIM-118 [P]
- [x] **BROKEN-005** stray lines — `stray_veto.rs` veto at packet-compile sites + 3D segment-vs-mesh PASS — CLAIM-118 [P]

### G — test gates (run after waves land)
- [x] **G1** `node viewer/tests/*.js` — comparison_ui_test **180/0** (CLAIM-139), bead_physics 31/0, tessellation + mesh_bench PASS exit 0 (CLAIM-141 stub fix); all exit 0
- [x] **G2** `cargo test -p tessera-slicer -p vectra-cli` (0 failures) — re-run fresh 2026-11-02: 5-crate gate 467/0 exit 0 each + e2e 304/2 (2 stale-triaged) (CLAIM-116/119; /home/fff/pw/agentA_step0.txt)
- [x] **G3** `cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl` — single authorized benchy run, exit 0, `OW PASS 6/6`, `DS PASS 3/3` (CLAIM-117; /home/fff/pw/step1_audit_print_benchy.out)
- [x] **G4** `cargo run --release -p vectra-cli --example audit_segments_vs_mesh -- tests/fixtures/3d_benchy.stl` — re-ran 2026-11-03 on current tree: `SEGMENT-VS-MESH: PASS (110490 segments, 0 model-role violations, 684 non-model in air by design)` exit 0 — CLAIM-036 gate holds

### 2026-11-01 plan — `docs/development/PLAN_2026-11-01_BROKEN004_DECK.md` (chosen options + deep `kind_at` finding)
- [x] **T1** `kind_at` gate-1 off-by-one fix (empty `above[0]` = air; `contains_solid`, 43 refs in `solid_layers.rs`) [P]
- [x] **T2** unit tests for T1 (mask/kind_at tests in `solid_layers.rs`) [P]
- [x] **T3** loud signal when `default_above` fallback fires (`fallback_lookahead_used`, `pipeline.rs:815,1839`) [P]
- [x] **T4** solid-layer invariant gate via `layer_proof_audit.rs` (per-bead proof, DECK/SOLID PASS 210/210) [P]
- [x] **T5** BROKEN-001 skirt-first emission order fix — `pipeline.rs:2264` layer-0 drain [P]
- [x] **T6** BROKEN-002 skirt = bbox-chained union silhouette — `adhesion.rs` [P]
- [x] **T7** BROKEN-005 stray-line veto at generating pass — `stray_veto.rs` [P]
- [x] **T8** verify (full gate: cargo 467/0, node 4/4, Playwright 27/27, benchy audits exit 0) + ledger addenda [P]

### 2026-11-01 plan — revalidate / tooling / deck 28-30 / viewer (Steps 0-5, CLAIM-116..123)

- [x] **S0** test-charter revalidation: 5-crate 467/0 exit 0 each + e2e 304/2 (2 stale assertions triaged) + examples build exit 0 — CLAIM-116/119; artifacts /home/fff/pw/agentA_step0.txt, agentA_step4.txt
- [x] **S1** deck 28-30 verdict: legitimate sparse ×3 (dump/audit L27-32 + debug_skin_mismatch + single authorized benchy release exit 0) — CLAIM-117
- [x] **S4** single authorized change (audit_print.rs speck-scale n/a scoping) landed + post-change gates 467/0, cube audits PASS — CLAIM-118
- [x] **S2a** bead shader v3: zero dynamic uniform indexing, `vectra-bead-v3` cache key, `?v=3` cache-bust — CLAIM-121 (node checks 43-61)
- [x] **S2b** roleMap: `OVERHANG`→overhang(7), plain `PERIMETER`→innerWall; per-role `ROLE_COLORS` — CLAIM-121
- [x] **S2c** `updateDiffOverlay` re-parents `refToolpathGroup` back to `refScene` — CLAIM-121
- [x] **S2d** camera sync gated to primary-moved, `diffSwap` in sync key — CLAIM-121
- [x] **S2e** Z-based layer sync (`nearestRefLayerByZ`) + standalone `;Z:` parsing — CLAIM-121
- [x] **S2f** gates: node 99/0 + 31/0 + 2 benches exit 0; Playwright `tools/run_ui_gate.sh` 27/27 exit 0, zero console errors — CLAIM-121; /home/fff/pw/agentB_node.txt, agentB_pw.txt
- [x] **S3a** PrusaSlicer real **2.9.2 arm64** in git-ignored `tools/prusaslicer/` (no 3.0 aarch64 asset exists; never labeled 3.0) — CLAIM-122
- [x] **S3b** fixture `tests/fixtures/ref_cube.gcode` from `calibration_cube.stl` (3,836 lines / 94,049 bytes, 44 `;LAYER_CHANGE`/`;Z:`) — CLAIM-122
- [x] **S3c** `.gitignore` marked tools block; `tools/README.md` (install/run, version + regenerate, apt deps); app-local Playwright 1.64.1 + `tools/run_ui_gate.sh` — CLAIM-122
- [x] **S5** bookkeeping: ledger CLAIM-119..123 (baseline supersession, freeze-baseline correction df22d9a, viewer, tooling, verification table), root WORK_LOG Active/Blocked/Next, docs WORK_LOG batch entry, this TODO
### 2026-11-02 batch — tooling, render, native preview (CLAIM-124..142)
- [x] **S6a** `tools/install.sh` idempotent installer + PrusaSlicer **3.0.0-alpha12** via flathub-beta flatpak (repo-local) + `ref_cube.gcode` regenerated with 3.0 (5192 lines, 44 layers) — CLAIM-124
- [x] **S6b** full-print diff tooling (`dump_all_layers` + `diff_print_vs_prusa.py`) vs PrusaSlicer 3.0 benchy ref (211 layers, dx=15.13 alignment, no stray/wall regressions) — CLAIM-125/126
- [x] **S6c** render batch: MSAA/HDR/tonemap (134), dark-half lift + crown AO (135), benchy.vir regen L36/37 skin (136), drag striations (137), studio rig (138), ghost overlay + Display card (139), no-external-assets rule (AGENTS.md)
- [x] **S6d** native `crates/vectra-preview` (winit+wgpu): orbit camera, `.vir` flatten, MSAA/ACES loop, `--check` (211 layers/77k instances exit 0); 11/11 tests — CLAIM-140
- [x] **S6e** native per-bucket colors (Globals 96→160B, WGSL if-chain, defaults pinned; tessera-render 22/0, preview check clean) + mesh_bench stub fix (4/4 node exit 0) — CLAIM-141/142
- [x] **S6f** autopilot guardrail: promise + dispatch in the same message (AGENTS.md)
- [x] **S6g** L25/45/47 missing hull walls fixed at generating pass (miter-spike containment + hairpin cleanup, `polygon_clipper.rs`; 4 regression tests incl. real-L25-geometry red-proof; L3-skin + brick assert updates with Prusa-ref evidence) — CLAIM-143; e2e `test_3d_benchy_pipeline` 2/2 exit 0; audit_print benchy OW 6/6 DS 3/3 exit 0
- [x] **S6h** Q4 triage closed (M1 grid-step flat → C1 rejected; M2 hw trade small on current output; C3 bead-plane census; wall-band double + bridge/support/fin/overhang phantom exemptions; phantom gate <0.01) — CLAIM-144; cube Q4 PASS exit 0; **benchy Q4-GATE: PASS (miss 0.0123/double 0.0203/phantom 0.0047) exit 0, DECK/SOLID 210/210**
- [x] **S6i** build/viewer freshness tooling (watch_rebuild.py auto-rebuild + .vir refresh, check_fresh.py gate, serve.sh boot, full .gitignore tools block, classifier short-circuit) — CLAIM-145; stale→fresh loop proven live; benchy.vir regenerated with L25 walls; `check_fresh` exit 0
- [ ] **BLOCKED** benchy nightly promotion (WARN→block) until deck **41-45** signal-loss resolves (CLAIM-113)
- [x] **IN-FLIGHT→DONE** 2 stale e2e assertions fix — real defects found instead: L25 missing walls (fixed, CLAIM-143), L3 skin assert re-baselined to Prusa ref, brick-as-inner accepted; e2e `test_3d_benchy_pipeline` 2/2 exit 0
- [ ] **BLOCKED** hardware-rig items: Q9/Q10 sag+dimension rig, wave/tent/arch print validation, wall/side + 3D ironing builds, union-hull merge, anchored-trim follow-up (incl. ring-vs-small-void trimming from CLAIM-143 residual)
- [ ] **NOT STARTED→SUPERSEDED** native parity gaps (viewer deleted 2026-11-03 per directive, CLAIM-161): per-role colors DONE in the renderer (CLAIM-164); reference-G-code pane / compare-diff / ghost mesh / HIL UI live in scripts/diff_* + tools/hil + accuracy_vs_ref.py (CLAIM-165), not in a viewer — no viewer work remains
- [x] **L0/L1 wall adjacency (CLAIM-161)**: inner rings restored (L0 Inner 0->88mm), whole-bead veto clips walls to solid arcs (dangling 112->0), brick descends to lower seam (no 0.5h pocket); slicer 340+17 green, e2e 3/3
- [x] **L0 solid + dotted joints (CLAIM-159/160)**: anchor->veto kill chain fixed at generating pass (hole-margin pullback, L0 role3 48->672mm); sealed tube caps + axial-normal shader branch (dotted joints); per-layer bottom-solid gate (`benchy_bottom_solid_consistency`, mean leg recalibrated to absolute 3.0mm floor); smoke harness count floor; gates: slicer 357/0, render 26/0, e2e 3/3, smoke/UI/ghost PASS
- [x] **B5/B6/B7/B8 verified in code 2026-11-03** (ledger addendum effective-VERIFIED + recon pins; audit_layer exempt from arc-length by construction) — remaining audit backlog: CI integration, Prusa cross-section area, per-layer void contours, travel optimization

### 2026-11-03 batch — render path hardening
- [x] **R1** `VirReader`/64-bit container size math made 32-bit-safe (`usize` overflow on wasm32 for huge/malicious counts; layer packet ranges validated against `packet_count`; regression tests added) — CLAIM-153
- [x] **R2** frustum near plane uses wgpu `0..1` depth (row 2), not OpenGL `row3+row2`; pinned by test — CLAIM-153
- [x] **R4** desktop target abandoned: `crates/vectra-preview` removed from workspace + lock and deleted from the tree; AGENTS.md updated — CLAIM-153
- [x] **R6 per-role palette (CLAIM-164)**: Globals 160→304B, ROLE_COLORS_DEFAULT 13 roles, raw role codes through flatten→shader (bucket only for draw ranges), WGSL static if-chain — render 26/0, wasm check clean — CLAIM-164
- [x] **T1 accuracy tooling (CLAIM-165)**: ray_probe --dist (Grid3 + Ericson 5.1.5, additive, check PASS) + scripts/accuracy_vs_ref.py (323 lines, zero remote URLs, thresholds calibrated, CWD-safe) — vectra-cli lib 16/0, cube OW/DS 6/6 — CLAIM-165 (full benchy accuracy run = nightly, not blocking)
- [ ] **NOT STARTED→SUPERSEDED** viewer parity (viewer/ deleted per directive CLAIM-161): per-role colors DONE (CLAIM-164); ref-G-code/compare/diff/ghost/HIL covered by scripts/diff_*, tools/hil, accuracy_vs_ref.py (CLAIM-165)
- [x] Viewer render/UI refinements (no animation for instant assets, nozzle parked at boot, live thumb + pulse during slicing, badge-as-slicing-indicator, two-line badge) — CLAIM-189
