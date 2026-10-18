# Exhaustive Hardware & Firmware Specification Gap Audit Report
**Target Platform**: Flashforge Adventurer 5M (AD5M Non-Pro)  
**Evaluated Firmware**: VectraFW (`#![no_std]` Multi-Core Bare-Metal Control Stack) & TesseraSlice  
**Author**: `spec_miner_hardware` (`teamwork_preview_spec_miner`)  
**Audit Date**: 2026-10-18  

---

## 1. Executive Summary

This report delivers an exhaustive white-box and black-box gap audit of VectraFW against the three authoritative hardware reference specifications:
1. `Flashforge Adventurer 5M (AD5M Non-Pro) Audited Hardware Reference Report.txt`
2. `System Architecture Specification: Bare-Metal Multi-Core Rust Control Stack & Out-of-Core Streaming Slicer (Flashforge Adventurer 5M Target).txt`
3. `Technical White Paper: VectraFW & TesseraSlice Control Stack Architecture.txt`
and the core project requirements in `ORIGINAL_REQUEST.md`.

The audit evaluated six primary crates (`vectra-core`, `vectra-mcu-main`, `vectra-mcu-tool`, `vectra-host`, `vectra-motion`, `vectra-safety`), the standalone firmware targets in `firmware/` (`firmware/host`, `firmware/mainboard`, `firmware/toolhead`), and the build script `scripts/build-bare-metal.sh`.

### Key High-Level Findings
1. **Under-Bed Strain Gauge vs. Hotend Carriage**: The negative constraint (`HAS_NOZZLE_LOAD_CELL == false`) is strictly observed across all crates. The under-bed 4-point piezoresistive bridge latch on `!PB4` via Sub-MCU U7 (`STS8G1K08A`) and ADC `U4` is modeled with `H1`, `H2`, `H3`, `H7` commands. However, the probe trigger acceptance window in `crates/vectra-mcu-main/src/bed_leveling.rs:154` permits up to $266\text{ g}$ (`PROBE_TRIGGER_MAX_GRAMS + 50`), which is wider than the audited physical latch window of $200\text{ g} - 216\text{ g}$ ($\approx 2.0\text{ N}$). Furthermore, `H7` telemetry frames are parsed locally on the MCU but have no wire serialization back to Host Core 1.
2. **Endstop Microswitches & Homing Order**: Physical switches on `!eboard:PA15` (X), `!eboard:PB11` (Y), and `PB15` (Z) are correctly defined. However, `crates/vectra-host/src/homing_coordinator.rs:34-44` implements a combined `CoarseSearch25MmS` that does not enforce a strict serial transition $Z \to X \to Y$ (X and Y are treated as a combined state). Furthermore, `crates/vectra-mcu-main/src/stallguard_tuner.rs` contains a 210-line TMC2209 StallGuard auto-tuner which directly contradicts the strict negative constraint ("zero StallGuard sensorless homing").
3. **TMC2209 UART & Extruder Enable**: Dedicated single-wire UART lines on `PC2` (X), `PA4` (Y), `PC5` (Z), and `eboard:PB10` (Extruder) with fixed address `0x00` and $R_{\text{sense}} = 0.100\ \Omega$ are accurately specified in `hardware_map.rs` and `tmc2209.rs`. Crucially, an audit conflict was identified in the source documents: the Hardware Reference Report lines 104, 119, 135, 155, 311 erroneously cited `!eboard:PB3` as the extruder enable pin, whereas the audited Klipper configuration (`ad5m_klipper_base.cfg:60`), `ORIGINAL_REQUEST.md:24`, and `hardware_map.rs:175` established the true physical pin is `!eboard:PB12`. In `crates/vectra-mcu-tool/src/extruder_hotend.rs:4`, the module header still mentions `!eboard:PB3`. Furthermore, physical half-duplex bit-bang transmission of TMC2209 register packets to the GPIO pins is unmodeled on the bare-metal MCUs.
4. **Mainboard 350W PSU Power Governor**: The mathematical governor `PsuPowerBudgetGovernor` is implemented in `crates/vectra-host/src/peripherals.rs:403-442` enforcing a $330.0\text{ W}$ ($94.28\%$) ceiling. However, it is an isolated struct that is NOT wired into `VectraHostExecutive`, `Core1RealTimeExecutive`, or `JobManager`. Moreover, UART5 protocol executive on the Mainboard MCU (`crates/vectra-mcu-main/src/protocol_executive.rs:148-152`) only accepts target temperature `0xB3` and lacks an opcode or parameter to receive dynamic bed PWM clamp duty from the host. In `thermal_fans.rs`, the bed PID calculates output up to 255 without a governor clamp.
5. **Vector Tables, Interrupts & LIS2DW12TR SPI1 DMA**:
   - `scripts/build-bare-metal.sh` compiles and verifies 70-entry Cortex-M4 vector tables for Mainboard and Toolhead.
   - In `crates/vectra-mcu-tool/src/boot.rs:143`, `SPI1_DMA_RX_BUFFER` is defined as `[u8; 6]` (a single 6-byte sample) instead of a 96-byte double buffer (16 samples). While `Lis2dw12PingPongDmaBuffer` (96 bytes) and `AccelTelemetryBatch` (106 bytes with CRC-32C and COBS framing) exist in `lis2dw12.rs` and `cobs_wire.rs`, they are not integrated into `ToolheadMcuExecutive` or `ToolheadIsrDispatcher::on_spi1_dma_rx_irq`, which still processes single 8-byte frames.
   - In `crates/vectra-host/src/boot.rs:145-146`, the ARMv7-A exception vector `_irq_entry` is an unserviced stub (`subs pc, lr, #4`). It does not acknowledge `GICC_IAR` (`0x0302_200C`), call `Gic400InterruptDispatcher::dispatch_irq`, process UART1 FIFO bytes, or signal `GICC_EOIR` (`0x0302_2010`).
   - In `firmware/host/src/main.rs:12-16`, the host bare-metal binary `_start` is an empty `loop {}`.

