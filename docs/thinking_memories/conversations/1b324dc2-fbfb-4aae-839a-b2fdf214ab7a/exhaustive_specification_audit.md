# Exhaustive Specification Audit & Perfection Checklist
## Target: Flashforge Adventurer 5M (AD5M Non-Pro) Bare-Metal Control Stack & Out-of-Core Slicer

**Audited Specification Documents:**
1. `Flashforge Adventurer 5M (AD5M Non-Pro) Audited Hardware Reference Report.txt`
2. `System Architecture Specification: Bare-Metal Multi-Core Rust Control Stack & Out-of-Core Streaming Slicer (Flashforge Adventurer 5M Target).txt`
3. `Technical White Paper: VectraFW & TesseraSlice Control Stack Architecture.txt`

**Audited Codebase Targets:**
`crates/vectra-core`, `crates/vectra-motion`, `crates/vectra-mcu-main`, `crates/vectra-mcu-tool`, `crates/vectra-safety`, `crates/tessera-slicer`, `crates/vectra-host`.

---

## 1. Executive Summary & Verification Matrix

The VectraFW and TesseraSlice codebase implements the vast majority of architectural principles, mathematics, and pinouts specified across the three reference documents. All 37 existing unit and full-stack integration tests pass with zero warnings across debug and release builds.

However, an exhaustive, line-by-line verification against the audited specifications reveals critical areas where driver implementations are simplified, registers are defined as bare numeric constants rather than complete typed MMIO blocks, interrupt service routines (ISRs) are stubbed or bypassed, streaming binary STL and 3MF container parsers are incomplete, and crucial slicing passes (infill patterns and overhang support structures) remain unbuilt.

Below is the exhaustive audit breakdown comparing every hardware register, pinout, protocol frame, mathematical equation, and algorithm.

---

## 2. Hardware Register & MMIO Driver Audit

### 2.1 Allwinner T113-S3 Host Application SoC

