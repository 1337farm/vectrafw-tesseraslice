# Project: VectraFW & TesseraSlice Full-Stack Completion (Flashforge AD5M)

## Architecture
- Bare-metal `#![no_std]` multi-core firmware architecture:
  - Toolhead MCU (STM32F401, Cortex-M4F): `crates/vectra-mcu-tool`, `firmware/toolhead`
  - Mainboard Motion MCU (STM32F407, Cortex-M4F): `crates/vectra-mcu-main`, `firmware/mainboard`
  - Host Processor (Allwinner T113-S3, Dual Cortex-A7): `crates/vectra-host`, `firmware/host`
- Out-of-core streaming slicer & format pipeline:
  - `crates/tessera-slicer` (16 MB static DDR3 carve-out, 16-layer ECS sliding window)
  - `crates/tessera-export` (G-code, Flashforge .gx with 80x60 RGB565 thumbnail, .vir container)
- Motion, Safety & Simulation:
  - `crates/vectra-motion` (Kinodynamics, 4th-order feedforward, Skyhook active damping, bed mesh)
  - `crates/vectra-safety` (330W PSU power governor, thermal observer)
  - `crates/vectra-cli` (Virtual Twin HIL simulation, calibration CLI)
  - `crates/vectra-core` (Hardware map, Klipper parity, COBS wire framing, IR representation)

## Code Layout
- `crates/vectra-core/`
  - `src/cobs_wire.rs`: `AccelTelemetryBatch` structure, CRC-32C, COBS framing.
  - `src/vectra_ir.rs`: `VectraIrQuinticSplinePacket::eval_derivative2` for trajectory acceleration.
  - `src/hardware_map.rs`: Flashforge AD5M audited pinouts and constraints.
- `crates/vectra-mcu-tool/`
  - `src/lis2dw12.rs`: 3.2 kHz LIS2DW12TR SPI1 DMA ping-pong buffers, batch packing.
  - `src/tool_executive.rs`: COBS framing over UART1 at 230,400 / 460,800 baud.
  - `src/boot.rs`: Vector table with `EXTI1_IRQHandler` (`eboard:PA1`).
- `crates/vectra-mcu-main/`
  - `src/boot.rs`: Vector table with `EXTI15_10_IRQHandler` (`PB14` runout, `PB15` Z endstop).
  - `src/protocol_executive.rs`: Opcode `0xB2` (tare & probe latching) and `0xB4`/`0xB3` (dynamic bed PWM throttle).
  - `src/bed_leveling.rs`: Sustained force detection (`> 300g` for `> 250 ms`).
- `crates/vectra-host/`
  - `src/interrupts.rs`: GIC-400 `IRQ_UART1_TOOLHEAD (49)` dispatching into COBS batch decoder.
  - `src/executive.rs`: Reference acceleration $\ddot{\mathbf{q}}_{ref}[n]$ and structural residual error $\mathbf{e}_a[n]$ evaluation.
  - `src/homing_coordinator.rs`: Mandatory `Z -> X -> Y` sequence with $Z=220.0\text{ mm}$ limit latch before CoreXY moves.
  - `src/dsp_msgbox.rs`: Cadence HiFi4 DSP 20-120 Hz Goertzel STFT bank, 512 KB carve-out `0x47F8_0000`, RLS $|\Delta f_n| > 1.5\text{ Hz}$ trigger.
- `crates/vectra-motion/`
  - `src/bed_mesh.rs`: Bicubic Hermite spline surface interpolation (16/25 point) with $Z_{fade} = 10.0\text{ mm}$.
  - `src/proactive_controller.rs`: 20 ms Hann window raised-cosine FIR crossfader.
  - `src/vibration_control.rs`: Skyhook active damping $\Delta \mathbf{v}_{damp}$ injection into step pulse generator.
- `crates/vectra-safety/`
  - `src/power_governor.rs`: Strict 330W (94.3%) PSU power budget governor with dynamic bed PWM throttle.
- `crates/vectra-cli/`
  - `src/virtual_twin.rs`: CoreXY spring-damper, 3.2 kHz accelerometer noise, $>20\text{ dB}$ attenuation assertion.
  - `src/main.rs`: CLI subcommands `test-twin` and `shaper-tune`.
