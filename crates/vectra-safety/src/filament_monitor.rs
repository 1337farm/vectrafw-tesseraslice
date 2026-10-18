//! Filament Health, Runout Switch, and Extruder Stall/Clog Monitor.
//!
//! Tracks toolhead `!eboard:PC5` runout microswitch state and Trinamic TMC2209 `SG_RESULT`
//! motor load metrics to detect filament exhaustion, partial nozzle jams, and extruder stalls.

/// Filament health assessment status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilamentStatus {
    /// Normal operation: filament present, healthy motor back-EMF load.
    Normal,
    /// Physical filament runout switch open for >= debounce limit.
    RunoutDetected,
    /// Nozzle clog or extruder motor stall detected under active flow command.
    ClogOrStallDetected,
}

/// Real-time filament health monitor with debounced switch and StallGuard evaluation.
pub struct FilamentHealthMonitor {
    /// Debounce threshold ticks for physical runout switch.
    pub runout_debounce_ticks: u32,
    /// StallGuard threshold below which extruder is considered overloaded/stalled.
    pub clog_sg_threshold: u16,
    /// Debounce threshold ticks for extruder stall condition.
    pub clog_debounce_ticks: u32,
    /// Minimum commanded volumetric flow in mm^3/s required to trigger clog detection.
    pub min_flow_threshold_mm3_s: f32,

    /// Counter of consecutive runout ticks.
    pub consecutive_runout_ticks: u32,
    /// Counter of consecutive stall ticks under active flow.
    pub consecutive_stall_ticks: u32,
    /// Current evaluated filament status.
    pub current_status: FilamentStatus,
}

impl FilamentHealthMonitor {
    pub fn new(
        runout_debounce_ticks: u32,
        clog_sg_threshold: u16,
        clog_debounce_ticks: u32,
        min_flow_threshold_mm3_s: f32,
    ) -> Self {
        Self {
            runout_debounce_ticks,
            clog_sg_threshold,
            clog_debounce_ticks,
            min_flow_threshold_mm3_s,
            consecutive_runout_ticks: 0,
            consecutive_stall_ticks: 0,
            current_status: FilamentStatus::Normal,
        }
    }

    /// Default profile tuned for Flashforge Adventurer 5M (AD5M Non-Pro) toolhead.
    pub fn ad5m_default() -> Self {
        Self::new(
            10,   // 10 ticks (25 ms @ 400 Hz) runout debounce
            64,   // StallGuard result < 64 indicates extruder stall
            15,   // 15 consecutive ticks of high motor load
            1.0,  // Only evaluate stall when commanded flow >= 1.0 mm^3/s
        )
    }

    pub fn is_healthy(&self) -> bool {
        self.current_status == FilamentStatus::Normal
    }

    pub fn reset(&mut self) {
        self.consecutive_runout_ticks = 0;
        self.consecutive_stall_ticks = 0;
        self.current_status = FilamentStatus::Normal;
    }

    /// Evaluates current sensor readings:
    /// - `pc5_switch_present`: `true` when filament is present (active-low switch pulled to ground on `!PB14`), `false` when switch is open.
    /// - `extruder_sg_result`: TMC2209 `SG_RESULT` register value ($0 \dots 1023$).
    /// - `commanded_flow_mm3_s`: commanded volumetric extrusion rate in $\text{mm}^3/\text{s}$.
    pub fn update(
        &mut self,
        pc5_switch_present: bool,
        extruder_sg_result: u16,
        commanded_flow_mm3_s: f32,
    ) -> FilamentStatus {
        // 1. Evaluate Runout Switch
        if !pc5_switch_present {
            self.consecutive_runout_ticks = self.consecutive_runout_ticks.saturating_add(1);
            if self.consecutive_runout_ticks >= self.runout_debounce_ticks {
                self.current_status = FilamentStatus::RunoutDetected;
                return self.current_status;
            }
        } else {
            self.consecutive_runout_ticks = 0;
        }

        // 2. Evaluate Extruder Motor Clog / Stall
        if commanded_flow_mm3_s >= self.min_flow_threshold_mm3_s {
            if extruder_sg_result < self.clog_sg_threshold {
                self.consecutive_stall_ticks = self.consecutive_stall_ticks.saturating_add(1);
                if self.consecutive_stall_ticks >= self.clog_debounce_ticks {
                    self.current_status = FilamentStatus::ClogOrStallDetected;
                    return self.current_status;
                }
            } else {
                self.consecutive_stall_ticks = 0;
            }
        } else {
            // Idle or retracting: do not evaluate stall
            self.consecutive_stall_ticks = 0;
        }

        self.current_status = FilamentStatus::Normal;
        self.current_status
    }
}
