# Test Infrastructure Specification: VectraFW & TesseraSlice E2E Test Suite

**Target Platform**: Flashforge Adventurer 5M (AD5M Non-Pro)  
**Execution Environment**: Ubuntu Linux / ARMv7-A & Cortex-M4F Emulation  
**Test Suite Path**: `/root/code/tests/`  
**Test Harness Package**: `vectra-e2e-tests` (`/root/code/tests/Cargo.toml`)  
**Primary Test Target**: `cargo test --test e2e_requirements_test`

---

## 1. Architecture & 4-Tier Test Methodology

The E2E test suite adheres to a strict 4-Tier opaque-box verification methodology covering all 24 features cataloged in `PROJECT.md` and derived from `ORIGINAL_REQUEST.md`. Every test is self-contained, deterministic, and independently verifiable.

```
+-----------------------------------------------------------------------------------+
|                         E2E TEST HARNESS ARCHITECTURE                             |
+-----------------------------------------------------------------------------------+
|                                                                                   |
|  [Tier 1: Feature Coverage]               [Tier 2: Boundary & Corner Cases]       |
|  - >=5 isolated tests per feature         - >=5 boundary/limit tests per feature  |
|  - 24 features x 5 = 120 test cases       - 24 features x 5 = 120 test cases      |
|  - Pure contract validation               - Overflow, underflow, NaN, zero limits |
|                                                                                   |
|  [Tier 3: Cross-Feature Combinations]     [Tier 4: Real-World Scenarios]          |
|  - Pairwise state & control interactions  - Full end-to-end print workflows       |
|  - Homing + Bed Mesh + Steppers           - STL Ingestion -> Slicing -> Export   |
|  - Telemetry + Shaper + Skyhook           - Closed-loop Virtual Twin Simulation   |
|  - Power Governor + Bed PWM + Accel       - Automated Calibration & M500 Save     |
|                                                                                   |
+-----------------------------------------------------------------------------------+
```

### Tier Definitions
1. **Tier 1: Feature Coverage (Isolated Verification)**:
   - Validates the primary nominal behavior (happy path) for each of the 24 features in isolation.
   - Strictly verifies interface contracts: packet layouts, CRC digests, state transitions, and return types.
   - Enforces a minimum of 5 distinct test cases per feature (120 test cases).

2. **Tier 2: Boundary & Corner Cases**:
   - Stresses edge cases, limit values, zero/empty/overflow conditions, and numerical stability.
   - Tests boundary thresholds: $Z=220.0\text{ mm}$ limits, $330\text{W}$ PSU ceiling, $16\text{ MB}$ memory carve-out, $300\text{g} / 250\text{ ms}$ snag force, $|\Delta f_n| = 1.5\text{ Hz}$ frequency shift, and 14-bit ADC saturation.
   - Enforces a minimum of 5 distinct test cases per feature (120 test cases).

3. **Tier 3: Cross-Feature Combinations**:
   - Tests pairwise and multi-module interactions across features sharing state, data flow, or control flow.
   - Examples:
     - Feature 2 (Opcode `0xB2`) + Feature 5 (Bed Mesh Spline) + Feature 1 (EXTI4 / EXTI15 IRQs).
     - Feature 6 (`AccelTelemetryBatch`) + Feature 8 ($\ddot{\mathbf{q}}_{ref}$) + Feature 9 ($\mathbf{e}_a[n]$) + Feature 13 (Skyhook damping).
     - Feature 14 (330W Power Governor) + Feature 15 (Dynamic UART5 PWM) + Feature 8 (Kinematic Acceleration).
     - Feature 4 (Z->X->Y Homing) + Feature 1 (`EXTI15_10` / `EXTI1` Endstops) + Feature 13 (Step Freeze).