- `firmware/host/`
  - Standalone `#![no_std]` binary crate for `armv7a-none-eabihf` with eGON header (`b"eGON.BT0"`).
- `scripts/build-bare-metal.sh`:
  - Builds and validates `vectra-mcu-main`, `vectra-mcu-tool`, and `firmware/host`.

## Feature Inventory
| # | Feature | Description | Milestone | Source |
|---|---------|-------------|-----------|--------|
| 1 | Mainboard & Toolhead Vector IRQs | `EXTI15_10` (`PB14`/`PB15`) and `EXTI1` (`eboard:PA1`) in `boot.rs` | M1 | Survey 1 |
| 2 | Mainboard Opcode `0xB2` Dispatch | Under-bed strain gauge tare and probe latching | M1 | Survey 1 |
| 3 | Mainboard Sustained Snag Force | Trigger emergency pause if force $> 300\text{ g}$ for $> 250\text{ ms}$ | M1 | Survey 1 |
| 4 | Mandatory Z -> X -> Y Homing Order | Bed drops to $Z=220\text{ mm}$ (`PB15`) before CoreXY travel | M1 | Survey 1 |
| 5 | Bed Mesh Surface Interpolation | Bicubic Hermite splines (16/25 point) with $Z_{fade} = 10.0\text{ mm}$ | M1 | Survey 2 |
| 6 | `AccelTelemetryBatch` COBS Wire Frame | 16-sample (96-byte payload) batch + CRC-32C + COBS | M2 | Survey 1 & 2 |
| 7 | Toolhead LIS2DW12TR DMA Ping-Pong | 3.2 kHz continuous sampling, double-buffered ping-pong over UART1 | M2 | Survey 1 & 2 |
| 8 | Trajectory Accel $\ddot{\mathbf{q}}_{ref}[n]$ | `VectraIrQuinticSplinePacket::eval_derivative2` | M2 | Survey 2 |
| 9 | Host Structural Residual Error $\mathbf{e}_a[n]$ | $\mathbf{e}_a[n] = \mathbf{a}_{meas}[n] - \ddot{\mathbf{q}}_{ref}[n]$ via GIC-400 UART1 | M2 | Survey 2 |
| 10 | Cadence HiFi4 DSP 20-120 Hz STFT | 256-sample sliding Goertzel bank (20-120 Hz in 1.0 Hz steps) | M2 | Survey 2 |
| 11 | DSP 512 KB Carve-Out `0x47F8_0000` | Uncached shared memory ring layout for DSP co-processor | M2 | Survey 2 |
| 12 | RLS Modal Shift & Hann Crossfader | $|\Delta f_n| > 1.5\text{ Hz}$ triggers 20 ms Hann raised-cosine crossfade | M2 | Survey 2 |
| 13 | Skyhook Step DMA Injection | Corrective $\Delta \mathbf{v}_{damp}$ injected into TIM1 step generator | M2 | Survey 2 |
| 14 | 330W PSU Power Budget Governor | Strict 330W ceiling (94.3%) dynamically throttling bed PWM | M3 | Survey 2 |
| 15 | Dynamic Bed PWM over UART5 | Wire throttle commands to Mainboard pin `PB9` / `TIM4_CH4` | M3 | Survey 2 |
| 16 | Host Bare-Metal `#![no_std]` Binary | `firmware/host` crate for `armv7a-none-eabihf` with eGON header | M3 | Survey 1 |
| 17 | Bare-Metal Build Script Extension | Build & validate Cortex-M4F and Cortex-A7 binaries | M3 | Survey 1 |
| 18 | Virtual Twin Physical Simulation Model | CoreXY belt compliance, accelerometer noise, 50W thermal plant | M4 | Survey 3 |
| 19 | CLI `vectra-cli test-twin` | Asserts $> 20\text{ dB}$ attenuation under active skyhook damping | M4 | Survey 3 |
| 20 | CLI `vectra-cli shaper-tune` | Sweeps 1 Hz - 133 Hz and detects modal peaks within $\pm 0.5\text{ Hz}$ | M4 | Survey 3 |
| 21 | Test Fixture `calibration_cube.stl` | Synthetic 10mm calibration cube STL fixture | M4 | Survey 3 |
| 22 | 16 MB Out-of-Core Sliding Window Slicer | Complete model slicing within 16 MB static carve-out | M5 (Final) | Survey 3 |
| 23 | Comprehensive 100% E2E Test Suite | Opaque-box Tiers 1-4 test runner and cases in E2E Testing Track | Testing Track | ORIGINAL_REQUEST |
| 24 | Adversarial Coverage Hardening | White-box Tier 5 edge case testing and bug elimination | M5 (Final Phase 2) | Dual Track Spec |

