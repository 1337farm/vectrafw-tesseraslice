# Master Feature Burndown: VectraFW & TesseraSlice (Flashforge AD5M Non-Pro)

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
- [ ] **B2** `audit_print` per-layer outer-wall invariant `OW=ok/FAIL` + `exit(1)` on FAIL + arc length + outer-wall proximity-to-contour and skin-anchoring assertions — CLAIM-030 [P]
- [~] **B3** `VECTRA_FULL_LAYER_BEADS=1` full `layer_beads` — lib.rs side DONE; `audit_layer`/`dump_layer` set the env var (in flight) — CLAIM-033 [P]
- [x] **B4** `benchmark_runner` fixes: real coverage vs `true_area`, path-based `travel_ratio`, VmHWM `peak_memory_mb`, no duplicate CSV, production-path slicing, arc length — CLAIM-028 [P] (verified: over-extrusion counters now live, 16/16 models)
- [ ] **B5** real G-code adapter in `statistical_slice_analysis` + SkinGap guard fix (zero skin flagged, top layers too) — CLAIM-031 [P]
- [ ] **B6** remove false-positive improvement detectors (ScarfSeam/BetterWallOrdering/ReducedTravel; brick keyed to 12; drop code-11 variable-width) — CLAIM-032 [P]
- [ ] **B7** `audit_layer` `outside_hull` vs all depth-0 contours (multi-island) — CLAIM-034 [P]
- [ ] **B8** arc length via `eval_position` in all three analyzers — CLAIM-035 [P]
- [ ] **B9** top/bottom outer-wall regression test (`crates/tessera-slicer/tests/outer_wall_top_bottom.rs`); fix itself in `308becc`; verify `infill_poly` is the full island contour — CLAIM-025 [P]
- [ ] **B10** NEW `crates/vectra-cli/examples/audit_segments_vs_mesh.rs`: intersect every filament segment (5 samples/segment) against the actual 3D mesh via XY-grid-accelerated ray casting; tolerance = max_wall_width/2 + 0.05 mm; per-layer/per-role violations; `exit(1)` on any — CLAIM-036 [P]

### C — docs/ [P]
- [x] **C1** `docs/audit/AUDIT_TOOLING_FLAWS.md` — CLAIM-027 [P]
- [x] **C2** `docs/audit/ROOT_CAUSE_TOP_BOTTOM_WALLS.md` — CLAIM-027 [P]
- [x] **C3** F11 addendum in `docs/audit/LAYER_AUDIT_VS_SLICERS.md` — CLAIM-027 [P]
- [x] **C4** comparison/diff section in `viewer/RENDERING_IMPROVEMENTS.md` — CLAIM-022 [P]
- [x] **C5** CLAIMS_LEDGER.md entries CLAIM-022..CLAIM-036 + BROKEN-001..005 + WORK_LOG.md entries — CLAIM-027 [P]

### BROKEN — user-reported defects (tracked in CLAIMS_LEDGER.md "Known Broken Defects", 2026-11-01)
- [ ] **BROKEN-001** skirt not printed first on bottom layer (verify order with `dump_layer ... 0`) [P]
- [ ] **BROKEN-002** skirt = outer silhouette of ALL models only (union hull + outward offset), never inner features, never intersects bottom layers [P]
- [x] **BROKEN-003** topbar buttons flow off page → scroll+fade + ⋯ overflow menu (A11) [P]
- [ ] **BROKEN-004** deck missing solid top/bottom layers + stray solid-infill specks — add solid-layer invariant to CLAIM-030 gate (role 3 ≈ 100%, role 4 ≈ 0 on solid layers) [P]
- [ ] **BROKEN-005** stray lines sticking out of model — detected by B7 (2D) + B10 (3D segment-vs-mesh); fix at generating pass [P]

### G — test gates (run after waves land)
- [ ] **G1** `node viewer/tests/*.js` (bead_physics_test 36/36, tessellation_bench <0.055mm, comparison_ui_test 30/30, mesh_bench)
- [ ] **G2** `cargo test -p tessera-slicer -p vectra-cli` (0 failures)
- [ ] **G3** `cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl` (expect `OW=ok` everywhere, exit 0)
- [ ] **G4** `cargo run --release -p vectra-cli --example audit_segments_vs_mesh -- tests/fixtures/3d_benchy.stl` (expect `SEGMENT-VS-MESH: PASS`, exit 0, < 60 s) — CLAIM-036

### 2026-11-01 plan — `docs/development/PLAN_2026-11-01_BROKEN004_DECK.md` (chosen options + deep `kind_at` finding)
- [ ] **T1** `kind_at` gate-1 off-by-one fix (empty `above[0]` = air; gate 2 subsumes empties) — `solid_layers.rs` [P]
- [ ] **T2** unit tests for T1 (air@i+1 → TopSurface, air@i+2 → SolidTop, covered → Sparse, `&[]` → sparse) [P]
- [ ] **T3** loud signal when `default_above` fallback fires — `pipeline.rs` [P]
- [ ] **T4** solid-layer invariant gate (role4≈0, role3≈100% on solid layers, exit 1) via `layer_proof_audit.rs` — depends T1 [P with T3]
- [ ] **T5** BROKEN-001 skirt-first emission order fix — `pipeline.rs`/`adhesion.rs` [P]
- [ ] **T6** BROKEN-002 skirt = bbox-chained union silhouette, no bottom-layer intersection — `adhesion.rs`/`polygon_clipper.rs` [P]
- [ ] **T7** BROKEN-005 stray-line veto at generating pass — `pipeline.rs`/`travel_planner.rs` [P]
- [ ] **T8** verify (full gate in the plan §5) + ledger addendum flipping BROKEN-00x
