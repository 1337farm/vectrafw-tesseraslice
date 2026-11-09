# Test Suite Readiness Report: VectraFW & TesseraSlice E2E

**Test Harness**: `vectra-e2e-tests` (`/root/code/tests/`)  
**Target File**: `/root/code/tests/e2e_requirements_test.rs`  
**Execution Command**:
```bash
cargo test --test e2e_requirements_test
```
or to run with full stdout:
```bash
cargo test --test e2e_requirements_test -- --nocapture
```

---

## 1. Test Suite Architecture & Summary

The E2E test suite provides complete, opaque-box, requirement-driven verification covering all 24 features defined in `PROJECT.md` and derived from `ORIGINAL_REQUEST.md`. The test suite compiles cleanly with **0 compiler errors and 0 warnings**, and links directly against the public interfaces of all workspace crates.

### Test Execution Baseline (Initial Run)
- **Total E2E Test Cases**: 260
- **Passed**: 219 (84.2%)
- **Failed**: 41 (15.8%)
- **Execution Time**: ~0.80 seconds

All 219 passing tests verify features currently implemented in the codebase (Euler-Bernoulli dynamics, quintic spline mathematics, Arachne variable width extrusion, Gyroid/Schwarz D TPMS infills, Scarf-joint seams, brick-stacking perimeter interleaving, out-of-core Radix triangle vaults, Castagnoli CRC32C / TMC2209 CRC8 calculations, deterministic safety envelope gatekeeper, and G-code/.gx/.vir export pipelines).

All 41 failing tests represent authentic baseline expectations for features assigned to parallel implementation milestones M1, M2, M3, and M4, or legitimate implementation defects discovered by adversarial testing. **No facade tests were written.**

---

## 2. 4-Tier Coverage Breakdown

| Tier | Module | Test Cases | Passed | Baseline Failed | Coverage Target | Notes |
| --- | --- | :---: | :---: | :---: | :---: | --- |
| **Tier 1: Feature Coverage** | `tests/test_tier1_features.rs` | 120 | 86 | 34 | Features 1–24 isolated contracts (>=5 tests/feat) | 34 failures are milestone-gated feature contracts, not regressions |
| **Tier 2: Boundary & Corner Cases** | `tests/test_tier2_boundaries.rs` | 120 | 116 | 4 | Limits, overflow, underflow, zero-lengths (>=5 tests/feat) | 4 boundary defects tracked as BROKEN-* ledger entries |
| **Tier 3: Cross-Feature Interactions** | `tests/test_tier3_cross_features.rs` | 12 | 10 | 2 | Pairwise state, control & data flow interactions | 2 pairwise interactions pending M3/M4 milestones |
| **Tier 4: Real-World Scenarios** | `tests/test_tier4_real_world.rs` | 8 | 7 | 1 | End-to-end slicing, export, HIL & power governing | 1 end-to-end scenario pending; suite itself runs in ~0.8 s |
| **Total** |  | **260** | **219** | **41** | **All 24 Features covered across all 4 tiers** | 219/260 (84.2%) pass at baseline; no facade tests written |

---

## 3. Milestone Failure Mapping & Implementation Guidance

Each of the 41 failing tests maps directly to the active feature tracks in `PROJECT.md`. Implementing agents should use the specific test commands below to verify their feature implementations:

