//! Toolhead E-Board Extruder Stepper, 50W Ceramic Hotend & Cooling Fan Controller.
//!
//! Audited Pin Assignments (`eboard`):
//! - Extruder Stepper: Step `eboard:PB14`, Dir `!eboard:PB15`, Enable `!eboard:PB12` (active-low, audited physical pin),
//!   TMC2209 UART `eboard:PB10` (Addr `0x00`, $R_{\text{sense}} = 0.100\ \Omega$, $0.80\text{ A}$ RMS,
//!   $4.40\text{ mm}$ rotation distance $\implies 1.375\ \mu\text{m}$ per 16x microstep).
//! - 50W 24V Ceramic Heater: PWM on `eboard:PA8` paired with hardware power gate on `eboard:PB7` ($280^\circ\text{C}$ Max).
//! - Hotend Thermistor: $100\text{ k}\Omega$ NTC 3950 on `eboard:PA0` ADC.
//! - Heatbreak Fan: `eboard:PB4` (automatically activated whenever $T_{\text{nozzle}} > 50.0^\circ\text{C}$).
//! - Part Cooling Blower: `eboard:PB5` (24V high-RPM centrifugal blower PWM).
//! - Nozzle Load Cells: ZERO (`HAS_NOZZLE_LOAD_CELL == false`).

use vectra_core::hardware_map::toolhead_eboard::*;

/// Physical extruder enable pin is active-low `!eboard:PB12`.
/// Resolves schematic documentation conflict where historical reports erroneously cited PB3.
pub const PHYSICAL_EXTRUDER_ENABLE_PIN_PB12: u8 = E_EN_PIN_PB12_ACTIVE_LOW;

/// Maximum certified continuous operating temperature for the 50W ceramic hotend ($280.0^\circ\text{C}$).
pub const HOTEND_MAX_TEMP_C: f32 = 280.0;
/// Linear filament displacement per 16x microstep in nanometers ($4.40\text{ mm} / (200 \times 16) = 1,375\text{ nm}$).
pub const NM_PER_EXTRUDER_MICROSTEP: i64 = 1_375;

/// Toolhead Extruder & Thermal Subsystem State.
#[derive(Clone, Copy, Debug)]
pub struct ToolheadExtruderHotendController {
    pub current_extruder_steps: i64,
    pub target_hotend_temp_c: f32,
    pub measured_hotend_temp_c: f32,
    pub hotend_power_gate_pb7_enabled: bool,
    pub hotend_pwm_pa8: u8,
    pub heatbreak_fan_pb4_on: bool,
    pub part_cooling_blower_pb5_pwm: u8,
    pub integral_error: f32,
    pub prev_error: f32,
}

impl ToolheadExtruderHotendController {
    pub const fn new() -> Self {
        Self {
            current_extruder_steps: 0,
            target_hotend_temp_c: 0.0,
            measured_hotend_temp_c: 25.0,
            hotend_power_gate_pb7_enabled: false,
            hotend_pwm_pa8: 0,
            heatbreak_fan_pb4_on: false,
            part_cooling_blower_pb5_pwm: 0,
            integral_error: 0.0,
            prev_error: 0.0,
        }
    }

    /// Computes the signed microstep delta for `eboard:PB14` (Step) and `!eboard:PB15` (Inverted Dir)
    /// from the commanded absolute extruder position in nanometers.
    #[inline(always)]
    pub fn compute_extruder_step_delta(&mut self, target_extruder_nm: i64) -> (i32, bool) {
        let target_steps = target_extruder_nm / NM_PER_EXTRUDER_MICROSTEP;
        let delta = (target_steps - self.current_extruder_steps) as i32;
        self.current_extruder_steps = target_steps;
        // Direction pin !eboard:PB15 is active-inverted: forward extrusion pulls PB15 low (false)
        let pb15_pin_level_high = delta < 0;
        (delta.abs(), pb15_pin_level_high)
    }

    /// Sets the target hotend temperature, enforcing the $280.0^\circ\text{C}$ hardware ceiling
    /// and managing the hardware power gate (`eboard:PB7`).
    pub fn set_hotend_target_temp(&mut self, target_c: f32) -> Result<(), &'static str> {
        if target_c > HOTEND_MAX_TEMP_C {
            self.emergency_disable_heater();
            return Err("Commanded hotend temperature exceeds 280C hardware ceiling");
        }
        self.target_hotend_temp_c = target_c.max(0.0);
        self.hotend_power_gate_pb7_enabled = self.target_hotend_temp_c > 0.0;
        Ok(())
    }

    /// Immediately de-asserts both the PWM line (`eboard:PA8`) and hardware power gate (`eboard:PB7`).
    #[inline(always)]
    pub fn emergency_disable_heater(&mut self) {
        self.target_hotend_temp_c = 0.0;
        self.hotend_power_gate_pb7_enabled = false;
        self.hotend_pwm_pa8 = 0;
        self.integral_error = 0.0;
    }

    /// Updates the 50W ceramic heater PID (`eboard:PA8` + `eboard:PB7`) and automatic heatbreak fan (`eboard:PB4`).
    pub fn update_thermal_tick(&mut self, measured_temp_c: f32, dt_sec: f32) -> u8 {
        self.measured_hotend_temp_c = measured_temp_c;
        // Hardware safety rule: Heatbreak fan on eboard:PB4 automatically activates whenever T > 50.0C
        self.heatbreak_fan_pb4_on =
            measured_temp_c > HEATBREAK_FAN_AUTO_TEMP_C || self.target_hotend_temp_c > 0.0;

        if !self.hotend_power_gate_pb7_enabled
            || self.target_hotend_temp_c <= 0.0
            || measured_temp_c >= HOTEND_MAX_TEMP_C
        {
            self.hotend_pwm_pa8 = 0;
            return 0;
        }

        let err = self.target_hotend_temp_c - measured_temp_c;
        self.integral_error = (self.integral_error + err * dt_sec).clamp(-40.0, 40.0);
        let deriv = (err - self.prev_error) / dt_sec.max(1e-3);
        self.prev_error = err;

        // 50W cylindrical ceramic heater PID gains (25C -> 200C in 35s)
        let kp = 14.2;
        let ki = 0.95;
        let kd = 22.0;
        let pwm = (kp * err + ki * self.integral_error + kd * deriv).clamp(0.0, 255.0) as u8;
        self.hotend_pwm_pa8 = pwm;
        pwm
    }
}

impl Default for ToolheadExtruderHotendController {
    fn default() -> Self {
        Self::new()
    }
}
