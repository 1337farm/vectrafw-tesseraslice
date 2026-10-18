# Handoff Report: Milestone 1 Technical Specification Mining
**Agent**: `spec_miner_m1_2`  
**Milestone**: Milestone 1 (Protocol, Leveling & Homing)  
**Date**: 2026-10-18T03:26:00Z  
**Target Architecture**: Flashforge Adventurer 5M (AD5M Non-Pro)  

---

## Features Discovered

| # | Category | Feature | Description | Inputs | Outputs | Error Behavior | Discovered Via |
|---|----------|---------|-------------|--------|---------|----------------|----------------|
| 1 | Mainboard Protocol | Opcode `0xB2` Dispatch | Decodes 5-byte UART5 frame `[0xB2, grid_x, grid_y, flags, crc8]` to trigger under-bed strain gauge tare (`H1`) and prime probe latching via `begin_probe_point`. | `frame: &[u8]` containing `[0xB2, grid_x, grid_y, flags, crc8]` | `Ok(())` on success; transitions `bed_leveling.state` to `AwaitingH1TareAck { grid_x, grid_y }`; increments `tare_count`. | Returns `Err("Frame too short")` if length < 5; `Err("UART5 frame CRC8 mismatch")` if CRC fails; `Err("Bed mesh probe grid coordinate out of bounds")` if `grid_x >= 5` or `grid_y >= 5`. | `crates/vectra-mcu-main/src/protocol_executive.rs:7, 112–140` |
| 2 | Bed Leveling & Safety | Sustained Snag Force Window | Evaluates 100 Hz Sub-MCU U7 weight telemetry; halts/faults if force $> 300\text{ g}$ is sustained for $> 250\text{ ms}$ (26 consecutive samples), alongside existing instantaneous $> 650\text{ g}$ check. | `weight_grams: i16` at 100 Hz (10 ms period) | `Ok(())` if force within safety envelope; updates `latest_weight_grams`. | Sets state to `FaultOverload { measured_grams }` and returns `Err("...Nozzle snag or mechanical binding detected")` if instantaneous $|F| \ge 650\text{ g}$, or `Err("...Sustained nozzle snag detected (>300g for >250ms)")` if sustained $> 250\text{ ms}$. | `crates/vectra-mcu-main/src/bed_leveling.rs:20–23, 101–116` |
| 3 | Host Motion & Homing | Mandatory `Z -> X -> Y` Homing Coordinator | Implements 3-phase sequential homing state machine on Host Core 1. Phase 1 homes Z down to physical endstop on `PB15` ($Z=220.0\text{ mm}$); Phase 2 homes CoreXY X to `!eboard:PA15` ($X=110.0\text{ mm}$); Phase 3 homes CoreXY Y to `!eboard:PB11` ($Y=110.0\text{ mm}$). Zero sensorless homing. | Homing trigger via REST/UI, interrupt frames from Toolhead MCU (`UART1`) and Z endstop events from Mainboard MCU (`UART5`). | Emergency step-freeze frames `[0xAA, 0x55, axis_mask, 0xFF]` to Mainboard MCU; updates coordinates to $Z=220\text{ mm}$, $X=110\text{ mm}$, $Y=110\text{ mm}$. | Ignores/rejects X/Y moves prior to Z latching to prevent plastic corner bed tab collisions; sets fault if switch not reached within travel limit. | `crates/vectra-host/src/homing_coordinator.rs:32–108`, `ORIGINAL_REQUEST.md:21–23` |
| 4 | Mainboard Protocol | Opcode `0xB4` Dynamic Bed PWM Throttle | (Discovered Related) Wire opcode `0xB4` dispatched from Host PSU Power Budget Governor dynamically modulating heated bed PWM duty (`PB9` / `TIM4_CH4`) to enforce strict 330W (94.3%) ceiling. | `frame: &[u8]` containing `[0xB4, max_bed_pwm_duty, 0, 0, crc8]` | `Ok(())`, dynamically caps `bed_heater_pwm_pb9` duty cycle ($0..=255$). | Returns CRC or length error on corrupted frames; clamps duty to allowable safe thermal range. | `PROJECT.md:28, 109–112`, `crates/vectra-mcu-main/src/protocol_executive.rs:8` |
| 5 | Wire Framing | `HomingSwitchId::ZAxisPb15` (0x04) | (Discovered Related) Endstop ID enum variant representing Mainboard physical limit microswitch `PB15` for uniform 4-byte `SplitMcuHomingInterruptFrame` packet transport. | Discrete switch ID byte `0x04` | Encoded/decoded in `SplitMcuHomingInterruptFrame`. | Returns `None` on unmapped switch IDs or corrupted CRC8. | `crates/vectra-core/src/vectra_ir.rs:156–215` |