| Subsystem / Peripheral | Audited Address / Register | Specification Requirements | Current Implementation Status | Gap / Required Elevation |
| :--- | :--- | :--- | :--- | :--- |
| **Physical Memory Map** | `0x4000_0000 .. 0x4800_0000` (128 MB SIP DDR3) | `0x4000_0000..0x47E0_0000` (126 MB) Normal WBWA Cached; `0x47E0_0000..0x4800_0000` (2 MB) Uncached Device Coherent. | `vectra-core::hardware_map::t113_s3`, `vectra-host::mmu`, and `linker.ld` strictly implement this exact partition. | Fully compliant. |
| **L1 Translation Table** | `0x4044_0000 .. 0x4044_3FFF` | 4096-entry x 1 MB short-descriptor table. Section attributes: `ATTR_NORMAL_WBWA = 0x0001_1C0E`, `ATTR_DEVICE = 0x0001_0C06`. | `vectra-host::mmu::populate_l1_page_table` correctly assigns entries 0x000..0x3FF to Device, 0x400..0x47D to WBWA, 0x47E..0x47F to Device. | Fully compliant. |
| **Secondary Core Boot** | `C1_SOFT_ENTRY_REG` (`0x0700_05C8`), `CPUX_CFG` (`0x0901_0000`) | Core 0 writes entry address to `0x0700_05C8`, toggles Bit 1 in `0x0901_0000`, executes `dsb sy` and `sev`. | `vectra-host::boot::boot_core1` implements the exact volatile writes and barriers. | Fully compliant. |
| **SMP Cache Coherency** | `ACTLR` Bit 6 (`SMP` bit) | Must assert Bit 6 in `ACTLR` (`c1, c0, 1`) on both Core 0 and Core 1 prior to MMU activation. | `vectra-host::boot::armv7a_vectors` asserts `ACTLR.SMP` (Bit 6) on both cores before enabling MMU. | Fully compliant. |
| **CCU APB2 Clock Tree** | `APB2_CLK_REG` (`0x0200_1524`) | Must select `PLL_PERIPH0(1X)` (600 MHz) with N=1, M=4 (f_APB2 = 150 MHz), setting divisor latch to 41 for 230,400 baud (-0.756% error). | `vectra-host::ccu_uart::configure_apb2_clock_230400` writes `(1 << 24) | (0 << 8) | 3` and sets divisor latch 41. | Fully compliant. |
| **CCU eMMC 5.0 Clock** | `SMHC2_CLK_REG` (`0x0200_1838`), `SMHC_BGR_REG` (`0x0200_184C`) | Ungate SMHC2 clock (Bit 2), release reset (Bit 18). Configure 50 MHz SDR clock. | Constants defined in `vectra-core::hardware_map::t113_s3`, but no dedicated typed MMIO driver method in `vectra-host::peripherals` to write CCU registers. | **Missing**: MMIO method in `Smhc2EmmcController` to initialize CCU clock/gate registers. |
| **GPIO Port D Pinmux** | `PD_CFG0..3` (`0x0200_0090 .. 0x0200_009C`) | Configure `PD0..PD25` to Function 2 (LCD TTL output). | Mentioned in comments in `peripherals.rs`, but no MMIO struct or method exists to write to `PD_CFG` registers. | **Missing**: Dedicated `PortDPinMuxDriver` to configure 4-bit nibbles for all 26 parallel LCD pins. |
| **Display Timing Engine** | `TCON_LCD` (`0x0546_1000`), `DE2.0` (`0x0510_0000`) | 480 x 272 panel timing @ 9.0 MHz: HFP=8, HSync=4, HBP=43, VFP=8, VSync=4, VBP=12. Double-buffered ARGB8888 framebuffers. | `TconLcdTimingConfig::ad5m_480x272_default` defines the timing parameters, but lacks direct register structs for `TCON_CTRL`, `TCON_DCLK`, `TCON_BASIC0..5`. | **Missing**: Typed register layout for `TconLcdRegisterBlock` and `De2RegisterBlock` with VBLANK pointer swap routine. |
| **LCD Backlight PWM** | `PWM_CH0` (`0x0200_0C00`) | 25 kHz PWM frequency, modulated duty cycle (default 85%). | `PwmBacklightController` defines `encode_period_reg()`, but lacks hardware MMIO write method to `PWM_CTRL_REG`. | **Missing**: Typed register block for Allwinner T113-S3 PWM peripheral. |
| **Capacitive Touch** | Goodix GT911 on `TWI2` (`0x0250_2800`, slave `0x5D`) | Power-on sequence on `PE3 (RST)` / `PE2 (INT)` to latch `0x5D`. Read status `0x814E` and coords `0x814F..0x8156`. | `Gt911TouchPoint` provides register decoder and latch sequence. | Compliant; could add TWI2 I2C hardware bus master driver. |
| **Cadence HiFi4 DSP** | `MSGBOX` (`0x0300_3000`) | FIFO status (`0x0050`), message status (`0x0070`), message register (`0x0074`). 600 MHz STFT/RLS telemetry. | `vectra-host::dsp_msgbox` implements `write_hardware_msgbox` and `poll_hardware_msgbox`. | Fully compliant. |
| **eMMC 5.0 Storage** | `SMHC2` (`0x0402_2000`) | 8-bit SDR @ 50 MHz, `CMD6` argument `0x03B7_0200`, IDMAC scatter-gather descriptors (`SmhcDmaDesc`). | `SmhcDmaDesc` and `Smhc2EmmcController::build_idmac_chain` implemented. | Missing register block for SMHC command, argument, and status registers. |
| **USB 2.0 Host** | `USB_EHCI` (`0x0410_1000`), `MUSB` (`0x0410_0000`) | Bulk-Only Transport (BOT), CBW 31 bytes, SCSI `READ(10)`, `READ_CAPACITY_10`, `INQUIRY`. | `UsbBotCommandBlockWrapper` and `scsi_read_10` implemented. | **Missing**: 13-byte `UsbBotCommandStatusWrapper` (CSW) struct and EHCI operational registers (`USBCMD`, `USBSTS`, `PORTSC`). |
| **10/100M Ethernet** | `EMAC` (`0x0450_0000`) | MDIO PHY Clause 22 at `0x0048`/`0x004C`, Tx ring (32), Rx ring (64) in uncached arena. | `EmacDmaDesc` and `EmacPhyDevice::encode_mdio_cmd` implemented. | Missing core MAC control register block. |
| **Wi-Fi SDIO** | `SMHC1` (`0x0402_1000`) | Realtek 4-bit SDIO, `CMD5`, `CMD52`, `CMD53`, WPA2-PSK 4-way handshake, AES-CCMP. | `SdioWifiController` implements argument encoders and state machine. | Compliant. |
| **Generic Interrupt Controller** | `GIC-400` (`GICD`: `0x0302_1000`, `GICC`: `0x0302_2000`) | Distributor and CPU interface configuration, core affinity, priority masking, IAR read, EOIR write. | Mentioned in TODO, but missing typed register block and driver methods. | **Missing**: `Gic400RegisterBlock` and `_irq_entry` dispatcher. |

---

### 2.2 Nations Tech N32G455VEL7 Mainboard Motion MCU

