# Project: VectraFW & TesseraSlice Gap Remediation, Optimization & 3D Benchy End-to-End Pipeline

## Architecture
- **Bare-Metal Multi-Core Firmware (`#![no_std]`)**:
  - Toolhead MCU (`crates/vectra-mcu-tool`, Cortex-M4F): 3.2 kHz LIS2DW12TR SPI1 DMA 16-sample (96-byte) ping-pong buffers emitting `AccelTelemetryBatch` with CRC-32C over UART1.
  - Mainboard Motion MCU (`crates/vectra-mcu-main`, Cortex-M4F): 40 kHz TIM1 DMA step pulse generator, under-bed strain gauge probe latch on `!PB4` ($200\text{ g} - 216\text{ g}$), opcode `0xB4` dynamic bed PWM throttle on `PB9` (`TIM4_CH4`).
  - Host Processor (`crates/vectra-host`, `firmware/host`, Allwinner T113-S3 Dual Cortex-A7): ARMv7-A GIC-400 interrupt controller, 4 kHz kinodynamic loop, `BresenhamNanostepAccumulator`, 330W PSU power governor, Cadence HiFi4 DSP co-processor communication (`0x0300_3000`, uncached carve-out `0x47F8_0000`).
- **Out-of-Core Streaming Slicer & Formats (`crates/tessera-slicer`, `crates/tessera-export`)**:
  - 16 MB DDR3 swap arena (`0x4500_0000 .. 0x45FF_FFFF`) memory ceiling.
  - Auto-centering coordinate translation & 2-pass out-of-core ingestion with 1,100 Z-bins radix scatter.
  - Rolling 16-layer ECS `SliceWorld` window recycling with layer-scoping guards.
  - Arachne variable-width walls ($w \in [0.25, 0.65]\text{ mm}$), analytical 3D TPMS minimal surfaces (Gyroid, Schwarz Diamond), continuous $3.5^\circ$ scarf seams ($4.0\text{ mm}$ overlap), interlocking brick tabs ($\pm 0.04\text{ mm}$), and aero-thermal draft shields.
  - Streaming export: G-code writer, Flashforge `.gx` container with $80 \times 60$ RGB565 thumbnail, and indexed `.vir` packet stream.
- **Motion, Safety & Kinodynamic Simulation (`crates/vectra-motion`, `crates/vectra-safety`, `crates/vectra-cli`)**:
  - Zero heap allocations in real-time loops.
  - 4th-order derivative feedforward, dimensionless scaling ($\tau = \omega_n \Delta t$).
  - `Ad5mVirtualTwin`: authentic 3D Benchy toolpath execution, verifying $> 20.0\text{ dB}$ resonant vibration attenuation under active Skyhook damping.

## Code Layout
- `crates/tessera-slicer/src/`:
  - `stl_parser.rs`: `BinaryStlStreamParser` coordinate bounding and streaming parsing.
  - `ingest_vault.rs`: `IngestVault`, `QuantizedTriangleMicron` auto-centering bed translation, 1,100 Z-bins prefix-sum radix scatter.
  - `pipeline.rs`: `TesseraSlicer` layer slice loop using Z-bucket index, `generate_medial_axis_variable_bead` integration.
  - `infill_patterns.rs`: Analytical 3D TPMS Schwarz Diamond and Gyroid infill bead generation.
  - `scarf_seam.rs`: Continuous $3.5^\circ$ scarf seams with $4.0\text{ mm}$ overlap and complementary start/end ramps.
  - `brick_stack_plugin.rs`: Layer-scoped interlocking tabs with `meta.layer_index == current_layer` guards.
  - `aero_thermal.rs`: Layer-scoped aero-thermal cooling passes and non-recursive windbreak draft shields.
- `crates/tessera-export/src/`:
  - `gx.rs`: Flashforge `.gx` container with 32-byte header `0x58473031` and $80 \times 60$ RGB565 binary thumbnail slot.
  - `vir.rs`: Indexed `.vir` container writer and packet stream.
  - `gcode.rs`: Streaming layer-by-layer G-code generation.
