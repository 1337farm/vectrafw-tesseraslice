# Phase 2 Backlog — Gaps Found After Phase 1 (550/550) Completion

Evidence-based audit (grep + code review, 2026-10-17). Phase 1 delivered library-level
completeness; Phase 2 closes the gap between "tested libraries" and "a printer that prints".

## Audit findings
- `tessera-slicer` pipeline has **no** skirt/brim/raft, ironing, bridging, travel planning,
  retraction/combing, adaptive layer height, fuzzy skin, or cross-layer top/bottom solid detection.
- **No G-code / `.gx` writer**, no print-time / filament estimate, no indexed `.vir` container
  (needed for PLR seek). `vectra-cli slice` only dumps a flat packet stream.
- **No bare-metal entry points**: no vector tables, reset handlers, `memory.x`, `.cargo/config.toml`
  or cargo targets for `thumbv7em-none-eabihf` (N32G455) / `armv7a-none-eabihf` (T113-S3).
  Crates are host-testable libraries only.
- Resonance sweep (`vectra-mcu-tool`) is **not wired** to the shaper bank (`vectra-motion`):
  no automatic best-shaper selection / hot-swap.
- No pressure-advance or flow-rate calibration generators; no persistent settings store (`M500`).
- `vectra-host` has no OTA updater (bundle is produced but never consumed), no event/crash log,
  no `M486` exclude-object, no job state machine tying pause/resume/cancel to PLR.

## Workstreams (disjoint file ownership)

### WS-A `tessera-slicer` — print-quality passes  (owner: opus-systems-architect)
- [x] A1 `adhesion.rs`: skirt, brim (N loops, mouse-ear aware), raft (base/interface/surface)
- [x] A2 `solid_layers.rs`: cross-layer top/bottom skin detection (N solid layers above/below via contour diff)
- [x] A3 `bridging.rs`: bridge detection over unsupported regions, directional anchored bridge lines, slow/high-fan flag
- [x] A4 `ironing.rs`: top-surface low-flow ironing passes
- [x] A5 `travel_planner.rs`: nearest-neighbour + 2-opt ordering, retract-on-travel threshold, combing inside perimeters, wipe-on-retract, Z-hop policy
- [x] A6 `adaptive_layers.rs`: curvature/slope driven variable layer height (0.08–0.28 mm, nozzle-limited)
- [x] A7 `fuzzy_skin.rs`: deterministic seeded outer-wall jitter
- [x] A8 wire A1–A7 into `pipeline.rs`; extend `SynthesizedSliceProfile` toggles; unit tests

### WS-B `tessera-export` (NEW crate) — output formats & estimation  (owner: pro)
- [x] B1 `gcode_writer.rs`: Flashforge/Orca-compatible G-code emitter from bead streams (header, M104/M140/M106, G1 E, layer comments)
- [x] B2 `gx_header.rs`: Flashforge `.gx` header (`xgcode 1.0`, bed/temp/time/filament fields) + bitmap thumbnail slot
- [x] B3 `estimator.rs`: print time (trapezoid+accel aware) and filament length/mass/cost
- [x] B4 `vir_container.rs`: indexed `.vir` container (header, per-layer offset table, CRC) enabling PLR seek
- [x] B5 `gcode_to_beads` round-trip test against `gcode_parser`
- [x] B6 add to workspace; unit tests

### WS-C `vectra-mcu-main` / `vectra-mcu-tool` — bare-metal bring-up  (owner: flash)
- [x] C1 Cortex-M4 vector tables + reset handlers (`#[cfg(target_arch = "arm")]`-gated so host tests keep passing)
- [x] C2 `memory.x` for N32G455 app slot (0x0800_A000.. 512 KB, SRAM 0x2000_0000 144 KB) per MCU
- [x] C3 `.cargo/config.toml` target aliases + `build-bare-metal.sh`
- [x] C4 `settings_store.rs`: wear-leveled flash page journal for M500/M501/M502 (CRC32C, generation counter)
- [x] C5 StallGuard sensorless-homing tuner (`SGTHRS`, `TCOOLTHRS`) for TMC2209
- [x] C6 unit tests

### WS-D `vectra-motion` / `vectra-safety` — control loops  (owner: pro)
- [x] D1 `shaper_autotune.rs`: pick best shaper from sweep (f_n, zeta) by residual vibration vs smoothing score; hot-swap FIR
- [x] D2 `pa_calibration.rs`: pressure-advance tower/line generator + fit from measured corner bulge
- [x] D3 `flow_calibration.rs`: extrusion multiplier estimator from measured wall thickness
- [x] D4 `safety` thermal runaway: heating-rate watchdog (min °C/s while heating), bed/hotend max-error hysteresis, self-test routine
- [x] D5 unit tests

### WS-E `vectra-host` — job lifecycle  (owner: flash)
- [x] E1 `ota_update.rs`: parse firmware bundle, verify CRC32C + eGON checksum, A/B slot selection, rollback flag
- [x] E2 `event_log.rs`: fixed-size ring crash/event log with severity + timestamps, eMMC flush
- [x] E3 `job_manager.rs`: Idle/Heating/Printing/Paused/Cancelling/Recovering state machine bound to PLR journal
- [x] E4 `M486` exclude-object support in Flashforge/Moonraker handlers
- [x] E5 unit tests

### Integration (orchestrator)
- [x] I1 Cross-compile check for `thumbv7em-none-eabihf` / `armv7a-none-eabihf` (build-std)
- [x] I2 `vectra-cli`: `slice --gcode`, `--gx`, `estimate`, `ota-verify`; demo shows Phase 2 metrics
- [x] I3 Full `cargo test --workspace`, zero warnings