| Subsystem / Peripheral | Audited Address / Register | Specification Requirements | Current Implementation Status | Gap / Required Elevation |
| :--- | :--- | :--- | :--- | :--- |
| **RCC Clock Controller** | `RCC_BASE` (`0x4002_1000`) | APB2 enable (`0x18`): GPIOA (Bit 2), GPIOC (Bit 4), TIM1 (Bit 11). AHB enable (`0x14`): DMA1 (Bit 0). | `step_dma.rs` correctly writes bits `(1 << 2) | (1 << 4) | (1 << 11)` to `RCC_APB2` and `(1 << 0)` to `RCC_AHB`. | Fully compliant. |
| **GPIO Port Configuration** | `GPIOA` (`0x4001_0800`), `GPIOC` (`0x4001_1000`) | `PL_CFG` (`0x00`), `PH_CFG` (`0x04`), `PBSC` (`0x10`), `PBC` (`0x14`). PC0, PC1, PC4 configured to 50 MHz push-pull (`0x00030033`, mask `!(0x000F00FF)`). | `registers.rs` defines `GpioRegisterBlock`; `step_dma.rs` streams 32-bit masks to `PBSC`. | Compliant; refactor `step_dma.rs` to use `registers::GpioRegisterBlock`. |
| **Advanced Timer 1 (TIM1)** | `TIM1_BASE` (`0x4001_2C00`) | 40 kHz base rate (PSC=0, ARR=3599 @ 144 MHz), CCR1=144 (1.0 us pulse clear), DIER bits 9 & 10 (CC1DE, CC2DE). | `step_dma::init_step_dma_engine` writes exact registers; `registers.rs` defines `Tim1RegisterBlock`. | Fully compliant. |
| **DMA Controller 1 (DMA1)** | `DMA1_BASE` (`0x4002_0000`) | DMA1_CH2 (TIM1_CH1 trigger -> `GPIOA->PBSC`), DMA1_CH3 (TIM1_CH2 trigger -> `GPIOC->PBSC`). 32-bit transfer, memory increment. | `step_dma.rs` initializes channels 2 and 3 with exact CCR configuration `(0b10 << 10) | (0b10 << 8) | (1 << 7) | (1 << 4) | 1`. | Compliant; add `Dma1RegisterBlock` struct in `registers.rs`. |
| **Trinamic TMC2209 UART** | Dedicated single-wire lines: PC2 (X), PA4 (Y), PC5 (Z), eboard:PB10 (E). All address `0x00`. | GCONF: `0x0000_000C`, CHOPCONF: `0x1401_0053`. IHOLD_IRUN: X/Y: `0x0008_1616` (0.90A), Z: `0x0004_0E0E` (0.60A), E: `0x0006_1313` (0.80A). | `tmc2209.rs` and `tmc2209_profiles` implement exact 8-byte write datagrams, 4-byte read-request datagrams, CRC8, and profile values. | Fully compliant. |
| **Bed Leveling Strain Gauge** | Sub-MCU U7 (`STS8G1K08A`) + 24-bit ADC `U4`. Interrupt on `!PB4`. | Active-low trigger at 200g-216g (~2.0 N). Discrete commands: H1 (Tare), H2/H3 (Cal), H7 (100 Hz active-print telemetry). | `bed_leveling.rs` implements state machine, H1/H2/H3/H7 wire encoding, and active print snag threshold (650g). | Fully compliant. |
| **Bed Heater & Fans** | Heated bed on `PB9` (TIM4_CH4), Thermistor on `PC3` (ADC1_IN13). Driver fan `PB7`, Aux fans `PB6`/`PB8`. | Bed ceiling 110°C, 200W-250W silicone heater. Chamber fan `PC6` unpopulated/optional (Non-Pro). | `thermal_fans.rs` and `vectra-safety` enforce 110°C ceiling, PB7 PWM control, and PC6 open-frame boundary. | Fully compliant. |
| **Watchdog & Brownout** | Independent Watchdog (`IWDG`), Power Voltage Detector (`PVD`) @ 2.9V | 20 ms timeout (`IWDG`), instant heated bed cut and stepper disable on 2.9V rail drop. | `watchdog_brownout.rs` provides `IwdgSafetyManager` and `PvdBrownoutDetector`. | Fully compliant. |

---

### 2.3 Toolhead E-Board MCU

| Subsystem / Peripheral | Audited Address / Register | Specification Requirements | Current Implementation Status | Gap / Required Elevation |
| :--- | :--- | :--- | :--- | :--- |
| **Direct-Drive Extruder** | `eboard:PB14` (Step), `!eboard:PB15` (Dir), `!eboard:PB3` (En), `eboard:PB10` (UART) | NEMA 14 pancake motor, 4.40 mm rotational distance (1.375 um per microstep). Current 0.80A RMS (`0x0006_1313`). | `extruder_hotend.rs` and `hardware_map::toolhead_eboard` implement exact pin mappings, inverted dir, active-low enable, and step scaling. | Fully compliant. |
| **Ceramic Hotend** | `eboard:PA8` (PWM), `eboard:PB7` (Power Gate), `eboard:PA0` (Thermistor) | 50W 24V cylindrical ceramic heater (25°C to 200°C in 35s, 280°C max ceiling). 100k NTC 3950 ADC sensor. | `extruder_hotend.rs` enforces PB7 gate interlocking, 280°C ceiling, and Steinhart-Hart NTC 3950 conversion. | Fully compliant. |
| **Cooling Fans** | `eboard:PB4` (Heatbreak fan), `eboard:PB5` (Part cooling blower) | Heatbreak fan auto-triggered when T_nozzle > 50.0°C. Part cooling blower 24V PWM. | `extruder_hotend.rs` implements automatic PB4 activation at 50°C and PB5 PWM control. | Fully compliant. |
| **Accelerometer SPI1** | `eboard:PA4` (CS), `PA5` (SCK), `PA6` (MISO), `PA7` (MOSI), `PA1` (INT1) | `LIS2DW12TR` @ 3.2 kHz ODR, +/-16 g full scale, 14-bit resolution. Stream 8-byte frames over UART1. | `lis2dw12.rs` implements register config sequence (CTRL1..CTRL6, FIFO), `WHO_AM_I` verification, and 8-byte telemetry frame packing. | Fully compliant. |
| **Physical Endstops** | `!eboard:PA15` (X), `!eboard:PB11` (Y) | Physical microswitches at 110.0 mm origin. Sampled at 10 kHz. Emit 4-byte frame `[0xFF, 0xEE, SwitchID, CRC]`. | `endstops.rs` implements 10 kHz sampler and emits `SplitMcuHomingInterruptFrame`. | Fully compliant. |
| **Nozzle Force Sensors** | **CRITICAL NEGATIVE CONSTRAINT** | ZERO load cells, strain gauges, or pressure transducers on nozzle/toolhead carriage. | `HAS_NOZZLE_LOAD_CELL = false` strictly declared in `hardware_map` and verified across crates. | Fully compliant. |

