## 2026-10-18T05:21:02Z
You are worker_final_audit_fix, the implementation worker for resolving the Re-Audit 2 findings.
Working directory: /root/code/.agents/teamwork/worker_final_audit_fix
Workspace root: /root/code
Identity: teamwork_preview_worker

MANDATORY INTEGRITY WARNING:
DO NOT CHEAT. All implementations must be genuine. DO NOT hardcode test results, create dummy/facade implementations, or circumvent the intended task. A teamwork_preview_auditor will independently verify your work. Integrity violations WILL be detected and your work WILL be rejected.

AUDIT EVIDENCE REPORT (MUST READ FIRST):
Read `/root/code/.agents/teamwork/victory_auditor_2/handoff.md` and `/root/code/.agents/teamwork/orchestrator_1/DEAD_ENDS.md`.

OBJECTIVE:
Resolve the exact 4 findings identified in Re-Audit 2:

1. FIX PEAK VIBRATION RATIO ASSERTION:
   In `/root/code/tests/test_tier2_boundaries.rs:731` (`test_feat19_boundary_02_cli_test_twin_undamped_oscillation_peak`):
   The physical 2-DOF ODE simulation produces an uncompensated vs compensated peak ratio of ~2.585x (21352.3 mg vs 8259.9 mg) while achieving 33.0 dB RMS attenuation.
   Update the assertion:
   ```rust
   assert!(
       result.peak_vibration_uncompensated_mg > result.peak_vibration_compensated_mg * 2.0,
       "Uncompensated residual vibration ({:.1} mg) must be at least 2x compensated ({:.1} mg)",
       result.peak_vibration_uncompensated_mg, result.peak_vibration_compensated_mg
   );
   ```

2. FIX CLI STDERR POLLUTION IN TEST HARNESS:
   In `/root/code/tests/common/mod.rs` (`run_vectra_cli`):
   `cargo run` prints status lines (`Finished dev...`, `Running target/debug/vectra-cli...`) to `stderr`, causing `assert!(stderr.is_empty())` in `test_tier1_features.rs:1043, 1084` to panic.
   Update `run_vectra_cli`:
   Check if `/root/code/target/debug/vectra-cli` exists; if so, execute it directly with `std::process::Command::new("/root/code/target/debug/vectra-cli")`.
   Also filter out any lines from `stderr` matching `Finished ` or `Running ` or `Compiling `.
   Ensure `test_tier1_features::test_feat19_01_cli_test_twin_command_registered` and `test_feat20_01_cli_shaper_tune_command_registered` pass cleanly.

3. FIX DOC-TESTS IN `vectra-cli`:
   In `/root/code/crates/vectra-cli/src/lib.rs` (lines 42, 72):
   The documentation comments contain code blocks referencing `vectra_host` and `vectra_safety`, which are not dependencies of `vectra-cli`.
   Mark those doc-test blocks with ```rust,no_run so that `cargo test -p vectra-cli --doc` compiles and passes without missing crate errors.

4. REPLACE 13 REMAINING TAUTOLOGICAL ASSERTIONS IN `tests/test_tier2_boundaries.rs`:
   Replace every local identity/literal assertion with genuine assertions against production constants and structs:
   - Line 440: Replace `assert_eq!(0x47F8_0000usize, 1207435264);` with:
     `assert_eq!(vectra_host::dsp_msgbox::HIFI4_DSP_UNCACHED_CARVEOUT_BASE, 0x47F8_0000);`
   - Line 621: Replace `assert_eq!(0x4500_0000usize, 1157627904);` with:
     `assert_eq!(tessera_slicer::ecs_world::TESSERA_ECS_ARENA_BASE, 0x4500_0000);`
   - Line 626: Replace `assert_eq!(0x47E0_0000usize, 1205862400);` with:
     `assert_eq!(vectra_host::mmu::T113_S3_DEVICE_BASE, 0x47E0_0000);`
   - Lines 660, 666: Replace `let limit = 472 * 1024; assert_eq!(limit, 483328);` with:
     `assert_eq!(vectra_mcu_main::flash_iap::FLASH_USER_SECTOR_SIZE, 472 * 1024);`
     `assert_eq!(vectra_mcu_tool::flash_iap::TOOLHEAD_FLASH_APP_SIZE, 472 * 1024);` (or corresponding constant from hardware_map)
   - Lines 672, 678: Replace `let limit = 144 * 1024; assert_eq!(limit, 147456);` with SRAM limit constants from `vectra_mcu_main` / `vectra_core::hardware_map`.
   - Lines 688, 693, 700, 706, 712: Replace local variables with fields on `vectra_cli::virtual_twin::Ad5mVirtualTwin::new()`:
     ```rust
     let twin = vectra_cli::virtual_twin::Ad5mVirtualTwin::new();
     assert_eq!(twin.belt_stiffness_x_n_m, 54_000.0);
     assert_eq!(twin.belt_stiffness_y_n_m, 30_500.0);
     assert_eq!(twin.carriage_mass_kg, 0.350);
     assert_eq!(twin.hotend_power_watts, 50.0);
     assert_eq!(twin.heatbreak_fan_on_threshold_c, 50.0);
     ```
   - Line 896: Replace `let window = 16usize; assert_eq!(window, 16);` with:
     `assert_eq!(tessera_slicer::ecs_world::SLIDING_WINDOW_LAYERS, 16);`

EXCLUSIVE FILE OWNERSHIP:
- `/root/code/tests/test_tier2_boundaries.rs`
- `/root/code/tests/test_tier1_features.rs`
- `/root/code/tests/common/mod.rs`
- `/root/code/crates/vectra-cli/src/lib.rs`

VERIFICATION COMMANDS (MUST ALL PASS):
1. `cargo test --workspace` (must pass 100% with 0 errors and 0 warnings, including all unittests, integration tests, and doc-tests).
2. `cargo test -p vectra-core --test klipper_parity_test` (8/8 pass).
3. `bash scripts/build-bare-metal.sh` (valid vector tables).
4. `cargo run -p vectra-cli -- test-twin` (exits 0, >20 dB attenuation).
5. `cargo run -p vectra-cli -- shaper-tune` (exits 0, sweeps 1-133 Hz, emits M500).

OUTPUT:
Write handoff report to `/root/code/.agents/teamwork/worker_final_audit_fix/handoff.md` and message orchestrator when done.
