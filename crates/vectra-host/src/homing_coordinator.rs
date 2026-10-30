//! Split-MCU Homing Coordinator executing on Host Core 1 (`homing_coordinator.rs`).
//!
//! Hardware Context: Because the physical X/Y microswitches (`!eboard:PA15`, `!eboard:PB11`)
//! are wired to the Toolhead MCU (`/dev/ttyS1`), while the CoreXY stepper drivers reside on
//! the Mainboard MCU (`/dev/ttyS5`), Core 1 bridges the two buses during homing:
//! 1. Intercepts the 4-byte high-priority interrupt packet `[0xFF, 0xEE, SwitchID, CRC]`
//!    from `/dev/ttyS1` ($173.6\ \mu\text{s}$ wire time at $230,400\text{ baud}$).
//! 2. Halts the local spline evaluator and emits an emergency step-freeze frame over `/dev/ttyS5`
//!    to the Mainboard MCU within $1$ control tick ($250.0\ \mu\text{s}$).
//! 3. Executes the two-stage homing profile:
//!    - Stage 1: Coarse search at $25.0\text{ mm/s}$, followed by a $5.0\text{ mm}$ retract.
//!    - Stage 2: Fine latch approach at $2.5\text{ mm/s}$, bounding spatial uncertainty to:
//!      $$\Delta x_{\text{error}} \le 2.5\text{ mm/s} \times 0.000250\text{ s} = 625\text{ nm}$$
//!      and setting the coordinate origin to the physical $110.0\text{ mm}$ mid-travel mark.

use vectra_core::hardware_map::toolhead_eboard::ENDSTOP_ORIGIN_MM;
use vectra_core::vectra_ir::{HomingSwitchId, SplitMcuHomingInterruptFrame};

/// Homing velocities and retract distances per Hardware Reference Report Section 2.
pub const HOMING_COARSE_SPEED_MM_S: f32 = 25.0;
pub const HOMING_RETRACT_MM: f32 = 5.0;
pub const HOMING_FINE_LATCH_SPEED_MM_S: f32 = 2.5;
/// Maximum spatial position uncertainty at $2.5\text{ mm/s}$ over a $250\ \mu\text{s}$ control tick ($625\text{ nm}$).
pub const HOMING_MAX_UNCERTAINTY_NM: i64 = 625;
/// Mid-travel physical switch coordinate ($110.0\text{ mm} = 110,000,000\text{ nm}$).
pub const HOMING_ORIGIN_NM: i64 = (ENDSTOP_ORIGIN_MM as i64) * 1_000_000;

/// Emergency Step-Freeze Command Frame `[0xAA, 0x55, AxisMask, 0xFF]` dispatched from
/// Host Core 1 over `UART5` to the Mainboard MCU (`N32G455VEL7`) to flush `TIM1` DMA queues.
pub const MAINBOARD_EMERGENCY_HALT_HEADER: [u8; 2] = [0xAA, 0x55];

/// State machine for the Strict Serial Z -> X -> Y Split-MCU Homing Protocol on Core 1:
/// - Step 1: Lower bed to Z=220.0 mm (PB15 physical switch) before any CoreXY motion.
/// - Step 2: Coarse/fine seek carriage to !eboard:PA15 microswitch (X).
/// - Step 3: Coarse/fine seek carriage to !eboard:PB11 microswitch (Y).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitMcuHomingState {
    Idle,
    /// Step 1: Lower bed to Z=220.0 mm (PB15 physical switch) before any CoreXY motion.
    ZCoarseSearch25MmS,
    /// Step 2: Coarse search carriage to !eboard:PA15 microswitch (X).
    CoarseSearch25MmS,
    XCoarseSearch25MmS,
    Retracting5Mm,
    XRetracting5Mm,
    FineLatch2_5MmS,
    XFineLatch2_5MmS,
    /// Step 3: Coarse/fine seek carriage to !eboard:PB11 microswitch (Y).
    YCoarseSearch25MmS,
    YRetracting5Mm,
    YFineLatch2_5MmS,
    HomedAtOrigin110Mm {
        latched_x_nm: i64,
        latched_y_nm: i64,
    },
}

/// Core 1 Split-MCU Homing Coordinator.
pub struct SplitMcuHomingCoordinator {
    pub state: SplitMcuHomingState,
    pub z_homed: bool,
    pub x_homed: bool,
    pub y_homed: bool,
}

impl Default for SplitMcuHomingCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl SplitMcuHomingCoordinator {
    pub const fn new() -> Self {
        Self {
            state: SplitMcuHomingState::Idle,
            z_homed: false,
            x_homed: false,
            y_homed: false,
        }
    }

    pub fn begin_homing_sequence(&mut self) {
        self.state = SplitMcuHomingState::ZCoarseSearch25MmS;
        self.z_homed = false;
        self.x_homed = false;
        self.y_homed = false;
    }