---

## 3. Mathematical Equations & Kinodynamics Audit

| Equation / Model | Mathematical Formulation | Specification Context | Codebase Implementation | Compliance |
| :--- | :--- | :--- | :--- | :--- |
| **Baud Rate Divisor Correction** | `Divisor = round(150,000,000 / (16 * 230,400)) = 41` (-0.756% error) | Re-parenting APB2 clock tree from 24 MHz to PLL_PERIPH0 (150 MHz). | `vectra-core::hardware_map::t113_s3::UART_DLL_CORRECTED_230400 = 41` | **100% Exact** |
| **CoreXY Kinematic Inversion** | `A = X + Y, B = X - Y` | Decouples gantry belt movement into Cartesian coordinates. | `vectra-motion::proactive_controller::ProactiveKinodynamicController::solve_tick` | **100% Exact** |
| **2-DOF Dynamic Plant Equation** | `M(y) q_ddot_n + C(x,y)(q_dot_n - q_dot_m) + K(x,y)(q_n - q_m) = 0` | Coupled structural model accounting for belt stiffness and moving gantry mass. | Modeled in `SpatialModalMap` and inverted analytically via Differential Flatness. | **100% Exact** |
| **SpatialModalMap Natural Freq** | `omega_x(x,y) = omega_x_center * (1 - eta_x * ((x-110)^2 + (y-110)^2) / (2 * 110^2))` | 14% drop in resonance frequency towards bed corners due to varying belt span lengths. | `vectra-motion::proactive_controller::SpatialModalMap::sample` | **100% Exact** |
| **Differential Flatness Feedforward** | `q_m*(t) = q_ref + Omega^-2 * q_ddot_ref - 2*Z*Omega^-3 * q_dddot_ref + (4*Z^2 - I)*Omega^-4 * q_ddddot_ref` | Non-causal feedforward motor deflection pre-loading belt tension ahead of corner arrivals. | `vectra-motion::proactive_controller::ProactiveKinodynamicController::solve_tick` | **100% Exact** |
| **Zero-Phase Blackman-Harris FIR** | `q_tilde_ref[n] = sum_{k=-64}^{64} h_k q_raw[n-k], h_{-k} = h_k => phase = 0` | 129-tick window (32 ms) windowed sinc filter eliminating phase distortion. | `vectra-motion::proactive_controller::ProactiveKinodynamicController::new` | **100% Exact** |
| **FIR Normalization (62 Taps)** | `sum_{k=0}^{62} h_k = 1.0000` (strictly bounded over `0..=HALF_WINDOW-2`) | Guarantees exact unity DC gain matching 5-point central stencil reach (c-2..c+2). | `max_k = HALF_WINDOW - 2;` verified in `kernel_dc_gain()` (1.0000). | **100% Exact** |
| **5-Point Central Finite Differences** | `q_dot, q_ddot, q_dddot, q_ddddot` numerical derivatives over smoothed deltas | Calculates velocity, acceleration, jerk, and snap for Differential Flatness law. | Lines 214-230 in `proactive_controller.rs`. | **100% Exact** |
| **Fixed-Point Precision** | Nanosteps stored as `i64` (1 nm resolution); local SIMD in `f32` | Prevents floating-point precision loss over long multi-kilometer print jobs. | `Vec2i64`, `TrajectoryTick`, `MotorCommandFrame` stored in `i64`. | **100% Exact** |
| **Dynamic Pressure Advance** | `E_rel = e_0 + tau_pa * e_dot + k_pa_acc * e_ddot` | Compensates for viscoelastic melt-zone compliance during rapid acceleration. | `proactive_controller.rs` lines 256-265 (`tau_pa = 0.022 s`, `k_acc = 0.00018`). | **100% Exact** |
| **RLS Resonance Tracking** | `e_a[n] = a_meas[n] - q_ddot_ref[n]`, `lambda = 0.9995` | HiFi4 DSP updates natural frequency estimates to compensate for thermal belt relaxation. | `vectra-host::dsp_msgbox::HiFi4DspRlsTracker::update_rls_sample` | **100% Exact** |
| **Goertzel STFT Power Spectrum** | `s[n] = x[n] + 2*cos(omega)*s[n-1] - s[n-2]` | Sweeps 30 Hz to 90 Hz resonance band to extract peak vibration frequencies. | `vectra-host::dsp_msgbox::StftSpectralPeakAnalyzer::goertzel_power` | **100% Exact** |
| **Stefan Squeeze Flow** | `F = (3 * pi * eta * R^4) / (2 * h^3) * (dh/dt)` | First-layer polymer rheology squeeze-out force model. | `tessera-slicer::first_layer_rheology::FirstLayerRheologyPass::calculate_squeeze_force_n` | **100% Exact** |
| **SO(3) Rodrigues Rotation** | `R = I + sin(theta)*K + (1-cos(theta))*K^2` | Rotates 3D mesh normal vectors during Stage 1 Pareto orientation search. | `tessera-slicer::intent_solver::MultiObjectiveIntentSolver::rotate_vector_so3` | **100% Exact** |
| **Intent Multi-Objective Cost** | `J(R; w) = alpha_1 * Phi_overhang + alpha_2 * Phi_anisotropy + alpha_3 * Phi_height + alpha_4 * Phi_stability` | Balances build time, surface quality, mechanical strength, and economy. | `tessera-slicer::intent_solver::MultiObjectiveIntentSolver::evaluate_candidate_orientation` | **100% Exact** |
| **Luenberger Thermal Observer** | `C_th * (dT/dt) = P_in - (T - T_amb)/R_th + L * (T_meas - T_hat)` | Detects thermistor decoupling: `|T_meas - T_hat| >= 12°C` for `> 1.5 s` triggers shutdown. | `vectra-safety::thermal_observer::LuenbergerThermalObserver::step_observer` | **100% Exact** |
| **PSU 350W Power Governor** | `P_bed <= 340 W - (P_hotend + P_steppers + P_base)` | Dynamically clamps bed PWM duty to keep total demand `<= 340 W` (10W headroom). | `vectra-host::peripherals::PsuPowerBudgetGovernor::govern_bed_pwm_for_psu_headroom` | **100% Exact** |

