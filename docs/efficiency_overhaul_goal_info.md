# Efficiency Overhaul — Goal Info Reference (end-to-end, firmware → slicer)

## 1. Mission statement

Comprehensive end-to-end efficiency overhaul spanning the embedded firmware on
the printer controller (mainboard/toolhead MCUs, host SoC) through the host
slicer software (tessera-slicer / vectra-cli) and the web viewer. Objectives:
eliminate computational waste, reduce complexity, increase execution speed,
lower CPU utilization, and minimize RAM and overall memory footprint — while
strictly preserving functional correctness and operational safety. No change may
alter user-visible slicing results beyond accepted tolerances, and no change may
weaken any safety mechanism.

## 2. LEAN method: value stream mapping

Apply LEAN value stream mapping to (a) slicing pipeline workflows (ingest →
slice → walls/infill/supports → order → export → preview) and (b) firmware
runtime workflows (ISR → parse → plan → step/thermal → report). Classify every
operation as value-adding (improves print quality, speed, reliability, usability)
or waste. Waste categories to eliminate:

1. Overprocessing (computing what is never used)
2. Latency / blocking waits (polling where event-driven design is viable)
3. Redundant computation (recomputed contours, repeated scans)
4. Superfluous data retention (whole-model contour retention, lingering
   intermediate geometry, redundant mesh representations)
5. Unnecessary copying (clone-heavy passes, double buffering without need)
6. Excessive branching (per-vertex re-checks that a prefilter removes)
7. Duplicated logic across modules
8. Unused branches / dead code / overgeneral abstractions / oversized interfaces
9. Oversized buffers, bloated queues, redundant caching, verbose logging in hot
   paths, compiled-in unreferenced features, heavy dependencies, inefficient
   container abstractions

Preferred replacements: stream processing, in-place computation, fixed-point
arithmetic where appropriate on MCUs, compact data structures (tighter int
widths), contiguous memory pools, lazy loading, on-demand evaluation, spatial
indexing (grids/bands) instead of linear scans, lower-complexity algorithms with
equivalent output quality.

## 3. Firmware review scope (one subsection per area)

### 3.1 Main loop scheduling and ISR handling
Review `firmware/{host,mainboard,toolhead}/src/main.rs` loop pacing (wfi vs
timer), IRQ handler prologue/epilogue cost in
`crates/vectra-mcu-*/src/boot.rs`, `vectra-host/src/interrupts.rs`. Remove
polling loops that can be event-driven; keep deterministic ISR latency.

### 3.2 Motion planning, lookahead, stepper timing, pulse generation
`crates/vectra-motion/src/lookahead_planner.rs` (trapezoid solve, dense m×m
matrix — replace with banded storage), `proactive_controller.rs`,
`vibration_control.rs`, `spatially_varying_shaper.rs`, `vfa_compensator.rs`,
`crates/vectra-mcu-main/src/step_dma.rs` / `step_compression.rs` (DMA buffer
wiring, CCR values), `spline_evaluator.rs` (per-tick 4 kHz path).

### 3.3 Kinematics transformations
CoreXY forward/inverse transforms in `vectra-motion/src/lib.rs`; fixed-point
Q16.16 in `vectra-core/src/fixed_point.rs`; reduce redundant evaluations.

### 3.4 Thermal regulation (PID loops), fan operation, bed leveling, geometric compensation
`vectra-safety/src/{thermal_observer,thermal_runaway,pid_autotune}.rs`,
`vectra-mcu-tool/src/extruder_hotend.rs`, `vectra-motion/src/bed_mesh.rs`.
Preserve thermal runaway and ceiling behavior exactly.

### 3.5 Endstop and sensor processing
`vectra-mcu-tool/src/lis2dw12.rs` (accel DMA ping-pong), homing coordinator
(`vectra-host/src/homing_coordinator.rs`), `vectra-core/src/cobs_wire.rs`.

### 3.6 Display management and storage peripheral access
`vectra-host/src/ui_engine.rs`, `filesystem.rs` (VslabDiskRing), `peripherals.rs`
(eMMC/SMHC init), `ota_update.rs`.

### 3.7 Serial / USB / network communication protocols
`vectra-host/src/network_stack.rs` (TCP :8899), `api_server.rs` (REST),
`vectra-mcu-main/src/protocol_executive.rs` (UART5), USB MSC
(`vectra-drivers/src/usb_msc.rs`).

### 3.8 Command parsing and G-code execution pipeline
`vectra-host/src/executive.rs`, G-code flavor generation in vectra-cli.

### 3.9 Error recovery, logging
PLR journal (`vectra-safety/src/plr_journal.rs`), panic handlers
(`firmware/*/src/main.rs`), `tracing` usage; trim verbose logging buffers on
hot paths.

### 3.10 Allocation policies, buffers, queues, stack utilization
Bump allocators in `firmware/*/src/main.rs` (never free — bound or free-list),
SPSC ring `vectra-host/src/ipc.rs`, `ecs_world.rs` 16 MB sliding window in the
slicer, `work_intake` queue.

## 4. Slicer review scope (one subsection per area)

### 4.1 3D model ingestion, mesh validation, topological repair
`vectra-cli/src/lib.rs` STL/3MF ingest, `tessera-slicer/src/{stl_parser,threemf_parser,ingest_vault}.rs`.