4. **Tier 4: Real-World Application Scenarios**:
   - Exercises realistic end-to-end workflows from user input to physical motor actuation and export artifacts.
   - Slicing through out-of-core vault, 16-layer sliding window, Arachne walls, TPMS infills, and native `.vir` export.
   - Closed-loop Virtual Twin simulation with CoreXY compliance and accelerometer noise asserting $>20\text{ dB}$ resonance reduction.
   - Automated sine-chirp resonance sweep (1 Hz – 133 Hz) and 62-tap Blackman-Harris FIR filter synthesis.

---

## 2. Feature Inventory Mapping (24 Features)

| Feature # | Feature Name | Target Source File | Interface Contract | Primary Assertion | Notes |
| :---: | :--- | :--- | :--- | :--- | :--- |
| **F01** | Mainboard & Toolhead Vector IRQs | `crates/vectra-mcu-main/src/boot.rs`, `crates/vectra-mcu-tool/src/boot.rs` | NVIC vector table slots `16+40` (`EXTI15_10`) and `16+7` (`EXTI1`) | Handlers mapped with Thumb bit 1; reserved slots zeroed | IRQ vector slots pinned by unit tests in boot.rs |
| **F02** | Mainboard Opcode `0xB2` Dispatch | `crates/vectra-mcu-main/src/protocol_executive.rs` | UART5 `[0xB2, px, py, 0, crc8]` | Dispatches under-bed tare `H1` and probe latching | UART5 frame CRC8 checked in protocol_executive tests |
| **F03** | Mainboard Sustained Snag Force | `crates/vectra-mcu-main/src/bed_leveling.rs` | Sub-MCU `H7` force telemetry stream | Trips `FaultOverload` when force $>300\text{g}$ sustained for $>250\text{ ms}$ | Overload threshold 300 g / 250 ms pinned in bed_leveling tests |
| **F04** | Mandatory Z -> X -> Y Homing Order | `crates/vectra-host/src/homing_coordinator.rs` | CoreXY motion interlock before Z limit | Lowers bed to $Z=220.0\text{ mm}$ on `PB15` before X/Y coarse search | Homing order interlock verified by homing_coordinator tests |
| **F05** | Bed Mesh Surface Interpolation | `crates/vectra-motion/src/bed_mesh.rs` | Bicubic Hermite splines + $Z_{fade}=10\text{ mm}$ | $C^1$ continuous interpolation with $Z_{corr} \to 0$ at $z \ge 10\text{ mm}$ | C1 continuity and fade pinned in bed_mesh tests |
| **F06** | `AccelTelemetryBatch` COBS Wire Frame | `crates/vectra-core/src/cobs_wire.rs` | 16-sample (96B payload) + CRC-32C + COBS | Zero-byte elimination, 106B batch frame, Castagnoli CRC | COBS+CRC32C round-trip test in cobs_wire.rs |
| **F07** | Toolhead LIS2DW12TR DMA Ping-Pong | `crates/vectra-mcu-tool/src/lis2dw12.rs` | Double-buffered SPI1 DMA ping-pong buffers | 3.2 kHz continuous sampling, 200 Hz batch emission | Ping-pong buffer indices covered by lis2dw12 unit tests |
| **F08** | Trajectory Accel $\ddot{\mathbf{q}}_{ref}[n]$ | `crates/vectra-core/src/vectra_ir.rs` | `VectraIrQuinticSplinePacket::eval_derivative2` | Normalized 2nd derivative scaled by $(T_{ticks} \cdot 0.00025)^2$ | eval_derivative2 pinned against numeric differentiation |
| **F09** | Host Structural Residual Error $\mathbf{e}_a[n]$ | `crates/vectra-host/src/executive.rs` | GIC-400 `IRQ_UART1_TOOLHEAD (49)` | Evaluates $\mathbf{e}_a[n] = \mathbf{a}_{meas}[n] - \ddot{\mathbf{q}}_{ref}[n]$ | Residual error path exercised in executive tests |
| **F10** | Cadence HiFi4 DSP 20-120 Hz STFT | `crates/vectra-host/src/dsp_msgbox.rs` | 256-sample sliding Goertzel STFT bank | Sweeps 20 Hz to 120 Hz in 1.0 Hz steps (101 bins) | Goertzel bank sweep validated in dsp_msgbox tests |
| **F11** | DSP 512 KB Carve-Out `0x47F8_0000` | `crates/vectra-host/src/dsp_msgbox.rs` | Uncached shared memory carve-out | Maps `0x47F8_0000 .. 0x4800_0000` as `ATTR_DEVICE` | Carve-out address asserted in dsp_msgbox layout test |
| **F12** | RLS Modal Shift & Hann Crossfader | `crates/vectra-motion/src/proactive_controller.rs` | RLS $\lambda=0.9995$ + 20 ms Hann raised-cosine | Triggered on $\|\Delta f_n\| > 1.5\text{ Hz}$; zero jerk at boundaries | RLS lambda and Hann window pinned in proactive_controller tests |
| **F13** | Skyhook Step DMA Injection | `crates/vectra-motion/src/vibration_control.rs` | `ClosedLoopActiveVibrationDamper` | Injects $\Delta \mathbf{v}_{damp}$ into 40 kHz TIM1 DMA step pulse generator | DMA injection asserted in vibration_control tests |
| **F14** | 330W PSU Power Budget Governor | `crates/vectra-safety/src/power_governor.rs` | Strict 330W (94.28%) continuous capacity ceiling | $P_{total} \le 330.0\text{ W}$; dynamically caps bed PWM duty | 330 W ceiling pinned in power_governor tests |
| **F15** | Dynamic Bed PWM over UART5 | `crates/vectra-mcu-main/src/protocol_executive.rs` | UART5 `0xB4` dynamic duty override | Throttles Mainboard pin `PB9` / `TIM4_CH4` PWM duty | UART5 0xB4 duty override covered in protocol_executive tests |
| **F16** | Host Bare-Metal `#![no_std]` Binary | `firmware/host` | `armv7a-none-eabihf` binary with eGON header | Valid eGON header `b"eGON.BT0"` and SMP dual-core bootstrap | eGON header check in build-bare-metal.sh validation |
| **F17** | Bare-Metal Build Script Extension | `scripts/build-bare-metal.sh` | Bash cross-compilation pipeline | Builds and validates Cortex-M4F and Cortex-A7 binaries | Script exit code checked by CI-style gate |
| **F18** | Virtual Twin Physical Simulation Model | `crates/vectra-cli/src/virtual_twin.rs` | CoreXY compliance ($m=0.35\text{kg}, k_x=54\text{kN/m}, k_y=30.5\text{kN/m}$) | Models resonance peaks (62.5 Hz X, 47.0 Hz Y) and accelerometer noise | Resonance peaks 62.5/47.0 Hz pinned in virtual_twin tests |
| **F19** | CLI `vectra-cli test-twin` | `crates/vectra-cli/src/main.rs` | Virtual Twin test command | Asserts $>20\text{ dB}$ resonant vibration attenuation under Skyhook | test-twin asserts >20 dB attenuation |
| **F20** | CLI `vectra-cli shaper-tune` | `crates/vectra-cli/src/main.rs` | Automated resonance sweep command | Sweeps 1 Hz – 133 Hz and detects modal peaks within $\pm 0.5\text{ Hz}$ | Peak detection tolerance +/-0.5 Hz pinned in shaper tests |
| **F21** | Test Fixture `calibration_cube.stl` | `tests/fixtures/calibration_cube.stl` | Synthetic 10mm calibration cube STL | Valid 80-byte header, 12 triangles, $10\times 10\times 10\text{ mm}$ bounds | Fixture bounds asserted in fixture validation test |
| **F22** | 16 MB Out-of-Core Sliding Window Slicer | `crates/tessera-slicer/src/ecs_world.rs` | 16 MB static carve-out (`0x4500_0000`) | Slices model within 16 MB; rolling 16-layer ECS window recycling | 16 MB window recycling covered by ecs_world tests |
| **F23** | Comprehensive 100% E2E Test Suite | `tests/e2e_requirements_test.rs` | 4-Tier Opaque-Box Test Runner | 100% pass across all 24 features upon milestone completion | 4-tier runner aggregates all feature contracts |
| **F24** | Adversarial Coverage Hardening | `tests/test_tier2_boundaries.rs` | Malformed inputs, extreme stress, safety fault injection | Verifies crash-free operation, strict clamping, and graceful error handling | Adversarial inputs must not panic; clamping asserted |