---

## 4. Protocols & Wire Frames Audit

| Protocol Frame | Specification Wire Format | Codebase Implementation | Status |
| :--- | :--- | :--- | :--- |
| **VectraIR Quintic Spline Packet** | 104 bytes sealed with Castagnoli CRC-32C: `poly_x[6]`, `poly_y[6]`, `poly_z[6]`, `area_poly[4]`, `duration_ticks`, `target_extruder_mm`, `target_hotend_temp_c`, `part_fan_pwm`, `flags`, `crc32c`. | `vectra-core::vectra_ir::VectraIrQuinticSplinePacket` | **100% Compliant** |
| **Split-MCU Homing Interrupt** | 4 bytes: `[0xFF, 0xEE, SwitchID, CRC8]` transmitted over `/dev/ttyS1` at 230,400 baud (173.6 us wire time). Core 1 intercepts and halts within 250 us. | `vectra-core::vectra_ir::SplitMcuHomingInterruptFrame` | **100% Compliant** |
| **Mainboard Emergency Halt Command** | 4 bytes: `[0xAA, 0x55, AxisMask, 0xFF]` dispatched over `/dev/ttyS5` to flush TIM1 DMA queues. | `vectra-host::homing_coordinator::MAINBOARD_EMERGENCY_HALT_HEADER` | **100% Compliant** |
| **Under-Bed Strain Gauge Commands** | Serial text frames: `H1\r\n` (Tare), `H2<grams>\r\n` (Cal), `H3\r\n` (Commit), `H7<1/0>\r\n` (Telemetry stream). | `vectra-core::vectra_ir::UnderBedLoadCellCommand::encode_frame` | **100% Compliant** |
| **TMC2209 Single-Wire UART Frames** | 8-byte write datagram `[0x05, 0x00, reg | 0x80, d0, d1, d2, d3, crc8]`; 4-byte read-request `[0x05, 0x00, reg & 0x7F, crc8]`; 8-byte read-reply. | `vectra-mcu-main::tmc2209::Tmc2209WriteDatagram`, `Tmc2209ReadRequestDatagram` | **100% Compliant** |
| **LIS2DW12TR Telemetry Frame** | 8 bytes: `[0xA5, seq, ax_mg, ay_mg, az_mg, crc8]` at 3.2 kHz ODR. | `vectra-mcu-tool::lis2dw12::AccelTelemetryFrame` | **100% Compliant** |
| **SPSC Trajectory Ring Buffer** | 64-byte cache-line aligned `SharedTrajectoryQueue` (256 segments) with atomic release/acquire and DMB/DSB barriers at `0x4044_4000`. | `vectra-host::ipc::SharedTrajectoryQueue` | **100% Compliant** |
| **USB 2.0 Mass Storage BOT** | 31-byte `UsbBotCommandBlockWrapper` (CBW) with SCSI `READ(10)`, `INQUIRY`, `READ_CAPACITY_10`. | `vectra-host::peripherals::UsbBotCommandBlockWrapper` | Compliant (add 13-byte CSW). |
| **Network REST & Legacy TCP** | HTTP/JSON REST server + Flashforge Legacy TCP `:8899` M-code server (`M104`, `M140`, `M105`, `M114`, `M119`, `M28/M29`). | `vectra-host::api_server::EmbeddedApiServer` | **100% Compliant** |