- `crates/vectra-mcu-main/src/`:
  - `bed_leveling.rs`: Clamp under-bed strain gauge probe trigger strictly to $[200\text{ g}, 216\text{ g}]$.
  - `protocol_executive.rs`: Opcode `0xB4` dynamic bed PWM throttle decoding.
  - `thermal_fans.rs`: Bed PID output clamping to dynamic power governor ceiling.
  - `stallguard_tuner.rs`: Sensorless homing retired in adherence to negative hardware constraint.
- `crates/vectra-mcu-tool/src/`:
  - `boot.rs`: 96-byte double-buffered SPI1 DMA buffer for LIS2DW12TR emitting 16-sample `AccelTelemetryBatch`.
  - `extruder_hotend.rs`: Extruder enable pin confirmed `!eboard:PB12`.
- `crates/vectra-host/src/`:
  - `homing_coordinator.rs`: Strict serial $Z \to X \to Y$ state machine.
  - `executive.rs`: Wire `PsuPowerBudgetGovernor` (330W ceiling), `BresenhamNanostepAccumulator`, `solve_tick_mut()`, and `ClosedLoopActiveVibrationDamper` velocity injection.
  - `boot.rs`: Clean-room ARMv7-A IRQ handler with GIC-400 acknowledge (`GICC_IAR`) and EOI (`GICC_EOIR`).
- `crates/vectra-cli/src/`:
  - `lib.rs`: Radix Z-bucket index lookup during layer slicing; streaming export to avoid 16 MB heap accumulation.
  - `virtual_twin.rs`: Remove silent fallback; execute authentic 3D Benchy trajectory packets in `Ad5mVirtualTwin`, asserting $> 20.0\text{ dB}$ attenuation.
  - `main.rs`: CLI subcommands `slice`, `test-twin`, `shaper-tune`.
- `firmware/host/src/`:
  - `main.rs`: Standalone bare-metal host entry point with eGON header.

## Feature Inventory
| # | Feature | Description | Milestone | Source |
|---|---------|-------------|-----------|--------|
| 1 | Auto-Centering STL Ingest | Model extent measurement, auto-centering bed translation $(110, 110)$, negative coord relaxation | M1 | Survey 2 & 3 |
| 2 | Radix Z-Bin Layer Indexing | 1,100 Z-bin prefix-sum bucket lookup in `IngestVault` and `vectra-cli` | M1 | Survey 2 & 3 |
| 3 | Streaming Layer Export | Layer-by-layer G-code / `.gx` / `.vir` emission within 16 MB swap arena | M1 | Survey 2 |
| 4 | Sliding-Window Pass Scoping | `meta.layer_index == current_layer` guards in `brick_stack_plugin.rs` and `aero_thermal.rs` | M1 | Survey 2 |
| 5 | Arachne & 3D TPMS Beads | Wire medial axis variable walls; analytical Schwarz Diamond 3D TPMS surface; $3.5^\circ$ scarf ramps | M1 | Survey 2 |
| 6 | Bed Probe Force $[200\text{ g}, 216\text{ g}]$ | Strict clamping of under-bed piezoresistive bridge trigger on `!PB4` | M2 | Survey 1 |
| 7 | Strict Serial $Z \to X \to Y$ Homing | Serial homing coordinator state machine; zero StallGuard sensorless homing | M2 | Survey 1 |
| 8 | 330W PSU UART5 Dynamic Bed Clamp | Wire `PsuPowerBudgetGovernor` to UART5 opcode `0xB4` clamping `PB9` / `TIM4_CH4` bed PWM | M2 | Survey 1 |
| 9 | Toolhead 96-Byte SPI1 DMA Batch | Double-buffered 16-sample `AccelTelemetryBatch` with CRC-32C and COBS over UART1 | M2 | Survey 1 |
| 10 | Host Kinodynamic Step Damping | `BresenhamNanostepAccumulator`, `solve_tick_mut()`, and `ClosedLoopActiveVibrationDamper` injection | M2 | Survey 1 & 3 |
| 11 | Host Bare-Metal ARMv7-A GIC-400 | IRQ entry with `GICC_IAR`/`GICC_EOIR`, and `firmware/host/src/main.rs` entry | M2 | Survey 1 |
| 12 | 3D Benchy Streaming Slicing | Stream and slice 11 MB Benchy within 16 MB arena generating valid G-code, `.gx`, and `.vir` | M3 | Survey 2 & 3 |
| 13 | 3D Benchy Kinodynamic Simulation | Run `Ad5mVirtualTwin` over authentic Benchy trajectory, verifying $> 20.0\text{ dB}$ attenuation | M3 | Survey 3 |
| 14 | Workspace Verification & Audit | `cargo test --workspace` 100% pass (0 warnings), klipper parity, bare-metal build, forensic audit | M4 | System Invariants |

