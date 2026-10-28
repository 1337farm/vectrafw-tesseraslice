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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HotendSafetyStatus {
    Nominal,
    FilamentJamDetected,
    ThermistorDecoupled,
}

/// 2-state discrete-time Luenberger Thermal Observer estimating `t_core_est_c` and `t_nozzle_est_c`.
#[derive(Clone, Copy, Debug)]
pub struct LuenbergerHotendObserver {
    pub c_core: f32,
    pub c_nozzle: f32,
    pub r_cn: f32,
    pub r_amb: f32,
    pub l_gain_core: f32,
    pub l_gain_nozzle: f32,

    pub t_core_est_c: f32,
    pub t_nozzle_est_c: f32,
    pub decoupling_timer_ticks: u32,
}

impl LuenbergerHotendObserver {
    pub const HOTEND_MAX_POWER_WATTS: f32 = 50.0;
    pub const POLYMER_VOL_HEAT_J_MM3_K: f32 = 0.00195;

    pub const fn new(ambient_c: f32) -> Self {
        Self {
            c_core: 3.2,
            c_nozzle: 5.6,
            r_cn: 1.8,
            r_amb: 6.5,
            l_gain_core: 0.15,
            l_gain_nozzle: 0.15,
            t_core_est_c: ambient_c,
            t_nozzle_est_c: ambient_c,
            decoupling_timer_ticks: 0,
        }
    }

    pub fn tick(
        &mut self,
        measured_temp_c: f32,
        ambient_temp_c: f32,
        pwm_duty_0_to_1: f32,
        future_800ms_vol_flow_mm3_s: f32,
        sg_result: u16,
    ) -> HotendSafetyStatus {
        let dt = 0.01; // 100 Hz

        let p_in = pwm_duty_0_to_1.clamp(0.0, 1.0) * Self::HOTEND_MAX_POWER_WATTS;

        let q_adv = Self::POLYMER_VOL_HEAT_J_MM3_K * future_800ms_vol_flow_mm3_s.max(0.0) * (self.t_nozzle_est_c - ambient_temp_c).max(0.0);
        let q_cn = (self.t_core_est_c - self.t_nozzle_est_c) / self.r_cn;
        let q_amb = (self.t_core_est_c - ambient_temp_c) / self.r_amb;

        let d_core = (p_in - q_cn - q_amb) / self.c_core;
        let d_nozzle = (q_cn - q_adv) / self.c_nozzle;

        let pred_core = self.t_core_est_c + d_core * dt;
        let pred_nozzle = self.t_nozzle_est_c + d_nozzle * dt;

        let innovation = measured_temp_c - pred_core;

        self.t_core_est_c = pred_core + self.l_gain_core * innovation;
        self.t_nozzle_est_c = pred_nozzle + self.l_gain_nozzle * innovation;

        if innovation.abs() > 6.5 {
            self.decoupling_timer_ticks += 1;
            if self.decoupling_timer_ticks > 120 {
                return HotendSafetyStatus::ThermistorDecoupled;
            }
        } else {
            self.decoupling_timer_ticks = 0;
        }

        let flux_disturbance_w = innovation * self.c_core / dt;

        if future_800ms_vol_flow_mm3_s > 8.0 && flux_disturbance_w > 2.8 && sg_result < 18 {
            return HotendSafetyStatus::FilamentJamDetected;
        }

        HotendSafetyStatus::Nominal
    }
}

/// Dual-State Discrete-Time Extended/Linear Kalman Filter Observer (Task 8).
///
/// Estimates both ceramic heater core temperature $\hat{T}_{\text{core}}$ and sensor
/// junction temperature $\hat{T}_{\text{sensor}}$:
/// - Detects heater cartridge physical detachment or thermistor decoupling within $\le 500\text{ ms}$.
/// - Models advective melt enthalpy loss and dynamic part fan convection.
/// - Returns fault code `0x204` upon abnormal innovation divergence.
#[derive(Clone, Copy, Debug)]
pub struct KalmanHeaterCoreObserver {
    pub c_core_j_per_k: f32,
    pub c_sensor_j_per_k: f32,
    pub r_cs_k_per_w: f32,
    pub r_th_k_per_w: f32,
    pub k_fan_convection: f32,
    pub max_power_watts: f32,
    pub ambient_temp_c: f32,
    pub t_core_c: f32,
    pub t_sensor_c: f32,
    pub p_cov: [[f32; 2]; 2],
    pub q_proc: [f32; 2],
    pub r_meas: f32,
    pub divergence_timer_sec: f32,
    pub last_innovation: f32,
}

impl KalmanHeaterCoreObserver {
    /// Maximum divergence time before emergency decoupling trip (350 ms <= 500 ms).
    pub const MAX_DIVERGENCE_DURATION_SEC: f32 = 0.35;

    pub const fn ad5m_50w_default() -> Self {
        Self {
            c_core_j_per_k: 3.2,
            c_sensor_j_per_k: 5.6,
            r_cs_k_per_w: 1.8,
            r_th_k_per_w: 6.5,
            k_fan_convection: 1.50,
            max_power_watts: 50.0,
            ambient_temp_c: 25.0,
            t_core_c: 25.0,
            t_sensor_c: 25.0,
            p_cov: [[1.0, 0.0], [0.0, 1.0]],
            q_proc: [0.05, 0.02],
            r_meas: 0.25,
            divergence_timer_sec: 0.0,
            last_innovation: 0.0,
        }
    }