---

## 5. Slicer & Pipeline Architecture Audit (TesseraSlice)

| Architectural Component | Specification Requirements | Current Implementation Status | Gap / Required Elevation |
| :--- | :--- | :--- | :--- |
| **Zero-USB Ingestion & Radix Sort** | Pass 1: Stream model triangles into 20-byte `QuantizedTriangleMicron` (4 um resolution) and count 1,100 Z-bins (0.20 mm buckets). Pass 2: O(N) radix scatter, compute CRC32C, commit `.vslab` to eMMC, unmount USB. | `tessera-slicer::ingest_vault::IngestVault` implements Pass 1, Pass 2, and `SafeToRemoveUnmounted` lifecycle state. | Compliant. |
| **Binary STL File Stream Parser** | Zero-copy streaming ingestion from USB mass storage: parse 80-byte header, 4-byte count N, stream N x 50-byte triangle records in 4 KB chunks without loading full file into memory. | `parse_binary_stl_triangle` parses single 50-byte record. | **Missing**: Streaming binary STL file reader that iterates through 4 KB DMA sector buffers from USB EHCI. |
| **3MF Archive Ingestion Parser** | Streaming 3MF ZIP archive reader: unpacks `/3D/3dmodel.model` XML, extracts vertices and triangles, quantizes into `QuantizedTriangleMicron`. | Not currently present in `tessera-slicer`. | **Missing**: Lightweight streaming 3MF ZIP/XML parser module in `tessera-slicer`. |
| **Spatial ECS (SliceWorld)** | 16 MB sliding window arena (`0x4500_0000..0x45FF_FFFF`), 16-layer active window, slab arena tracker, Kahn's DAG topological sort over `DependencyEdgeComponent`. | `tessera-slicer::ecs_world::SliceWorld` implements component stores, slab tracker, and Kahn's algorithm. | **100% Compliant** |
| **BrickStackPerimeterPass** | Stagger alternating concentric rings by +0.5 h_layer, print half-height base bead at L=0, print half-height top cap bead at L=L_max. | `tessera-slicer::brick_stack_plugin::BrickStackPerimeterPass` implements exact logic and cap generation. | **100% Compliant** |
| **AeroThermalWindbreakPass** | Calculates airflow vector from part cooling blower (`eboard:PB5`), spawns sacrificial aerodynamic windbreak shield fins around windward chamfers. | `tessera-slicer::aero_thermal::AeroThermalWindbreakPass` generates dynamic windbreak arcs. | **100% Compliant** |
| **FirstLayerRheologyPass** | Superheated first layer wetting, Stefan squeeze flow calculation, zero-lift tangential guillotine shear wipe at loop closures, hydrostatic de-squish relief. | `tessera-slicer::first_layer_rheology::FirstLayerRheologyPass` implements exact equations and wipe flags. | **100% Compliant** |
| **ScarfJointSeamPass** | 10-25 mm linear ramp-down / ramp-up extrusion volume along overlap taper to eliminate surface seam bumps. | `tessera-slicer::scarf_seam::ScarfJointSeamPass` implements 15 mm taper and volumetric ramping. | **100% Compliant** |
| **Infill Generation Pass** | Rasterizes internal infill patterns (rectilinear +/-45° alternating hatch or gyroid) inside innermost perimeter loop at user-specified density. | Not currently present in `tessera-slicer` (only perimeters are generated). | **Missing**: `RectilinearInfillPass` / `InfillPatternGenerator` module in `tessera-slicer`. |
| **Overhang Support Generation Pass** | Detects unsupported cantilevered downward normals exceeding critical angle (> 45° or 52°), generates vertical support pillars/towers in `SliceWorld`. | Only sacrificial aero fins exist; geometric overhang support pillars are missing. | **Missing**: `OverhangSupportPass` in `tessera-slicer`. |
| **Two-Stage Multi-Objective Intent Solver** | Stage 1: SO(3) Rodrigues rotation search over 64 Fibonacci + 12 convex hull normals. Stage 2: Parameter synthesis (when w_strength >= 0.45, enable brick stacking, widen inner walls, cap fans). | `tessera-slicer::intent_solver` implements complete 5-axis solver and Pareto cost optimization. | **100% Compliant** |
| **Neuro-Symbolic SLM Integration** | Qwen-2.5-3B prompt compiler with strict GBNF grammar constraints outputting validated JSON intent maps and bounding box modifiers. | `tessera-slicer::slm_gbnf_compiler` implements GBNF grammar compiler and JSON parser. | **100% Compliant** |
| **Deterministic Safety Gatekeeper** | Enforces 220^3 mm workspace bounds, 280°C / 110°C thermal ceilings, and 3D nozzle cone check (1.85 mm height, 52° half-angle) at 0.5 mm arc steps. | `vectra-safety::gatekeeper::DeterministicSafetyGatekeeper` implements exact cone check and Z-horizon rasterization. | **100% Compliant** |

