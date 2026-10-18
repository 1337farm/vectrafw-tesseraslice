# Handoff Report — Hardware & Firmware Specification Gap Audit
**Agent**: `spec_miner_hardware` (`teamwork_preview_spec_miner`)  
**Task**: Exhaustive White-Box and Black-Box Gap Audit of VectraFW against Hardware Reference Specifications  
**Recipient**: `orchestrator_2` (`868d4479-e99f-45d1-b7d2-9472458a6bf3`)  
**Date**: 2026-10-18  

---

## 1. Observation

Direct observations made from reading the authoritative specifications, examining the codebase, and executing the test suite:

1. **Hardware Invariants & Hotend Carriage**:
   - `ORIGINAL_REQUEST.md:22` establishes: *"Zero load cells on the hotend carriage; bed contact sensing relies strictly on the 4-point piezoresistive bridge under the bed via Sub-MCU U7 (`STS8G1K08A`) asserting `!PB4` ($200\text{ g} - 216\text{ g}$)."*
   - `crates/vectra-core/src/hardware_map.rs:208` enforces: `pub const HAS_NOZZLE_LOAD_CELL: bool = false;`.
   - `crates/vectra-mcu-main/src/bed_leveling.rs:153-155` implements:
     ```rust
     if measured_grams >= PROBE_TRIGGER_MIN_GRAMS
         && measured_grams <= PROBE_TRIGGER_MAX_GRAMS + 50
     ```
     `PROBE_TRIGGER_MAX_GRAMS` is 216, so the code accepts up to $266\text{ g}$, exceeding the physical $200\text{ g} - 216\text{ g}$ window.
   - `crates/vectra-mcu-main/src/protocol_executive.rs:132-146` decodes `0xB2` for probe dispatch, but does not implement serialization to send `H7` $100\text{ Hz}$ telemetry samples back to Host Core 1.

2. **Endstops & Homing Order**:
   - `ORIGINAL_REQUEST.md:23` establishes: *"Physical limit microswitches on `!eboard:PA15` (X), `!eboard:PB11` (Y), and `PB15` (Z) with zero StallGuard sensorless homing. Mandatory `Z -> X -> Y` homing sequence ensuring the bed lowers to $Z=220\text{ mm}$ before CoreXY travel."*
   - `crates/vectra-core/src/hardware_map.rs:137, 200-201` maps `Z_ENDSTOP_PIN_PB15 = 15`, `X_ENDSTOP_PIN_PA15_ACTIVE_LOW = 15`, `Y_ENDSTOP_PIN_PB11_ACTIVE_LOW = 11`.
   - `crates/vectra-mcu-main/src/stallguard_tuner.rs:1-210` contains a 210-line `StallGuardTuner` for sensorless homing, directly contradicting the zero StallGuard negative constraint.
   - `crates/vectra-host/src/homing_coordinator.rs:34-44` defines `SplitMcuHomingState` with a single combined `CoarseSearch25MmS` state that does not enforce serial $Z \to X \to Y$ ordering (X and Y are triggered within the same state).

3. **TMC2209 UART & Extruder Enable Pin**:
   - `Flashforge Adventurer 5M (AD5M Non-Pro) Audited Hardware Reference Report.txt` lines 104, 119, 135, 155, 311 erroneously cited `!eboard:PB3` as the extruder enable pin.
   - `ad5m_klipper_base.cfg:60`, `ORIGINAL_REQUEST.md:24`, and `crates/vectra-core/src/hardware_map.rs:175` prove the physical enable pin is `!eboard:PB12`.
   - `crates/vectra-mcu-tool/src/extruder_hotend.rs:4` still references `!eboard:PB3` in module header documentation.
   - `crates/vectra-mcu-main/src/tmc2209.rs:36-175` models write/read datagrams and current scaling (`0x0008_1616` X/Y, `0x0004_0E0E` Z, `0x0006_1313` Extruder), but no low-level GPIO bit-bang half-duplex transceiver exists to transmit them over `PC2`, `PA4`, `PC5`, and `PB10`.

