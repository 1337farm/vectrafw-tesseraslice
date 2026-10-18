# BRIEFING — 2026-10-18T03:18:00Z

## Mission
Comprehensive read-only survey of VectraFW bare-metal firmware and hardware subsystems for Flashforge AD5M target.

## 🔒 My Identity
- Archetype: explorer
- Roles: investigation, survey, synthesis
- Working directory: /root/code/.agents/teamwork/explorer_survey_1
- Original parent: 9194e827-b596-480d-b99d-2cea46dfbde2
- Milestone: milestone_1_survey

## 🔒 Key Constraints
- Read-only investigation — do NOT implement
- Write files ONLY inside working directory `/root/code/.agents/teamwork/explorer_survey_1/`
- Parity with klipper references and Flashforge AD5M hardware specifications

## Current Parent
- Conversation ID: 9194e827-b596-480d-b99d-2cea46dfbde2
- Updated: 2026-10-18T03:18:00Z

## Investigation State
- **Explored paths**:
  - `crates/vectra-core`: `hardware_map.rs`, `cobs_wire.rs`, `vectra_ir.rs`, `tests/klipper_parity_test.rs`
  - `crates/vectra-mcu-main`: `boot.rs`, `interrupts.rs`, `protocol_executive.rs`, `bed_leveling.rs`, `tmc2209.rs`, `stallguard_tuner.rs`, `link.x`
  - `crates/vectra-mcu-tool`: `boot.rs`, `lis2dw12.rs`, `interrupts.rs`, `tool_executive.rs`, `link.x`
  - `crates/vectra-host`: `boot.rs`, `interrupts.rs`, `executive.rs`, `homing_coordinator.rs`, `dsp_msgbox.rs`, `linker.ld`
  - `crates/vectra-motion`: `vibration_control.rs`, `shaper_autotune.rs`, `proactive_controller.rs`
  - `firmware/`: `firmware/mainboard`, `firmware/toolhead`, verified lack of `firmware/host`
  - `scripts/build-bare-metal.sh`
- **Key findings**:
  - Baseline tests (`cargo test --workspace`) and bare-metal Cortex-M4 build pass 100% with 0 warnings.
  - Klipper parity is 100% verified across 8 automated tests.
  - Mainboard vector table is missing `EXTI15_10` (PB14/PB15). Toolhead vector table is missing `EXTI1` (PA1).
  - Accelerometer pipeline has 8-byte frame but lacks 16-sample (96-byte) `AccelTelemetryBatch`, CRC-32C, DMA ping-pong, and COBS streaming.
  - Homing coordinator only homes X/Y; missing mandatory Z -> X -> Y sequence to drop bed to Z=220 mm before CoreXY movement.
  - Standalone `firmware/host` crate for `armv7a-none-eabihf` does not yet exist.
- **Unexplored areas**: None within the assigned focus areas; survey is complete.

## Key Decisions Made
- Confirmed full toolchain availability for both `thumbv7em-none-eabihf` and `armv7a-none-eabihf`.
- Documented exact file paths, line numbers, and proposed milestone assignment in `handoff.md`.

## Artifact Index
- `/root/code/.agents/teamwork/explorer_survey_1/DISPATCH.md` — Initial task dispatch
- `/root/code/.agents/teamwork/explorer_survey_1/progress.md` — Liveness and execution progress
- `/root/code/.agents/teamwork/explorer_survey_1/handoff.md` — Comprehensive survey report