---

## 6. Interrupt Service Routines (ISRs) & Hardware Handlers Audit

| Target MCU / Processor | Interrupt Vector / Source | Specification Functionality | Current Code Status | Gap / Required Elevation |
| :--- | :--- | :--- | :--- | :--- |
| **Allwinner T113-S3 Host** | `ARMv7-A IRQ` (`0x18`) | Dispatches to GIC-400 interrupt handler: reads `GICC_IAR`, identifies IRQ source (UART1, UART5, EXTI2, VBLANK), invokes service handler, writes `GICC_EOIR`. | `_irq_entry` in `boot.rs` is a stub: `subs pc, lr, #4`. | **Missing**: Real GIC-400 IRQ dispatcher saving context, reading `GICC_IAR`, calling handlers, writing `GICC_EOIR`. |
| **N32G455VEL7 Mainboard** | `TIM1_UP_IRQHandler` | Hardware compare match delayed by 1.0 us: writes upper-16-bit reset mask to `GPIOA->PBSC` and `GPIOC->PBSC` to enforce minimum step pulse width. | Constant masks defined in `step_dma.rs`, but no explicit `extern "C" fn TIM1_UP_IRQHandler()` handler. | **Missing**: Real `TIM1_UP_IRQHandler` ISR function in `vectra-mcu-main`. |
| **N32G455VEL7 Mainboard** | `DMA1_Channel2_3_IRQHandler` | Triggered at end of 10-subtick DMA sequence (250 us kinodynamic frame): swaps active DMA double buffers (`DMA_A_BUF`, `DMA_C_BUF`). | Double buffers defined in `step_dma.rs`, but buffer swap ISR is simulated synchronously. | **Missing**: Real `DMA1_Channel2_3_IRQHandler` ISR function in `vectra-mcu-main`. |
| **N32G455VEL7 Mainboard** | `EXTI4_IRQHandler` | Active-low interrupt on `!PB4` when under-bed strain gauge contact exceeds 200g-216g: latches exact Z-axis position with sub-microsecond latency. | Latched logic modeled in `bed_leveling.rs`, but no hardware `EXTI4_IRQHandler` vector. | **Missing**: Real `EXTI4_IRQHandler` ISR function in `vectra-mcu-main`. |
| **N32G455VEL7 Mainboard** | `PVD_IRQHandler` | 2.9V rail brownout interrupt: immediately clears PB9 bed heater and sets PA1/PA6/PB1 stepper disable lines high. | Safety masks defined in `watchdog_brownout.rs`, but no `PVD_IRQHandler` function. | **Missing**: Real `PVD_IRQHandler` ISR function in `vectra-mcu-main`. |
| **Toolhead E-Board MCU** | `SysTick_Handler` / `TIM2_IRQHandler` | 10 kHz periodic interrupt: polls `!eboard:PA15` and `!eboard:PB11`, emits 4-byte `SplitMcuHomingInterruptFrame` over UART1 upon trigger. | `poll_10khz()` implemented in `endstops.rs`, but no ISR function. | **Missing**: Real `TIM2_IRQHandler` or `SysTick_Handler` in `vectra-mcu-tool`. |
| **Toolhead E-Board MCU** | `EXTI1_IRQHandler` | LIS2DW12TR FIFO watermark threshold interrupt on `eboard:PA1`: triggers SPI1 burst transfer to drain accelerometer samples. | Telemetry frames implemented in `lis2dw12.rs`, but no EXTI1 ISR function. | **Missing**: Real `EXTI1_IRQHandler` in `vectra-mcu-tool`. |

---

## 7. Structured, Prioritized Action Checklist

The checklist below prioritizes the missing details and enhancements required to elevate the VectraFW & TesseraSlice codebase to 100% specification perfection.

### Priority 0 (P0): Critical Hardware Invariants & Interrupt Handlers
- [ ] **GIC-400 Interrupt Controller & IRQ Dispatcher (`crates/vectra-host/src/boot.rs`)**
  - Implement `Gic400RegisterBlock` (`GICD` at `0x0302_1000`, `GICC` at `0x0302_2000`).
  - Upgrade `_irq_entry` assembly routine to save scratch registers, read `GICC_IAR` (`0x0302_200C`), dispatch based on hardware IRQ ID, and signal completion via `GICC_EOIR` (`0x0302_2010`).
- [ ] **Mainboard N32G455 Hardware ISR Handlers (`crates/vectra-mcu-main/src/step_dma.rs` & `bed_leveling.rs`)**
  - Implement `TIM1_UP_IRQHandler` to write the 1.0 us step-clear masks to `GPIOA->PBSC` and `GPIOC->PBSC`.
  - Implement `DMA1_Channel2_3_IRQHandler` to execute atomic double-buffer swapping between kinodynamic frames.
  - Implement `EXTI4_IRQHandler` on `!PB4` for immediate Z-step coordinate latching during bed probing.
  - Implement `PVD_IRQHandler` in `watchdog_brownout.rs` to cut bed power and disable steppers on 2.9V rail drop.