## Milestones
| # | Name | Scope | Dependencies | Status |
|---|------|-------|-------------|--------|
| M1 | TesseraSlice Pipeline & 16 MB Arena Optimization | Features 1, 2, 3, 4, 5 (auto-centering, radix Z-bins, streaming export, pass scoping, Arachne/TPMS) | none | DONE |
| M2 | Firmware Hardware Invariants & Real-Time Step Loop | Features 6, 7, 8, 9, 10, 11 (bed probe clamp, serial homing, PSU opcode 0xB4, 96B DMA, damping injection, GIC-400) | none | DONE |
| M3 | End-to-End 3D Benchy Slicing & Virtual Twin Simulation | Features 12, 13 (slice 11MB Benchy in 16MB arena, export .gx/.vir, simulate in Ad5mVirtualTwin >20.0 dB attenuation) | M1, M2 | DONE |
| M4 | Final Acceptance Verification & Multi-Agent Review Gate | Feature 14 (cargo test, klipper parity, bare-metal build, reviewer/challenger/auditor gate) | M1, M2, M3 | BLOCKED: AUDIT FAILURE (firmware/host build error masking) |


## Interface Contracts
### Auto-Centering Ingestion Contract
- Input: Arbitrary binary STL stream (including CAD-centered $X, Y < 0$).
- Translation Offset: $(x_0, y_0) = (110.0 - \frac{X_{\min}+X_{\max}}{2}, 110.0 - \frac{Y_{\min}+Y_{\max}}{2})$.
- Invariant: All translated vertices satisfy $x, y \in [0.0, 220.0]\text{ mm}, z \in [0.0, 220.0]\text{ mm}$.
- Quantization: $q(v) = (v \times 250.0)\text{ as } u16$ with zero clipping under $[0, 262.14]\text{ mm}$.

### Radix Z-Bucket Slicing Contract
- `IngestVault::pass2_radix_scatter_and_vault`: 1,100 Z-bins ($0.20\text{ mm}$ bins).
- Layer query $z_{\text{layer}}$ evaluates ONLY triangles in bucket $B(z_{\text{layer}}) = \lfloor z_{\text{layer}} / 0.20 \rfloor$, eliminating full mesh linear scanning.

### Streaming Layer Export Contract
- Extrusion beads generated per layer are written immediately to output streams (`GcodeWriter`, `.gx` file, `.vir` stream) and dropped from memory, maintaining working RAM under $6\text{ MB} \ll 16.0\text{ MB}$.

### Dynamic Bed PWM Throttle Contract
- Wire protocol: UART5 opcode `0xB4`.
- Payload: `[0xB4, max_bed_pwm_duty, checksum]`.
- Mainboard `MainboardThermalFanController::update_bed_pid` clamps duty: `duty = min(calculated_pid, max_bed_pwm_duty)`.
- Power governor: $P_{\text{total}} = P_{\text{bed}} + P_{\text{hotend}} + P_{\text{stepper}} + P_{\text{fans\_logic}} \le 330.0\text{W}$.

### Homing Sequence Contract
- Strict serial state machine: $Z \to X \to Y$.
- Step 1: Lower bed down to $Z=220.0\text{ mm}$ (`PB15` microswitch), latch coordinate.
- Step 2: Seek X carriage left to `!eboard:PA15` microswitch.
- Step 3: Seek Y gantry back to `!eboard:PB11` microswitch.
- Rule: Sensorless StallGuard is zeroed and deactivated.
