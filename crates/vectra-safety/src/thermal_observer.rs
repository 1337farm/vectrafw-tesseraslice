//! Gate 3: Luenberger Thermal State Observer (Thermistor Decoupling & Runaway Protection).
//!
//! Models the AD5M 50W 24V cylindrical ceramic hotend thermal plant ($C_{\text{th}}, R_{\text{th}}$)
//! in real time:
//! $$C_{\text{th}} \frac{d\hat{T}}{dt} = P_{\text{in}}(u_{\text{PWM}}) - \frac{\hat{T} - T_{\text{amb}}}{R_{\text{th}}} + L \left(T_{\text{meas}} - \hat{T}\right)$$
//! If the residual temperature estimation error $|T_{\text{meas}} - \hat{T}| \ge 12.0^\circ\text{C}$
//! persists continuously for $> 1.5\text{ seconds}$, the observer triggers an immediate
//! hardware power-gate shutdown (`eboard:PB7` + `eboard:PA8`), preventing thermal runaway
//! from thermistor physical decoupling or heater short-circuit.

use vectra_core::math::abs_f32;

/// Thermal Observer Verdict.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ThermalObserverStatus {
    Nominal {
        estimated_temp_c: f32,
        residual_error_c: f32,
    },
    EmergencyShutdown {
        fault_code: u16,
        residual_error_c: f32,
        divergence_duration_sec: f32,
        reason: &'static str,
    },
}

/// Thermal Safety Fault details for emergency shutdown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThermalSafetyFault {
    pub fault_code: u16,
    pub residual_error_c: f32,
    pub divergence_duration_sec: f32,
    pub reason: &'static str,
}

/// Real-Time Luenberger Thermal State Observer for the 50W Ceramic Hotend.
#[derive(Clone, Copy, Debug)]
pub struct LuenbergerThermalObserver {
    /// Thermal capacitance $C_{\text{th}}$ ($\text{J/K}$) of the 50W ceramic hotend assembly.
    pub c_th_j_per_k: f32,
    /// Thermal resistance $R_{\text{th}}$ ($\text{K/W}$) to ambient air.
    pub r_th_k_per_w: f32,
    /// Forced convective cooling enhancement factor $k_{\text{fan}}$ (default: 1.50 for AD5M blower).
    pub k_fan_convection: f32,
    /// Maximum nominal heater power ($50.0\text{ W}$ at 24V DC).
    pub max_power_watts: f32,
    /// Ambient reference temperature ($^\circ\text{C}$).
    pub ambient_temp_c: f32,
    /// Luenberger observer correction gain $L$ ($\text{s}^{-1}$).
    pub observer_gain_l: f32,
    /// Current internal state estimate $\hat{T}$ ($^\circ\text{C}$).
    pub estimated_temp_c: f32,
    /// Accumulated continuous duration (seconds) where $|T_{\text{meas}} - \hat{T}| \ge 12.0^\circ\text{C}$.
    pub divergence_timer_sec: f32,
}

impl LuenbergerThermalObserver {
    /// Divergence threshold ($12.0^\circ\text{C}$) per specification Section 8.
    pub const MAX_DIVERGENCE_C: f32 = 12.0;
    /// Maximum allowable continuous divergence window ($1.5\text{ seconds}$) per specification Section 8.
    pub const MAX_DIVERGENCE_DURATION_SEC: f32 = 1.50;

    /// Audited thermal model for the AD5M 24V 50W cylindrical ceramic cartridge heater
    /// (heats from $25^\circ\text{C}$ to $200^\circ\text{C}$ in $35\text{ seconds}$).
    pub const fn ad5m_50w_ceramic_default() -> Self {
        Self {
            c_th_j_per_k: 8.8,
            r_th_k_per_w: 6.5,
            k_fan_convection: 1.50,
            max_power_watts: 50.0,
            ambient_temp_c: 25.0,
            observer_gain_l: 0.15,
            estimated_temp_c: 25.0,
            divergence_timer_sec: 0.0,
        }
    }

