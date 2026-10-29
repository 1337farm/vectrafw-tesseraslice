//! Toolhead E-Board MCU Real-Time Executive (`tool_executive.rs`).
//!
//! Integrates all real-time tasks running on the moving carriage Toolhead E-Board MCU:
//! - $10\text{ kHz}$ physical X/Y microswitch polling (`!eboard:PA15`, `!eboard:PB11`) with
//!   preemptive 4-byte `[0xFF, 0xEE, SwitchID, CRC]` emission over `UART1`.
//! - $4\text{ kHz}$ NEMA 14 pancake extruder pulse engine (`eboard:PB14` Step, `!eboard:PB15` Dir,
//!   `!eboard:PB3` En, `eboard:PB10` TMC2209 UART).
//! - $3.2\text{ kHz}$ `LIS2DW12TR` `SPI1` (`eboard:PA4..PA7`) accelerometer telemetry streaming.
//! - 50W 24V ceramic heater PID (`eboard:PA8` PWM + `eboard:PB7` power gate), NTC 3950 thermistor
//!   (`eboard:PA0`), auto heatbreak fan (`eboard:PB4` at $T > 50^\circ\text{C}$), and part cooling blower (`eboard:PB5`).

use crate::endstops::ToolheadEndstopSampler;
use crate::extruder_hotend::ToolheadExtruderHotendController;
use crate::lis2dw12::AccelTelemetryFrame;
use vectra_core::vectra_ir::SplitMcuHomingInterruptFrame;

/// Complete Toolhead E-Board Firmware Executive.
pub struct ToolheadMcuExecutive {
    pub extruder_hotend: ToolheadExtruderHotendController,
    pub endstops: ToolheadEndstopSampler,
    pub accel_seq: u8,
    pub last_accel_frame: Option<AccelTelemetryFrame>,
}

impl ToolheadMcuExecutive {
    pub const fn new() -> Self {
        Self {
            extruder_hotend: ToolheadExtruderHotendController::new(),
            endstops: ToolheadEndstopSampler::new(),
            accel_seq: 0,
            last_accel_frame: None,
        }
    }

    /// Executes the $10\text{ kHz}$ physical endstop poll (`!eboard:PA15`, `!eboard:PB11`).
    /// Returns the preemptive 4-byte interrupt packet immediately upon switch closure.
    #[inline(always)]
    pub fn tick_10khz_endstops(
        &mut self,
        pa15_low: bool,
        pb11_low: bool,
    ) -> Option<SplitMcuHomingInterruptFrame> {
        self.endstops.poll_10khz(pa15_low, pb11_low)
    }

    /// Executes the $3.2\text{ kHz}$ `LIS2DW12TR` `SPI1` accelerometer sample conversion.
    #[inline(always)]
    pub fn tick_3200hz_accelerometer(&mut self, raw_spi_6bytes: [u8; 6]) -> AccelTelemetryFrame {
        let seq = self.accel_seq;
        self.accel_seq = self.accel_seq.wrapping_add(1);
        let frame = AccelTelemetryFrame::from_raw_spi_bytes(seq, raw_spi_6bytes);
        self.last_accel_frame = Some(frame);
        frame
    }

    /// Executes the $4\text{ kHz}$ extruder step command and updates part cooling blower PWM (`eboard:PB5`).
    #[inline(always)]
    pub fn tick_4khz_extruder_and_fan(
        &mut self,
        target_extruder_nm: i64,
        part_fan_pwm_pb5: u8,
    ) -> (i32, bool) {
        self.extruder_hotend.part_cooling_blower_pb5_pwm = part_fan_pwm_pb5;
        self.extruder_hotend
            .compute_extruder_step_delta(target_extruder_nm)
    }
}

impl Default for ToolheadMcuExecutive {
    fn default() -> Self {
        Self::new()
    }
}