4. **350W PSU Power Governor**:
   - `ORIGINAL_REQUEST.md:25` establishes: *"Mainboard 350W PSU power governor enforcing a strict 330W (94.3%) ceiling by dynamically throttling bed PWM over UART5 (`PB9` / `TIM4_CH4`)."*
   - `crates/vectra-host/src/peripherals.rs:403-442` implements `PsuPowerBudgetGovernor` with `safe_ceiling_watts = 330.0f32` and dynamic stepper power calculation $P_{\text{stepper}} = 12.0 + 32.0 \times \frac{|\ddot{q}|}{20,000}$.
   - In `crates/vectra-host/src/executive.rs`, `PsuPowerBudgetGovernor` is NOT called by `Core0HostExecutive`, `Core1RealTimeExecutive`, or `VectraHostExecutive`.
   - In `crates/vectra-mcu-main/src/protocol_executive.rs:148-152`, command opcode `0xB3` only sets target temperature and stepper enable; no opcode exists to set dynamic bed PWM duty limits.
   - In `crates/vectra-mcu-main/src/thermal_fans.rs:88`, the bed PID calculates output up to 255 without clamping to a power governor ceiling.

5. **Vector Tables, Interrupts & LIS2DW12TR SPI1 DMA**:
   - `bash scripts/build-bare-metal.sh` executes with exit code 0; validates vector table headers for `mainboard-firmware.bin` (size 1720 B, SP `0x2002_4000`, Reset `0x0800_A167`) and `toolhead-firmware.bin` (size 1320 B, SP `0x2002_4000`, Reset `0x0800_A145`).
   - In `crates/vectra-mcu-tool/src/boot.rs:143`, `SPI1_DMA_RX_BUFFER` is `[u8; 6]` (a single sample) instead of a 96-byte double buffer (16 samples). `on_spi1_dma_rx_irq()` emits 8-byte `AccelTelemetryFrame`s instead of 106-byte `AccelTelemetryBatch`es with CRC-32C and COBS framing.
   - In `crates/vectra-host/src/boot.rs:145-146`, `_irq_entry` is a bare assembly stub:
     ```assembly
     _irq_entry:
         subs pc, lr, #4
     ```
     It does not read `GICC_IAR` (`0x0302_200C`) or write `GICC_EOIR` (`0x0302_2010`).
   - In `firmware/host/src/main.rs:12-16`, the host bare-metal `_start` is an empty `loop {}`.
   - In `crates/vectra-host/src/executive.rs:382-390`, `on_vibration_hook` updates RLS but never evaluates $|\Delta f_n| > 1.5\text{ Hz}$ or triggers the 20 ms Hann window raised-cosine crossfade.

6. **Test Suite Verification**:
   - `cargo test --workspace` passed 100% (23 host tests, 16 mainboard tests, 10 toolhead tests, 30 motion tests, 12 safety tests).
   - `cargo test -p vectra-core --test klipper_parity_test` passed all 8 tests.
   - `cargo test -p vectra-e2e-tests --test e2e_requirements_test` passed all 260 tests across Tiers 1-4.

---

## 2. Logic Chain