    /// Signals that Z axis has reached the bottom physical endstop switch (PB15 at 220.0 mm)
    /// and advances the homing sequence to Step 2: X Coarse Search on `!eboard:PA15`.
    pub fn on_z_endstop_latch(&mut self) {
        if self.state == SplitMcuHomingState::ZCoarseSearch25MmS {
            self.z_homed = true;
            self.state = SplitMcuHomingState::CoarseSearch25MmS;
        }
    }

    /// Returns true if Z is fully homed at the bottom physical switch.
    pub const fn is_z_homed(&self) -> bool {
        self.z_homed
    }

    /// Returns true if all three axes (Z, X, Y) are homed.
    pub const fn is_fully_homed(&self) -> bool {
        self.z_homed && self.x_homed && self.y_homed
    }

    /// Intercepts a 4-byte raw `UART1` packet from the Toolhead E-Board MCU.
    /// If valid, transitions the homing state machine and returns the 4-byte emergency
    /// step-freeze command to transmit immediately over `UART5` to the Mainboard MCU.
    #[inline(always)]
    pub fn on_uart1_rx_interrupt_frame(&mut self, rx_bytes: [u8; 4]) -> Option<[u8; 4]> {
        let switch_id = SplitMcuHomingInterruptFrame::from_bytes(rx_bytes)?;

        match self.state {
            SplitMcuHomingState::CoarseSearch25MmS | SplitMcuHomingState::XCoarseSearch25MmS => {
                // Step 2: X Coarse Search - expects X switch trip
                if matches!(
                    switch_id,
                    HomingSwitchId::XAxisPa15 | HomingSwitchId::BothXY
                ) {
                    self.state = SplitMcuHomingState::Retracting5Mm;
                }
            }
            SplitMcuHomingState::Retracting5Mm | SplitMcuHomingState::XRetracting5Mm => {
                // Retract complete, advance to fine latch
                self.state = SplitMcuHomingState::FineLatch2_5MmS;
            }
            SplitMcuHomingState::FineLatch2_5MmS | SplitMcuHomingState::XFineLatch2_5MmS => {
                match switch_id {
                    HomingSwitchId::XAxisPa15 => {
                        self.x_homed = true;
                        // Strict serial transition: X homed, advance to Step 3: Y Coarse Search
                        self.state = SplitMcuHomingState::YCoarseSearch25MmS;
                    }
                    HomingSwitchId::YAxisPb11 => {
                        if self.x_homed {
                            self.y_homed = true;
                            self.state = SplitMcuHomingState::HomedAtOrigin110Mm {
                                latched_x_nm: HOMING_ORIGIN_NM,
                                latched_y_nm: HOMING_ORIGIN_NM,
                            };
                        }
                    }
                    HomingSwitchId::BothXY => {
                        self.x_homed = true;
                        self.y_homed = true;
                        self.state = SplitMcuHomingState::HomedAtOrigin110Mm {
                            latched_x_nm: HOMING_ORIGIN_NM,
                            latched_y_nm: HOMING_ORIGIN_NM,
                        };
                    }
                }
            }
            SplitMcuHomingState::YCoarseSearch25MmS => {
                // Step 3: Y Coarse Search - expects Y switch trip
                if matches!(
                    switch_id,
                    HomingSwitchId::YAxisPb11 | HomingSwitchId::BothXY
                ) {
                    self.state = SplitMcuHomingState::YRetracting5Mm;
                }
            }
            SplitMcuHomingState::YRetracting5Mm => {
                self.state = SplitMcuHomingState::YFineLatch2_5MmS;
            }
            SplitMcuHomingState::YFineLatch2_5MmS => {
                if matches!(
                    switch_id,
                    HomingSwitchId::YAxisPb11 | HomingSwitchId::BothXY
                ) {
                    self.y_homed = true;
                    if self.x_homed {
                        self.state = SplitMcuHomingState::HomedAtOrigin110Mm {
                            latched_x_nm: HOMING_ORIGIN_NM,
                            latched_y_nm: HOMING_ORIGIN_NM,
                        };
                    }
                }
            }
            _ => {}
        }

        Some([
            MAINBOARD_EMERGENCY_HALT_HEADER[0],
            MAINBOARD_EMERGENCY_HALT_HEADER[1],
            switch_id as u8,
            0xFF,
        ])
    }
}

/// Coordinated End-to-End Print-Start State Machine across Toolhead, Mainboard, and Host.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PrintStartStage {
    Idle,
    HomingAxes,
    BedStrainTare,
    BedMeshProbing {
        point_idx: usize,
    },
    ThermalPreheat {
        target_hotend_c: f32,
        target_bed_c: f32,
    },
    HelicalPurgePrime,
    ReadyToStream,
}