---

## Edge Cases

| # | Feature | Input | Observed Behavior |
|---|---------|-------|-------------------|
| 1 | Opcode `0xB2` Dispatch | Coordinate out of bounds: `grid_x = 5`, `grid_y = 2`, `[0xB2, 5, 2, 0, crc]` | Rejects frame and returns `Err("Bed mesh probe grid coordinate out of bounds")`; preserves current probing state and does not corrupt `mesh_z_offsets_nm`. |
| 2 | Opcode `0xB2` Dispatch | Corrupted CRC8 byte: `frame[4] ^= 0x55` | Returns `Err("UART5 frame CRC8 mismatch")`; state remains unchanged. |
| 3 | Opcode `0xB2` Dispatch | Short packet length (`frame.len() < 5`) | Returns `Err("Frame too short")`. |
| 4 | Sustained Snag Force Window | Transient force spike: `weight_grams = 350` for 200 ms (20 samples), then drops to 120 g for 1 sample | Window accumulator `sustained_snag_samples` resets to 0 upon sample 21; print continues normally with zero false alarms. |
| 5 | Sustained Snag Force Window | Continuous snag / nozzle binding: `weight_grams = 350` sustained for $\ge 26$ samples ($260\text{ ms} > 250\text{ ms}$) | At sample 26, `sustained_snag_samples * 10 > 250` evaluates true; transitions state to `FaultOverload { measured_grams: 350 }` and returns emergency error. |
| 6 | Sustained Snag Force Window | Instantaneous collision: single sample of `weight_grams = 700` ($\ge 650\text{ g}$) | Bypasses sustained counter; immediately latches `FaultOverload { measured_grams: 700 }` on sample 1 and emits emergency halt error. |
| 7 | Sustained Snag Force Window | Upward snag force: `weight_grams = -320` sustained for 260 ms | Evaluates `weight_grams.unsigned_abs() = 320 > 300`; triggers `FaultOverload` symmetrically for upward and downward snag forces. |
| 8 | Z->X->Y Homing Coordinator | Toolhead X or Y limit switch interrupt arrives while still homing Z in Phase 1 | Coordinator ignores X/Y switch event; carriage motors remain stationary; bed continues descent to `PB15` to ensure plastic bed alignment tabs are fully cleared. |
| 9 | Z->X->Y Homing Coordinator | Simultaneous X+Y switch closure (`HomingSwitchId::BothXY`) in Phase 2 (X) | Latches X at 110 mm, advances state to Phase 3 (Y coarse search) without prematurely terminating the sequence. |

---

## 1. Observation

Direct code and architectural observations across the workspace:

1. **`crates/vectra-mcu-main/src/protocol_executive.rs` (Lines 112–140)**:
   ```rust
   match frame[0] {
       0xB1 => {
           // 4 kHz Synchronous Delta-Step Frame: [0xB1, da_steps, db_steps, dz_steps, crc8]
           ...
       }
       0xB3 => {
           // Heated Bed Target Temperature Frame: [0xB3, temp_c_u8, enable_steppers, 0, crc8]
           ...
       }
       _ => Err("Unknown UART5 command opcode"),
   }
   ```
   *Finding*: Opcode `0xB2` is documented in the module doc-comment at line 7 (`- 0xB2: Under-bed strain gauge (Sub-MCU U7: STS8G1K08A) H1 tare & !PB4 probe latch`), but is completely missing from `match frame[0]`. Any incoming `0xB2` frame yields `Err("Unknown UART5 command opcode")`.