---

## 2. Features Discovered

| # | Category | Feature | Description | Inputs | Outputs | Error Behavior | Discovered Via |
|---|----------|---------|-------------|--------|---------|----------------|----------------|
| 1 | Silicon & Memory | T113-S3 Dual Cortex-A7 Memory Carve-Out | 128 MB SIP DDR3: 126 MB cached WBWA (`0x4000_0000..0x47DF_FFFF`), 2 MB uncached Device Coherent (`0x47E0_0000..0x4800_0000`) for DMA rings & framebuffers | Physical address space | MMU L1 4096 section table (`ATTR_NORMAL_WBWA` vs `ATTR_DEVICE`) | MMU translation fault, cache corruption | `hardware_map.rs:9-35`, `mmu.rs:24-60` |
| 2 | Silicon & Clocks | APB2 Clock Tree & UART Baud Correction | CCU `APB2_CLK_REG` (`0x0200_1524`) re-parented to `PLL_PERIPH0(1X)` (600 MHz, N=1, M=4 -> 150 MHz). UART divisor DLL=41 for 230,400 baud (-0.756% timing error) | CCU config | Stable 230,400 baud serial on `/dev/ttyS1` & `/dev/ttyS5` | Framing drops (+8.51% error if uncorrected at DLL=6) | `hardware_map.rs:41-49`, `ccu_uart.rs:20-40` |
| 3 | Silicon & Storage | eMMC 5.0 8-bit Controller (`SMHC2`) | 8 GB eMMC 5.0 wired to `SMHC2` (`0x0402_2000`) in 8-bit SDR mode @ 50 MHz. CCU gating offset `0x0838` / `0x084C` | Block read/write | High-speed zero-USB `.vslab` vaulting | Storage init fail (SMHC0/1 are 4-bit only) | `hardware_map.rs:50-55`, `peripherals.rs:88-120` |
| 4 | Negative Constraint | XuanTie C906 RISC-V Silicon Absence | 64-bit C906 core present in D1s/F133 die family is NOT bonded out on T113-S3 package | Target triple | Must never be compiled or addressed | Invalid instruction / bus stall | `hardware_map.rs:82`, `Technical White Paper §2` |
| 5 | Co-Processor | Cadence HiFi4 DSP @ 600 MHz & MSGBOX | Hardware Message Box at `0x0300_3000` + 512 KB uncached carve-out (`0x47F8_0000`) for STFT and RLS tracking ($\lambda = 0.9995$) | 3.2 kHz residual error $e_a[n]$ | Tracked modal frequencies $(\omega_x, \omega_y)$ | RLS divergence clamping | `hardware_map.rs:65`, `dsp_msgbox.rs:1-120` |
| 6 | Motion MCU PAC | N32G455VEL7 STM32F103-Style Register Map | ARM Cortex-M4F @ 144 MHz. APB2 GPIO clocking (`RCC_APB2PCLKEN`), 4-bit nibble pin configuration (`GPIOx_PL_CFG`/`PH_CFG`), atomic `PBSC` (`0x10`) | MMIO register writes | Atomic pin assertion/clearing | Bus fault / clock gating stall | `hardware_map.rs:89-105`, `registers.rs:10-68` |
| 7 | Motion Timing | Dual-Channel Step Pulse DMA Engine | TIM1 @ 40 kHz ($25\ \mu\text{s}$) triggering DMA1_CH2 (GPIOA->PBSC for PA3/PA2) and DMA1_CH3 (GPIOC->PBSC for PC1/PC0/PC4). Hardware compare clear on TIM1_CCR1 ($1.0\ \mu\text{s}$) | Delta-step frame (da, db, dz) | Jitter-free $1.0\ \mu\text{s}$ step pulses on PA3, PC1, PC4 | Stepper driver pulse width violation ($t_{\text{STEP}} < 100\text{ ns}$) | `step_dma.rs:1-120`, `Hardware Reference §2` |
| 8 | Stepper Drivers | Dedicated TMC2209 Single-Wire UARTs | Dedicated point-to-point UART on X (`PC2`), Y (`PA4`), Z (`PC5`), Extruder (`eboard:PB10`). Fixed address `0x00`, $R_{\text{sense}} = 0.100\ \Omega$ | 64-bit write datagram / 32-bit read request | Authenticated driver register configuration | Bus collision if multiplexed; IFCNT mismatch | `hardware_map.rs:114-134`, `tmc2209.rs:1-176` |
| 9 | Stepper Current | Audited Stepper Current Scales (`IHOLD_IRUN`) | X/Y: 0.90A RMS (`0x0008_1616`), Z: 0.60A RMS (`0x0004_0E0E`), Extruder: 0.80A RMS (`0x0006_1313`). CHOPCONF = `0x1401_0053` | TMC2209 init sequences | Programmed motor phase current | Thermal runaway / driver OTPW fault | `hardware_map.rs:212-231`, `tmc2209.rs:150-175` |
| 10 | Negative Constraint | Zero Hotend Load Cells | Absolute zero load cells, strain gauges, or pressure sensors on nozzle, heatblock, or carriage | Downward nozzle contact | Rigid carriage mechanical reaction | False probe logic if expected on toolhead | `hardware_map.rs:208`, `Hardware Reference §3` |
| 11 | Bed Leveling | Under-Bed 4-Point Strain Gauge Bridge | 4-point piezoresistive bridge beneath heated bed carrier, 24-bit $\Sigma-\Delta$ ADC `U4`, Sub-MCU U7 (`STS8G1K08A`). Latches on Mainboard `!PB4` | Downward touch force | Active-low interrupt latching Z step coordinate at $200\text{ g}-216\text{ g}$ | Overload fault if force exceeds $450\text{ g}$ | `hardware_map.rs:139-144`, `bed_leveling.rs:1-189` |
| 12 | Sub-MCU Protocol | Sub-MCU U7 Command Set (`H1`, `H2`, `H3`, `H7`) | Serial protocol: `H1` Tare/Zero reset, `H2` 500g gain calibration, `H3` commit calibration, `H7` 100 Hz real-time weight telemetry | Command enums | Formatted ASCII/binary frames (`b"H1\r\n"`, etc.) | Framing error, unrecognized command | `vectra_ir.rs:232-279`, `bed_leveling.rs:75-106` |
| 13 | Safety Telemetry | Active Print Nozzle Snag Detection (`H7`) | 100 Hz bed weight monitoring: instantaneous threshold $650\text{ g}$, sustained threshold $300\text{ g}$ for $> 250\text{ ms}$ | 100 Hz weight samples | `FaultOverload` triggering print pause/halt | Part tear-off, Z-axis binding | `bed_leveling.rs:20-28`, `112-142` |
| 14 | Physical Endstops | Distributed Endstop Microswitches | X limit switch on `!eboard:PA15` (Toolhead), Y on `!eboard:PB11` (Toolhead), Z on `PB15` (Mainboard). 110 mm mid-travel mark | Switch contact closures | Active-low GPIO level changes | Frame impact if not detected | `hardware_map.rs:137, 200-204`, `endstops.rs:1-66` |
| 15 | Homing Sequence | Mandatory Z -> X -> Y Homing Order | Bed lowers to bottom $Z=220\text{ mm}$ (`PB15`) before X/Y CoreXY travel to clear corner tabs | Homing start command | Sequential axis homing transitions | Carriage collision with bed clips | `ORIGINAL_REQUEST.md:23`, `ad5m_klipper_base.cfg:280` |
| 16 | Split-MCU Protocol | Split-MCU 4-Byte Emergency Homing Frame | Toolhead samples PA15/PB11 @ 10 kHz, emits `[0xFF, 0xEE, switch_id, crc8]` over UART1. Host Core 1 emits `[0xAA, 0x55, mask, 0xFF]` over UART5 | Switch contact event | Mainboard flushes TIM1 DMA queue within 250 µs ($< 625\text{ nm}$ uncertainty) | High-speed gantry crash | `vectra_ir.rs:168-230`, `step_dma.rs:180-205` |
| 17 | Negative Constraint | Zero StallGuard Sensorless Homing | Absolute prohibition of sensorless StallGuard homing on AD5M target | Back-EMF stall signal | None (Sensorless homing disabled) | False triggering / skipped steps | `ORIGINAL_REQUEST.md:23`, `System Architecture §1` |
| 18 | Power Management | 350W PSU Dynamic Power Budget Governor | Restricts total continuous draw to strict $330.0\text{ W}$ ($94.28\%$). Models bed (250W), hotend (50W), base electronics (18W), and steppers (12W + up to 32W back-EMF) | Requested bed duty, hotend duty, accel | Dynamically throttled bed PWM duty | 24V DC rail sag, stepper driver UVLO reset | `peripherals.rs:403-442`, `ORIGINAL_REQUEST.md:25` |
| 19 | Actuation Protocol | UART5 Real-Time Motion Protocol | Frame decoding: `0xB1` (4 kHz delta-steps), `0xB2` (bed probe point), `0xB3` (bed temp target), `0xAA, 0x55` (emergency freeze) | 5-byte CRC8 frames | Stepper movement, heater target update | Frame dropped on CRC8 mismatch | `protocol_executive.rs:93-155` |
| 20 | Thermal Delivery | 50W Cylindrical Ceramic Hotend Subsystem | 24V 50W cartridge on `eboard:PA8` (PWM) + `eboard:PB7` (Hardware Power Gate). 100k NTC 3950 on `eboard:PA0`. $280^\circ\text{C}$ max ceiling | Target temp, measured temp | PWM output duty, gate enable | Thermal runaway trip if $T > 280^\circ\text{C}$ | `extruder_hotend.rs:1-110`, `Hardware Reference §3` |
| 21 | Toolhead Fans | Heatbreak Interlock & Part Cooling Blower | Heatbreak fan on `eboard:PB4` auto-triggered at $T > 50.0^\circ\text{C}$. Part cooling centrifugal blower PWM on `eboard:PB5` | Hotend temperature | 24V DC fan PWM outputs | Cold-end heat creep, filament jamming | `extruder_hotend.rs:85-88`, `Hardware Reference §3` |
| 22 | Negative Constraint | Open-Frame Non-Pro Chamber Fan Absence | Base AD5M Non-Pro is open-frame; mainboard pin `PC6` (Chamber Fan header) is UNPOPULATED / UNUSED | PC6 PWM request | None (treated as unpopulated feature) | Software hangs waiting for chamber response | `hardware_map.rs:164-166`, `Hardware Reference §5` |
| 23 | Auxiliary Cooling | Stepper Driver & Chassis Auxiliary Fans | Heatsink fan on `PB7` (active when steppers energized), chassis auxiliary fans on `PB6` / `PB8` | Stepper enabled status, bed temp | 24V DC PWM outputs | Stepper driver over-temperature shutdown | `hardware_map.rs:148-150`, `thermal_fans.rs:61-68` |
| 24 | Hotend Safety | Gate 3 Luenberger Thermal Observer | Real-time thermal state estimation ($C_{\text{th}}, R_{\text{th}}$). Latches emergency heater kill if $\|T_{\text{meas}} - \hat{T}\| \ge 12.0^\circ\text{C}$ for $> 1.5\text{ s}$ | Measured temp, PWM duty, fan speed | Emergency shutdown (`PB7` & `PA8` killed) | Fire prevention on thermistor detachment | `thermal_observer.rs:1-166`, `White Paper §8` |
| 25 | Kinodynamics | 3D Nozzle & Shroud Clearance Cone Check | Gate 2 clearance check: $1.85\text{ mm}$ vertical clearance, $52^\circ$ half-angle cone rasterized at $0.5\text{ mm}$ intervals against `printed_z_horizon_mm` | Toolpath start/target coordinates | `Approved`, `Clamped`, or `Rejected(0x301)` | Toolpath collision with previously printed layers | `gatekeeper.rs:90-160`, `System Architecture §6` |
| 26 | Telemetry SPI | LIS2DW12TR 3-Axis Accelerometer SPI1 DMA | Toolhead SPI1 on `eboard:PA4` (CS), `PA5` (SCK), `PA6` (MISO), `PA7` (MOSI) + `PA1` (INT1). 3.2 kHz ODR, FIFO continuous watermark 16 samples (96 bytes) | SPI1 DMA burst | 96-byte raw accelerometer buffer | Watermark overrun / SPI bus collision | `hardware_map.rs:190-197`, `lis2dw12.rs:1-58` |
| 27 | Telemetry Wire | AccelTelemetryBatch COBS Transmission | 16 samples (96 bytes) packed with sequence number, timestamp, CRC-32C into 106-byte batch; framed via COBS over UART1 @ 230.4k / 460.8k baud | 96-byte DMA buffer | COBS delimited byte stream | Packet dropped on CRC-32C mismatch | `cobs_wire.rs:523-571`, `ORIGINAL_REQUEST.md:15` |
| 28 | Interrupt Matrix | Host ARM GIC-400 Dispatcher & Priority Map | GIC-400 distributor at `0x0302_1000`, CPU interface at `0x0302_2000`. IRQ 49 (UART1, prio 0x10), IRQ 53 (UART5, prio 0x20), IRQ 17 (MSGBOX, prio 0x40), IRQ 86 (VBLANK, prio 0x80) | GICC_IAR read | Priority routed interrupt dispatch, GICC_EOIR write | Spurious IRQ (1023) handling | `interrupts.rs:1-180`, `registers.rs:10-103` |
| 29 | Vector Tables | Mainboard & Toolhead Cortex-M4 Vectors | 70-entry vector tables @ `0x0800_A000`. Initial SP `0x2002_4000`, Reset Vector Thumb-bit set. Hardware peripheral slots mapped | Hardware reset / exception | CPU vectors to handler routines | HardFault if vector invalid | `vectra-mcu-main::boot`, `vectra-mcu-tool::boot` |
| 30 | Closed-Loop Res | Residual Error $e_a[n]$ & 20 ms Hann Crossfade | $e_a[n] = a_{\text{meas}}[n] - \ddot{q}_{\text{ref}}[n]$. STFT Goertzel sweep 20–120 Hz in 1.0 Hz steps. Raised-cosine Hann crossfade over 20 ms (80 ticks @ 4 kHz) on $\|\Delta f_n\| > 1.5\text{ Hz}$ | Measured accel, reference accel | Seamless FIR filter tap transition | Discontinuous step pulse jerk / glitching | `dsp_msgbox.rs:1-200`, `proactive_controller.rs:205-316` |

