//! Toolhead $10\text{ kHz}$ Physical Endstop Sampler & Split-MCU Interrupt Frame Emitter.
//!
//! Hardware Audit Correction: The physical X limit switch (`!eboard:PA15`) and Y limit switch
//! (`!eboard:PB11`) are wired to the Toolhead E-Board MCU (`/dev/ttyS1`), whereas the CoreXY
//! stepper motors are driven by the Mainboard MCU (`/dev/ttyS5`).
//! During homing, this module samples `PA15` and `PB11` at $10\text{ kHz}$ ($100\ \mu\text{s}$ period)
//! and immediately emits the 4-byte high-priority interrupt frame `[0xFF, 0xEE, SwitchID, CRC]`
//! upon switch contact.

use vectra_core::vectra_ir::{HomingSwitchId, SplitMcuHomingInterruptFrame};

/// $10\text{ kHz}$ Endstop Polling Engine on the Toolhead E-Board MCU.
#[derive(Clone, Copy, Debug, Default)]
pub struct ToolheadEndstopSampler {
    pub homing_active: bool,
    pub x_triggered_latched: bool,
    pub y_triggered_latched: bool,
}

impl ToolheadEndstopSampler {
    pub const fn new() -> Self {
        Self {
            homing_active: false,
            x_triggered_latched: false,
            y_triggered_latched: false,
        }
    }

    /// Arms or disarms the $10\text{ kHz}$ high-priority homing interrupt emitter.
    #[inline(always)]
    pub fn set_homing_active(&mut self, active: bool) {
        self.homing_active = active;
        if active {
            self.x_triggered_latched = false;
            self.y_triggered_latched = false;
        }
    }

    /// Executes one $10\text{ kHz}$ ($100\ \mu\text{s}$) sample of active-low pins `!eboard:PA15` (X)
    /// and `!eboard:PB11` (Y). Returns a 4-byte `SplitMcuHomingInterruptFrame` immediately
    /// upon newly detected contact.
    #[inline(always)]
    pub fn poll_10khz(
        &mut self,
        pa15_pin_low: bool,
        pb11_pin_low: bool,
    ) -> Option<SplitMcuHomingInterruptFrame> {
        if !self.homing_active {
            return None;
        }

        let new_x = pa15_pin_low && !self.x_triggered_latched;
        let new_y = pb11_pin_low && !self.y_triggered_latched;

        self.x_triggered_latched |= pa15_pin_low;
        self.y_triggered_latched |= pb11_pin_low;

        match (new_x, new_y) {
            (true, true) => Some(SplitMcuHomingInterruptFrame::new(HomingSwitchId::BothXY)),
            (true, false) => Some(SplitMcuHomingInterruptFrame::new(HomingSwitchId::XAxisPa15)),
            (false, true) => Some(SplitMcuHomingInterruptFrame::new(HomingSwitchId::YAxisPb11)),
            (false, false) => None,
        }
    }
}