---

## 3. Directory Layout & Test Artifacts

```
/root/code/
├── Cargo.toml                          # Workspace root manifest (includes "tests")
├── TEST_INFRA.md                       # This test infrastructure document
├── TEST_READY.md                       # Test suite readiness checklist & runner instructions
├── tests/                              # Dedicated E2E Test Harness Package
│   ├── Cargo.toml                      # Test harness manifest (dependencies on all workspace crates)
│   ├── e2e_requirements_test.rs        # Root integration test entry point
│   ├── common/                         # Shared test helpers, models, and mock generators
│   │   ├── mod.rs                      # Common module index
│   │   ├── synthetic_data.rs           # Synthetic splines, frames, and batches
│   │   └── mock_subsystems.rs          # Virtual hardware mocks and telemetry injectors
│   ├── test_tier1_features.rs          # Tier 1: Feature Coverage (120 test cases)
│   ├── test_tier2_boundaries.rs        # Tier 2: Boundary & Corner Cases (120 test cases)
│   ├── test_tier3_cross_features.rs    # Tier 3: Cross-Feature Interactions
│   ├── test_tier4_real_world.rs        # Tier 4: Real-World Application Scenarios
│   └── fixtures/                       # Synthetic Test Fixtures
│       └── calibration_cube.stl        # 684-byte synthetic 10mm calibration cube
```