---

## 3. Edge Cases

| # | Feature | Input / Condition | Observed Behavior | Specification Invariant |
|---|---------|-------------------|-------------------|------------------------|
| 1 | Under-bed Strain Gauge Latch | Force = 210g on downward probe descent | Latches Z nanometer coordinate, transitions to `ContactLatched` (`bed_leveling.rs:153`) | Normal trigger ($200\text{ g} \le F \le 216\text{ g}$) |
| 2 | Under-bed Strain Gauge Latch | Force = 250g on downward probe descent | Latched by current code (`PROBE_TRIGGER_MAX_GRAMS + 50 = 266g`) | **Gap**: Spec states trigger is strictly $200\text{ g} - 216\text{ g}$; 250g is excessive |
| 3 | Under-bed Overload Fault | Force = 500g downward contact | Enters `FaultOverload` state; returns `false` (`bed_leveling.rs:148`) | Prevents bed carrier bending ($F > 450\text{ g}$) |
| 4 | Sustained Nozzle Snag Telemetry | Bed force = 350g for 260 ms during print | Returns `Err("H7 Under-Bed Strain Telemetry: Sustained nozzle snag detected (>250ms)")` | `ACTIVE_PRINT_SNAG_SUSTAINED_WINDOW_MS = 250` |
| 5 | Instantaneous Snag Telemetry | Bed force = 700g transient collision | Immediate `FaultOverload` abort (`bed_leveling.rs:116`) | `ACTIVE_PRINT_SNAG_THRESHOLD_GRAMS = 650` |
| 6 | Homing Sequence Order | Command `begin_homing_sequence()` | State becomes `ZCoarseSearch25MmS`; X/Y remain false (`homing_coordinator.rs:63`) | Bed drops to Z=220 mm before CoreXY moves |
| 7 | Homing Axis Interleaving | Switch `!eboard:PB11` (Y) trips during coarse search | Coordinator advances state to `Retracting5Mm` without homing X | **Gap**: X and Y must be strictly sequenced ($Z \to X \to Y$) |
| 8 | PSU Dynamic Power Governor | Bed=1.0, Hotend=1.0, Accel=20,000 mm/s² | Capped bed duty drops to ~0.768, total watts = 330.0W (`peripherals.rs:428`) | Total load strictly $\le 330.0\text{ W}$ ($94.28\%$) |
| 9 | PSU Idle Power Allocation | Bed=1.0, Hotend=0.0, Accel=0 mm/s² | Full 100% bed duty allowed (30W non-bed + 250W bed = 280W $\le$ 330W) | 100% duty when adequate headroom |
| 10 | Thermal Runaway Ceiling | Commanded bed temp = 111.0°C | Returns `Err("Commanded bed temperature exceeds 110C hardware ceiling")` | Hard continuous ceiling 110°C |
| 11 | Hotend Thermal Ceiling | Commanded hotend temp = 285.0°C | Returns `Err("Commanded hotend temperature exceeds 280C hardware ceiling")` | Hard continuous ceiling 280°C |
| 12 | Thermistor Decoupling | Hotend temp divergence = 14°C for 1.6s | Luenberger observer triggers `EmergencyShutdown` (`thermal_observer.rs:113`) | Trip when divergence $\ge 12^\circ\text{C}$ for $> 1.5\text{ s}$ |
| 13 | Accelerometer DMA Burst Size | Toolhead SPI1 DMA RX complete | Reads only 6 bytes (`SPI1_DMA_RX_BUFFER` in `boot.rs:143`) | **Gap**: Hardware FIFO bursts 16 samples (96 bytes) |
| 14 | Host GIC-400 Exception Entry | Hardware IRQ arrives on ARM Cortex-A7 | `_irq_entry` executes `subs pc, lr, #4` without acknowledging GIC | **Gap**: Interrupt lockup on physical silicon |
| 15 | Host Bare-Metal Main Entry | Bootloader branches to `_start` | Infinite empty spin `loop {}` in `firmware/host/src/main.rs:15` | **Gap**: Unimplemented host firmware executable |
| 16 | TMC2209 Extruder Enable Pin | Toolhead firmware sets enable pin | `hardware_map.rs:175` uses pin 12; `extruder_hotend.rs:4` comments cite pin 3 | Ambiguity resolved: physical pin is `!eboard:PB12` |
| 17 | Open-Frame Chamber Fan Header | Software requests chamber fan PWM on PC6 | Ignored (`CHAMBER_FAN_PIN_PC6_POPULATED == false` in `thermal_fans.rs:70`) | Open-frame printer constraint enforced |
| 18 | Modal Frequency Drift Trigger | DSP tracks $\Delta f_x = 2.1\text{ Hz}$ ($> 1.5\text{ Hz}$) | `start_crossfade_20ms` exists in controller, but caller hook missing | **Gap**: Threshold check & crossfade trigger missing |

