//! Mainboard 350W PSU Dynamic Power Budget Governor (`power_governor.rs`).
//!
//! Enforces the audited electrical power limits for the Flashforge Adventurer 5M:
//! - 350W 24V Mean Well PSU rating.
//! - Strict 330.0W (94.28%) safe operational ceiling per specification to prevent 24V DC rail sag
//!   and stepper driver UVLO brownouts.
//! - Heated Bed (`PB9`): 250.0W at 100% duty.
//! - Ceramic Hotend (`PA8`): 50.0W at 100% duty.
//! - Base Electronics (T113-S3 SoC, HiFi4 DSP, fans, UI): 18.0W continuous.
//! - Stepper Drivers (X, Y, Z, Extruder): 12.0W idle + up to 32.0W dynamic back-EMF draw at 20,000 mm/s².

use vectra_core::math::crc8_tmc2209;

/// 350W PSU Power Budget Governor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PsuPowerBudgetGovernor {
    pub max_psu_watts: f32,
    pub safe_ceiling_watts: f32,
    pub bed_max_watts: f32,
    pub hotend_max_watts: f32,
    pub base_electronics_watts: f32,
}

impl PsuPowerBudgetGovernor {
    /// Safe continuous operational ceiling (330.0W = 94.28% of 350W PSU rating).
    pub const SAFE_CEILING_WATTS: f32 = 330.0;
    /// Maximum heated bed electrical draw (250.0W).
    pub const BED_MAX_WATTS: f32 = 250.0;
    /// Maximum hotend electrical draw (50.0W).
    pub const HOTEND_MAX_WATTS: f32 = 50.0;
    /// Continuous baseline electronics draw (18.0W).
    pub const BASE_ELECTRONICS_WATTS: f32 = 18.0;

    pub const fn ad5m_350w_default() -> Self {
        Self {
            max_psu_watts: 350.0,
            safe_ceiling_watts: Self::SAFE_CEILING_WATTS,
            bed_max_watts: Self::BED_MAX_WATTS,
            hotend_max_watts: Self::HOTEND_MAX_WATTS,
            base_electronics_watts: Self::BASE_ELECTRONICS_WATTS,
        }
    }

    /// Computes total instantaneous electrical demand and returns `(capped_bed_duty, estimated_total_watts)`
    /// strictly bounded to $\le 330.0\text{ W}$.
    pub fn govern_bed_pwm_for_psu_headroom(
        &self,
        requested_bed_duty: f32,
        hotend_duty: f32,
        kinematic_accel_mm_s2: f32,
    ) -> (f32, f32) {
        let hotend_watts = hotend_duty.clamp(0.0, 1.0) * self.hotend_max_watts;
        let accel_ratio = (kinematic_accel_mm_s2.abs() / 20_000.0).clamp(0.0, 1.0);
        let stepper_watts = 12.0 + 32.0 * accel_ratio;

        let non_bed_watts = self.base_electronics_watts + hotend_watts + stepper_watts;
        let available_bed_watts = (self.safe_ceiling_watts - non_bed_watts).max(0.0);
        let max_allowed_bed_duty = (available_bed_watts / self.bed_max_watts).clamp(0.0, 1.0);
        let capped_bed_duty = requested_bed_duty.clamp(0.0, max_allowed_bed_duty);
        let total_watts = non_bed_watts + capped_bed_duty * self.bed_max_watts;

        (capped_bed_duty, total_watts)
    }

    /// Generates a 5-byte UART5 dynamic bed PWM throttle frame:
    /// `[0xB4, duty_u8, 0, 0, crc8]` to dispatch to Mainboard Motion MCU (`N32G455VEL7`).
    pub fn encode_uart5_throttle_frame(&self, capped_duty: f32) -> [u8; 5] {
        let duty_u8 = (capped_duty.clamp(0.0, 1.0) * 255.0) as u8;
        let hdr = [0xB4u8, duty_u8, 0u8, 0u8];
        let crc = crc8_tmc2209(&hdr);
        [hdr[0], hdr[1], hdr[2], hdr[3], crc]
    }
}

impl Default for PsuPowerBudgetGovernor {
    fn default() -> Self {
        Self::ad5m_350w_default()
    }
}
