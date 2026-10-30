//! Two-State Discrete-Time Luenberger Thermal Observer for the AD5M 50W Clip-In Hotend (`luenberger_observer.rs`).
//!
//! State $x = [T_{\text{block}}\ (\text{measured at eboard:PA0}), T_{\text{melt}}\ (\text{unmeasured nozzle tip core})]^T$.

/// Two-State Discrete-Time Luenberger Thermal Observer for the AD5M 50W Clip-In Hotend
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct HotendLuenbergerObserver {
    pub t_block_c: f32,
    pub t_melt_c: f32,
    pub c_block_j_per_k: f32,
    pub c_melt_j_per_k: f32,
    pub r_bm_k_per_w: f32,
    pub r_amb_k_per_w: f32,
    pub l1_gain: f32,
    pub l2_gain: f32,
}

/// One observer tick: measured/commanded state and the ambient/flow conditions it sees.
#[derive(Clone, Copy, Debug)]
pub struct ThermalInputs {
    pub measured_thermistor_c: f32,
    pub target_melt_c: f32,
    pub applied_power_w: f32,
    pub volumetric_flow_mm3s: f32,
    pub fan_duty_0_to_1: f32,
    pub t_ambient_c: f32,
    pub dt_sec: f32,
}

impl HotendLuenbergerObserver {
    /// Constructs default observer configured for the Flashforge Adventurer 5M 50W clip-in hotend assembly
    pub const fn new_ad5m_default(initial_temp_c: f32) -> Self {
        Self {
            t_block_c: initial_temp_c,
            t_melt_c: initial_temp_c,
            c_block_j_per_k: 6.8,
            c_melt_j_per_k: 1.4,
            r_bm_k_per_w: 1.8,
            r_amb_k_per_w: 22.0,
            l1_gain: 0.35,
            l2_gain: 0.18,
        }
    }

    /// Updates state estimate at dt_sec (e.g., 0.010s = 100 Hz) and returns feed-forward heater power (0.0..50.0 W)
    #[inline]
    pub fn update(&mut self, inputs: ThermalInputs) -> f32 {
        let ThermalInputs {
            measured_thermistor_c,
            target_melt_c,
            applied_power_w,
            volumetric_flow_mm3s,
            fan_duty_0_to_1,
            t_ambient_c,
            dt_sec,
        } = inputs;
        // 1. Heat advected out by cold filament entering the melt zone (PLA: rho*Cp ~ 0.0021 J/(mm^3 * K))
        let q_advection_w =
            0.0021_f32 * volumetric_flow_mm3s.max(0.0) * (self.t_melt_c - t_ambient_c);

        // 2. Heat transferred from heater block to melt core
        let q_bm_w = (self.t_block_c - self.t_melt_c) / self.r_bm_k_per_w;

        // 3. Ambient + part-cooling fan (eboard:PB5) convection loss
        let eff_r_amb = self.r_amb_k_per_w / (1.0 + 0.45 * fan_duty_0_to_1);
        let q_loss_w = (self.t_block_c - t_ambient_c) / eff_r_amb;

        // 4. Predictor step
        let d_block = (applied_power_w - q_bm_w - q_loss_w) / self.c_block_j_per_k;
        let d_melt = (q_bm_w - q_advection_w) / self.c_melt_j_per_k;
        let pred_block = self.t_block_c + d_block * dt_sec;
        let pred_melt = self.t_melt_c + d_melt * dt_sec;

        // 5. Corrector step using thermistor innovation error (y - y_hat)
        let innovation = measured_thermistor_c - pred_block;
        self.t_block_c = pred_block + self.l1_gain * innovation;
        self.t_melt_c = pred_melt + self.l2_gain * innovation;

        // 6. Compute state-feedback + advection feedforward power (clamped to 50W AD5M cartridge)
        let kp = 4.2_f32;
        let kd = 1.8_f32;
        let p_cmd = kp * (target_melt_c - self.t_melt_c) - kd * d_melt + q_loss_w + q_advection_w;
        p_cmd.clamp(0.0_f32, 50.0_f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_luenberger_observer_advection_feedforward() {
        let mut obs_zero_flow = HotendLuenbergerObserver::new_ad5m_default(215.0);
        let mut obs_high_flow = HotendLuenbergerObserver::new_ad5m_default(215.0);

        // At steady state 215 C, zero flow:
        let p_zero = obs_zero_flow.update(ThermalInputs {
            measured_thermistor_c: 215.0,
            target_melt_c: 215.0,
            applied_power_w: 8.64,
            volumetric_flow_mm3s: 0.0,
            fan_duty_0_to_1: 0.0,
            t_ambient_c: 25.0,
            dt_sec: 0.010,
        });

        // At steady state 215 C, 20.0 mm^3/s high-speed extrusion:
        // Advection heat loss = 0.0021 * 20 * (215 - 25) = 0.042 * 190 = 7.98 W
        let p_flow = obs_high_flow.update(ThermalInputs {
        measured_thermistor_c: 215.0,
        target_melt_c: 215.0,
        applied_power_w: 8.64,
        volumetric_flow_mm3s: 20.0,
        fan_duty_0_to_1: // 20 mm^3/s
            0.0,
        t_ambient_c: 25.0,
        dt_sec: 0.010,
    });

        // High volumetric flow must trigger additional feedforward heating power
        assert!(
            p_flow > p_zero,
            "High flow power {} must exceed zero flow power {}",
            p_flow,
            p_zero
        );

        let delta_p = p_flow - p_zero;
        // The expected advection feedforward + kd derivative term increases power significantly
        assert!(
            delta_p > 7.0,
            "Advection feedforward increase expected > 7.0 W, got {}",
            delta_p
        );
    }

    #[test]
    fn test_luenberger_observer_innovation_correction() {
        let mut obs = HotendLuenbergerObserver::new_ad5m_default(200.0);
        // Suppose internal state was 200 C, but thermistor reports 205 C
        let _ = obs.update(ThermalInputs {
        measured_thermistor_c: 205.0,
        target_melt_c: // measured thermistor
            215.0,
        applied_power_w: // target
            20.0,
        volumetric_flow_mm3s: // power
            0.0,
        fan_duty_0_to_1: // flow
            0.0,
        t_ambient_c: // fan
            25.0,
        dt_sec: // ambient
            0.010,
    });
        // Corrector should have updated t_block_c towards 205 C
        assert!(obs.t_block_c > 200.0);
        assert!(obs.t_melt_c > 200.0);
    }
}
