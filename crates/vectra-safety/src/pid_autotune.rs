//! Åström-Hägglund Relay Feedback PID Autotuner.
//!
//! Characterizes hotend thermal dynamics ($K_u$, $T_u$, $C_{\text{th}}$, $R_{\text{th}}$)
//! via limit-cycle relay oscillation around `target_temp_c` and computes optimal PID gains
//! across Classic Ziegler-Nichols, Pessen Integral, and Tyreus-Luyben rules.

use vectra_core::math::PI;

/// Maximum number of oscillation cycles recorded.
pub const MAX_AUTOTUNE_CYCLES: usize = 16;

/// PID tuning gain triplet $(K_p, K_i, K_d)$.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct PidParameters {
    pub kp: f32,
    pub ki: f32,
    pub kd: f32,
}

/// Characterized thermal plant identification and computed PID gain sets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutotuneResults {
    /// Ultimate gain $K_u = \frac{4 d}{\pi a}$.
    pub ku: f32,
    /// Ultimate period $T_u$ in seconds.
    pub tu_sec: f32,
    /// Classic Ziegler-Nichols PID tuning parameters.
    pub classic_zn: PidParameters,
    /// Pessen Integral Rule PID tuning parameters (aggressive settling).
    pub pessen_integral: PidParameters,
    /// Tyreus-Luyben PID tuning parameters (conservative, zero-overshoot).
    pub tyreus_luyben: PidParameters,
    /// Estimated thermal capacitance $C_{\text{th}}$ in Joules/Kelvin.
    pub c_th_j_per_k: f32,
    /// Estimated thermal resistance $R_{\text{th}}$ in Kelvin/Watt.
    pub r_th_k_per_w: f32,
}

/// Lifecycle state of the relay autotuner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutotuneState {
    /// Initial ramp to setpoint.
    HeatingInitial,
    /// Actively oscillating in relay limit cycle.
    RelayOscillating { cycles_completed: u32 },
    /// Successfully converged with finalized results.
    Converged,
    /// Aborted due to safety timeout or unachievable setpoint.
    Failed,
}

/// Åström-Hägglund relay feedback autotuner with hysteresis band $\pm 0.5^\circ\text{C}$.
pub struct PidAutotuner {
    pub target_temp_c: f32,
    pub hysteresis_deg_c: f32,
    pub heater_power_watts: f32,
    pub target_cycles: u32,
    pub state: AutotuneState,
    pub is_heating: bool,
    pub elapsed_time_sec: f32,

    // Peak tracking
    current_cycle_min: f32,
    current_cycle_max: f32,
    cycle_start_time: f32,
    heating_start_time: f32,
    total_on_time_in_cycle: f32,

    // History of stable cycle metrics
    cycle_amplitudes: [f32; MAX_AUTOTUNE_CYCLES],
    cycle_periods: [f32; MAX_AUTOTUNE_CYCLES],
    cycle_duty_ratios: [f32; MAX_AUTOTUNE_CYCLES],
    cycle_count: usize,

    // Final output
    results: Option<AutotuneResults>,
}

impl PidAutotuner {
    pub fn new(target_temp_c: f32, heater_power_watts: f32, target_cycles: u32) -> Self {
        Self {
            target_temp_c,
            hysteresis_deg_c: 0.5,
            heater_power_watts,
            target_cycles: target_cycles.clamp(2, MAX_AUTOTUNE_CYCLES as u32),
            state: AutotuneState::HeatingInitial,
            is_heating: true,
            elapsed_time_sec: 0.0,
            current_cycle_min: 999.0,
            current_cycle_max: -999.0,
            cycle_start_time: 0.0,
            heating_start_time: 0.0,
            total_on_time_in_cycle: 0.0,
            cycle_amplitudes: [0.0; MAX_AUTOTUNE_CYCLES],
            cycle_periods: [0.0; MAX_AUTOTUNE_CYCLES],
            cycle_duty_ratios: [0.0; MAX_AUTOTUNE_CYCLES],
            cycle_count: 0,
            results: None,
        }
    }

    pub fn with_ad5m_50w_default(target_temp_c: f32) -> Self {
        Self::new(target_temp_c, 50.0, 3)
    }

    pub fn is_converged(&self) -> bool {
        self.state == AutotuneState::Converged
    }

    pub fn results(&self) -> Option<AutotuneResults> {
        self.results
    }