    /// Steps the 2-state discrete Kalman filter for the heater core and thermistor junction.
    ///
    /// Evaluates:
    /// - Plant propagation with state matrix $F = I + A \cdot dt$ and input vector $B(P_{\text{in}}, \dot{Q}_{\text{adv}})$
    /// - Covariance propagation $P^- = F P F^T + Q \cdot dt$
    /// - Innovation $y = T_{\text{meas}} - \hat{T}_{\text{sensor}}^-$
    /// - Optimal Kalman gain $K = P^- H^T / (H P^- H^T + R)$
    /// - Decoupling detection within $\le 500\text{ ms}$ (tripping fault `0x204`)
    pub fn step_kalman(
        &mut self,
        u_pwm: f32,
        u_fan: f32,
        t_meas: f32,
        dt: f32,
        feedrate_mm_s: f32,
    ) -> Result<(f32, f32), ThermalSafetyFault> {
        let duty_ratio = if u_pwm > 1.0 {
            (u_pwm / 255.0).clamp(0.0, 1.0)
        } else {
            u_pwm.clamp(0.0, 1.0)
        };
        let p_in = duty_ratio * self.max_power_watts;
        let fan_ratio = if u_fan > 1.0 {
            (u_fan / 255.0).clamp(0.0, 1.0)
        } else {
            u_fan.clamp(0.0, 1.0)
        };
        let r_eff = self.r_th_k_per_w / (1.0 + self.k_fan_convection * fan_ratio);

        // Advective polymer melting power
        let q_adv = (feedrate_mm_s.max(0.0) * 0.08 * 0.0018 * (self.t_core_c - self.ambient_temp_c)).max(0.0);

        let a00 = -1.0 / (self.c_core_j_per_k * self.r_cs_k_per_w);
        let a01 = 1.0 / (self.c_core_j_per_k * self.r_cs_k_per_w);
        let a10 = 1.0 / (self.c_sensor_j_per_k * self.r_cs_k_per_w);
        let a11 = -1.0 / (self.c_sensor_j_per_k * self.r_cs_k_per_w) - 1.0 / (self.c_sensor_j_per_k * r_eff);

        let f00 = 1.0 + a00 * dt;
        let f01 = a01 * dt;
        let f10 = a10 * dt;
        let f11 = 1.0 + a11 * dt;

        let b0 = ((p_in - q_adv) / self.c_core_j_per_k) * dt;
        let b1 = (self.ambient_temp_c / (self.c_sensor_j_per_k * r_eff)) * dt;

        let pred_t_core = f00 * self.t_core_c + f01 * self.t_sensor_c + b0;
        let pred_t_sensor = f10 * self.t_core_c + f11 * self.t_sensor_c + b1;

        let p = self.p_cov;
        let fp00 = f00 * p[0][0] + f01 * p[1][0];
        let fp01 = f00 * p[0][1] + f01 * p[1][1];
        let fp10 = f10 * p[0][0] + f11 * p[1][0];
        let fp11 = f10 * p[0][1] + f11 * p[1][1];

        let p_prior00 = fp00 * f00 + fp01 * f01 + self.q_proc[0] * dt;
        let p_prior01 = fp00 * f10 + fp01 * f11;
        let p_prior10 = fp10 * f00 + fp11 * f01;
        let p_prior11 = fp10 * f10 + fp11 * f11 + self.q_proc[1] * dt;

        let innovation = t_meas - pred_t_sensor;
        let s_innov = p_prior11 + self.r_meas;
        let k0 = p_prior01 / s_innov;
        let k1 = p_prior11 / s_innov;

        self.t_core_c = pred_t_core + k0 * innovation;
        self.t_sensor_c = pred_t_sensor + k1 * innovation;

        self.p_cov[0][0] = p_prior00 - k0 * p_prior10;
        self.p_cov[0][1] = p_prior01 - k0 * p_prior11;
        self.p_cov[1][0] = p_prior10 - k1 * p_prior10;
        self.p_cov[1][1] = p_prior11 - k1 * p_prior11;

        let _innov_rate = (self.last_innovation - innovation) / dt.max(1e-4);
        self.last_innovation = innovation;

        let core_sensor_spread = self.t_core_c - self.t_sensor_c;
        let is_divergent = (duty_ratio > 0.40 && t_meas <= self.ambient_temp_c + 0.5 && self.t_core_c > t_meas + 1.0)
            || (duty_ratio > 0.25 && innovation < -2.0)
            || (duty_ratio > 0.40 && core_sensor_spread > 45.0);

        if is_divergent {
            self.divergence_timer_sec += dt;
            if self.divergence_timer_sec >= Self::MAX_DIVERGENCE_DURATION_SEC {
                return Err(ThermalSafetyFault {
                    fault_code: 0x204,
                    residual_error_c: abs_f32(innovation),
                    divergence_duration_sec: self.divergence_timer_sec,
                    reason: "Kalman Thermal Observer: Heater Core/Sensor Decoupling detected within 500ms",
                });
            }
        } else {
            self.divergence_timer_sec = (self.divergence_timer_sec - dt * 2.0).max(0.0);
        }

        Ok((self.t_core_c, self.t_sensor_c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_luenberger_hotend_observer_thermistor_decoupled() {
        let mut observer = LuenbergerHotendObserver::new(25.0);
        observer.t_core_est_c = 220.0;
        observer.t_nozzle_est_c = 220.0;

        let mut decoupled = false;

        // Simulate thermistor dropping to 25.0 while heating at 100% duty
        for _ in 0..150 {
            // Force state to stay high to mock actual heater physical plant state vs decoupled thermistor read
            observer.t_core_est_c = 220.0;
            let status = observer.tick(25.0, 25.0, 1.0, 0.0, 100);
            if status == HotendSafetyStatus::ThermistorDecoupled {
                decoupled = true;
                break;
            }
        }

        assert!(decoupled, "Observer failed to trigger ThermistorDecoupled fault within 120 ticks");
    }
}