---

## 4. Deep-Dive Gap Analysis Across the 5 Focus Areas

### 4.1 Focus Area 1: Hotend Carriage & Under-Bed Strain Gauge Leveling Protocol
- **Specification Source**:
  - `Flashforge Adventurer 5M (AD5M Non-Pro) Audited Hardware Reference Report.txt` lines 150–151, 170–218.
  - `ORIGINAL_REQUEST.md` line 22: *"Zero load cells on the hotend carriage; bed contact sensing relies strictly on the 4-point piezoresistive bridge under the bed via Sub-MCU U7 (`STS8G1K08A`) asserting `!PB4` ($200\text{ g} - 216\text{ g}$)."*
- **Audit Findings**:
  - **Negative Constraint**: Verified line-by-line across `crates/vectra-core/src/hardware_map.rs:208` (`pub const HAS_NOZZLE_LOAD_CELL: bool = false;`), `crates/vectra-mcu-tool/src/extruder_hotend.rs:11`, and `crates/vectra-core/tests/klipper_parity_test.rs`. The nozzle is 100% rigid.
  - **Sub-MCU U7 Commands**: `UnderBedLoadCellCommand` in `crates/vectra-core/src/vectra_ir.rs:234-279` implements `H1TareZeroReset` (`b"H1\r\n"`), `H2CalibrateGain`, `H3CommitCalibration`, and `H7StreamTelemetry`.
  - **Discrepancy 1A (Trigger Range Upper Bound)**: In `crates/vectra-mcu-main/src/bed_leveling.rs:153-155`:
    ```rust
    if measured_grams >= PROBE_TRIGGER_MIN_GRAMS
        && measured_grams <= PROBE_TRIGGER_MAX_GRAMS + 50
    ```
    The specification states: *"asserts the active-low `!PB4` probe trigger upon detecting a 200 g–216 g contact force"* (Technical White Paper §2, Hardware Reference §4). The code allows up to $266\text{ g}$, introducing potential mechanical deformation before latching.
  - **Discrepancy 1B (UART Telemetry Wire Integration)**: While `on_h7_telemetry_sample()` in `bed_leveling.rs:112-142` performs snag checking (instantaneous $650\text{ g}$, sustained $300\text{ g} > 250\text{ ms}$), the Mainboard protocol executive (`protocol_executive.rs:132-146`) only handles opcode `0xB2` for probe dispatch. It has no mechanism to stream real-time bed force telemetry back to Host Core 1 over UART5.

