# VectraFW & TesseraSlice Completion & Verification Plan

This plan covers the remaining firmware and slicer work required to achieve 100% completion, compilation integrity, and end-to-end verification on the **Flashforge Adventurer 5M (AD5M Non-Pro)** control stack (**VectraFW** `#![no_std]` bare-metal firmware and **TesseraSlice** out-of-core streaming slicer).

---

## 1. Current State Assessment

Based on our codebase audit ([GAP_AUDIT_REPORT.md](file:///root/code/GAP_AUDIT_REPORT.md)), the majority of Slicer and MCU subsystems are implemented and passing unit tests, with one active blocker in the **Host ARMv7-A bare-metal firmware target**:

### Completed & Passing Subsystems
- **TesseraSlice Pipeline (`crates/tessera-slicer`, `crates/tessera-export`)**:
  - 2-pass out-of-core STL ingestion (`BinaryStlStreamParser` in [stl_parser.rs](file:///root/code/crates/tessera-slicer/src/stl_parser.rs) and `IngestVault` in [ingest_vault.rs](file:///root/code/crates/tessera-slicer/src/ingest_vault.rs)) with CAD auto-centering to $(110, 110)\text{ mm}$ and 1,100 Z-bin ($0.20\text{ mm}$) prefix-sum radix indexing.
  - 16-layer rolling ECS `SliceWorld` window with active-layer scoping guards in [brick_stack_plugin.rs](file:///root/code/crates/tessera-slicer/src/brick_stack_plugin.rs) and [aero_thermal.rs](file:///root/code/crates/tessera-slicer/src/aero_thermal.rs).
  - Arachne medial-axis variable-width walls ($w \in [0.25, 0.65]\text{ mm}$) in [pipeline.rs](file:///root/code/crates/tessera-slicer/src/pipeline.rs), analytical 3D TPMS Schwarz Diamond & Gyroid infills in [infill_patterns.rs](file:///root/code/crates/tessera-slicer/src/infill_patterns.rs), and continuous $3.5^\circ$ scarf seams ($4.0\text{ mm}$ overlap) in [scarf_seam.rs](file:///root/code/crates/tessera-slicer/src/scarf_seam.rs).
  - Layer-by-layer streaming export for G-code ([gcode.rs](file:///root/code/crates/tessera-export/src/gcode.rs)), Flashforge `.gx` container with $80 \times 60$ RGB565 thumbnail ([gx.rs](file:///root/code/crates/tessera-export/src/gx.rs)), and indexed `.vir` container ([vir.rs](file:///root/code/crates/tessera-export/src/vir.rs)) within the 16 MB DDR3 swap arena (`0x4500_0000 .. 0x45FF_FFFF`).
- **VectraFW Subsystems (`crates/vectra-mcu-main`, `crates/vectra-mcu-tool`, `crates/vectra-host`, `crates/vectra-safety`)**:
  - Under-bed 4-point piezoresistive strain gauge latch clamped strictly to $[200\text{ g}, 216\text{ g}]$ on `!PB4` ([bed_leveling.rs](file:///root/code/crates/vectra-mcu-main/src/bed_leveling.rs)) with zero nozzle load cells (`HAS_NOZZLE_LOAD_CELL = false`).
  - Strict serial $Z \to X \to Y$ physical microswitch homing (`PB15`, `!eboard:PA15`, `!eboard:PB11`) in [`SplitMcuHomingCoordinator`](file:///root/code/crates/vectra-host/src/homing_coordinator.rs#L36-L167) and permanent StallGuard sensorless homing deactivation ([stallguard_tuner.rs](file:///root/code/crates/vectra-mcu-main/src/stallguard_tuner.rs)).
  - 350W PSU Power Budget Governor enforcing a $330.0\text{W}$ ceiling ([power_governor.rs](file:///root/code/crates/vectra-safety/src/power_governor.rs)) wired to UART5 opcode `0xB4` bed PWM throttling ([thermal_fans.rs](file:///root/code/crates/vectra-mcu-main/src/thermal_fans.rs)).
  - 3.2 kHz `LIS2DW12TR` SPI1 DMA 96-byte (16-sample) batching with CRC-32C and COBS framing ([boot.rs](file:///root/code/crates/vectra-mcu-tool/src/boot.rs)).
  - Core 1 4 kHz real-time step loop with `BresenhamNanostepAccumulator`, `solve_tick_mut()` 20 ms Hann FIR crossfading, and Skyhook active damping velocity injection ([executive.rs](file:///root/code/crates/vectra-host/src/executive.rs)).

### Identified Blockers to Resolve
> [!WARNING]
> **Blocker 1 — Host Bare-Metal Compilation Error (`E0599`)**:
> In [`rust_core0_entry`](file:///root/code/firmware/host/src/main.rs#L153), `host_executive.step_thermal_safety_observer(0, 0.001)` is called directly on `VectraHostExecutive` instead of `host_executive.core0.step_thermal_safety_observer(0, 0.001)`.
>
> **Blocker 2 — Undefined Assembly Symbol (`_svc_handler`) & Missing Target Configuration in `firmware/host`**:
> In [`armv7a_vectors`](file:///root/code/crates/vectra-host/src/boot.rs#L81), the ARMv7-A vector table branches to `b _svc_handler` at offset `0x08`, but `_svc_handler` is never defined in the assembly block. Additionally, `firmware/host` lacks `.cargo/config.toml` to target `armv7a-none-eabihf` with [linker.ld](file:///root/code/crates/vectra-host/linker.ld).
>
> **Blocker 3 — Error Suppression in Build Script**:
> In [build-bare-metal.sh](file:///root/code/scripts/build-bare-metal.sh#L36), `(cd "$REPO_ROOT/firmware/host" && cargo check --release || true)` masks build failures with `|| true` and only runs `cargo check` instead of producing and validating the release binary.

---

## 2. Architecture & Dataflow Overview

```mermaid
flowchart LR
    subgraph Slicer["TesseraSlice (Core 0 / CLI - 16 MB Arena)"]
        STL["Binary STL Stream\n(3D Benchy 11.28 MB)"] --> Ingest["2-Pass IngestVault\nAuto-Center + 1,100 Z-Bins"]
        Ingest --> ECS["16-Layer Rolling ECS\nArachne + TPMS + Scarf Seam"]
        ECS --> Export["Streaming Exporter\n(.gx / .vir / .gcode)"]
    end

    subgraph Host["VectraFW Host (Allwinner T113-S3 ARMv7-A)"]
        Core0["Core 0 Executive\nSafety Gate + Thermal Observer"] -->|Lock-Free SPSC| Core1["Core 1 4kHz Loop\n62-Tap FIR + Skyhook Damper"]
        DSP["HiFi4 DSP\nGoertzel STFT + RLS"] <-->|MSGBOX| Core0
    end

    subgraph MCUs["Cortex-M4F Sub-MCUs (N32G455VEL7)"]
        MainMCU["Mainboard MCU\n40kHz TIM1 Step DMA\nPiezo Bed (!PB4) + Bed PWM (0xB4)"]
        ToolMCU["Toolhead E-Board MCU\nLIS2DW12 3.2kHz SPI1 DMA\nHotend PID + Endstops"]
    end

    Export --> Core0
    Core1 -->|UART5 COBS| MainMCU
    ToolMCU -->|UART1 96B Batch| Core1
```

---

## 3. Step-by-Step Implementation Plan

### Phase 1: Bare-Metal Host Firmware (`armv7a-none-eabihf`) & Build System Remediation
1. **Fix `VectraHostExecutive` Method Resolution**:
   - Update [`rust_core0_entry`](file:///root/code/firmware/host/src/main.rs#L153) in [firmware/host/src/main.rs](file:///root/code/firmware/host/src/main.rs) to invoke `host_executive.core0.step_thermal_safety_observer(0, 0.001)`.
   - Also wire `Core1RealTimeExecutive` into [`rust_core1_entry`](file:///root/code/firmware/host/src/main.rs#L162-L179) so Core 1 has a complete real-time loop ready on bare metal.
2. **Fix ARMv7-A Vector Table Symbol (`_svc_handler`)**:
   - In [`armv7a_vectors`](file:///root/code/crates/vectra-host/src/boot.rs#L75-L156) ([crates/vectra-host/src/boot.rs](file:///root/code/crates/vectra-host/src/boot.rs)), define `_svc_handler:` (returning cleanly via `movs pc, lr` or routing to `_hang`) so the linker resolves all 8 exception vector entries at `0x4000_0000`.
3. **Configure `armv7a-none-eabihf` Target & Linker Script for `firmware/host`**:
   - Create `firmware/host/.cargo/config.toml` configured for `target = "armv7a-none-eabihf"`, `build-std = ["core", "alloc", "compiler_builtins"]`, and linker script `-C link-arg=-T/root/code/crates/vectra-host/linker.ld`.
4. **Harden [scripts/build-bare-metal.sh](file:///root/code/scripts/build-bare-metal.sh)**:
   - Remove `|| true` on line 36 so `set -euo pipefail` strictly fails on any compilation or linking error.
   - Build the full release ELF (`host-firmware`) and extract `host-firmware.bin`, verifying the ARMv7-A exception vector table (8 branch instructions `0xEA......` at `0x4000_0000`) alongside `mainboard-firmware.bin` and `toolhead-firmware.bin`.

### Phase 2: Slicer & Virtual Twin Verification on 3D Benchy
1. **Verify Out-of-Core Slicing & Multi-Format Export**:
   - Run `vectra-cli slice` on [tests/fixtures/3d_benchy.stl](file:///root/code/tests/fixtures/3d_benchy.stl) (225,706 triangles, 11.28 MB) to generate `.gx`, `.vir`, and `.gcode` outputs.
   - Confirm memory footprint stays within the 16 MB DDR3 swap arena (`0x4500_0000 .. 0x45FF_FFFF`), `.gx` contains the $80 \times 60$ RGB565 bitmap preview and `0x58473031` magic header, and `.vir` supports $O(1)$ layer seek with valid CRC-32C.
2. **Verify Closed-Loop Kinodynamic Simulation (`Ad5mVirtualTwin`)**:
   - Execute `vectra-cli test-twin --stl tests/fixtures/3d_benchy.stl` and `vectra-cli shaper-tune` to verify $> 20.0\text{ dB}$ resonant vibration attenuation under 4 kHz Skyhook active damping and $\pm 0.5\text{ Hz}$ modal frequency identification.

### Phase 3: Full Workspace Test Suite & Parity Gate
1. Execute `cargo check --workspace --all-targets` and `cargo test --workspace` — asserting 100% pass rate with 0 errors and 0 compiler warnings.
2. Execute `cargo test -p vectra-core --test klipper_parity_test` — asserting 8/8 AD5M hardware pinout parity checks pass.
3. Execute `cargo test -p vectra-e2e-tests --test test_3d_benchy_pipeline` — asserting end-to-end 3D Benchy slicing, container validation, and Virtual Twin attenuation pass.
4. Execute `bash scripts/build-bare-metal.sh` — asserting exit code 0 and verified binary outputs for Mainboard, Toolhead, and Host targets.