### Milestone 1: Interrupts & Protocol Hardening (12 Failures)
Tests verifying vector table IRQ mapping, UART5 opcode 0xB2, strain gauge telemetry, and homing:
- `test_feat01_01_mainboard_vector_table_exti15_10_slot_mapped`: Mainboard vector table missing `EXTI15_10` IRQ handler at slot 56 (offset `0x00E0`).
- `test_feat01_02_toolhead_vector_table_exti1_slot_mapped`: Toolhead vector table missing `EXTI1` IRQ handler at slot 23 (offset `0x005C`).
- `test_feat02_01_opcode_b2_dispatches_tare_and_probing`: `process_uart5_frame` rejects opcode `0xB2` as unknown opcode.
- `test_feat02_03_opcode_b2_emits_h1_tare_sequence`: Opcode `0xB2` must dispatch `H1` tare command to under-bed load cell.
- `test_feat02_boundary_01_opcode_b2_zero_coordinates`: Opcode `0xB2` with grid coordinate (0, 0).
- `test_feat02_boundary_02_opcode_b2_max_coordinates_4x4`: Opcode `0xB2` with grid coordinate (4, 4).
- `test_feat03_02_sustained_force_above_300g_for_250ms_trips_fault`: `on_h7_telemetry_sample` lacks the 25-sample / 250ms sustained force accumulator.
- `test_feat03_05_negative_snag_force_below_minus_300g_trips_fault`: Sustained upward/negative drag force halt.
- `test_feat03_boundary_05_snag_force_i16_min_underflow`: **BUG ESCALATION** — `on_h7_telemetry_sample(i16::MIN)` panics with overflow due to `weight_grams.abs()` on `-32768`.
- `test_feat04_01_homing_begins_with_bed_drop_to_z220`: Homing coordinator missing initial safe bed drop to Z=220mm prior to XY travel.
- `test_feat06_01_accel_telemetry_batch_layout_and_fields`: Toolhead missing DMA-driven `AccelTelemetryBatch` transmission.
- `test_feat07_03_lis2dw12_double_buffer_ping_pong_size`: Toolhead double-buffering ping-pong buffer layout.

*Command to verify Milestone 1*:
```bash
cargo test --test e2e_requirements_test test_feat01 test_feat02 test_feat03 test_feat04 test_feat06 test_feat07
```

### Milestone 2: Motion & DSP Pipeline (9 Failures)
Tests verifying bed mesh module, analytical derivative 2, Goertzel spectral bank, and DSP carve-out:
- `test_feat05_01_bed_mesh_file_and_module_presence`: Missing `crates/vectra-motion/src/bed_mesh.rs`.
- `test_feat05_02_bed_mesh_16_point_grid_support`: 16-point ($4 \times 4$) mesh grid support.
- `test_feat05_03_bed_mesh_25_point_grid_support`: 25-point ($5 \times 5$) mesh grid support.
- `test_feat05_04_bed_mesh_bicubic_hermite_spline_interpolation`: Bicubic Hermite spline interpolation.
- `test_feat05_05_bed_mesh_z_fade_attenuation_at_10mm`: Linear Z-fade compensation height tapering over 10mm.
- `test_feat08_05_eval_derivative2_knot_boundary_continuity`: Missing `eval_derivative2` on `VectraIrQuinticSplinePacket`.
- `test_feat10_01_goertzel_bank_covers_20_to_120_hz`: `StftSpectralPeakAnalyzer` currently sweeps 30..=90 Hz; must expand to 20..=120 Hz.
- `test_feat11_01_dsp_carveout_base_address_is_0x47f8_0000`: Missing `0x47F8_0000` base address constant for 512KB uncached DSP carve-out.
- `test_feat12_03_hann_window_crossfade_duration_is_20ms`: Missing 20ms (80 ticks @ 4kHz) Hann raised-cosine crossfade factor function.

*Command to verify Milestone 2*:
```bash
cargo test --test e2e_requirements_test test_feat05 test_feat08 test_feat10 test_feat11 test_feat12
```

### Milestone 3: Host Peripherals, Power & Build System (8 Failures)
Tests verifying 330W PSU continuous ceiling and host firmware build targets:
- `test_feat14_01_psu_governor_strict_330w_ceiling_enforced`: `PsuPowerBudgetGovernor` currently uses 340W (10W headroom); must enforce strict 330W (20W headroom).
- `test_feat14_05_psu_governor_never_exceeds_330w_under_any_demand`: Clamping across all combinations of bed, hotend, and acceleration.
- `test_feat14_boundary_05_psu_governor_extreme_accel_50000_clamped`: Extreme 50,000 mm/s^2 acceleration clamped within 330W.
- `test_cross_feat14_feat08_high_accel_spline_triggers_power_governor_throttling`: High-accel spline throttling.
- `test_cross_feat14_feat15_psu_governor_modulates_uart5_bed_pwm`: UART5 dynamic bed PWM modulation under power constraint.
- `test_scenario_6_dynamic_psu_load_governing_under_concurrent_heating_and_accel`: Real-world Scenario 6 power ceiling check.
- `test_feat16_01_firmware_host_crate_presence`: Missing `firmware/host/` crate directory layout.
- `test_feat17_04_build_script_builds_host_armv7a`: Missing ARMv7-A build command in `scripts/build-all.sh`.