---

## 4. Test Execution Commands

### Run Full E2E Test Suite
```bash
cargo test --test e2e_requirements_test
```

### Run by Methodology Tier
```bash
# Tier 1: Feature Coverage (Nominal Contract Tests)
cargo test --test e2e_requirements_test tier1

# Tier 2: Boundary, Limit & Corner Cases
cargo test --test e2e_requirements_test tier2

# Tier 3: Cross-Feature Combinations
cargo test --test e2e_requirements_test tier3

# Tier 4: Real-World Scenarios & Workflows
cargo test --test e2e_requirements_test tier4
```

### Run by Specific Feature
```bash
# Example: Run all tests for Feature 1 (Vector Tables)
cargo test --test e2e_requirements_test feat01_

# Example: Run all tests for Feature 14 (330W Power Governor)
cargo test --test e2e_requirements_test feat14_

# Example: Run all tests for Feature 22 (16MB Slicer Arena)
cargo test --test e2e_requirements_test feat22_
```

### Execute with Detailed Output
```bash
cargo test --test e2e_requirements_test -- --nocapture
```

---

## 5. Baseline Status & Invalidation Gates

The test harness is designed to execute as an opaque-box validator across the development lifecycle:

1. **Compilation Guarantee**:
   All test code compiles cleanly with zero warnings (`0 errors, 0 warnings`).
2. **Milestone Progression**:
   - Features implemented in the baseline (e.g. Slicer 16MB arena, Arachne walls, TPMS infills, print estimator, `.vir` container, Bresenham accumulator, Blackman-Harris FIR) pass on first run.
   - Features undergoing active milestone implementation (M1 Hardware Vectors & Homing, M2 Live Shaper Pipeline, M3 330W Governor & Host Firmware, M4 Virtual Twin CLI) will fail until the respective milestone worker merges verified changes.
3. **Escalation Protocol**:
   Test writers modify test files only. Discovered implementation defects are documented in `handoff.md` and escalated to the orchestrator for assignment to implementation workers.