- [ ] **Toolhead MCU 10 kHz & Sensor ISR Handlers (`crates/vectra-mcu-tool/src/endstops.rs` & `lis2dw12.rs`)**
  - Implement hardware timer ISR (`TIM2_IRQHandler`) executing the 10 kHz endstop sampler.
  - Implement `EXTI1_IRQHandler` triggered by LIS2DW12TR `INT1` on `eboard:PA1` to drain accelerometer FIFO.

### Priority 1 (P1): Deeper Register-Level MMIO Driver Blocks
- [ ] **Allwinner T113-S3 Port D Pinmux Driver (`crates/vectra-host/src/peripherals.rs`)**
  - Implement typed `PortDRegisterBlock` configuring `PD_CFG0..3` (`0x0200_0090..0x0200_009C`) to Alternate Function 2 for parallel RGB TTL lines `PD0..PD25`.
- [ ] **Allwinner T113-S3 CCU Clock Gating Driver (`crates/vectra-host/src/ccu_uart.rs`)**
  - Add safe MMIO methods for `SMHC2_CLK_REG` (`0x0200_1838`) and `SMHC_BGR_REG` (`0x0200_184C`) to ungate eMMC clock and release reset.
- [ ] **TCON_LCD & DE2.0 Display Register Blocks (`crates/vectra-host/src/peripherals.rs`)**
  - Define `TconLcdRegisterBlock` (`0x0546_1000`) and `De2RegisterBlock` (`0x0510_0000`).
  - Implement hardware VBLANK interrupt callback swapping framebuffer pointers between `0x47E0_0000` and `0x47E9_0000`.
- [ ] **USB 2.0 Host EHCI Operational Registers & CSW (`crates/vectra-host/src/peripherals.rs`)**
  - Implement `UsbBotCommandStatusWrapper` (CSW, 13 bytes).
  - Define `EhciOperationalRegisters` (`USBCMD`, `USBSTS`, `USBINTR`, `FRINDEX`, `PERIODICLISTBASE`, `ASYNCLISTADDR`, `CONFIGFLAG`, `PORTSC`).
- [ ] **Mainboard N32G455 DMA1 & ADC1 Register Blocks (`crates/vectra-mcu-main/src/registers.rs`)**
  - Add `Dma1RegisterBlock` (`CPAR`, `CMAR`, `CNDTR`, `CCR`) and `Adc1RegisterBlock` (for `PC3` NTC 3950 bed thermistor conversions).
  - Refactor `step_dma.rs` initialization to write through `Tim1RegisterBlock` and `GpioRegisterBlock`.

### Priority 2 (P2): Binary STL/3MF Streaming Parsers & Slicing Passes
- [ ] **Zero-Allocation Streaming Binary STL Parser (`crates/tessera-slicer/src/mesh_slicer.rs`)**
  - Implement `StreamingStlParser`: reads 80-byte header, extracts 4-byte triangle count, and streams N x 50-byte records directly into `QuantizedTriangleMicron` across 4 KB DMA sector buffers.
- [ ] **Out-of-Core 3MF Container Parser (`crates/tessera-slicer/src/mesh_slicer.rs` or `ingest_vault.rs`)**
  - Implement a lightweight streaming 3MF archive unpacker: parses ZIP Central Directory, streams `/3D/3dmodel.model` XML payload, extracts vertex coordinates and triangle indices, and packs into `QuantizedTriangleMicron`.
- [ ] **Internal Infill Generation Pass (`crates/tessera-slicer/src/infill.rs` or `pipeline.rs`)**
  - Implement `RectilinearInfillPass`: generates alternating +/-45° hatch toolpaths clipped against the innermost perimeter loop according to user infill density from `SynthesizedSliceProfile`.
- [ ] **Geometric Overhang Support Generation Pass (`crates/tessera-slicer/src/support.rs`)**
  - Implement `OverhangSupportPass`: detects downward normals where overhang angle theta > 45° (or 52°), generating vertical support pillar structures from the bed horizon to the overhang boundary.

### Priority 3 (P3): Diagnostics, Telemetry & Full-Stack Integration Hardening
- [ ] **TMC2209 Register Readback Diagnostics (`crates/vectra-mcu-main/src/tmc2209.rs`)**
  - Add driver methods to poll `IFCNT` (`0x02`) after each configuration write to guarantee datagram reception.
  - Implement periodic `DRV_STATUS` (`0x6F`) interrogation to detect open-load (`ola`, `olb`), over-temperature warnings (`otpw`), and ground shorts (`s2ga`, `s2gb`).
- [ ] **End-to-End Test Suite Expansion (`crates/vectra-host/tests/full_stack_integration.rs`)**
  - Add unit and integration tests verifying GIC-400 interrupt acknowledgment, binary STL/3MF streaming ingestion, infill toolpath generation, and overhang support pillar emission.