### 4.2 Focus Area 2: Endstop Microswitches & Mandatory Homing Sequence
- **Specification Source**:
  - `Flashforge Adventurer 5M (AD5M Non-Pro) Audited Hardware Reference Report.txt` lines 91–98, 319.
  - `ORIGINAL_REQUEST.md` line 23: *"Physical limit microswitches on `!eboard:PA15` (X), `!eboard:PB11` (Y), and `PB15` (Z) with zero StallGuard sensorless homing. Mandatory `Z -> X -> Y` homing sequence ensuring the bed lowers to $Z=220\text{ mm}$ before CoreXY travel."*
- **Audit Findings**:
  - **Hardware Pinouts**: `crates/vectra-core/src/hardware_map.rs:137, 200-201` defines `Z_ENDSTOP_PIN_PB15 = 15`, `X_ENDSTOP_PIN_PA15_ACTIVE_LOW = 15`, `Y_ENDSTOP_PIN_PB11_ACTIVE_LOW = 11`.
  - **Discrepancy 2A (StallGuard Contradiction)**: `crates/vectra-mcu-main/src/stallguard_tuner.rs` implements a complete 210-line `StallGuardTuner` for sensorless homing. The hardware specification explicitly identifies sensorless homing on AD5M as a critical defect: *"Incorrect Baseline Assumptions: Sensorless StallGuard on mainboard pins PC4 / PC5; Verified Hardware Realities: Physical limit switches wired to Toolhead MCU... Gantry impacts frame during homing; mainboard pins PC4/PC5 map to Z-Step and Z-UART."* This module represents dead/misleading code that violates the negative hardware constraint.
  - **Discrepancy 2B (Non-Sequential X/Y Coordinator)**: In `crates/vectra-host/src/homing_coordinator.rs:34-44`, the homing coordinator defines:
    ```rust
    pub enum SplitMcuHomingState {
        Idle,
        ZCoarseSearch25MmS,
        CoarseSearch25MmS,
        Retracting5Mm,
        FineLatch2_5MmS,
        HomedAtOrigin110Mm { latched_x_nm: i64, latched_y_nm: i64 },
    }
    ```
    Although Z homing precedes X/Y (`ZCoarseSearch25MmS` $\to$ `on_z_endstop_latch` $\to$ `CoarseSearch25MmS`), the coordinator handles X and Y simultaneously in `CoarseSearch25MmS` and `FineLatch2_5MmS`. The specification and community reference configuration (`ad5m_klipper_base.cfg:280-286`) strictly demand serial order: `G28 Z0` $\to$ `G28 X0` $\to$ `G28 Y0`. In CoreXY kinematics, simultaneous diagonal search can drive the gantry into corner tabs.

