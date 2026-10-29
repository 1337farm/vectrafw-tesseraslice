//! Fault-injection rig: hotend thermal plant + extruder/filament plant + the real
//! `HotendLuenbergerObserver` (heater control) and `FilamentFaultDetector` (verdict).
//! Plant constants (filament area, SG model, load levels, sensor-to-gear distance) are emulator
//! assumptions; every scenario is registered in `FaultKind::ALL` with an expected verdict and a
//! detection-latency bound, and `tests` fails if a kind is added without an expectation.
use vectra_mcu_tool::luenberger_observer::ThermalInputs;
use vectra_mcu_tool::HotendLuenbergerObserver;
use vectra_safety::filament_fault::{
    FilamentAction, FilamentFaultDetector, FilamentTickInputs, FilamentVerdict,
};

pub const FILAMENT_AREA_MM2: f32 = 2.405; // 1.75 mm filament
pub const AMB: f32 = 25.0;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FaultKind {
    None = 0,
    RunoutSensorFarFromGear = 1,
    BreakAfterSensor = 2,
    GearGrinding = 3,
    FullJam = 4,
    PartialClog = 5,
    MildRestriction = 6,
}

impl FaultKind {
    pub const ALL: [FaultKind; 7] = [
        FaultKind::None,
        FaultKind::RunoutSensorFarFromGear,
        FaultKind::BreakAfterSensor,
        FaultKind::GearGrinding,
        FaultKind::FullJam,
        FaultKind::PartialClog,
        FaultKind::MildRestriction,
    ];

    pub fn from_u32(val: u32) -> Self {
        match val {
            1 => FaultKind::RunoutSensorFarFromGear,
            2 => FaultKind::BreakAfterSensor,
            3 => FaultKind::GearGrinding,
            4 => FaultKind::FullJam,
            5 => FaultKind::PartialClog,
            6 => FaultKind::MildRestriction,
            _ => FaultKind::None,
        }
    }

    /// (expected verdict, max seconds from onset to that verdict)
    pub const fn expected(self) -> (FilamentVerdict, f32) {
        match self {
            FaultKind::None => (FilamentVerdict::Ok, 0.0),
            FaultKind::RunoutSensorFarFromGear => (FilamentVerdict::Runout, 0.3),
            FaultKind::BreakAfterSensor => (FilamentVerdict::Starved, 5.0),
            FaultKind::GearGrinding => (FilamentVerdict::Starved, 5.0),
            FaultKind::FullJam => (FilamentVerdict::Jam, 5.0),
            FaultKind::PartialClog => (FilamentVerdict::Jam, 25.0),
            FaultKind::MildRestriction => (FilamentVerdict::HighPressure, 3.0),
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            FaultKind::None => "Nominal Printing (No Fault)",
            FaultKind::RunoutSensorFarFromGear => "Spool Runout (Sensor 60mm Upstream)",
            FaultKind::BreakAfterSensor => "PTFE Tube Break (Sensor Reads Present)",
            FaultKind::GearGrinding => "Extruder Gear Grinding / Stripping",
            FaultKind::FullJam => "Nozzle Jam / Complete Clog",
            FaultKind::PartialClog => "Partial Clog (40% Flow Constraint)",
            FaultKind::MildRestriction => "Mild Backpressure (90% Flow)",
        }
    }
}

pub const SENSOR_TO_GEAR_MM: f32 = 60.0; // assumption: runout switch is 60 mm upstream of the gear