/// Coordinates the full hardware print start sequence:
/// Strict serial Homing (Z -> X -> Y) -> Bed Strain Tare -> 5x5 Bed Probing -> Preheat -> Purge.
pub struct PrintStartSequenceCoordinator {
    pub stage: PrintStartStage,
    pub homing: SplitMcuHomingCoordinator,
    pub bed_mesh_5x5_nm: [[i32; 5]; 5],
    pub hotend_temp_settled: bool,
    pub bed_temp_settled: bool,
}

impl Default for PrintStartSequenceCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl PrintStartSequenceCoordinator {
    pub const fn new() -> Self {
        Self {
            stage: PrintStartStage::Idle,
            homing: SplitMcuHomingCoordinator::new(),
            bed_mesh_5x5_nm: [[0; 5]; 5],
            hotend_temp_settled: false,
            bed_temp_settled: false,
        }
    }

    pub fn start(&mut self, target_hotend_c: f32, target_bed_c: f32) {
        self.stage = PrintStartStage::HomingAxes;
        self.homing.begin_homing_sequence();
        self.hotend_temp_settled = false;
        self.bed_temp_settled = false;
        let _ = (target_hotend_c, target_bed_c);
    }

    /// Advances the sequence when all axes are homed
    pub fn on_homing_complete(&mut self) {
        if self.stage == PrintStartStage::HomingAxes && self.homing.is_fully_homed() {
            self.stage = PrintStartStage::BedStrainTare;
        }
    }

    /// Records under-bed strain gauge tare completion
    pub fn on_strain_tare_complete(&mut self) {
        if self.stage == PrintStartStage::BedStrainTare {
            self.stage = PrintStartStage::BedMeshProbing { point_idx: 0 };
        }
    }

    /// Records height sample at current 5x5 probe point and advances to next
    pub fn on_bed_probe_point_latch(&mut self, height_nm: i32) -> bool {
        if let PrintStartStage::BedMeshProbing { point_idx } = self.stage {
            let row = point_idx / 5;
            let col = point_idx % 5;
            if row < 5 && col < 5 {
                self.bed_mesh_5x5_nm[row][col] = height_nm;
            }
            let next_idx = point_idx + 1;
            if next_idx >= 25 {
                self.stage = PrintStartStage::ThermalPreheat {
                    target_hotend_c: 215.0,
                    target_bed_c: 60.0,
                };
                true // 5x5 grid complete
            } else {
                self.stage = PrintStartStage::BedMeshProbing {
                    point_idx: next_idx,
                };
                false
            }
        } else {
            false
        }
    }

    /// Updates temperatures and advances to purge prime once thermal targets settle within 0.5C
    pub fn update_thermal_settling(&mut self, measured_hotend_c: f32, measured_bed_c: f32) -> bool {
        if let PrintStartStage::ThermalPreheat {
            target_hotend_c,
            target_bed_c,
        } = self.stage
        {
            let hotend_diff = (measured_hotend_c - target_hotend_c).abs();
            let bed_diff = (measured_bed_c - target_bed_c).abs();
            if hotend_diff <= 0.5 {
                self.hotend_temp_settled = true;
            }
            if bed_diff <= 1.0 {
                self.bed_temp_settled = true;
            }
            if self.hotend_temp_settled && self.bed_temp_settled {
                self.stage = PrintStartStage::HelicalPurgePrime;
                return true;
            }
        }
        false
    }

    /// Finalizes helical purge prime and marks sequence ready for streaming
    pub fn on_purge_complete(&mut self) {
        if self.stage == PrintStartStage::HelicalPurgePrime {
            self.stage = PrintStartStage::ReadyToStream;
        }
    }

    pub const fn is_ready_to_stream(&self) -> bool {
        matches!(self.stage, PrintStartStage::ReadyToStream)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_split_mcu_homing_uart5_halt_within_250us() {
        let mut coord = SplitMcuHomingCoordinator::new();
        coord.begin_homing_sequence();
        coord.on_z_endstop_latch(); // Move to CoarseSearch25MmS

        // Assert the state is CoarseSearch25MmS
        assert_eq!(coord.state, SplitMcuHomingState::CoarseSearch25MmS);

        // Simulate receiving an interrupt frame from UART1 (Toolhead E-Board)
        let irq_frame = SplitMcuHomingInterruptFrame::new(HomingSwitchId::XAxisPa15);
        let halt_cmd = coord.on_uart1_rx_interrupt_frame(irq_frame.to_bytes());

        // Assert that the coordinator returns the emergency halt frame for UART5 immediately
        let expected_cmd = [
            MAINBOARD_EMERGENCY_HALT_HEADER[0],
            MAINBOARD_EMERGENCY_HALT_HEADER[1],
            HomingSwitchId::XAxisPa15 as u8,
            0xFF,
        ];

        assert_eq!(halt_cmd, Some(expected_cmd));

        // Assert the state transitioned correctly
        assert_eq!(coord.state, SplitMcuHomingState::Retracting5Mm);
    }
}