### 4.3 Focus Area 3: TMC2209 Single-Wire UART & Extruder Enable
- **Specification Source**:
  - `Flashforge Adventurer 5M (AD5M Non-Pro) Audited Hardware Reference Report.txt` lines 68–90, 100–104, 133–136.
  - `ORIGINAL_REQUEST.md` line 24: *"TMC2209 single-wire UART addressing: X on `PC2`, Y on `PA4`, Z on `PC5`, Extruder on `eboard:PB10` (Addr `0x00`, $R_{\text{sense}} = 0.100\ \Omega$). Extruder enable pin on `!eboard:PB12`."*
- **Audit Findings**:
  - **Addressing & Rsense**: `crates/vectra-core/src/hardware_map.rs:213-231` verifies slave address `0x00`, $R_{\text{sense}} = 0.100\ \Omega$, dedicated pins `PC2`, `PA4`, `PC5`, `eboard:PB10`.
  - **Current Scaling**: IHOLD_IRUN registers are correctly defined: X/Y = `0x0008_1616` (0.90A RMS), Z = `0x0004_0E0E` (0.60A RMS), Extruder = `0x0006_1313` (0.80A RMS).
  - **Discrepancy 3A (Extruder Enable Pin Reference Conflict)**: The Hardware Reference Report lines 104, 119, 135, 155, 311 lists the enable pin as `!eboard:PB3`. However, the physical trace routing, community Klipper baseline (`ad5m_klipper_base.cfg:60`), and `ORIGINAL_REQUEST.md:24` establish that the physical pin is `!eboard:PB12`. In `crates/vectra-core/src/hardware_map.rs:175-177`, both constants are aliased to `12`. However, in `crates/vectra-mcu-tool/src/extruder_hotend.rs:4`, the comments still cite `!eboard:PB3`.
  - **Discrepancy 3B (Missing Physical Half-Duplex Bit-Bang Transceiver)**: `crates/vectra-mcu-main/src/tmc2209.rs` models write datagrams and read request datagrams in memory. However, neither `vectra-mcu-main` nor `vectra-mcu-tool` implements the physical half-duplex single-wire UART transceiver routine to actually transmit these bits across GPIO pins `PC2`, `PA4`, `PC5`, and `PB10`.

