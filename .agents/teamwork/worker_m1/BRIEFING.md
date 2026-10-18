# BRIEFING — 2026-10-18T03:28:00Z

## Mission
Implement Milestone 1: Hardware Vectors & Homing Parity across Mainboard, Toolhead MCU, Host, and Motion crates.

## 🔒 My Identity
- Archetype: teamwork_preview_worker
- Roles: implementer, qa, specialist
- Working directory: /root/code/.agents/teamwork/worker_m1
- Original parent: 9194e827-b596-480d-b99d-2cea46dfbde2
- Milestone: Milestone 1: Hardware Vectors & Homing Parity

## 🔒 Key Constraints
- DO NOT CHEAT: Genuine implementations only, real state and real behavior, no hardcoding test results.
- Exclusive file ownership: Only edit the 13 specified files across vectra-mcu-main, vectra-mcu-tool, vectra-host, and vectra-motion. DO NOT edit tests/ or other crates.
- Verification required: `cargo check --workspace` (0 err, 0 warn), `cargo test --workspace` (100% pass), `cargo test -p vectra-core --test klipper_parity_test` (8/8 pass), `bash scripts/build-bare-metal.sh` (Mainboard & Toolhead bare-metal builds pass).

## Current Parent
- Conversation ID: 9194e827-b596-480d-b99d-2cea46dfbde2
- Updated: 2026-10-18T03:28:00Z

## Task Summary
- **What to build**:
  1. Mainboard & Toolhead Vector Tables & Registers (ExtiRegisterBlock, ToolDma1RegisterBlock, EXTI15_10_IRQHandler, EXTI1_IRQHandler, SPI1_DMA_IRQHandler, SPI1_DMA_RX_BUFFER, vector table slots).
  2. Mainboard Opcode `0xB2` Dispatch in `protocol_executive.rs`.
  3. Mainboard Sustained Snag Force Window (consecutive samples $|F| > 300\text{ g}$ for $> 250\text{ ms}$ / $\ge 26$ samples at 100 Hz triggers `FaultOverload`).
  4. Mandatory `Z -> X -> Y` Homing Sequence in `homing_coordinator.rs`.
  5. Bed Mesh Surface Interpolation (`BedMeshGrid<const N: usize>`, bicubic Hermite spline, $Z_{fade} = 10.0\text{ mm}$).
- **Success criteria**: All checks, tests, bare-metal builds succeed; klipper parity passes; genuine logic.
- **Interface contracts**: `/root/code/.agents/teamwork/orchestrator_1/PROJECT.md`
- **Code layout**: Specified files in crates/

## Key Decisions Made
- [TBD]

## Artifact Index
- `/root/code/.agents/teamwork/worker_m1/DISPATCH.md` — Dispatch instructions
- `/root/code/.agents/teamwork/worker_m1/progress.md` — Heartbeat and progress tracker
- `/root/code/.agents/teamwork/worker_m1/handoff.md` — Final completion report

## Change Tracker
- **Files modified**: [TBD]
- **Build status**: [TBD]
- **Pending issues**: [TBD]

## Quality Status
- **Build/test result**: [TBD]
- **Lint status**: [TBD]
- **Tests added/modified**: [TBD]

## Loaded Skills
- None
