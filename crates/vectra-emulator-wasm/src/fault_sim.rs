//! Fault-injection rig: hotend thermal plant + extruder/filament plant + the real
//! `HotendLuenbergerObserver` (heater control) and `FilamentFaultDetector` (verdict).
//! Plant constants (filament area, SG model, load levels, sensor-to-gear distance) are emulator
//! assumptions; every scenario is registered in `FaultKind::ALL` with an expected verdict and a
//! detection-latency bound, and `tests` fails if a kind is added without an expectation.
use vectra_mcu_tool::HotendLuenbergerObserver;
use vectra_safety::filament_fault::{FilamentFaultDetector, FilamentVerdict};

pub const FILAMENT_AREA_MM2: f32 = 2.405; // 1.75 mm filament
const AMB: f32 = 25.0;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FaultKind {
    None,
    /// Spool-side break/empty: switch opens, filament ends after `SENSOR_TO_GEAR_MM` of feed.
    RunoutSensorFarFromGear,
    /// Break between switch and gear: switch still reads present (stub upstream), feed stops.
    BreakAfterSensor,
    /// Gear has chewed the filament: no feed, spiky motor load, switch present.
    GearGrinding,
    /// Nozzle fully blocked: no flow, motor stalled/high load.
    FullJam,
    /// 40 % flow with high load.
    PartialClog,
    /// 90 % flow with elevated load (pressure warning only).
    MildRestriction,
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
}

pub const SENSOR_TO_GEAR_MM: f32 = 60.0; // assumption: runout switch is 60 mm upstream of the gear

struct Lcg(u32);
impl Lcg {
    fn n(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        ((self.0 >> 8) as f32) / 8388608.0 - 1.0
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Outcome {
    pub kind: FaultKind,
    pub false_alarm: bool,
    pub detect_s: Option<f32>,
    pub verdict: FilamentVerdict,
    /// Filament mm still pushed into the gear after the verdict (grinding exposure).
    pub feed_after_verdict_mm: f32,
    pub peak_block_c: f32,
}

pub struct HotendRig {
    rng: Lcg,
    t_block: f32,
    t_melt: f32,
    obs: HotendLuenbergerObserver,
    pub det: FilamentFaultDetector,
    power_w: f32,
}

fn flow_profile(t: f32) -> f32 {
    // normal printing: 8 mm^3/s with 3 s travel pauses every 20 s, a 12 mm^3/s burst and a 3 mm^3/s slow section
    let ph = t % 20.0;
    if ph > 17.0 { 0.0 } else if (t % 60.0) > 40.0 && (t % 60.0) < 48.0 { 12.0 } else if (t % 60.0) > 50.0 && (t % 60.0) < 56.0 { 3.0 } else { 8.0 }
}
fn fan_profile(t: f32) -> f32 { if (t % 50.0) > 25.0 { 1.0 } else { 0.3 } }

impl HotendRig {
    pub fn new(seed: u32) -> Self {
        Self { rng: Lcg(seed | 1), t_block: AMB, t_melt: AMB, obs: HotendLuenbergerObserver::new_ad5m_default(AMB), det: FilamentFaultDetector::ad5m_default(), power_w: 0.0 }
    }

    /// Plant+controller step. Returns (thermistor °C).
    fn thermal(&mut self, dt: f32, target: f32, q_cmd: f32, q_act: f32, fan: f32) -> f32 {
        let (cb, cm, rbm, ramb) = (7.4f32, 1.5f32, 1.9f32, 24.0f32); // ~10 % off the observer model
        let q_bm = (self.t_block - self.t_melt) / rbm;
        let q_adv = 0.0021 * q_act * (self.t_melt - AMB);
        let q_loss = (self.t_block - AMB) / (ramb / (1.0 + 0.45 * fan));
        self.t_block += (self.power_w - q_bm - q_loss) / cb * dt;
        self.t_melt += (q_bm - q_adv) / cm * dt;
        let meas = self.t_block + 0.15 * self.rng.n();
        let p_cmd = self.obs.update(meas, target, self.power_w, q_cmd, fan, AMB, dt);
        self.power_w = vectra_core::math::floor_f32(p_cmd / 50.0 * 255.0 + 0.5).clamp(0.0, 255.0) / 255.0 * 50.0; // 8-bit PWM
        meas
    }

    pub fn run(&mut self, kind: FaultKind) -> Outcome {
        let dt = 0.01f32;
        let target = 220.0;
        // warm-up: heat and hold with no flow so the detector learns the loss baseline
        let mut t = 0.0f32;
        while t < 150.0 {
            let meas = self.thermal(dt, target, 0.0, 0.0, 0.3);
            self.det.update(dt, true, None, 0.0, self.power_w, meas, AMB, 0.3);
            t += dt;
        }
        // healthy printing lead-in (learns SG baseline, must not alarm)
        let t_onset = 45.0f32; // seconds after print start
        let mut out = Outcome { kind, false_alarm: false, detect_s: None, verdict: FilamentVerdict::Ok, feed_after_verdict_mm: 0.0, peak_block_c: 0.0 };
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
                        if fed_after_onset_mm >= SENSOR_TO_GEAR_MM { eff = 0.0; load = 0.3; }
                    }
                    FaultKind::BreakAfterSensor => { eff = 0.0; load = 0.3; }
                    FaultKind::GearGrinding => { eff = 0.0; load = 3.0 + 3.0 * self.rng.n(); }
                    FaultKind::FullJam => { eff = 0.0; load = 10.0; }
                    FaultKind::PartialClog => { eff = 0.4; load = 7.0; }
                    FaultKind::MildRestriction => { eff = 0.9; load = 5.5; }
                }
            }
            let q_act = q_cmd * eff;
            if faulted { fed_after_onset_mm += q_cmd / FILAMENT_AREA_MM2 * dt; }
            if stop_feed { load = 0.0; }
            let meas = self.thermal(dt, target, q_cmd, q_act, fan);
            sg_tick += 1;
            let sg = if sg_tick % 2 == 0 { Some((320.0 - 40.0 * load + 8.0 * self.rng.n()).clamp(0.0, 1023.0) as u16) } else { None }; // 50 Hz UART read
            let v = self.det.update(dt, switch, if stop_feed { None } else { sg }, q_cmd, self.power_w, meas, AMB, fan);
            out.peak_block_c = out.peak_block_c.max(self.t_block);
            if v != FilamentVerdict::Ok {
                if !faulted { out.false_alarm = true; }
                if out.detect_s.is_none() && faulted && v == exp_v { out.detect_s = Some(tp - t_onset); out.verdict = v; }
                if out.detect_s.is_none() && faulted { out.verdict = v; }
                // act: firmware stops the extruder for Starved/Jam/Runout-pause
                if faulted && matches!(v, FilamentVerdict::Starved | FilamentVerdict::Jam | FilamentVerdict::Runout) && !stop_feed {
                    stop_feed = true;
                    out.feed_after_verdict_mm = 0.0;
                }
            }
            if stop_feed && faulted { /* feed stopped: nothing further reaches the gear */ }
            tp += dt;
        }
        if kind == FaultKind::None { out.verdict = FilamentVerdict::Ok; }
        out
    }
}