### 4.4 Focus Area 4: Mainboard 350W PSU Power Governor
- **Specification Source**:
  - `Flashforge Adventurer 5M (AD5M Non-Pro) Audited Hardware Reference Report.txt` lines 258–265, 274.
  - `ORIGINAL_REQUEST.md` line 25: *"Mainboard 350W PSU power governor enforcing a strict 330W (94.3%) ceiling by dynamically throttling bed PWM over UART5 (`PB9` / `TIM4_CH4`)."*
- **Audit Findings**:
  - **Governor Definition**: `PsuPowerBudgetGovernor` in `crates/vectra-host/src/peripherals.rs:403-442` correctly defines `max_psu_watts: 350.0`, `safe_ceiling_watts: 330.0` (94.28%), `bed_max_watts: 250.0`, `hotend_max_watts: 50.0`, `base_electronics_watts: 18.0`, and dynamic stepper power $P_{\text{stepper}} = 12.0 + 32.0 \times \frac{|\ddot{q}|}{20,000}$.
  - **Discrepancy 4A (Unwired Governor on Host)**: `PsuPowerBudgetGovernor` is not instantiated or invoked in `Core0HostExecutive`, `Core1RealTimeExecutive`, or `VectraHostExecutive` (`crates/vectra-host/src/executive.rs`). During real-time 4 kHz motion planning, the governor is never evaluated.
  - **Discrepancy 4B (Missing UART5 Capped Duty Opcode)**: In `crates/vectra-mcu-main/src/protocol_executive.rs:148-152`, command opcode `0xB3` only takes `target_c` and `enable_steppers`. There is no opcode or wire format to receive the throttled bed PWM duty limit from the host.
  - **Discrepancy 4C (Uncapped Local Bed PID)**: In `crates/vectra-mcu-main/src/thermal_fans.rs:83-89`, `MainboardThermalFanController::update_10hz()` computes bed PWM using its local PID algorithm and outputs up to 255 (100% duty). It has no internal clamp variable to apply the host's power ceiling.

### 4.5 Focus Area 5: Vector Tables, Interrupts & LIS2DW12TR SPI1 DMA
- **Specification Source**:
  - `Flashforge Adventurer 5M (AD5M Non-Pro) Audited Hardware Reference Report.txt` lines 142–149, 280–320.
  - `System Architecture Specification` Section 2 & 3.
  - `ORIGINAL_REQUEST.md` lines 15, 45, 48.
- **Audit Findings**:
  - **Cortex-M4 Vector Tables**: `crates/vectra-mcu-main/src/boot.rs` and `crates/vectra-mcu-tool/src/boot.rs` implement 70-word vector tables placed at `0x0800_A000` with initial SP `0x2002_4000`. The build script `scripts/build-bare-metal.sh` extracts flat binaries and validates vector headers successfully.
  - **Discrepancy 5A (Toolhead DMA Buffer Sizing)**: In `crates/vectra-mcu-tool/src/boot.rs:143`, `SPI1_DMA_RX_BUFFER` is declared as `[u8; 6]`. The specification requires streaming 16 samples ($16 \times 6 = 96\text{ bytes}$) per DMA burst. Although `Lis2dw12PingPongDmaBuffer` (96 bytes) is defined in `lis2dw12.rs:129`, it is not linked to the bare-metal DMA ISR.
  - **Discrepancy 5B (Missing Batch COBS Streaming)**: `ToolheadIsrDispatcher::on_spi1_dma_rx_irq` (`interrupts.rs:59`) and `ToolheadMcuExecutive::tick_3200hz_accelerometer` (`tool_executive.rs:48`) generate single 8-byte `AccelTelemetryFrame`s with CRC-8. They do not assemble the 106-byte `AccelTelemetryBatch` with CRC-32C and COBS framing defined in `cobs_wire.rs:527`.
  - **Discrepancy 5C (Stubbed Host IRQ Vector)**: In `crates/vectra-host/src/boot.rs:145-146`, the ARMv7-A exception vector `_irq_entry` consists of a single instruction:
    ```assembly
    _irq_entry:
        subs pc, lr, #4
    ```
    It does not preserve registers, read `GICC_IAR` (`0x0302_200C`), dispatch through `Gic400InterruptDispatcher`, or write `GICC_EOIR` (`0x0302_2010`).
  - **Discrepancy 5D (Empty Host Firmware Binary)**: `firmware/host/src/main.rs:12-16` contains an empty `loop {}` in `_start()`. The host bare-metal binary does not boot the MMU, GIC-400, or Core 1.
  - **Discrepancy 5E (Missing DSP Frequency Shift Trigger)**: In `crates/vectra-host/src/executive.rs:382-390`, `on_vibration_hook()` calls `update_rls_sample()`, but does not evaluate $|\Delta f_n| > 1.5\text{ Hz}$ or trigger the 20 ms Hann window raised-cosine crossfade via `start_crossfade_20ms()`.