1. From Observation 1, the under-bed 4-point strain bridge on `!PB4` via Sub-MCU U7 (`STS8G1K08A`) is modeled, but the threshold in `bed_leveling.rs:154` allows forces up to 266g. Because the physical specification establishes a $200\text{ g} - 216\text{ g}$ latch window, probe triggers between 217g and 266g risk introducing bed surface measurement errors unless clamped to 216g.
2. From Observation 2, `stallguard_tuner.rs` implements sensorless homing which is explicitly prohibited by the hardware architecture. The physical X/Y endstops are on the toolhead carriage (`!eboard:PA15`, `!eboard:PB11`) and Z is on the mainboard (`PB15`). Therefore, homing must rely exclusively on mechanical limit switches, and `SplitMcuHomingCoordinator` must be refactored to sequence $Z \to X \to Y$ serially to avoid gantry skew.
3. From Observation 3, the contradiction between the Hardware Reference Report (`!eboard:PB3`) and Klipper/ORIGINAL_REQUEST (`!eboard:PB12`) for extruder enable is resolved in favor of `!eboard:PB12`. To enable full bare-metal standalone operation, a bit-bang half-duplex UART driver must be added to transmit TMC2209 register packets.
4. From Observation 4, `PsuPowerBudgetGovernor` enforces the 330W ceiling mathematically, but is completely disconnected from real-time motion and thermal execution loops. Because the mainboard PID operates autonomously up to 255 PWM duty, concurrent bed heating, hotend heating, and 20,000 mm/s² acceleration will exceed the 330W limit on real hardware unless:
   - Host Core 1 calculates the capped bed duty on each tick.
   - The capped duty is transmitted over UART5 (e.g. via opcode `0xB4`).
   - `MainboardThermalFanController` clamps its output duty to this ceiling.
5. From Observation 5, the toolhead accelerometer pipeline does not match the 16-sample (96-byte) DMA requirement, emitting single 8-byte frames instead of `AccelTelemetryBatch`es. On the host side, the ARMv7-A exception vector `_irq_entry` and standalone binary `main.rs` are stubs that cannot run bare-metal without proper context switching and GIC handling.

---

## 3. Caveats

- **No Code Modifications Made**: In accordance with the SPECIFICATION MINER persona constraints, this agent operated strictly in read-only mode. No code, configuration files, or build scripts were modified.
- **Physical Hardware Testing**: Tests were run against mock MMIO structures and simulated Virtual Twin hardware in software. True physical silicon timing (e.g., analog noise on `!PB4` strain bridge, optical Z endstop bounce) cannot be physically observed without bench hardware.
- **Opcode Backward Compatibility**: Introducing a new UART5 opcode (e.g., `0xB4` for dynamic bed PWM duty) or modifying `0xB3` must maintain compatibility with existing tests in `tests/test_tier1_features.rs`.

---

## 4. Conclusion

The VectraFW codebase possesses strong mathematical foundations and structural modeling of the Flashforge Adventurer 5M hardware. However, a complete gap audit reveals that critical hardware integrations remain uncompleted or disconnected:
1. `PsuPowerBudgetGovernor` must be wired into `Core1RealTimeExecutive` and communicated to `vectra-mcu-main` over UART5 to clamp `PB9` PWM.
2. `SplitMcuHomingCoordinator` must enforce a strict sequential $Z \to X \to Y$ state machine.
3. `vectra-mcu-tool` must transition from single 6-byte SPI1 DMA reads to 96-byte (16-sample) double-buffering packed into `AccelTelemetryBatch` with CRC-32C and COBS framing.
4. `vectra-host::boot` must implement a real ARMv7-A IRQ handler with GIC-400 acknowledge/EOI.
5. `firmware/host/src/main.rs` must be implemented to boot MMU, GIC-400, and `VectraHostExecutive`.

All detailed line citations, discovered feature tables, edge case matrices, and remediation recommendations have been compiled into `/root/code/.agents/teamwork/spec_miner_hardware/analysis.md`.

---

## 5. Verification Method

To independently verify all findings and claims:
1. Inspect the detailed audit report:
   ```bash
   cat /root/code/.agents/teamwork/spec_miner_hardware/analysis.md
   ```
2. Run the full workspace unit tests:
   ```bash
   cargo test --workspace
   ```
3. Run the Klipper parity verification suite:
   ```bash
   cargo test -p vectra-core --test klipper_parity_test
   ```
4. Run the 260-test E2E requirements suite:
   ```bash
   cargo test -p vectra-e2e-tests --test e2e_requirements_test
   ```
5. Run the bare-metal Cortex-M4 build and vector table validation script:
   ```bash
   bash scripts/build-bare-metal.sh
   ```
6. Inspect the specific code lines cited in Section 1 using `view_file`.