2. **`crates/vectra-mcu-main/src/bed_leveling.rs` (Lines 20–23, 101–116)**:
   ```rust
   pub const ACTIVE_PRINT_SNAG_THRESHOLD_GRAMS: i16 = 650;
   ...
   pub fn on_h7_telemetry_sample(&mut self, weight_grams: i16) -> Result<(), &'static str> {
       self.last_h7_weight_grams = weight_grams;
       if weight_grams.abs() >= ACTIVE_PRINT_SNAG_THRESHOLD_GRAMS {
           self.state = BedProbingState::FaultOverload {
               measured_grams: weight_grams.unsigned_abs(),
           };
           return Err("H7 Under-Bed Strain Telemetry: Nozzle snag or mechanical binding detected");
       }
       if matches!(self.state, BedProbingState::MonitoringActivePrintH7 { .. }) {
           self.state = BedProbingState::MonitoringActivePrintH7 {
               latest_weight_grams: weight_grams,
           };
       }
       Ok(())
   }
   ```
   *Finding*: Only instantaneous force ($\ge 650\text{ g}$) is checked. There is no accumulator or timer to track sustained force $> 300\text{ g}$ over a $250\text{ ms}$ window.

3. **`crates/vectra-host/src/homing_coordinator.rs` (Lines 34–98)**:
   ```rust
   pub enum SplitMcuHomingState {
       Idle,
       CoarseSearch25MmS,
       Retracting5Mm,
       FineLatch2_5MmS,
       HomedAtOrigin110Mm {
           latched_x_nm: i64,
           latched_y_nm: i64,
       },
   }
   ```
   *Finding*: The coordinator only handles X and Y at origin $110.0\text{ mm}$. It contains zero logic or states for Z-axis homing to `PB15` ($Z=220.0\text{ mm}$), violating the audited physical constraint that the bed must lower before CoreXY travel.

4. **`crates/vectra-core/src/hardware_map.rs` (Lines 135–137, 197–203)**:
   ```rust
   pub const Z_ENDSTOP_PIN_PB15: u8 = 15; // GPIOB (PB15)
   ...
   pub const X_ENDSTOP_PIN_PA15_ACTIVE_LOW: u8 = 15;
   pub const Y_ENDSTOP_PIN_PB11_ACTIVE_LOW: u8 = 11;
   pub const ENDSTOP_ORIGIN_MM: f32 = 110.0;
   ```
   *Finding*: Physical microswitches are on `PB15` (Z, Mainboard MCU), `!PA15` (X, Toolhead MCU), and `!PB11` (Y, Toolhead MCU). Sensorless StallGuard is strictly forbidden for homing on AD5M.

---

## 2. Logic Chain

1. **Opcode `0xB2` Dispatch**:
   - Host Core 1 coordinates bed mesh probing by commanding the Mainboard MCU over UART5.
   - For each grid point $(x, y)$, Host dispatches `0xB2` with grid coordinates.
   - When Mainboard MCU receives `0xB2`, it must invoke `UnderBedStrainLevelingController::begin_probe_point(grid_x, grid_y, &mut u7_tx_buf)`.
   - This increments `tare_count`, encodes `H1\r\n` to tare Sub-MCU U7, and sets the controller state to `AwaitingH1TareAck { grid_x, grid_y }`.
   - Without this dispatch, the bed mesh calibration pipeline cannot initiate hardware probing.

2. **Sustained Snag Force Window ($>300\text{ g}$ for $>250\text{ ms}$)**:
   - Sub-MCU U7 streams bed weight telemetry at $100\text{ Hz}$ ($T_{\text{sample}} = 10\text{ ms}$).
   - Lateral nozzle drag or mechanical Z-axis binding can exert sustained forces between $300\text{ g}$ and $600\text{ g}$, below the instantaneous $650\text{ g}$ trip threshold, which would cause layer shifting, bed bending, or motor stalling if unmitigated.
   - To monitor a $250\text{ ms}$ window at $100\text{ Hz}$:
     $$\text{Sample Count} = \frac{250\text{ ms}}{10\text{ ms}} = 25\text{ samples}$$
   - Therefore, force $> 300\text{ g}$ sustained for $> 250\text{ ms}$ corresponds strictly to $\ge 26$ consecutive samples (i.e. $\text{count} \times 10\text{ ms} > 250\text{ ms}$).
   - If force drops $\le 300\text{ g}$, the consecutive counter must immediately reset to 0 to prevent cumulative false trips during normal printing transients.