    /// Steps the Luenberger observer with both part cooling fan convection and advective melt enthalpy depletion:
    /// $$C_{\text{th}} \frac{d\hat{T}}{dt} = P_{\text{in}} - P_{\text{loss}} - \dot{Q}_{\text{advective}} + L \cdot (T_{\text{meas}} - \hat{T})$$
    pub fn step_observer_with_advection(
        &mut self,
        pwm_duty: f32,
        fan_pwm: u8,
        advective_loss_watts: f32,
        measured_temp_c: f32,
        dt_sec: f32,
    ) -> Result<f32, ThermalSafetyFault> {
        let fan_ratio = fan_pwm as f32 / 255.0;
        let r_eff = self.r_th_k_per_w / (1.0 + self.k_fan_convection * fan_ratio);

        let duty_ratio = if pwm_duty > 1.0 {
            (pwm_duty / 255.0).clamp(0.0, 1.0)
        } else {
            pwm_duty.clamp(0.0, 1.0)
        };
        let p_in = duty_ratio * self.max_power_watts;
        let p_loss = (self.estimated_temp_c - self.ambient_temp_c) / r_eff;
        let residual = measured_temp_c - self.estimated_temp_c;

        // Open-loop net thermal power including advective polymer melting draw
        let p_net = p_in - p_loss - advective_loss_watts.max(0.0);
        let d_temp_dt =
            (p_net / self.c_th_j_per_k) + self.observer_gain_l * residual.clamp(-5.0, 5.0);
        self.estimated_temp_c += d_temp_dt * dt_sec;

        let updated_residual = abs_f32(measured_temp_c - self.estimated_temp_c);
        if updated_residual >= Self::MAX_DIVERGENCE_C {
            self.divergence_timer_sec += dt_sec;
            if self.divergence_timer_sec > Self::MAX_DIVERGENCE_DURATION_SEC {
                return Err(ThermalSafetyFault {
                    fault_code: 0x203,
                    residual_error_c: updated_residual,
                    divergence_duration_sec: self.divergence_timer_sec,
                    reason: "Luenberger Thermal Observer: Thermistor decoupling / runaway (>=12C for >1.5s)",
                });
            }
        } else {
            self.divergence_timer_sec = 0.0;
        }

        Ok(self.estimated_temp_c)
    }

    /// Evaluates the feedforward heater PWM duty boost required to cancel advective enthalpy loss:
    /// $$\Delta u_{\text{PWM}} = \left(\frac{\dot{Q}_{\text{advective}}}{P_{\text{max}}}\right) \cdot 255.0$$
    pub fn feedforward_pwm_for_advection(&self, advective_loss_watts: f32) -> f32 {
        (advective_loss_watts.max(0.0) / self.max_power_watts.max(1.0)) * 255.0
    }

    /// Steps the Luenberger observer with part cooling fan convection modeling:
    /// $$R_{\text{eff}}(u_{\text{fan}}) = \frac{R_{\text{th}}}{1.0 + k_{\text{fan}} \cdot (u_{\text{fan}} \text{ as } f32 / 255.0)}$$
    pub fn step_observer_with_fan(
        &mut self,
        pwm_duty: f32,
        fan_pwm: u8,
        measured_temp_c: f32,
        dt_sec: f32,
    ) -> Result<f32, ThermalSafetyFault> {
        self.step_observer_with_advection(pwm_duty, fan_pwm, 0.0, measured_temp_c, dt_sec)
    }

    /// Steps the Luenberger thermal state observer by `dt_sec` given PWM duty (`0..=255`)
    /// and measured NTC 3950 thermistor temperature `measured_temp_c`.
    /// Delegates to `step_observer_with_fan` with `fan_pwm = 0` for backward compatibility.
    pub fn step_observer(
        &mut self,
        pwm_duty: u8,
        measured_temp_c: f32,
        dt_sec: f32,
    ) -> ThermalObserverStatus {
        match self.step_observer_with_fan(pwm_duty as f32, 0, measured_temp_c, dt_sec) {
            Ok(est) => ThermalObserverStatus::Nominal {
                estimated_temp_c: est,
                residual_error_c: (measured_temp_c - est).abs(),
            },
            Err(fault) => ThermalObserverStatus::EmergencyShutdown {
                fault_code: fault.fault_code,
                residual_error_c: fault.residual_error_c,
                divergence_duration_sec: fault.divergence_duration_sec,
                reason: fault.reason,
            },
        }
    }
}