---

## 5. Architectural Gap Summary & Remediation Roadmap

The following table summarizes all identified gaps across the codebase and specifies the required clean-room pure Rust implementation:

| Subsystem | Source File Citation | Discovered Gap | Required Specification Parity |
|---|---|---|---|
| Bed Leveling | `crates/vectra-mcu-main/src/bed_leveling.rs:154` | Latch acceptance allows $F \le 266\text{ g}$ (`PROBE_TRIGGER_MAX_GRAMS + 50`) | Clamp upper latch acceptance strictly to $216\text{ g}$ ($\approx 2.0\text{ N}$) |
| Bed Telemetry | `crates/vectra-mcu-main/src/protocol_executive.rs:132` | Opcode `0xB2` does not serialize `H7` weight telemetry back to Host Core 1 | Add 100 Hz UART5 telemetry response frame `[0xB5, weight_h, weight_l, status, crc8]` |
| Homing Loop | `crates/vectra-mcu-main/src/stallguard_tuner.rs:1-210` | 210 lines of StallGuard auto-tuner contradicting negative constraint | Deprecate / isolate module; enforce 100% mechanical microswitches |
| Homing Order | `crates/vectra-host/src/homing_coordinator.rs:34-107` | Combined `CoarseSearch25MmS` treats X and Y concurrently | Implement explicit sequential states: `ZHoming` $\to$ `ZRetract` $\to$ `XHoming` $\to$ `XRetract` $\to$ `YHoming` $\to$ `YRetract` $\to$ `Homed` |
| TMC2209 UART | `crates/vectra-mcu-main/src/tmc2209.rs` & `registers.rs` | Datagrams generated in memory but no half-duplex bit-banging IO routine | Implement pure Rust timer/GPIO bit-bang transmitter for single-wire half-duplex UART |
| Extruder Enable | `crates/vectra-mcu-tool/src/extruder_hotend.rs:4` | Doc comments cite `!eboard:PB3` instead of verified `!eboard:PB12` | Update all comments and references strictly to `!eboard:PB12` |
| PSU Governor | `crates/vectra-host/src/executive.rs:296-348` | `Core1RealTimeExecutive::step_4khz_tick` does not evaluate `PsuPowerBudgetGovernor` | Integrate `PsuPowerBudgetGovernor` into Core 1 step loop to calculate dynamic bed PWM cap |
| Bed PWM Wire | `crates/vectra-mcu-main/src/protocol_executive.rs:148` | Opcode `0xB3` only takes target temp, lacks duty cycle cap | Add `0xB4` dynamic bed PWM throttle frame: `[0xB4, max_bed_duty_u8, 0, 0, crc8]` |
| Bed PID Clamp | `crates/vectra-mcu-main/src/thermal_fans.rs:88` | Local PID clamps to 255 regardless of PSU power envelope | Clamp `bed_pwm_duty_pb9` to `max_allowed_duty` received from Host Core 1 |
| SPI1 DMA Buffer | `crates/vectra-mcu-tool/src/boot.rs:143` | `SPI1_DMA_RX_BUFFER` is `[u8; 6]` instead of 96 bytes (16 samples) | Expand DMA buffer to `[u8; 96]` and wire `Lis2dw12PingPongDmaBuffer` |
| Accel Batch | `crates/vectra-mcu-tool/src/tool_executive.rs:48` | Emits single 8-byte frames instead of `AccelTelemetryBatch` | Wire 16-sample burst into `AccelTelemetryBatch` with CRC-32C and COBS framing |
| Host IRQ Entry | `crates/vectra-host/src/boot.rs:145-146` | `_irq_entry` is a dummy `subs pc, lr, #4` stub | Implement full ARMv7-A IRQ context save/restore, GICC_IAR read, GIC dispatch, and GICC_EOIR write |
| Host Main Exec | `firmware/host/src/main.rs:12-16` | Standalone host binary is empty `loop {}` | Initialize MMU, GIC-400 distributor/CPU interface, and invoke `VectraHostExecutive` |
| DSP Crossfade | `crates/vectra-host/src/executive.rs:382-390` | `on_vibration_hook` does not check $|\Delta f_n| > 1.5\text{ Hz}$ | Add threshold comparison and trigger `start_crossfade_20ms()` on Core 1 controller |