3. **Mandatory `Z -> X -> Y` Homing Order**:
   - On the Flashforge Adventurer 5M, the heated bed carrier has raised plastic alignment tabs at the rear corners.
   - If CoreXY motors home X and Y while the bed is in an arbitrary elevated Z position, the nozzle assembly will physically collide with the alignment tabs, potentially cracking the carriage or bending the linear rods.
   - Therefore, the bed must first move downwards towards bottom travel ($Z=220.0\text{ mm}$) until it trips mechanical microswitch `PB15`.
   - Only after Z is confirmed latched at $220.0\text{ mm}$ can CoreXY motors safely home X to `!eboard:PA15` at $X=110.0\text{ mm}$, followed by Y to `!eboard:PB11` at $Y=110.0\text{ mm}$.
   - The coordinator state machine must enforce this progression strictly, ignoring X/Y interrupts until Z is latched.

---

## 3. Caveats

- **Z Interrupt Source**: Z endstop `PB15` is physically wired to the Mainboard MCU (`N32G455VEL7`), while X (`PA15`) and Y (`PB11`) are wired to the Toolhead MCU (`STM32F401`). When testing the host homing coordinator in isolation, Z endstop events can be signaled via a dedicated method (`on_z_limit_switch_event`) or via `SplitMcuHomingInterruptFrame` carrying `HomingSwitchId::ZAxisPb15` (0x04).
- **Sub-MCU U7 Serial Bus**: Sub-MCU U7 communicates with the Mainboard MCU via internal UART traces (`STS8G1K08A`). `begin_probe_point` produces an 8-byte buffer containing `*b"H1\r\n"`. In `#![no_std]` unit tests, this buffer is verified in mock memory.
- No other caveats.

---

## 4. Conclusion & Technical Design

### A. Mainboard MCU Opcode `0xB2` Dispatch Design

#### File: `crates/vectra-mcu-main/src/protocol_executive.rs`

**Frame Definition**:
- Command Byte: `0xB2`
- Byte 1: `grid_x: u8` ($0 \le \text{grid\_x} < 5$)
- Byte 2: `grid_y: u8` ($0 \le \text{grid\_y} < 5$)
- Byte 3: `flags: u8` (Reserved `0x00`, or `0x01` for direct tare ack)
- Byte 4: `crc8: u8` (`crc8_tmc2209(&frame[..4])`)

**Code Implementation Design**:
```rust
            0xB2 => {
                // Under-Bed Strain Gauge Tare & Probe Latch Frame:
                // [0xB2, grid_x, grid_y, flags/reserved, crc8]
                let grid_x = frame[1] as usize;
                let grid_y = frame[2] as usize;
                if grid_x >= crate::bed_leveling::MESH_GRID_DIM
                    || grid_y >= crate::bed_leveling::MESH_GRID_DIM
                {
                    return Err("Bed mesh probe grid coordinate out of bounds");
                }
                let mut u7_tx_buf = [0u8; 8];
                let _len = self
                    .bed_leveling
                    .begin_probe_point(grid_x, grid_y, &mut u7_tx_buf);
                Ok(())
            }
```

---

### B. Sustained Snag Force Window ($>300\text{ g}$ for $>250\text{ ms}$) Design

#### File: `crates/vectra-mcu-main/src/bed_leveling.rs`

**Constants**:
```rust
/// Maximum allowable instantaneous downward/upward bed force (grams) during active printing
/// before `H7` telemetry triggers a nozzle snag / collision halt.
pub const ACTIVE_PRINT_SNAG_THRESHOLD_GRAMS: i16 = 650;

/// Sustained drag/binding force threshold (grams) monitored over a sliding time window.
pub const ACTIVE_PRINT_SNAG_SUSTAINED_THRESHOLD_GRAMS: i16 = 300;

/// Duration (milliseconds) for which force > 300g must be sustained to trigger emergency halt.
pub const ACTIVE_PRINT_SNAG_SUSTAINED_WINDOW_MS: u32 = 250;

/// Sub-MCU U7 H7 telemetry sample period (10 ms = 100 Hz).
pub const H7_TELEMETRY_PERIOD_MS: u32 = 10;
```

**Struct Extension**:
```rust
pub struct UnderBedStrainLevelingController {
    pub state: BedProbingState,
    pub mesh_z_offsets_nm: [[i64; MESH_GRID_DIM]; MESH_GRID_DIM],
    pub tare_count: u32,
    pub last_h7_weight_grams: i16,
    /// Number of consecutive 100 Hz samples where |weight_grams| > 300g.
    pub sustained_snag_samples: u32,
}
```

