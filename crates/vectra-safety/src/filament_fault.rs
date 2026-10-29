//! Sensor-fusion filament fault detector (runout beyond the switch, filament break between switch and
//! gear, gear grinding, full/partial nozzle clog, high melt pressure).
//!
//! Physics: heat leaving the hotend = ambient/fan loss + advection into cold filament that actually
//! enters the melt zone (`q_adv = 0.0021 * Q * (T - T_amb)`, PLA constant shared with
//! `HotendLuenbergerObserver`). The energy balance `P_applied - C_block*dT/dt = loss + q_adv` therefore
//! reveals whether filament is really moving, independent of the PID. The extruder motor load
//! (TMC2209 `SG_RESULT`, relative to a learned healthy baseline) separates a *blocked* path (load up)
//! from a *starved* path (load normal/low). The runout switch is only one input: it cannot see a break
//! between the switch and the gear.
//!
//! Cost: ~17 floats of state, no loops, no allocation; call at the thermal tick (100 Hz).

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FilamentVerdict {
    Ok = 0,
    /// Runout switch open (debounced).
    Runout = 1,
    /// Commanded flow is not entering the melt zone and the motor is not loaded: break/empty/grinding.
    Starved = 2,
    /// Commanded flow is not entering the melt zone and the motor is heavily loaded: full/partial clog.
    Jam = 3,
    /// Motor load high but flow still arrives (partial restriction / too-fast / too-cold).
    HighPressure = 4,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FilamentAction {
    None = 0,
    /// Scale flow by ~0.7 and let the pressure/temperature recover.
    ReduceFlow = 1,
    /// Pause at a safe point, stop the extruder (no grinding), prompt reload/retract.
    PauseForReload = 2,
    /// Stop the extruder immediately, pause, drop nozzle to standby temperature (stub/clog removal).
    StopExtruderPauseStandby = 3,
}

impl FilamentVerdict {
    pub const fn action(self) -> FilamentAction {
        match self {
            FilamentVerdict::Ok => FilamentAction::None,
            FilamentVerdict::HighPressure => FilamentAction::ReduceFlow,
            FilamentVerdict::Runout => FilamentAction::PauseForReload,
            FilamentVerdict::Starved | FilamentVerdict::Jam => {
                FilamentAction::StopExtruderPauseStandby
            }
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            FilamentVerdict::Ok => "Nominal Extrusion: Filament moving, thermal advection and motor load balanced",
            FilamentVerdict::Runout => "Spool Runout: Physical runout microswitch open (no spool filament)",
            FilamentVerdict::Starved => "Filament Starvation / PTFE Break: Commanded flow not entering melt pool (advection deficit 100%), motor free-spinning",
            FilamentVerdict::Jam => "Nozzle Clog / Jam: Commanded flow blocked (advection deficit 100%), motor stall / high backpressure",
            FilamentVerdict::HighPressure => "High Viscous Backpressure: Elevated motor torque, flow partially constrained",
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct FilamentFaultDetector {
    // --- tunables ---
    pub c_block_j_per_k: f32,
    pub adv_coeff: f32,
    pub fan_loss_gain: f32,
    pub min_adv_w: f32,
    pub deficit_frac: f32,
    pub trip_s: f32,
    pub sg_low_frac: f32,
    pub runout_debounce_s: f32,
    // --- state ---
    pub t_lp1: f32,
    pub t_lp2: f32,
    pub p_lp: f32,
    pub k_loss_w_per_k: f32,
    pub frac_ema: f32,
    pub starve_s: f32,
    pub sg_base: f32,
    pub sg_lp: f32,
    pub sg_low_s: f32,
    pub runout_s: f32,
    pub primed: bool,
    pub verdict: FilamentVerdict,
}

/// One detector tick: command context and measured thermal/switch state.
#[derive(Clone, Copy, Debug)]
pub struct FilamentTickInputs {
    pub dt: f32,
    pub switch_present: bool,
    pub sg_result: Option<u16>,
    pub cmd_flow_mm3s: f32,
    pub applied_power_w: f32,
    pub t_block_c: f32,
    pub t_amb_c: f32,
    pub fan_duty_0_1: f32,
}

impl FilamentFaultDetector {
    pub const fn ad5m_default() -> Self {
        Self {
            c_block_j_per_k: 6.8,
            adv_coeff: 0.0021,
            fan_loss_gain: 0.45,
            min_adv_w: 1.5,
            deficit_frac: 0.5,
            trip_s: 1.5,
            sg_low_frac: 0.5,
            runout_debounce_s: 0.1,
            t_lp1: 25.0,
            t_lp2: 25.0,
            p_lp: 0.0,
            k_loss_w_per_k: 1.0 / 22.0,
            frac_ema: 0.0,
            starve_s: 0.0,
            sg_base: 0.0,
            sg_lp: 0.0,
            sg_low_s: 0.0,
            runout_s: 0.0,
            primed: false,
            verdict: FilamentVerdict::Ok,
        }
    }

    pub fn reset(&mut self) {
        let d = Self::ad5m_default();
        *self = d;
    }

    #[inline(always)]
    pub fn is_healthy(&self) -> bool {
        self.verdict == FilamentVerdict::Ok
    }

    #[inline(always)]
    pub fn advection_deficit_ratio(&self) -> f32 {
        self.frac_ema.clamp(0.0, 1.0)
    }

    #[inline(always)]
    pub fn motor_load_ratio(&self) -> f32 {
        if self.sg_base > 1.0 {
            (self.sg_lp / self.sg_base).clamp(0.0, 5.0)
        } else {
            1.0
        }
    }

    /// One tick. `sg_result`: latest TMC2209 SG_RESULT if a new UART read arrived this tick.
    pub fn update(&mut self, inputs: FilamentTickInputs) -> FilamentVerdict {
        let FilamentTickInputs {
            dt,
            switch_present,
            sg_result,
            cmd_flow_mm3s,
            applied_power_w,
            t_block_c,
            t_amb_c,
            fan_duty_0_1,
        } = inputs;
        if !self.primed {
            self.t_lp1 = t_block_c;
            self.t_lp2 = t_block_c;
            self.p_lp = applied_power_w;
            self.primed = true;
        }
        let a1 = dt / (0.2 + dt);
        let a2 = dt / (0.7 + dt);
        let ap = dt / (0.45 + dt);
        self.t_lp1 += a1 * (t_block_c - self.t_lp1);
        self.t_lp2 += a2 * (t_block_c - self.t_lp2);
        self.p_lp += ap * (applied_power_w - self.p_lp);
        // band-limited derivative of the block temperature (K/s)
        let dtdt = (self.t_lp1 - self.t_lp2) / 0.5;
        let dt_amb = t_block_c - t_amb_c;
        let fan_mult = 1.0 + self.fan_loss_gain * fan_duty_0_1;
        let p_eq = self.p_lp - self.c_block_j_per_k * dtdt;

        // learn the baseline loss coefficient while idle at temperature (corrects model error cheaply)
        if cmd_flow_mm3s < 0.2 && dtdt.abs() < 0.1 && dt_amb > 50.0 {
            let k_meas = (p_eq / (dt_amb * fan_mult)).clamp(0.01, 0.2);
            self.k_loss_w_per_k += (dt / (20.0 + dt)) * (k_meas - self.k_loss_w_per_k);
        }

        // --- advection deficit ---
        let adv_exp = self.adv_coeff * cmd_flow_mm3s.max(0.0) * dt_amb.max(0.0);
        if adv_exp >= self.min_adv_w {
            let loss_exp = self.k_loss_w_per_k * dt_amb * fan_mult;
            let adv_meas = p_eq - loss_exp;
            let frac = ((adv_exp - adv_meas) / adv_exp).clamp(-1.0, 2.0); // 0 = healthy, 1 = no filament
            self.frac_ema += (dt / (0.6 + dt)) * (frac - self.frac_ema);
            if self.frac_ema >= self.deficit_frac {
                self.starve_s += dt;
            } else {
                self.starve_s = (self.starve_s - 2.0 * dt).max(0.0);
            }
        } else {
            self.frac_ema = 0.0;
            self.starve_s = (self.starve_s - 2.0 * dt).max(0.0);
        }

        // --- motor load relative to learned healthy baseline ---
        if let Some(sg) = sg_result {
            let sg = sg as f32;
            if cmd_flow_mm3s >= 1.0 {
                if self.sg_lp == 0.0 {
                    self.sg_lp = sg;
                }
                self.sg_lp += 0.1 * (sg - self.sg_lp);
                // adapt baseline only while no fault evidence (never learn a jam as normal)
                if self.starve_s < 0.05 && self.sg_low_s < 0.05 {
                    if self.sg_base == 0.0 {
                        self.sg_base = self.sg_lp;
                    }
                    self.sg_base += 0.002 * (self.sg_lp - self.sg_base);
                }
            }
        }
        let sg_low = self.sg_base > 0.0
            && cmd_flow_mm3s >= 1.0
            && self.sg_lp < self.sg_low_frac * self.sg_base;
        if sg_low {
            self.sg_low_s += dt;
        } else {
            self.sg_low_s = (self.sg_low_s - 2.0 * dt).max(0.0);
        }

        // --- runout switch ---
        if !switch_present {
            self.runout_s += dt;
        } else {
            self.runout_s = 0.0;
        }

        self.verdict = if self.runout_s >= self.runout_debounce_s {
            FilamentVerdict::Runout
        } else if self.starve_s >= self.trip_s {
            if self.sg_low_s > 0.3 {
                FilamentVerdict::Jam
            } else {
                FilamentVerdict::Starved
            }
        } else if self.sg_low_s >= 1.0 {
            FilamentVerdict::HighPressure
        } else {
            FilamentVerdict::Ok
        };
        self.verdict
    }
}