    /// Steps the relay autotuner with the latest measured temperature and sample interval $dt$.
    ///
    /// Returns heater PWM command: `1.0` (full power) or `0.0` (off).
    pub fn step_relay(&mut self, current_temp_c: f32, dt_sec: f32) -> f32 {
        if self.state == AutotuneState::Converged || self.state == AutotuneState::Failed {
            return 0.0;
        }

        self.elapsed_time_sec += dt_sec;

        // Update cycle extrema
        if current_temp_c < self.current_cycle_min {
            self.current_cycle_min = current_temp_c;
        }
        if current_temp_c > self.current_cycle_max {
            self.current_cycle_max = current_temp_c;
        }

        let upper_threshold = self.target_temp_c + self.hysteresis_deg_c;
        let lower_threshold = self.target_temp_c - self.hysteresis_deg_c;

        match self.state {
            AutotuneState::HeatingInitial => {
                // Initial ramp to target
                if current_temp_c >= upper_threshold {
                    self.is_heating = false;
                    self.state = AutotuneState::RelayOscillating {
                        cycles_completed: 0,
                    };
                    self.cycle_start_time = self.elapsed_time_sec;
                    self.current_cycle_min = current_temp_c;
                    self.current_cycle_max = current_temp_c;
                    self.total_on_time_in_cycle = 0.0;
                }
            }
            AutotuneState::RelayOscillating { cycles_completed } => {
                if self.is_heating {
                    self.total_on_time_in_cycle += dt_sec;
                    if current_temp_c >= upper_threshold {
                        // Switch from heating to cooling: Peak of oscillation reached
                        self.is_heating = false;
                    }
                } else {
                    if current_temp_c <= lower_threshold {
                        // Switch from cooling to heating: Trough reached -> One full cycle complete!
                        self.is_heating = true;
                        self.heating_start_time = self.elapsed_time_sec;

                        let cycle_period = self.elapsed_time_sec - self.cycle_start_time;
                        let cycle_amp = (self.current_cycle_max - self.current_cycle_min) * 0.5;
                        let duty_ratio = if cycle_period > 1e-4 {
                            self.total_on_time_in_cycle / cycle_period
                        } else {
                            0.5
                        };

                        if self.cycle_count < MAX_AUTOTUNE_CYCLES && cycle_period > 0.5 {
                            self.cycle_amplitudes[self.cycle_count] = cycle_amp;
                            self.cycle_periods[self.cycle_count] = cycle_period;
                            self.cycle_duty_ratios[self.cycle_count] = duty_ratio;
                            self.cycle_count += 1;
                        }

                        let new_completed = cycles_completed + 1;
                        if new_completed >= self.target_cycles && self.cycle_count >= 2 {
                            self.finalize_tuning();
                            return 0.0;
                        }

                        self.state = AutotuneState::RelayOscillating {
                            cycles_completed: new_completed,
                        };
                        self.cycle_start_time = self.elapsed_time_sec;
                        self.current_cycle_min = current_temp_c;
                        self.current_cycle_max = current_temp_c;
                        self.total_on_time_in_cycle = 0.0;
                    }
                }
            }
            _ => {}
        }

        if self.is_heating {
            1.0
        } else {
            0.0
        }
    }

    fn finalize_tuning(&mut self) {
        if self.cycle_count == 0 {
            self.state = AutotuneState::Failed;
            return;
        }

        // Average recorded cycles
        let mut sum_a = 0.0f32;
        let mut sum_tu = 0.0f32;
        let mut sum_duty = 0.0f32;
        let n = self.cycle_count as f32;

        for i in 0..self.cycle_count {
            sum_a += self.cycle_amplitudes[i];
            sum_tu += self.cycle_periods[i];
            sum_duty += self.cycle_duty_ratios[i];
        }

        let a = (sum_a / n).max(0.01);
        let tu_sec = (sum_tu / n).max(0.1);
        let avg_duty = sum_duty / n;

        // Relay amplitude d = 1.0 (normalized full PWM)
        let d = 1.0f32;
        let ku = (4.0 * d) / (PI * a);

        // 1. Classic Ziegler-Nichols
        let classic_zn = PidParameters {
            kp: 0.60 * ku,
            ki: (1.20 * ku) / tu_sec,
            kd: 0.075 * ku * tu_sec,
        };

        // 2. Pessen Integral Rule (faster disturbance rejection)
        let pessen_integral = PidParameters {
            kp: 0.70 * ku,
            ki: (1.75 * ku) / tu_sec,
            kd: 0.105 * ku * tu_sec,
        };

        // 3. Tyreus-Luyben (Conservative, zero overshoot)
        let tl_kp = 0.45 * ku;
        let tyreus_luyben = PidParameters {
            kp: tl_kp,
            ki: tl_kp / (2.2 * tu_sec),
            kd: tl_kp * (tu_sec / 6.3),
        };

        // Estimate thermal plant parameters: R_th and C_th
        let ambient_temp_c = 25.0f32;
        let p_avg = avg_duty * self.heater_power_watts;
        let delta_t = (self.target_temp_c - ambient_temp_c).max(1.0);
        let r_th_k_per_w = delta_t / p_avg.max(1.0);

        // From limit cycle: C_th ~ (P_heater - P_avg) / (dT/dt_heat)
        let dt_half = 0.5 * tu_sec;
        let slope_heat = (2.0 * a) / dt_half.max(0.1);
        let c_th_j_per_k = (self.heater_power_watts - p_avg).max(5.0) / slope_heat.max(0.01);

        self.results = Some(AutotuneResults {
            ku,
            tu_sec,
            classic_zn,
            pessen_integral,
            tyreus_luyben,
            c_th_j_per_k,
            r_th_k_per_w,
        });

        self.state = AutotuneState::Converged;
    }
}
