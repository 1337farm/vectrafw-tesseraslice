//! Mainboard Heated Bed PID Controller & Open-Frame AD5M Cooling Fan Policy.
//!
//! Audited Pin Assignments (`N32G455VEL7`):
//! - Heated Bed MOSFET: `PB9` (`TIM4_CH4`, 24V 200W–250W Silicone Heater)
//! - Heated Bed Thermistor: `PC3` (`ADC1_IN13`, $100\text{ k}\Omega$ NTC 3950, $110^\circ\text{C}$ Max Limit)
//! - Stepper Driver Heatsink Fan: `PB7` (24V DC PWM)
//! - Chassis Auxiliary Fans: `PB6` / `PB8` (24V DC PWM)
//! - Chamber Fan (`PC6`): UNPOPULATED / UNUSED on the AD5M Non-Pro Open-Frame printer.

use vectra_core::hardware_map::n32g455_mainboard::CHAMBER_FAN_PIN_PC6_POPULATED;

/// Maximum certified continuous operating temperature for the AD5M heated bed ($110.0^\circ\text{C}$).
pub const BED_MAX_TEMP_C: f32 = 110.0;

/// Mainboard Thermal & Fan Actuation State.
#[derive(Clone, Copy, Debug)]
pub struct MainboardThermalFanController {
    pub target_bed_temp_c: f32,
    pub current_bed_temp_c: f32,
    pub integral_error: f32,
    pub prev_error: f32,
    pub bed_pwm_duty_pb9: u8,
    pub stepper_driver_fan_pwm_pb7: u8,
    pub chassis_aux_fan_pwm_pb6_pb8: u8,
    pub max_bed_pwm_duty: u8,
}

impl MainboardThermalFanController {
    pub const fn new() -> Self {
        Self {
            target_bed_temp_c: 0.0,
            current_bed_temp_c: 25.0,
            integral_error: 0.0,
            prev_error: 0.0,
            bed_pwm_duty_pb9: 0,
            stepper_driver_fan_pwm_pb7: 0,
            chassis_aux_fan_pwm_pb6_pb8: 0,
            max_bed_pwm_duty: 255,
        }
    }

    /// Sets the target heated bed temperature, clamping strictly to the $110^\circ\text{C}$ ceiling.
    pub fn set_bed_target_temp(&mut self, target_c: f32) -> Result<(), &'static str> {
        if target_c > BED_MAX_TEMP_C {
            self.target_bed_temp_c = 0.0;
            self.bed_pwm_duty_pb9 = 0;
            return Err("Commanded bed temperature exceeds 110C hardware ceiling");
        }
        self.target_bed_temp_c = target_c.max(0.0);
        Ok(())
    }

    /// Sets the dynamic maximum allowable bed PWM duty (0..=255) received from the Host Core 1
    /// 350W PSU power governor over UART5 (Opcode 0xB4).
    pub fn set_max_bed_pwm_duty(&mut self, max_duty: u8) {
        self.max_bed_pwm_duty = max_duty;
        if self.bed_pwm_duty_pb9 > max_duty {
            self.bed_pwm_duty_pb9 = max_duty;
        }
    }

    /// Updates the heated bed PID loop (`PB9` / `TIM4_CH4`) and stepper driver fan (`PB7`).
    /// Explicitly ignores `PC6` (Chamber Fan) on the open-frame AD5M Non-Pro.
    pub fn update_10hz(
        &mut self,
        measured_bed_temp_c: f32,
        steppers_enabled: bool,
        dt_sec: f32,
    ) -> u8 {
        self.current_bed_temp_c = measured_bed_temp_c;

        // Stepper Driver Cooling Fan on PB7 (audit correction: PB7, NOT PB6/PB8)
        self.stepper_driver_fan_pwm_pb7 = if steppers_enabled { 255 } else { 0 };
        self.chassis_aux_fan_pwm_pb6_pb8 = if measured_bed_temp_c > 45.0 || steppers_enabled {
            200
        } else {
            0
        };

        // Open-Frame AD5M Non-Pro invariant: PC6 is unpopulated
        let _chamber_fan_pc6_ignored = !CHAMBER_FAN_PIN_PC6_POPULATED;

        if self.target_bed_temp_c <= 0.0 || measured_bed_temp_c >= BED_MAX_TEMP_C {
            self.bed_pwm_duty_pb9 = 0;
            self.integral_error = 0.0;
            return 0;
        }

        let err = self.target_bed_temp_c - measured_bed_temp_c;
        // Conditional-integration anti-windup: freeze the integral while the output is saturated
        // (unless the error would pull it back out); clamp spans the full 0..255 duty range (ki = 1.2).
        let unsat = 18.5 * err + 1.2 * self.integral_error;
        let sat_hi = unsat >= self.max_bed_pwm_duty as f32 && err > 0.0;
        if !sat_hi {
            self.integral_error = (self.integral_error + err * dt_sec).clamp(0.0, 255.0 / 1.2);
        }
        let deriv = (err - self.prev_error) / dt_sec.max(1e-3);
        self.prev_error = err;

        // Tuned PID gains for 24V 250W silicone bed + 3mm aluminum spreader
        let kp = 18.5;
        let ki = 1.2;
        let kd = 35.0;
        let out = (kp * err + ki * self.integral_error + kd * deriv)
            .clamp(0.0, self.max_bed_pwm_duty as f32);
        self.bed_pwm_duty_pb9 = out as u8;
        self.bed_pwm_duty_pb9
    }
}

impl Default for MainboardThermalFanController {
    fn default() -> Self {
        Self::new()
    }
}