## Milestones
| # | Name | Scope | Dependencies | Status |
|---|------|-------|-------------|--------|
| E2E | E2E Testing Track | Design test runner, Tiers 1-4 tests, publish TEST_READY.md | none | DONE |
| M1 | Hardware Vectors & Homing Parity | Features 1, 2, 3, 4, 5 (boot.rs, opcode 0xB2, snag force, Z->X->Y, bed_mesh.rs) | none | DONE |
| M2 | Live Shaper Sensor Pipeline & DSP | Features 6, 7, 8, 9, 10, 11, 12, 13 (telemetry batch, DMA, eval_d2, e_a[n], Goertzel, Hann crossfade, Skyhook) | M1 contracts | DONE |
| M3 | PSU Power Governor & Host Firmware | Features 14, 15, 16, 17 (330W governor, UART5 PWM throttle, firmware/host, build script) | M1 | DONE |
| M4 | Virtual Twin Simulation & Kinodynamic CLI | Features 18, 19, 20, 21 (virtual_twin.rs, test-twin >20 dB, shaper-tune ±0.5 Hz, calibration_cube.stl) | M2 | DONE |
| M5 | Final Acceptance & Adversarial Hardening | Features 22, 24; 100% pass of E2E test suite (Tiers 1-4) + Tier 5 coverage hardening | M1, M2, M3, M4, E2E | DONE |

## Interface Contracts

### Telemetry Contract: Toolhead MCU -> Host Core 1
- Type: `AccelTelemetryBatch` (106 bytes total)
  - `seq_num`: `u8`
  - `sample_count`: `u8` (= 16)
  - `start_timestamp_us`: `u32`
  - `samples`: `[[i16; 3]; 16]` (96 bytes payload, 14-bit left justified, 1.952 mg/LSB)
  - `crc32c`: `u32` (Castagnoli)
- Wire format: COBS-encoded over UART1 (`/dev/ttyS1`), 0x00 delimiter, baud 230,400 or 460,800.

### Spline Acceleration Contract: Planner -> Host Core 1
- `VectraIrQuinticSplinePacket::eval_derivative2(&self, u: f32) -> [f32; 3]`
- Second derivative in normalized parameter $u \in [0, 1]$ scaled by time step duration $T$:
  $$\ddot{\mathbf{q}}_{ref}(t) = \frac{1}{(T_{ticks} \cdot 0.00025)^2} \frac{d^2 \mathbf{P}}{du^2}(u)$$

### DSP Shared Memory & MsgBox Contract: Host Core 1 <-> HiFi4 DSP
- Mailbox Base: `0x0300_3000` (FIFO status `0x50`, MSG status `0x70`, MSG reg `0x74`)
- Uncached Carve-Out: `0x47F8_0000 .. 0x4800_0000` (512 KB)
- Goertzel STFT Bank: 20 Hz to 120 Hz, 1.0 Hz step (101 bins)
- Crossfade Event: Triggered on $|\Delta f_n| > 1.5\text{ Hz}$

### Power Governor Contract: Host Safety <-> Mainboard Motion MCU
- Wire protocol: UART5 opcode `0xB4` (or payload in `0xB3`)
- Payload: `max_bed_pwm_duty: u8` ($0 .. 255$)
- Rule: $P_{\text{total}} = P_{\text{bed}} + P_{\text{hotend}} + P_{\text{motors}} + P_{\text{fans\_logic}} \le 330\text{W}$

### Homing Sequence Contract: Host Homing Coordinator <-> Mainboard / Toolhead
- Sequence: `Z -> X -> Y`
- Phase 1 (Z): Move bed down to physical endstop on `PB15` ($Z=220.0\text{ mm}$), latch limit.
- Phase 2 (X): Coarse/fine seek carriage to `!eboard:PA15`.
- Phase 3 (Y): Coarse/fine seek carriage to `!eboard:PB11`.
- Rule: Zero StallGuard sensorless homing; mechanical microswitches only.
