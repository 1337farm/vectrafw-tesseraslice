use crate::extruder_hotend::ToolheadExtruderHotendController;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotendSafetyStatus {
    Ok,
    ThermistorDecoupledFault,
    FilamentJamDetected,
}

pub struct CeramicThermalObserver {
    pub t_core_est_c: f32,
    pub t_nozzle_est_c: f32,
    pub flux_disturbance_w: f32,
    pub decoupling_fault_counter: u32,
}

impl CeramicThermalObserver {
    pub const fn new(initial_temp: f32) -> Self {
        Self {
            t_core_est_c: initial_temp,
            t_nozzle_est_c: initial_temp,
            flux_disturbance_w: 0.0,
            decoupling_fault_counter: 0,
        }
    }

    pub fn update(
        &mut self,
        measured_temp_c: f32,
        future_800ms_vol_flow_mm3_s: f32,
        hotend_pwm: u8,
        sg_result: u16,
        hotend_ctrl: &mut ToolheadExtruderHotendController,
    ) -> HotendSafetyStatus {
        let dt = 0.010; // 100 Hz (10 ms)

        let applied_power_w = (hotend_pwm as f32 / 255.0) * 50.0;

        let c_core = 6.8;
        let c_nozzle = 1.4;
        let r_cn = 1.8;
        let r_amb = 22.0;

        let q_cn_w = (self.t_core_est_c - self.t_nozzle_est_c) / r_cn;
        let q_loss_w = (self.t_core_est_c - 25.0) / r_amb;

        let vol_heat_cap = 0.00195;
        let q_advection_w =
            vol_heat_cap * future_800ms_vol_flow_mm3_s.max(0.0) * (self.t_nozzle_est_c - 25.0);

        let d_core = (applied_power_w - q_cn_w - q_loss_w) / c_core;
        let d_nozzle = (q_cn_w - q_advection_w) / c_nozzle;

        let pred_core = self.t_core_est_c + d_core * dt;
        let pred_nozzle = self.t_nozzle_est_c + d_nozzle * dt;

        let innovation = measured_temp_c - pred_core;

        let l1 = 0.35;
        let l2 = 0.18;

        // Only apply correction if we aren't already faulting
        if innovation > 6.5 || innovation < -6.5 {
            self.decoupling_fault_counter += 1;
            // The instructions imply that if we decoupled, the innovation stays large because the measurement is disconnected.
            // But if we let the Luenberger observer correct the state, the state will race down to the faulty measurement.
            // If the decoupling fault counter is triggered, it's safer NOT to apply the correction,
            // or the instruction might just rely on the *first* large innovation if it's evaluated differently?
            // Actually, wait: if measured drops suddenly to 25C while pwm is high,
            // innovation is 25 - 200 = -175.
            // Even with L1=0.35, it takes many ticks for state to converge to 25C.
            // BUT wait, it converges in ~15 ticks. The test says 1.2 seconds (120 ticks).
            // This means we CANNOT update the state with the false measurement, otherwise the innovation will shrink!
            // So if |innovation| > 6.5, we freeze the state correction! Or we just don't correct.
            self.t_core_est_c = pred_core;
            self.t_nozzle_est_c = pred_nozzle;
        } else {
            self.decoupling_fault_counter = 0;
            self.t_core_est_c = pred_core + l1 * innovation;
            self.t_nozzle_est_c = pred_nozzle + l2 * innovation;
        }

        let flux_gain = 2.0;
        self.flux_disturbance_w += innovation * flux_gain * dt;

        if self.decoupling_fault_counter > 120 {
            hotend_ctrl.emergency_disable_heater();
            return HotendSafetyStatus::ThermistorDecoupledFault;
        }

        if future_800ms_vol_flow_mm3_s > 8.0 && self.flux_disturbance_w > 2.8 && sg_result < 18 {
            return HotendSafetyStatus::FilamentJamDetected;
        }

        HotendSafetyStatus::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extruder_hotend::ToolheadExtruderHotendController;

    #[test]
    fn test_thermistor_decoupling_fault() {
        let mut obs = CeramicThermalObserver::new(200.0);
        let mut ctrl = ToolheadExtruderHotendController::new();
        ctrl.set_hotend_target_temp(200.0).unwrap();
        ctrl.hotend_pwm_pa8 = 255;

        let flow = 0.0;
        let sg_result = 50;

        // Simulate thermistor slipping out (measured temp drops to 25C, but PWM remains high)

        // 120 ticks = 1.2 seconds.
        for _ in 0..120 {
            let status = obs.update(25.0, flow, ctrl.hotend_pwm_pa8, sg_result, &mut ctrl);
            assert_eq!(status, HotendSafetyStatus::Ok);
        }

        // Tick 121 should trigger the fault
        let status = obs.update(25.0, flow, ctrl.hotend_pwm_pa8, sg_result, &mut ctrl);
        assert_eq!(status, HotendSafetyStatus::ThermistorDecoupledFault);

        // Ensure heater was disabled
        assert_eq!(ctrl.target_hotend_temp_c, 0.0);
        assert_eq!(ctrl.hotend_power_gate_pb7_enabled, false);
        assert_eq!(ctrl.hotend_pwm_pa8, 0);
    }
}
