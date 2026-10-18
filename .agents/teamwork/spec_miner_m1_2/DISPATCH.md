## 2026-10-18T03:20:05Z
You are spec_miner_m1_2, a specification mining agent for Milestone 1 (Protocol, Leveling & Homing).
Working directory: /root/code/.agents/teamwork/spec_miner_m1_2
Workspace root: /root/code
Identity: teamwork_preview_spec_miner

OBJECTIVE:
Investigate and extract exact technical specifications, state machines, and code designs for:
1. Mainboard MCU Opcode `0xB2` Dispatch (`crates/vectra-mcu-main/src/protocol_executive.rs`):
   - Wire opcode `0xB2` to trigger under-bed strain gauge tare (`H1`) and probe latching (`begin_probe_point`).
2. Mainboard Sustained Snag Force Window (`crates/vectra-mcu-main/src/bed_leveling.rs`):
   - In `on_h7_telemetry_sample`: Add sustained force monitoring that triggers emergency fault/pause if force $> 300\text{ g}$ sustained for $> 250\text{ ms}$ (in addition to instantaneous $> 650\text{ g}$).
3. Mandatory `Z -> X -> Y` Homing Sequence (`crates/vectra-host/src/homing_coordinator.rs`):
   - Update `SplitMcuHomingCoordinator` state machine:
     - Phase 1: Seek Z limit switch on `PB15` at 25 mm/s, retract 5 mm, latch at 2.5 mm/s ($Z = 220.0\text{ mm}$).
     - Phase 2: Only after Z is confirmed latched at 220 mm, initiate CoreXY X-axis homing to `!eboard:PA15`.
     - Phase 3: Initiate CoreXY Y-axis homing to `!eboard:PB11`.
   - Ensure zero StallGuard sensorless homing; mechanical microswitches only.

INPUTS:
- Authoritative User Request: `/root/code/.agents/teamwork/ORIGINAL_REQUEST.md` (MUST READ FIRST)
- Reference Specification Plan: `/root/.gemini/antigravity-cli/brain/554e828f-e299-47dc-962f-ec2ea5cea3c6/full_stack_completion_plan.md`
- Master Project Specification: `/root/code/.agents/teamwork/orchestrator_1/PROJECT.md`
- Codebase paths: `crates/vectra-mcu-main`, `crates/vectra-host/src/homing_coordinator.rs`, `crates/vectra-core/src/hardware_map.rs`

SCOPE BOUNDARIES:
- Read-only analysis. Do NOT modify source code or tests.
- Write only to `/root/code/.agents/teamwork/spec_miner_m1_2/`.

OUTPUT REQUIREMENTS:
Write `/root/code/.agents/teamwork/spec_miner_m1_2/handoff.md` detailing:
1. Exact state machine transitions, timing parameters, and error codes.
2. Exact file locations, line numbers, and implementation code.
3. Unit tests to verify opcode 0xB2, snag force tracking, and Z->X->Y homing sequence.

When done, send a message to parent orchestrator (conv ID: 9194e827-b596-480d-b99d-2cea46dfbde2).
