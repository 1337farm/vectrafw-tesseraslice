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

/// State machine for the Two-Phase Split-MCU Homing Protocol on Core 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitMcuHomingState {
    Idle,
    ZCoarseSearch25MmS,
    CoarseSearch25MmS,
    Retracting5Mm,
    FineLatch2_5MmS,
    HomedAtOrigin110Mm {
        latched_x_nm: i64,
        latched_y_nm: i64,
    },
}

/// Core 1 Split-MCU Homing Coordinator.
pub struct SplitMcuHomingCoordinator {
    pub state: SplitMcuHomingState,
    pub x_homed: bool,
    pub y_homed: bool,
}

impl SplitMcuHomingCoordinator {
    pub const fn new() -> Self {
        Self {
            state: SplitMcuHomingState::Idle,
            x_homed: false,
            y_homed: false,
        }
    }

    pub fn begin_homing_sequence(&mut self) {
        self.state = SplitMcuHomingState::ZCoarseSearch25MmS;
        self.x_homed = false;
        self.y_homed = false;
    }

    /// Signals that Z axis has reached the bottom physical endstop switch (PB15)
    /// and advances the homing sequence to X/Y Coarse Search.
    pub fn on_z_endstop_latch(&mut self) {
        if self.state == SplitMcuHomingState::ZCoarseSearch25MmS {
            self.state = SplitMcuHomingState::CoarseSearch25MmS;
        }
    }

    /// Intercepts a 4-byte raw `UART1` packet from the Toolhead E-Board MCU.
    /// If valid, transitions the homing state machine and returns the 4-byte emergency
    /// step-freeze command to transmit immediately over `UART5` to the Mainboard MCU.
    #[inline(always)]
    pub fn on_uart1_rx_interrupt_frame(&mut self, rx_bytes: [u8; 4]) -> Option<[u8; 4]> {
        let switch_id = SplitMcuHomingInterruptFrame::from_bytes(rx_bytes)?;

        match self.state {
            SplitMcuHomingState::CoarseSearch25MmS => {
                self.state = SplitMcuHomingState::Retracting5Mm;
            }
            SplitMcuHomingState::Retracting5Mm => {
                self.state = SplitMcuHomingState::FineLatch2_5MmS;
            }
            SplitMcuHomingState::FineLatch2_5MmS => {
                match switch_id {
                    HomingSwitchId::XAxisPa15 => self.x_homed = true,
                    HomingSwitchId::YAxisPb11 => self.y_homed = true,
                    HomingSwitchId::BothXY => {
                        self.x_homed = true;
                        self.y_homed = true;
                    }
                }
                if self.x_homed && self.y_homed {
                    self.state = SplitMcuHomingState::HomedAtOrigin110Mm {
                        latched_x_nm: HOMING_ORIGIN_NM,
                        latched_y_nm: HOMING_ORIGIN_NM,
                    };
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
