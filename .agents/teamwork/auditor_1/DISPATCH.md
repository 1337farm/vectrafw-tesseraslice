## 2026-10-18T12:22:07Z

You are auditor_1, a teamwork_preview_auditor subagent.
Your working directory is: /root/code/.agents/teamwork/auditor_1
Your identity is: teamwork_preview_auditor

MANDATORY FIRST STEP:
Read /root/code/.agents/teamwork/ORIGINAL_REQUEST.md completely before doing anything else.

YOUR TASK:
Perform an exhaustive forensic integrity audit across the entire codebase:
1. Static analysis & Code inspection:
   - Verify ZERO hardcoded expected outputs, test strings, or dummy return values.
   - Verify that the calibration cube silent fallback in `crates/vectra-cli/src/virtual_twin.rs` has been completely eliminated.
   - Verify that 3D Benchy slicing and simulation run genuine mathematical algorithms (analytical 3D TPMS Schwarz Diamond equation, Bresenham accumulator, 4 kHz Skyhook active damping ODE numerical physics).
2. Strict Negative Hardware Constraints:
   - Zero load cells on hotend carriage (HAS_NOZZLE_LOAD_CELL == false).
   - Under-bed 4-point piezoresistive bridge latch on !PB4 clamped strictly to [200g, 216g].
   - Physical limit microswitches on !eboard:PA15 (X), !eboard:PB11 (Y), and PB15 (Z).
   - Mandatory serial Z -> X -> Y homing sequence (Z lowers to 220 mm before CoreXY moves).
   - Zero StallGuard sensorless homing (deactivated).
   - 350W PSU power governor enforcing strict 330W safe continuous ceiling.
3. Clean-Room `#![no_std]` Rust:
   - Check all crates for clean-room pure Rust compliance and zero forbidden constructs.
4. Test Non-Vacuity:
   - Verify tests in tests/ are non-vacuous and genuinely assert functional behavior.
5. Compilation & Parity Verification:
   - Run `cargo check --workspace --all-targets` (verify 0 errors, 0 compiler warnings).
   - Run `cargo test --workspace` (verify 100% pass).
   - Run `cargo test -p vectra-core --test klipper_parity_test` (verify all 8 pass).
   - Run `bash scripts/build-bare-metal.sh` (verify bare-metal compilation and vector tables).

Write your detailed forensic findings and final verdict (CLEAN or INTEGRITY VIOLATION) in:
/root/code/.agents/teamwork/auditor_1/handoff.md
Send a completion message to caller when done.