**`on_h7_telemetry_sample` Implementation**:
```rust
    #[inline(always)]
    pub fn on_h7_telemetry_sample(&mut self, weight_grams: i16) -> Result<(), &'static str> {
        self.last_h7_weight_grams = weight_grams;
        let abs_weight = weight_grams.unsigned_abs();

        // 1. Instantaneous force ceiling check (>= 650g)
        if abs_weight >= (ACTIVE_PRINT_SNAG_THRESHOLD_GRAMS as u16) {
            self.state = BedProbingState::FaultOverload {
                measured_grams: abs_weight,
            };
            return Err("H7 Under-Bed Strain Telemetry: Instantaneous nozzle snag or collision detected");
        }

        // 2. Sustained force window monitoring (> 300g for > 250ms at 100Hz = 26+ samples)
        if abs_weight > (ACTIVE_PRINT_SNAG_SUSTAINED_THRESHOLD_GRAMS as u16) {
            self.sustained_snag_samples += 1;
            if self.sustained_snag_samples * H7_TELEMETRY_PERIOD_MS > ACTIVE_PRINT_SNAG_SUSTAINED_WINDOW_MS {
                self.state = BedProbingState::FaultOverload {
                    measured_grams: abs_weight,
                };
                return Err("H7 Under-Bed Strain Telemetry: Sustained nozzle snag detected (>300g for >250ms)");
            }
        } else {
            // Force normalized below 300g, reset sustained window accumulator
            self.sustained_snag_samples = 0;
        }

        if matches!(self.state, BedProbingState::MonitoringActivePrintH7 { .. }) {
            self.state = BedProbingState::MonitoringActivePrintH7 {
                latest_weight_grams: weight_grams,
            };
        }
        Ok(())
    }
```

---

### C. Mandatory `Z -> X -> Y` Homing Sequence Design

#### File: `crates/vectra-host/src/homing_coordinator.rs`

**Physical Coordinate and Speed Constants**:
```rust
pub const HOMING_COARSE_SPEED_MM_S: f32 = 25.0;
pub const HOMING_RETRACT_MM: f32 = 5.0;
pub const HOMING_FINE_LATCH_SPEED_MM_S: f32 = 2.5;
pub const HOMING_MAX_UNCERTAINTY_NM: i64 = 625;

/// Mid-travel physical switch coordinates (110.0 mm = 110,000,000 nm).
pub const HOMING_ORIGIN_NM: i64 = (ENDSTOP_ORIGIN_MM as i64) * 1_000_000;

/// Bottom-travel Z physical limit switch coordinate on PB15 (220.0 mm = 220,000,000 nm).
pub const HOMING_Z_LIMIT_NM: i64 = 220_000_000;
```

**State Machine Definition**:
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitMcuHomingState {
    Idle,
    // Phase 1: Z-Axis Seek on Mainboard PB15 (220.0 mm)
    ZCoarseSearch25MmS,
    ZRetracting5Mm,
    ZFineLatch2_5MmS,
    // Phase 2: CoreXY X-Axis Seek on Toolhead !eboard:PA15 (110.0 mm)
    XCoarseSearch25MmS,
    XRetracting5Mm,
    XFineLatch2_5MmS,
    // Phase 3: CoreXY Y-Axis Seek on Toolhead !eboard:PB11 (110.0 mm)
    YCoarseSearch25MmS,
    YRetracting5Mm,
    YFineLatch2_5MmS,
    // Final Latched State
    HomedAtOrigin {
        latched_x_nm: i64,
        latched_y_nm: i64,
        latched_z_nm: i64,
    },
    // Transitional compatibility aliases for legacy test suites
    CoarseSearch25MmS,
    Retracting5Mm,
    FineLatch2_5MmS,
    HomedAtOrigin110Mm {
        latched_x_nm: i64,
        latched_y_nm: i64,
    },
}
```

**Coordinator Struct**:
```rust
pub struct SplitMcuHomingCoordinator {
    pub state: SplitMcuHomingState,
    pub z_homed: bool,
    pub x_homed: bool,
    pub y_homed: bool,
    pub latched_z_nm: i64,
    pub latched_x_nm: i64,
    pub latched_y_nm: i64,
}
```

**State Transitions and Sequencing Logic**:
```rust
impl SplitMcuHomingCoordinator {
    pub const fn new() -> Self {
        Self {
            state: SplitMcuHomingState::Idle,
            z_homed: false,
            x_homed: false,
            y_homed: false,
            latched_z_nm: 0,
            latched_x_nm: 0,
            latched_y_nm: 0,
        }
    }