#[derive(Clone, Copy, Debug)]
pub struct Lcg(pub u32);
impl Lcg {
    pub fn n(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        ((self.0 >> 8) as f32) / 8388608.0 - 1.0
    }
    #[inline(always)]
    pub fn next_unit(&mut self) -> f32 {
        self.n()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Outcome {
    pub kind: FaultKind,
    pub false_alarm: bool,
    pub detect_s: Option<f32>,
    pub verdict: FilamentVerdict,
    pub feed_after_verdict_mm: f32,
    pub peak_block_c: f32,
}

pub struct HotendRig {
    pub rng: Lcg,
    pub t_block: f32,
    pub t_melt: f32,
    pub obs: HotendLuenbergerObserver,
    pub det: FilamentFaultDetector,
    pub power_w: f32,
}

pub fn flow_profile(t: f32) -> f32 {
    // normal printing: 8 mm^3/s with 3 s travel pauses every 20 s, a 12 mm^3/s burst and a 3 mm^3/s slow section
    let ph = t % 20.0;
    if ph > 17.0 {
        0.0
    } else if (t % 60.0) > 40.0 && (t % 60.0) < 48.0 {
        12.0
    } else if (t % 60.0) > 50.0 && (t % 60.0) < 56.0 {
        3.0
    } else {
        8.0
    }
}

pub fn fan_profile(t: f32) -> f32 {
    if (t % 50.0) > 25.0 {
        1.0
    } else {
        0.3
    }
}

impl HotendRig {
    pub fn new(seed: u32) -> Self {
        Self {
            rng: Lcg(seed | 1),
            t_block: AMB,
            t_melt: AMB,
            obs: HotendLuenbergerObserver::new_ad5m_default(AMB),
            det: FilamentFaultDetector::ad5m_default(),
            power_w: 0.0,
        }
    }

    /// Plant+controller step. Returns (thermistor °C).
    pub fn thermal(&mut self, dt: f32, target: f32, q_cmd: f32, q_act: f32, fan: f32) -> f32 {
        let (cb, cm, rbm, ramb) = (7.4f32, 1.5f32, 1.9f32, 24.0f32); // ~10 % off the observer model
        let q_bm = (self.t_block - self.t_melt) / rbm;
        let q_adv = 0.0021 * q_act * (self.t_melt - AMB);
        let q_loss = (self.t_block - AMB) / (ramb / (1.0 + 0.45 * fan));
        self.t_block += (self.power_w - q_bm - q_loss) / cb * dt;
        self.t_melt += (q_bm - q_adv) / cm * dt;
        let meas = self.t_block + 0.15 * self.rng.n();
        let p_cmd = self.obs.update(ThermalInputs {
            measured_thermistor_c: meas,
            target_melt_c: target,
            applied_power_w: self.power_w,
            volumetric_flow_mm3s: q_cmd,
            fan_duty_0_to_1: fan,
            t_ambient_c: AMB,
            dt_sec: dt,
        });
        self.power_w = vectra_core::math::floor_f32(p_cmd / 50.0 * 255.0 + 0.5).clamp(0.0, 255.0)
            / 255.0
            * 50.0; // 8-bit PWM
        meas
    }

    pub fn run(&mut self, kind: FaultKind) -> Outcome {
        let dt = 0.01f32;
        let target = 220.0;
        // warm-up: heat and hold with no flow so the detector learns the loss baseline
        let mut t = 0.0f32;
        while t < 150.0 {
            let meas = self.thermal(dt, target, 0.0, 0.0, 0.3);
            self.det.update(FilamentTickInputs {
                dt,
                switch_present: true,
                sg_result: None,
                cmd_flow_mm3s: 0.0,
                applied_power_w: self.power_w,
                t_block_c: meas,
                t_amb_c: AMB,
                fan_duty_0_1: 0.3,
            });
            t += dt;
        }
        // healthy printing lead-in (learns SG baseline, must not alarm)
        let t_onset = 45.0f32; // seconds after print start
        let mut out = Outcome {
            kind,
            false_alarm: false,
            detect_s: None,
            verdict: FilamentVerdict::Ok,
            feed_after_verdict_mm: 0.0,
            peak_block_c: 0.0,
        };
        let (exp_v, _) = kind.expected();
        let mut tp = 0.0f32;
        let mut fed_after_onset_mm = 0.0f32;
        let mut stop_feed = false;
        let mut sg_tick = 0u32;
        let total = t_onset + 40.0;
        while tp < total {
            let faulted = kind != FaultKind::None && tp >= t_onset;
            let q_cmd_raw = flow_profile(tp);
            let q_cmd = if stop_feed { 0.0 } else { q_cmd_raw };
            let fan = fan_profile(tp);
            // filament / motor plant
            let (mut eff, mut load, mut switch) = (1.0f32, 0.15 * q_cmd, true);
            if faulted {
                match kind {
                    FaultKind::None => {}
                    FaultKind::RunoutSensorFarFromGear => {
                        switch = false;
                        if fed_after_onset_mm >= SENSOR_TO_GEAR_MM {
                            eff = 0.0;
                            load = 0.3;
                        }
                    }
                    FaultKind::BreakAfterSensor => {
                        eff = 0.0;
                        load = 0.3;
                    }
                    FaultKind::GearGrinding => {
                        eff = 0.0;
                        load = 3.0 + 3.0 * self.rng.n();
                    }
                    FaultKind::FullJam => {
                        eff = 0.0;
                        load = 10.0;
                    }
                    FaultKind::PartialClog => {
                        eff = 0.4;
                        load = 7.0;
                    }
                    FaultKind::MildRestriction => {
                        eff = 0.9;
                        load = 5.5;
                    }
                }
            }
            let q_act = q_cmd * eff;
            if faulted {
                fed_after_onset_mm += q_cmd / FILAMENT_AREA_MM2 * dt;
            }
            if stop_feed {
                load = 0.0;
            }
            let meas = self.thermal(dt, target, q_cmd, q_act, fan);
            sg_tick += 1;
            let sg = if sg_tick.is_multiple_of(2) {
                Some((320.0 - 40.0 * load + 8.0 * self.rng.n()).clamp(0.0, 1023.0) as u16)
            } else {
                None
            }; // 50 Hz UART read
            let v = self.det.update(FilamentTickInputs {
                dt,
                switch_present: switch,
                sg_result: if stop_feed { None } else { sg },
                cmd_flow_mm3s: q_cmd,
                applied_power_w: self.power_w,
                t_block_c: meas,
                t_amb_c: AMB,
                fan_duty_0_1: fan,
            });
            out.peak_block_c = out.peak_block_c.max(self.t_block);
            if v != FilamentVerdict::Ok {
                if !faulted {
                    out.false_alarm = true;
                }
                if out.detect_s.is_none() && faulted && v == exp_v {
                    out.detect_s = Some(tp - t_onset);
                    out.verdict = v;
                }
                if out.detect_s.is_none() && faulted {
                    out.verdict = v;
                }
                // act: firmware stops the extruder for Starved/Jam/Runout-pause
                if faulted
                    && matches!(
                        v,
                        FilamentVerdict::Starved | FilamentVerdict::Jam | FilamentVerdict::Runout
                    )
                    && !stop_feed
                {
                    stop_feed = true;
                    out.feed_after_verdict_mm = 0.0;
                }
            }
            if stop_feed && faulted { /* feed stopped: nothing further reaches the gear */ }
            tp += dt;
        }
        if kind == FaultKind::None {
            out.verdict = FilamentVerdict::Ok;
        }
        out
    }
}

/// Interactive step-by-step fault simulator for browser animation, live debugging,
/// and complete closed-loop recovery demonstration without attached hardware.
pub struct InteractiveFaultSim {
    pub rig: HotendRig,
    pub kind: FaultKind,
    pub time_s: f32,
    pub fed_after_onset_mm: f32,
    pub stop_feed: bool,
    pub recovery_state: u32,
    pub target_temp_c: f32,
    pub z_pos_mm: f32,
    pub x_pos_mm: f32,
    pub y_pos_mm: f32,
    pub flow_scale: f32,
    pub sg_tick: u32,
    pub latest_sg: u16,
    pub latest_switch: bool,
    pub latest_q_cmd: f32,
    pub latest_q_act: f32,
    pub verdict: FilamentVerdict,
    pub detect_time_s: Option<f32>,
    pub fault_injected: bool,
    pub saved_grind_mm: f32,
}

impl InteractiveFaultSim {
    /// Constructs a pre-warmed, stabilized extrusion simulator ready for immediate interactive exploration.
    pub fn new_prewarmed(seed: u32) -> Self {
        let mut rig = HotendRig::new(seed);
        let dt = 0.01f32;
        let target = 220.0f32;

        // 1. Warm-up heat & hold (learns ambient dissipation baseline)
        let mut t = 0.0f32;
        while t < 120.0 {
            let meas = rig.thermal(dt, target, 0.0, 0.0, 0.3);
            rig.det.update(FilamentTickInputs {
                dt,
                switch_present: true,
                sg_result: None,
                cmd_flow_mm3s: 0.0,
                applied_power_w: rig.power_w,
                t_block_c: meas,
                t_amb_c: AMB,
                fan_duty_0_1: 0.3,
            });
            t += dt;
        }

        // 2. Prime steady-state extrusion (learns motor load baseline)
        let mut tp = 0.0f32;
        let mut sg_tick = 0u32;
        while tp < 20.0 {
            let q = flow_profile(tp);
            let fan = fan_profile(tp);
            let load = 0.15 * q;
            let meas = rig.thermal(dt, target, q, q, fan);
            sg_tick += 1;
            let sg = if sg_tick.is_multiple_of(2) {
                Some((320.0 - 40.0 * load + 8.0 * rig.rng.n()).clamp(0.0, 1023.0) as u16)
            } else {
                None
            };
            rig.det.update(FilamentTickInputs {
                dt,
                switch_present: true,
                sg_result: sg,
                cmd_flow_mm3s: q,
                applied_power_w: rig.power_w,
                t_block_c: meas,
                t_amb_c: AMB,
                fan_duty_0_1: fan,
            });
            tp += dt;
        }

        Self {
            rig,
            kind: FaultKind::None,
            time_s: 0.0,
            fed_after_onset_mm: 0.0,
            stop_feed: false,
            recovery_state: 0,
            target_temp_c: 220.0,
            z_pos_mm: 0.20,
            x_pos_mm: 110.0,
            y_pos_mm: 110.0,
            flow_scale: 1.0,
            sg_tick: 0,
            latest_sg: 320,
            latest_switch: true,
            latest_q_cmd: 8.0,
            latest_q_act: 8.0,
            verdict: FilamentVerdict::Ok,
            detect_time_s: None,
            fault_injected: false,
            saved_grind_mm: 0.0,
        }
    }

    /// Dynamically injects or clears a fault condition.
    pub fn inject_fault(&mut self, kind: FaultKind) {
        self.kind = kind;
        self.fault_injected = kind != FaultKind::None;
        if !self.fault_injected {
            self.stop_feed = false;
            self.recovery_state = 0;
            self.target_temp_c = 220.0;
            self.flow_scale = 1.0;
            self.detect_time_s = None;
            self.verdict = FilamentVerdict::Ok;
            self.fed_after_onset_mm = 0.0;
            self.rig.det.reset();
        }
    }

    /// Operator simulated action: reload fresh filament, unclamp toolhead, and resume print job.
    pub fn reload_and_recover(&mut self) {
        self.kind = FaultKind::None;
        self.fault_injected = false;
        self.stop_feed = false;
        self.recovery_state = 5; // ReloadedRecovered
        self.target_temp_c = 220.0;
        self.z_pos_mm = 0.20;
        self.x_pos_mm = 110.0;
        self.y_pos_mm = 110.0;
        self.flow_scale = 1.0;
        self.detect_time_s = None;
        self.verdict = FilamentVerdict::Ok;
        self.fed_after_onset_mm = 0.0;
        self.rig.det.reset();
    }

    /// Steps the virtual plant, observer, and safety detector by `dt_sec`.
    pub fn tick(&mut self, dt_sec: f32) {
        self.time_s += dt_sec;

        let q_cmd_nominal = flow_profile(self.time_s) * self.flow_scale;
        let q_cmd = if self.stop_feed { 0.0 } else { q_cmd_nominal };
        let fan = fan_profile(self.time_s);

        // Physical filament behavior
        let (mut eff, mut load, mut switch) = (1.0f32, 0.15 * q_cmd, true);
        if self.fault_injected {
            match self.kind {
                FaultKind::None => {}
                FaultKind::RunoutSensorFarFromGear => {
                    switch = false;
                    self.fed_after_onset_mm += (q_cmd / FILAMENT_AREA_MM2) * dt_sec;
                    if self.fed_after_onset_mm >= SENSOR_TO_GEAR_MM {
                        eff = 0.0;
                        load = 0.3;
                    }
                }
                FaultKind::BreakAfterSensor => {
                    switch = true; // Inverted switch remains depressed by upstream PTFE filament stub!
                    eff = 0.0; // No filament reaches nozzle
                    load = 0.3; // Drive gears spin freely in air
                }
                FaultKind::GearGrinding => {
                    switch = true;
                    eff = 0.0;
                    load = (3.0 + 3.0 * self.rig.rng.n()).max(0.5);
                }
                FaultKind::FullJam => {
                    switch = true;
                    eff = 0.0;
                    load = 10.0; // Motor stall torque limit
                }
                FaultKind::PartialClog => {
                    switch = true;
                    eff = 0.4;
                    load = 7.0;
                }
                FaultKind::MildRestriction => {
                    switch = true;
                    eff = 0.9;
                    load = 5.5;
                }
            }
        }

        let q_act = q_cmd * eff;
        self.latest_q_cmd = q_cmd;
        self.latest_q_act = q_act;
        self.latest_switch = switch;

        if self.stop_feed {
            load = 0.0;
        }

        let meas = self
            .rig
            .thermal(dt_sec, self.target_temp_c, q_cmd, q_act, fan);

        self.sg_tick += 1;
        let sg = if self.sg_tick.is_multiple_of(2) {
            let raw_sg = (320.0 - 40.0 * load + 8.0 * self.rig.rng.n()).clamp(0.0, 1023.0) as u16;
            self.latest_sg = raw_sg;
            Some(raw_sg)
        } else {
            None
        };

        let v = self.rig.det.update(FilamentTickInputs {
            dt: dt_sec,
            switch_present: switch,
            sg_result: if self.stop_feed { None } else { sg },
            cmd_flow_mm3s: q_cmd,
            applied_power_w: self.rig.power_w,
            t_block_c: meas,
            t_amb_c: AMB,
            fan_duty_0_1: fan,
        });

        if !self.stop_feed {
            self.verdict = v;
        }

        // Autonomous Firmware Fault Response & Recovery Handling
        if v != FilamentVerdict::Ok && self.detect_time_s.is_none() {
            self.detect_time_s = Some(self.time_s);
        }

        if !self.stop_feed {
            match v.action() {
                FilamentAction::StopExtruderPauseStandby => {
                    self.stop_feed = true;
                    self.recovery_state = 2; // ExtruderHalted immediately
                    self.saved_grind_mm = (25.0 - self.fed_after_onset_mm).max(8.0);
                }
                FilamentAction::PauseForReload => {
                    self.stop_feed = true;
                    self.recovery_state = 2;
                }
                FilamentAction::ReduceFlow => {
                    self.flow_scale = 0.70; // Throttle extrusion rate to relieve viscous melt pressure
                }
                FilamentAction::None => {
                    if self.recovery_state == 5 {
                        self.recovery_state = 0; // Back to nominal printing
                    }
                }
            }
        }

        // Continue driving the autonomous recovery state machine while stopped
        if self.stop_feed && self.recovery_state >= 2 {
            if self.recovery_state == 2 {
                // Execute +5.0 mm Z-hop and move XY to safe purge bucket (110, 220)
                self.z_pos_mm = (self.z_pos_mm + 15.0 * dt_sec).min(5.20);
                self.x_pos_mm = (self.x_pos_mm + 80.0 * dt_sec).min(110.0);
                self.y_pos_mm = (self.y_pos_mm + 80.0 * dt_sec).min(220.0);
                if self.z_pos_mm >= 5.0 && self.y_pos_mm >= 215.0 {
                    self.recovery_state = 3; // ZHopParked
                }
            } else if self.recovery_state == 3 {
                // Lower temperature to 150°C standby to prevent plastic carbonization
                self.target_temp_c = 150.0;
                self.recovery_state = 4; // StandbyTemp
            }
        }
    }

    /// Fills the exported 16-channel telemetry buffer (indices 48..64).
    pub fn fill_telemetry(&self, out: &mut [f32]) {
        if out.len() >= 64 {
            out[48] = self.rig.t_block;
            out[49] = self.rig.t_melt;
            out[50] = self.target_temp_c;
            out[51] = self.rig.power_w;
            out[52] = self.latest_q_cmd;
            out[53] = self.latest_q_act;
            out[54] = self.rig.det.frac_ema * 100.0; // Advection Deficit (%)
            out[55] = self.latest_sg as f32; // TMC2209 SG_RESULT
            out[56] = self.rig.det.sg_base; // Learned healthy baseline
            out[57] = if self.latest_switch { 1.0 } else { 0.0 };
            out[58] = self.verdict as u8 as f32;
            out[59] = self.verdict.action() as u8 as f32;
            out[60] = self.recovery_state as f32;
            out[61] = self.time_s;
            out[62] = self.detect_time_s.unwrap_or(-1.0);
            out[63] = self.z_pos_mm;
        }
    }
}
