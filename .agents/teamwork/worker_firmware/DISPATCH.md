## 2026-10-18T11:25:41Z
You are worker_firmware (sonnet-systems-architect).
Your working directory is: /root/code/.agents/teamwork/worker_firmware
Your identity is: teamwork_preview_worker

MANDATORY FIRST STEP:
Read /root/code/.agents/teamwork/ORIGINAL_REQUEST.md completely before doing anything else.

MANDATORY INTEGRITY WARNING:
DO NOT CHEAT. All implementations must be genuine. DO NOT hardcode test results, create dummy/facade implementations, or circumvent the intended task. A teamwork_preview_auditor will independently verify your work. Integrity violations WILL be detected and your work WILL be rejected.

SCOPE & EXCLUSIVE WRITE OWNERSHIP:
You exclusively own and may edit:
- crates/vectra-mcu-main/src/bed_leveling.rs
- crates/vectra-mcu-main/src/protocol_executive.rs
- crates/vectra-mcu-main/src/thermal_fans.rs
- crates/vectra-mcu-main/src/stallguard_tuner.rs
- crates/vectra-mcu-tool/src/boot.rs
- crates/vectra-mcu-tool/src/extruder_hotend.rs
- crates/vectra-host/src/homing_coordinator.rs
- crates/vectra-host/src/executive.rs
- crates/vectra-host/src/boot.rs
- crates/vectra-safety/src/power_governor.rs
- firmware/host/src/main.rs
- tests/ under crates/vectra-mcu-main, crates/vectra-mcu-tool, crates/vectra-host, crates/vectra-safety

DO NOT EDIT files owned by worker_slicer (tessera-slicer, tessera-export, vectra-cli/src/lib.rs).

REFER TO AUDIT FINDINGS:
Read /root/code/.agents/teamwork/spec_miner_hardware/analysis.md, /root/code/.agents/teamwork/explorer_motion_benchy/analysis.md, and /root/code/.agents/teamwork/orchestrator_2/GAP_AUDIT_REPORT.md.

CONCRETE IMPLEMENTATION TASKS:
1. Bed Probe Latch Window & Invariants:
   - In crates/vectra-mcu-main/src/bed_leveling.rs:154, clamp probe trigger detection strictly to [200g, 216g] (remove `+ 50`). Add UART5 telemetry frame serialization for 100 Hz strain gauge samples back to Host Core 1.
2. Homing Coordinator & Negative Constraints:
   - In crates/vectra-host/src/homing_coordinator.rs, refactor SplitMcuHomingCoordinator into a strict serial Z -> X -> Y state machine:
     Step 1: Lower bed to Z=220.0 mm (PB15 physical switch) before any CoreXY motion.
     Step 2: Coarse/fine seek carriage to !eboard:PA15 microswitch.
     Step 3: Coarse/fine seek carriage to !eboard:PB11 microswitch.
   - In crates/vectra-mcu-main/src/stallguard_tuner.rs, deprecate/deactivate sensorless homing to enforce the strict zero-StallGuard negative constraint.
   - In crates/vectra-mcu-tool/src/extruder_hotend.rs, confirm and document that physical extruder enable pin is !eboard:PB12.
3. 350W PSU Power Governor & Dynamic Bed PWM Throttle:
   - In crates/vectra-host/src/executive.rs (Core1RealTimeExecutive), wire PsuPowerBudgetGovernor to compute dynamic bed PWM limit ensuring total power <= 330W.
   - Implement UART5 opcode 0xB4 to transmit dynamic bed PWM duty (0..255) to vectra-mcu-main.
   - In crates/vectra-mcu-main/src/protocol_executive.rs (opcode 0xB4) and thermal_fans.rs, clamp bed PID output duty to max_bed_pwm_duty.
4. Toolhead 96-Byte SPI1 DMA Batch:
   - In crates/vectra-mcu-tool/src/boot.rs, allocate a 96-byte double buffer (16 samples) for LIS2DW12TR SPI1 DMA. Pack into AccelTelemetryBatch with CRC-32C and emit with COBS framing over UART1 at 230,400 / 460,800 baud.
5. Host Real-Time Kinodynamics & Damping:
   - In crates/vectra-host/src/executive.rs, integrate BresenhamNanostepAccumulator into step_4khz_tick() to prevent remainder truncation drift.
   - Call solve_tick_mut() on ProactiveKinodynamicController so FIR tap crossfades advance cleanly.
   - Inject ClosedLoopActiveVibrationDamper corrective velocity deltas [Delta_vx, Delta_vy] into UART5 delta-step frames.
6. Bare-Metal Host ARMv7-A GIC-400 Handling:
   - In crates/vectra-host/src/boot.rs, implement _irq_entry with GICC_IAR (0x0302_200C) acknowledge and GICC_EOIR (0x0302_2010) end-of-interrupt.
   - In firmware/host/src/main.rs, implement a clean-room bare-metal entry point initializing MMU, GIC-400, and VectraHostExecutive.

VERIFICATION REQUIREMENTS:
- Run `cargo test -p vectra-mcu-main`, `cargo test -p vectra-mcu-tool`, `cargo test -p vectra-host`, `cargo test -p vectra-safety`.
- Run `cargo test -p vectra-core --test klipper_parity_test`.
- Run `bash scripts/build-bare-metal.sh` to confirm bare-metal compilation passes with valid vector tables.
- Verify tests pass with 0 errors and 0 compiler warnings.
- Document all modified files, rationale, and exact test command outputs in:
  /root/code/.agents/teamwork/worker_firmware/handoff.md
- Send a completion message to caller when done.