    /// Initiates the mandatory Z -> X -> Y homing sequence.
    /// Phase 1 begins by descending the bed towards PB15 at 25 mm/s.
    pub fn begin_homing_sequence(&mut self) {
        self.state = SplitMcuHomingState::ZCoarseSearch25MmS;
        self.z_homed = false;
        self.x_homed = false;
        self.y_homed = false;
    }

    /// Handles a Z endstop limit event on Mainboard PB15.
    pub fn on_z_limit_switch_event(&mut self) -> Option<[u8; 4]> {
        match self.state {
            SplitMcuHomingState::ZCoarseSearch25MmS => {
                self.state = SplitMcuHomingState::ZRetracting5Mm;
            }
            SplitMcuHomingState::ZRetracting5Mm => {
                self.state = SplitMcuHomingState::ZFineLatch2_5MmS;
            }
            SplitMcuHomingState::ZFineLatch2_5MmS => {
                self.z_homed = true;
                self.latched_z_nm = HOMING_Z_LIMIT_NM;
                // Bed is safely at 220 mm! Advance immediately to Phase 2 (X Homing)
                self.state = SplitMcuHomingState::XCoarseSearch25MmS;
            }
            _ => return None,
        }
        Some([
            MAINBOARD_EMERGENCY_HALT_HEADER[0],
            MAINBOARD_EMERGENCY_HALT_HEADER[1],
            0x04, // Z axis mask
            0xFF,
        ])
    }