### 4.2 Slicing plane calculation, variable layer height management
`mesh_slicer.rs` sweep horizon, `adaptive_layers.rs`, layer-count formula.

### 4.3 Perimeter and wall generation
`polygon_clipper.rs` (offsetting, multiwall, hairpin removal), `wall_solid_bond.rs`, `variable_width.rs`.

### 4.4 Infill pattern synthesis
`infill_patterns.rs`, `gyroid_infill.rs`, `solid_layers.rs`.

### 4.5 Support structures, brim, raft
`overhang_support.rs`, `adhesion.rs`, `bridging.rs`.

### 4.6 Seam placement strategies
`seam_placement.rs`, `scarf_seam.rs`.

### 4.7 Travel move optimization and retraction planning
`travel_planner.rs` (nearest-neighbour, 2-opt), `purge_ooze.rs`.

### 4.8 Cooling, acceleration, speed, material profiles
`aero_thermal.rs`, `intent_solver.rs`, `first_layer_rheology.rs`, profile
handling in `vectra-cli`.

### 4.9 Configuration management
Profiles, intent solver, GBNF SLM compiler (`slm_gbnf_compiler.rs`).

### 4.10 G-code flavor generation and .vir export
`vectra-cli` writers, `tessera-export` (vir_container), viewer export.

### 4.11 Toolpath preview rendering
`viewer/main.js`, `tessera-render`, `vectra-layer-viz` (wgpu/wasm).

### 4.12 Background processing, multithreading, caching
`pipeline.rs` sliding window, `watch_rebuild.py`, caching in viewer.

### 4.13 Architectural decoupling of UI from compute engine
Viewer ↔ serve.py API boundary; keep the compute engine headless-testable.

## 5. Memory overhead objectives

1. Establish empirical baselines: firmware runtime RAM + flash per target;
   slicer peak working set across model load → slice → preview → export phases.
2. Drive total persistent/peak footprint from the current baseline near 18 MB
   down to a **mandatory target below 5 MB**, with an aggressive **stretch goal
   near 2 MB** wherever achievable without loss of stability, precision, or
   compatibility.
3. Waste targets: oversized static buffers, bloated queues, redundant mesh
   representations, lingering intermediate geometry, verbose logging buffers,
   default-compiled unreferenced features, heavy external dependencies,
   inefficient container abstractions.
4. Current measured ship set (2026-11-11, after release `strip=true`):
   release vectra-cli 0.92 MB + wasm pkg 0.67 MB + vendored three.js 2.18 MB +
   firmware bins 0.02 MB ≈ **3.79 MB** (already under 5 MB); stretch ≈ 2 MB via
   `opt-level="s"`, `wasm-opt -Oz`, three.js used-subset, further slicer
   streaming.

## 6. CPU utilization and execution speed objectives

1. Benchmark slicing duration across small + medium + large models (cube,
   benchy, 11-model standard set).
2. Profile firmware main-loop timing, interrupt latency, planner throughput.
3. Optimization actions: algorithmic complexity reduction, elimination of
   nested loops with high constant factors, refined spatial indexing,
   accelerated polygon clipping/intersection, streamlined path ordering,
   minimized string parsing, reduced FP ops in MCU hot paths, consolidation of
   redundant evaluations, early-exit branching, deliberate precompute vs
   on-the-fly balance; deterministic real-time execution on firmware paths.

## 7. Safety and operational correctness — inviolable constraints

Forbidden: any change causing motion discrepancy, missed steps, thermal runaway
hazard, watchdog reset, stack overflow, heap exhaustion/fragmentation failure,
data race, deadlock, G-code fidelity loss, dimensional inaccuracy, or unhandled
exception on edge-case input. Firmware critical paths must keep deterministic
timing; slicer outputs must be bit-level or geometrically equivalent unless an
intentional, documented, benchmarked, validated enhancement. Keep bounds
checking and deterministic fallback under resource constraints.

## 8. Edge cases requiring explicit handling (graceful degradation + clear errors)

Exceptionally large meshes / high polygon counts; degenerate and non-manifold
geometry; empty layers, ultra-thin features, ultra-low layer heights, single
layer prints; async pause/resume/power-loss recovery; communication dropout and
malformed G-code; out-of-memory and buffer saturation; thermal anomaly and
sensor noise; concurrent slicing during active preview rendering. No crash,
deadlock, leak, or corrupted output on malformed input.

## 9. Required deliverables

1. Before/after benchmarks: peak RAM, average RAM, firmware loop latency,
   interrupt execution duration, slicer wall-clock, CPU utilization profiles,
   compiled binary footprint, output fidelity.
2. Exhaustive subsystem-organized changelog: reviewed codebases, identified
   bottlenecks, implemented modifications, safety justifications, verification
   suites.
3. Automated regression suites: motion accuracy, thermal stability, slicing
   determinism, memory bounds, sustained soak + stress tests on extensive
   datasets.
4. Reproducibility: methodology, test models, configurations, compiler versions,
   hardware targets documented.

## 10. Definition of completion

Complete only when: all pipeline source has been inspected; LEAN waste
elimination is realized; slicer and firmware metrics show quantifiable
improvement; peak memory is reduced from near 18 MB toward the sub-5 MB
threshold with documented effort toward near 2 MB where safe; no functional
regression remains; all safety protocols pass; benchmarks are reproducible;
residual risks and future optimization vectors are articulated.