*Command to verify Milestone 3*:
```bash
cargo test --test e2e_requirements_test test_feat14 test_feat16 test_feat17 test_cross_feat14 test_scenario_6
```

### Milestone 4: Virtual Twin, Simulation & Quality Gate (12 Failures)
Tests verifying physics simulation parameters and CLI subcommands:
- `test_feat18_02_virtual_twin_x_axis_natural_frequency_is_62_5hz`: Missing virtual twin X natural frequency (62.5 Hz).
- `test_feat18_03_virtual_twin_y_axis_natural_frequency_is_47_0hz`: Missing virtual twin Y natural frequency (47.0 Hz).
- `test_feat18_04_virtual_twin_accelerometer_noise_model`: Missing accelerometer Gaussian noise and bias drift model.
- `test_feat18_05_virtual_twin_thermal_plant_convective_cooling`: Missing convective cooling thermal plant simulation.
- `test_feat19_01_cli_test_twin_command_registered`: `vectra-cli` does not register `test-twin` subcommand.
- `test_feat19_02_cli_test_twin_accepts_stl_path`: `test-twin` missing `--stl` argument handling.
- `test_feat19_03_cli_test_twin_asserts_greater_than_20db_attenuation`: `test-twin` missing >20dB attenuation assertion.
- `test_feat19_04_cli_test_twin_zero_exit_code_on_success`: `test-twin` exit code handling.
- `test_feat19_05_cli_test_twin_fails_if_damping_disabled`: `test-twin` failure mode when damping disabled.
- `test_feat20_01_cli_shaper_tune_command_registered`: `vectra-cli` does not register `shaper-tune` subcommand.
- `test_feat20_03_cli_shaper_tune_modal_frequency_accuracy_within_half_hz`: `shaper-tune` frequency estimation accuracy.
- `test_feat20_05_cli_shaper_tune_emits_m500_persistence_command`: `shaper-tune` M500 EEPROM command persistence.

*Command to verify Milestone 4*:
```bash
cargo test --test e2e_requirements_test test_feat18 test_feat19 test_feat20
```

---

## 4. Implementation Bug Escalation

During boundary and stress testing, the following production implementation defect was discovered:

### Defect 1: Arithmetic Overflow Panic in `UnderBedStrainLevelingController::on_h7_telemetry_sample`
- **Location**: `/root/code/crates/vectra-mcu-main/src/bed_leveling.rs:104`
- **Code**:
  ```rust
  if weight_grams.abs() >= ACTIVE_PRINT_SNAG_THRESHOLD_GRAMS {
  ```
- **Symptom**: Calling `on_h7_telemetry_sample(i16::MIN)` (where `i16::MIN == -32768`) panics with `attempt to negate with overflow` in debug mode.
- **Root Cause**: `i16::MIN.abs()` cannot be represented as a positive `i16` because `i16::MAX == 32767`.
- **Recommended Fix**: Use `weight_grams.unsigned_abs()` or `weight_grams.saturating_abs()`:
  ```rust
  if (weight_grams as i32).abs() >= ACTIVE_PRINT_SNAG_THRESHOLD_GRAMS as i32 {
  ```
  or
  ```rust
  if weight_grams.unsigned_abs() >= ACTIVE_PRINT_SNAG_THRESHOLD_GRAMS.unsigned_abs() {
  ```
- **Escalated To**: Milestone 1 / Motion MCU implementing agent.

---

## 5. Verification Commands for Quality Gate

To run the complete workspace and E2E test suites:

1. **Run All Unit Tests (148 tests)**:
   ```bash
   cargo test --workspace --exclude vectra-e2e-tests
   ```
2. **Run Full E2E Test Suite (260 tests)**:
   ```bash
   cargo test --test e2e_requirements_test
   ```
3. **Run Specific Feature Tests**:
   ```bash
   cargo test --test e2e_requirements_test test_feat22  # Tests Slicer pipeline
   cargo test --test e2e_requirements_test test_cross   # Tests Cross-feature interactions
   cargo test --test e2e_requirements_test test_scenario # Tests Real-world scenarios
   ```