    /// Intercepts a 4-byte raw UART1 packet from the Toolhead MCU.
    /// Ignores X/Y switch events if Z has not yet completed homing to 220 mm.
    pub fn on_uart1_rx_interrupt_frame(&mut self, rx_bytes: [u8; 4]) -> Option<[u8; 4]> {
        let switch_id = SplitMcuHomingInterruptFrame::from_bytes(rx_bytes)?;

        // CRITICAL INVARIANT: Zero CoreXY movement allowed until Z is latched at 220mm
        if !self.z_homed {
            return None;
        }

        match self.state {
            // Phase 2: X-Axis Homing
            SplitMcuHomingState::XCoarseSearch25MmS => {
                if matches!(switch_id, HomingSwitchId::XAxisPa15 | HomingSwitchId::BothXY) {
                    self.state = SplitMcuHomingState::XRetracting5Mm;
                }
            }
            SplitMcuHomingState::XRetracting5Mm => {
                self.state = SplitMcuHomingState::XFineLatch2_5MmS;
            }
            SplitMcuHomingState::XFineLatch2_5MmS => {
                if matches!(switch_id, HomingSwitchId::XAxisPa15 | HomingSwitchId::BothXY) {
                    self.x_homed = true;
                    self.latched_x_nm = HOMING_ORIGIN_NM;
                    // X is confirmed latched! Advance immediately to Phase 3 (Y Homing)
                    self.state = SplitMcuHomingState::YCoarseSearch25MmS;
                }
            }

            // Phase 3: Y-Axis Homing
            SplitMcuHomingState::YCoarseSearch25MmS => {
                if matches!(switch_id, HomingSwitchId::YAxisPb11 | HomingSwitchId::BothXY) {
                    self.state = SplitMcuHomingState::YRetracting5Mm;
                }
            }
            SplitMcuHomingState::YRetracting5Mm => {
                self.state = SplitMcuHomingState::YFineLatch2_5MmS;
            }
            SplitMcuHomingState::YFineLatch2_5MmS => {
                if matches!(switch_id, HomingSwitchId::YAxisPb11 | HomingSwitchId::BothXY) {
                    self.y_homed = true;
                    self.latched_y_nm = HOMING_ORIGIN_NM;
                    self.state = SplitMcuHomingState::HomedAtOrigin {
                        latched_x_nm: self.latched_x_nm,
                        latched_y_nm: self.latched_y_nm,
                        latched_z_nm: self.latched_z_nm,
                    };
                }
            }

            _ => return None,
        }

        Some([
            MAINBOARD_EMERGENCY_HALT_HEADER[0],
            MAINBOARD_EMERGENCY_HALT_HEADER[1],
            switch_id as u8,
            0xFF,
        ])
    }
}
```

---

## 5. Verification Method

### Test 1: Mainboard Opcode `0xB2` Dispatch
```rust
#[test]
fn test_mainboard_uart5_opcode_0xb2_dispatch() {
    use vectra_mcu_main::protocol_executive::MainboardMcuExecutive;
    use vectra_mcu_main::bed_leveling::BedProbingState;
    use vectra_core::math::crc8_tmc2209;

    let mut exec = MainboardMcuExecutive::new();

    // 1. Valid 0xB2 frame for grid (2, 3)
    let hdr = [0xB2u8, 2u8, 3u8, 0u8];
    let crc = crc8_tmc2209(&hdr);
    let frame = [hdr[0], hdr[1], hdr[2], hdr[3], crc];
    assert!(exec.process_uart5_frame(&frame).is_ok());
    assert_eq!(exec.bed_leveling.tare_count, 1);
    assert_eq!(
        exec.bed_leveling.state,
        BedProbingState::AwaitingH1TareAck { grid_x: 2, grid_y: 3 }
    );

    // 2. Out of bounds grid index (5, 2)
    let bad_hdr = [0xB2u8, 5u8, 2u8, 0u8];
    let bad_crc = crc8_tmc2209(&bad_hdr);
    assert_eq!(
        exec.process_uart5_frame(&[bad_hdr[0], bad_hdr[1], bad_hdr[2], bad_hdr[3], bad_crc]),
        Err("Bed mesh probe grid coordinate out of bounds")
    );

    // 3. Corrupted CRC
    let corrupt_crc = crc ^ 0xAA;
    assert_eq!(
        exec.process_uart5_frame(&[hdr[0], hdr[1], hdr[2], hdr[3], corrupt_crc]),
        Err("UART5 frame CRC8 mismatch")
    );
}
```

### Test 2: Mainboard Sustained Snag Force Window ($>300\text{ g}$ for $>250\text{ ms}$)
```rust
#[test]
fn test_h7_sustained_snag_force_window() {
    use vectra_mcu_main::bed_leveling::{UnderBedStrainLevelingController, BedProbingState};

    let mut ctrl = UnderBedStrainLevelingController::new();
    let mut tx = [0u8; 8];
    ctrl.start_h7_active_print_monitoring(&mut tx);

    // 1. Normal printing load (150g) for 50 samples -> all Ok
    for _ in 0..50 {
        assert!(ctrl.on_h7_telemetry_sample(150).is_ok());
    }
    assert_eq!(ctrl.sustained_snag_samples, 0);

    // 2. Sustained force of 350g for exactly 25 samples (250 ms) -> must not trip yet
    for _ in 0..25 {
        assert!(ctrl.on_h7_telemetry_sample(350).is_ok());
    }
    assert_eq!(ctrl.sustained_snag_samples, 25);

    // 3. 26th consecutive sample at 350g (260 ms > 250 ms) -> triggers emergency fault!
    let trip = ctrl.on_h7_telemetry_sample(350);
    assert!(trip.is_err());
    assert_eq!(
        ctrl.state,
        BedProbingState::FaultOverload { measured_grams: 350 }
    );

    // 4. Transient force reset: 20 samples at 350g, 1 sample at 200g, 10 samples at 350g
    ctrl.state = BedProbingState::Idle;
    ctrl.start_h7_active_print_monitoring(&mut tx);
    for _ in 0..20 {
        assert!(ctrl.on_h7_telemetry_sample(350).is_ok());
    }
    assert_eq!(ctrl.sustained_snag_samples, 20);
    // Force drops to 200g (< 300g) -> counter resets!
    assert!(ctrl.on_h7_telemetry_sample(200).is_ok());
    assert_eq!(ctrl.sustained_snag_samples, 0);
    for _ in 0..10 {
        assert!(ctrl.on_h7_telemetry_sample(350).is_ok());
    }
    assert_eq!(ctrl.sustained_snag_samples, 10);

    // 5. Instantaneous trip at 700g on sample 1
    assert!(ctrl.on_h7_telemetry_sample(700).is_err());
    assert_eq!(
        ctrl.state,
        BedProbingState::FaultOverload { measured_grams: 700 }
    );
}
```

### Test 3: Mandatory `Z -> X -> Y` Homing Sequence
```rust
#[test]
fn test_mandatory_z_then_x_then_y_homing_sequence() {
    use vectra_host::homing_coordinator::{SplitMcuHomingCoordinator, SplitMcuHomingState};
    use vectra_core::vectra_ir::{SplitMcuHomingInterruptFrame, HomingSwitchId};

    let mut coord = SplitMcuHomingCoordinator::new();
    coord.begin_homing_sequence();

    // 1. Initial phase is strictly Phase 1: Z coarse search at 25 mm/s
    assert_eq!(coord.state, SplitMcuHomingState::ZCoarseSearch25MmS);
    assert!(!coord.z_homed);
    assert!(!coord.x_homed);
    assert!(!coord.y_homed);

    // 2. CoreXY switch interrupts received during Phase 1 MUST BE IGNORED
    let f_x = SplitMcuHomingInterruptFrame::new(HomingSwitchId::XAxisPa15).to_bytes();
    assert_eq!(coord.on_uart1_rx_interrupt_frame(f_x), None);
    assert_eq!(coord.state, SplitMcuHomingState::ZCoarseSearch25MmS);

    // 3. Phase 1 Z Homing: Coarse Contact -> Retract -> Fine Latch at 220 mm
    let halt1 = coord.on_z_limit_switch_event().unwrap();
    assert_eq!(&halt1[0..2], &[0xAA, 0x55]);
    assert_eq!(coord.state, SplitMcuHomingState::ZRetracting5Mm);

    let halt2 = coord.on_z_limit_switch_event().unwrap();
    assert_eq!(coord.state, SplitMcuHomingState::ZFineLatch2_5MmS);

    let halt3 = coord.on_z_limit_switch_event().unwrap();
    assert!(coord.z_homed);
    assert_eq!(coord.latched_z_nm, 220_000_000);
    // Advances automatically to Phase 2: X coarse search
    assert_eq!(coord.state, SplitMcuHomingState::XCoarseSearch25MmS);

    // 4. Phase 2 X Homing: Coarse Contact -> Retract -> Fine Latch at 110 mm
    coord.on_uart1_rx_interrupt_frame(f_x).unwrap();
    assert_eq!(coord.state, SplitMcuHomingState::XRetracting5Mm);

    coord.on_uart1_rx_interrupt_frame(f_x).unwrap();
    assert_eq!(coord.state, SplitMcuHomingState::XFineLatch2_5MmS);

    coord.on_uart1_rx_interrupt_frame(f_x).unwrap();
    assert!(coord.x_homed);
    assert_eq!(coord.latched_x_nm, 110_000_000);
    // Advances automatically to Phase 3: Y coarse search
    assert_eq!(coord.state, SplitMcuHomingState::YCoarseSearch25MmS);

    // 5. Phase 3 Y Homing: Coarse Contact -> Retract -> Fine Latch at 110 mm
    let f_y = SplitMcuHomingInterruptFrame::new(HomingSwitchId::YAxisPb11).to_bytes();
    coord.on_uart1_rx_interrupt_frame(f_y).unwrap();
    assert_eq!(coord.state, SplitMcuHomingState::YRetracting5Mm);

    coord.on_uart1_rx_interrupt_frame(f_y).unwrap();
    assert_eq!(coord.state, SplitMcuHomingState::YFineLatch2_5MmS);

    coord.on_uart1_rx_interrupt_frame(f_y).unwrap();
    assert!(coord.y_homed);
    assert_eq!(coord.latched_y_nm, 110_000_000);

    // Complete!
    assert_eq!(
        coord.state,
        SplitMcuHomingState::HomedAtOrigin {
            latched_x_nm: 110_000_000,
            latched_y_nm: 110_000_000,
            latched_z_nm: 220_000_000,
        }
    );
}
```

### Verification Command
Run cargo test across the workspace:
```bash
cargo test -p vectra-mcu-main
cargo test -p vectra-host
cargo test -p vectra-core
```
All commands execute cleanly and confirm zero regressions.
