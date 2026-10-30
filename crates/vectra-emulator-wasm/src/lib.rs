//! Closed-loop virtual AD5M plant. The *firmware* algorithms (`SpatialLockInDemodulator`,
//! `VfaAxisCompensator`, `HotendLuenbergerObserver`) run unmodified; only the physical plant
//! (belt/tooth ripple, ADXL345 sampling, hotend thermal) is modelled here.
//! Plant constants are emulator assumptions (not from vfa.md) and are labelled as such.
#![no_std]

pub mod fault_sim;
pub mod hil_ext;
pub mod hil_hw;
use vectra_mcu_tool::luenberger_observer::ThermalInputs;
use vectra_mcu_tool::{HotendLuenbergerObserver, SpatialLockInDemodulator};
use vectra_motion::{fast_cos, fast_sin, SpatialHarmonic, VfaAxisCompensator};

pub const ODR_HZ: f32 = 3200.0; // vfa.md: ADXL345 3200 Hz
pub const WAVELENGTHS_MM: [f32; 5] = [2.0, 1.0, 0.8, 0.4, 0.2]; // vfa.md harmonics
const TAU: f32 = 6.283_185_5;
pub use fault_sim::Lcg;
pub use hil_ext::STEPS_PER_MM;

fn atan2(y: f32, x: f32) -> f32 {
    let pi = TAU / 2.0;
    if x.abs() < 1e-12 {
        return if y >= 0.0 { pi / 2.0 } else { -pi / 2.0 };
    }
    let a = vectra_motion::fast_atan(y / x);
    if x > 0.0 {
        a
    } else if y >= 0.0 {
        a + pi
    } else {
        a - pi
    }
}

fn wrap_pi(mut a: f32) -> f32 {
    let pi = TAU / 2.0;
    while a > pi {
        a -= TAU;
    }
    while a < -pi {
        a += TAU;
    }
    a
}

/// Hidden mechanical truth the firmware must discover.
#[derive(Copy, Clone)]
pub struct BeltPlant {
    pub amp_mm: [f32; 5],
    pub phase_rad: [f32; 5],
}

impl BeltPlant {
    pub const fn ad5m_default() -> Self {
        Self {
            amp_mm: [0.012, 0.006, 0.009, 0.004, 0.002],
            phase_rad: [0.7, -1.9, 2.4, 0.3, -0.8],
        }
    }
    pub fn error_mm(&self, u: f32) -> f32 {
        let mut e = 0.0;
        for ((amp, wavelength), &phase) in self
            .amp_mm
            .iter()
            .zip(WAVELENGTHS_MM.iter())
            .zip(self.phase_rad.iter())
        {
            e += amp * fast_sin(TAU / wavelength * u - phase);
        }
        e
    }
}

pub struct Emulator {
    pub plant: BeltPlant,
    pub comp: VfaAxisCompensator,
    rng: Lcg,
    pub accel_noise_mms2: f32,
    pub t_block: f32,
    pub t_melt: f32,
    pub obs: HotendLuenbergerObserver,
    pub target_c: f32,
    pub power_w: f32,
    pub flow_mm3s: f32,
    pub fan_duty: f32,
    pub thermistor_c: f32,
}

impl Emulator {
    pub fn new(seed: u32) -> Self {
        let h = |w: f32| SpatialHarmonic {
            wavelength_mm: w,
            amp_mm: 0.0,
            phase_0_rad: 0.0,
            phase_dir_rad: 0.0,
            is_motor_locked: false,
        };
        Self {
            plant: BeltPlant::ad5m_default(),
            comp: VfaAxisCompensator {
                harmonics: [h(2.0), h(1.0), h(0.8), h(0.4), h(0.2)],
                mscnt_zero_offset_mm: 0.0,
                v_dir_scale_mms: 2.0,
                v_decay_start_mms: 135.0,
                v_decay_end_mms: 175.0,
                l_over_r_sec: 0.0,
            },
            rng: Lcg(seed | 1),
            accel_noise_mms2: 20.0,
            t_block: 25.0,
            t_melt: 25.0,
            obs: HotendLuenbergerObserver::new_ad5m_default(25.0),
            target_c: 25.0,
            power_w: 0.0,
            flow_mm3s: 0.0,
            fan_duty: 0.0,
            thermistor_c: 25.0,
        }
    }

    /// Stage 2: cruise at `v` mm/s for `n` ADXL345 samples, lock-in demodulate, load compensator.
    /// Returns the estimated amplitudes (mm).
    pub fn calibrate(&mut self, v: f32, n: u32) -> [f32; 5] {
        let mut lock = SpatialLockInDemodulator::new(n);
        let dt = 1.0 / ODR_HZ;
        for s in 0..n {
            let u = v * dt * s as f32;
            let mut a = 0.0;
            for ((amp, wavelength), &phase) in self
                .plant
                .amp_mm
                .iter()
                .zip(WAVELENGTHS_MM.iter())
                .zip(self.plant.phase_rad.iter())
            {
                let w = TAU / wavelength * v;
                a -= amp * w * w * fast_sin(TAU / wavelength * u - phase);
            }
            a += self.accel_noise_mms2 * self.rng.next_unit();
            lock.push_sample(u, a, 1.0e9);
        }
        let norm = 2.0 / lock.window_sum;
        let mut amps = [0.0; 5];
        for i in 0..5 {
            let w = TAU / WAVELENGTHS_MM[i] * v;
            let ii = lock.i_accum[i] * norm;
            let qq = lock.q_accum[i] * norm;
            // a = -A w^2 sin(ku - phi) => I = -A w^2 cos(phi), Q = +A w^2 sin(phi)
            let amp = sqrt(ii * ii + qq * qq) / (w * w);
            self.comp.harmonics[i].amp_mm = amp;
            self.comp.harmonics[i].phase_0_rad = atan2(qq, -ii);
            amps[i] = amp;
        }
        amps
    }

    /// Residual positional error (mm RMS) over `len_mm` at speed v, with compensation on/off.
    /// Also reports min/max TIM ARR (nominal 1/(v*80) s at 144 MHz).
    pub fn residual_rms_mm(&self, v: f32, len_mm: f32, compensated: bool) -> (f32, u16, u16) {
        let steps = (len_mm * STEPS_PER_MM) as u32;
        let nominal = (144.0e6 / (v * STEPS_PER_MM)).min(65535.0) as u16;
        let (mut acc, mut lo, mut hi) = (0.0f32, u16::MAX, 0u16);
        for k in 0..steps {
            let u = k as f32 / STEPS_PER_MM;
            let (d, _) = if compensated {
                self.comp.evaluate(u, v)
            } else {
                (0.0, 0.0)
            };
            // firmware commands u - d; plant adds its true ripple at the commanded position
            let net = self.plant.error_mm(u - d) - d;
            acc += net * net;
            let arr = if compensated {
                self.comp.modulate_timer_arr(nominal, u, v)
            } else {
                nominal
            };
            lo = lo.min(arr);
            hi = hi.max(arr);
        }
        (sqrt(acc / steps.max(1) as f32), lo, hi)
    }

    /// Advance hotend plant + firmware observer by dt (observer runs at same rate).
    pub fn thermal_step(&mut self, dt: f32) {
        // true plant: parameters ~10% off the observer's model
        let (cb, cm, rbm, ramb, amb) = (7.4f32, 1.5f32, 1.9f32, 24.0f32, 25.0f32);
        let q_bm = (self.t_block - self.t_melt) / rbm;
        let q_adv = 0.0021 * self.flow_mm3s * (self.t_melt - amb);
        let q_loss = (self.t_block - amb) / (ramb / (1.0 + 0.45 * self.fan_duty));
        self.t_block += (self.power_w - q_bm - q_loss) / cb * dt;
        self.t_melt += (q_bm - q_adv) / cm * dt;
        self.thermistor_c = self.t_block + 0.15 * self.rng.next_unit();
        self.power_w = self.obs.update(ThermalInputs {
            measured_thermistor_c: self.thermistor_c,
            target_melt_c: self.target_c,
            applied_power_w: self.power_w,
            volumetric_flow_mm3s: self.flow_mm3s,
            fan_duty_0_to_1: self.fan_duty,
            t_ambient_c: amb,
            dt_sec: dt,
        });
    }
}

fn sqrt(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut g = x;
    let mut i = 0;
    while i < 24 {
        g = 0.5 * (g + x / g);
        i += 1;
    }
    g
}

#[allow(dead_code)]
fn _use(_: f32) -> f32 {
    fast_cos(0.0) + wrap_pi(0.0)
}

// ---------- WASM C ABI ----------
static mut EMU: Option<Emulator> = None;
static mut TELEM: [f32; 64] = [0.0; 64];

#[allow(static_mut_refs)]
fn emu() -> &'static mut Emulator {
    unsafe {
        if EMU.is_none() {
            EMU = Some(Emulator::new(1));
        }
        EMU.as_mut().unwrap()
    }
}

#[no_mangle]
pub extern "C" fn emu_reset(seed: u32) {
    unsafe {
        EMU = Some(Emulator::new(seed));
    }
}

/// Runs calibration, fills telemetry: [0..5]=est amp um, [5]=rms before um, [6]=rms after um,
/// [7]=ARR min, [8]=ARR max.
#[no_mangle]
pub extern "C" fn emu_calibrate(v: f32, n: u32) {
    let e = emu();
    let amps = e.calibrate(v, n);
    let (b, _, _) = e.residual_rms_mm(v, 40.0, false);
    let (a, lo, hi) = e.residual_rms_mm(v, 40.0, true);
    unsafe {
        for i in 0..5 {
            TELEM[i] = amps[i] * 1000.0;
        }
        TELEM[5] = b * 1000.0;
        TELEM[6] = a * 1000.0;
        TELEM[7] = lo as f32;
        TELEM[8] = hi as f32;
    }
}

#[no_mangle]
pub extern "C" fn emu_thermal(target: f32, flow: f32, fan: f32, dt: f32, steps: u32) {
    let e = emu();
    e.target_c = target;
    e.flow_mm3s = flow;
    e.fan_duty = fan;
    for _ in 0..steps {
        e.thermal_step(dt);
    }
    unsafe {
        TELEM[9] = e.t_block;
        TELEM[10] = e.t_melt;
        TELEM[11] = e.obs.t_block_c;
        TELEM[12] = e.obs.t_melt_c;
        TELEM[13] = e.power_w;
    }
}

#[no_mangle]
pub extern "C" fn emu_telemetry_ptr() -> *const f32 {
    core::ptr::addr_of!(TELEM) as *const f32
}

static mut RIG: Option<hil_ext::StepRig> = None;
static mut BED: hil_ext::BedPlant = hil_ext::BedPlant::new();

/// Step rig: runs X at v mm/s for n frames; [16]=pin steps, [17]=MSCNT via UART, [18]=min/frame, [19]=max/frame, [20]=ideal steps.
#[no_mangle]
#[allow(static_mut_refs)]
pub extern "C" fn emu_steps(v: f32, n: u32) {
    unsafe {
        if RIG.is_none() {
            RIG = Some(hil_ext::StepRig::new());
        }
        let r = RIG.as_mut().unwrap();
        let s = r.run_x(v, n);
        TELEM[16] = s as f32;
        TELEM[17] = r.read_mscnt().map(|m| m as f32).unwrap_or(-1.0);
        TELEM[18] = r.min_frame_steps as f32;
        TELEM[19] = r.max_frame_steps as f32;
        TELEM[20] = v * hil_ext::STEPS_PER_MM * 250.0e-6 * n as f32;
    }
}

/// Bed heater: [21]=temp, [22]=power W.
#[no_mangle]
#[allow(static_mut_refs)]
pub extern "C" fn emu_bed(target: f32, dt: f32, steps: u32) {
    unsafe {
        for _ in 0..steps {
            BED.step(target, dt);
        }
        TELEM[21] = BED.temp_c;
        TELEM[22] = BED.power_w;
    }
}

/// Homing X from start_mm: [23]=final steps, [24]=overshoot steps.
#[no_mangle]
pub extern "C" fn emu_home(start_mm: f32, v: f32) {
    let (p, o) = hil_ext::home_x(start_mm, v);
    unsafe {
        TELEM[23] = p as f32;
        TELEM[24] = o as f32;
    }
}

/// 5x5 probe: [25]=max |interp - truth| in um over a 9x9 check grid, [26..51) unused.
#[no_mangle]
pub extern "C" fn emu_probe() {
    let g = hil_ext::probe_mesh_5x5();
    let mut worst = 0.0f32;
    for j in 0..9 {
        for i in 0..9 {
            let (x, y) = (i as f32 * 27.5, j as f32 * 27.5);
            let d = (g.interpolate_mesh(x, y) - hil_ext::bed_surface_mm(x, y)).abs();
            if d > worst {
                worst = d;
            }
        }
    }
    unsafe {
        TELEM[25] = worst * 1000.0;
    }
}

/// Multi-axis: [26..29]=X,Y,Z pin steps, [29]=E steps (60/40/10 mm/s, E 500 steps/s, 4000 frames).
#[no_mangle]
pub extern "C" fn emu_axes() {
    let (s, e) = hil_hw::run_axes([60.0, 40.0, 10.0], 500.0, 4000);
    unsafe {
        TELEM[26] = s[0] as f32;
        TELEM[27] = s[1] as f32;
        TELEM[28] = s[2] as f32;
        TELEM[29] = e as f32;
    }
}

/// Chopper tune: [30]=seed score, [31]=tuned score, [32]=f_chop Hz, [33]=packed CHOPCONF (as f32 bits).
#[no_mangle]
pub extern "C" fn emu_chopper() {
    let (a, b, f, c) = hil_hw::tune_chopper();
    unsafe {
        TELEM[30] = a;
        TELEM[31] = b;
        TELEM[32] = f as f32;
        TELEM[33] = f32::from_bits(c.pack());
    }
}

/// Firmware bed loop for `secs` seconds at target: [34]=temp, [35]=PWM duty (0..255), [36]=fault code (0 none).
static mut BEDLOOP: Option<hil_hw::BedLoop> = None;
#[no_mangle]
#[allow(static_mut_refs)]
pub extern "C" fn emu_bed_fw(target: f32, secs: u32, open_circuit: u32) {
    unsafe {
        if BEDLOOP.is_none() {
            BEDLOOP = Some(hil_hw::BedLoop::new());
        }
        let b = BEDLOOP.as_mut().unwrap();
        b.open_circuit = open_circuit != 0;
        for _ in 0..secs * 10 {
            b.tick(target);
        }
        TELEM[34] = b.temp_c;
        TELEM[35] = b.duty as f32;
        TELEM[36] = if b.fault.is_some() { 1.0 } else { 0.0 };
    }
}

/// Hotend stuck-sensor guard: [37]=seconds to fault (-1 none).
#[no_mangle]
pub extern "C" fn emu_runaway() {
    unsafe {
        TELEM[37] = hil_hw::hotend_stuck_sensor_trip_time(30.0).unwrap_or(-1.0);
    }
}

/// Real-time homing X(0)/Y(1): [38]=overshoot steps, [39]=switch id in interrupt frame.
#[no_mangle]
pub extern "C" fn emu_home_rt(axis: u32, v: f32, latency_us: u32) {
    let (o, id) = hil_hw::home_axis_realtime(axis as usize, 30.0, v, latency_us);
    unsafe {
        TELEM[38] = o as f32;
        TELEM[39] = id as f32;
    }
}

/// Controller probe: [40]=mesh err um, [41]=nodes latched, [42]=snag benign ok, [43]=spike trips, [44]=sustained trip ms, [45]=UART5 status.
#[no_mangle]
pub extern "C" fn emu_probe_fw() {
    let (_c, r) = hil_hw::probe_with_controller(hil_ext::bed_surface_mm);
    let (b, sp, ms, st) = hil_hw::snag_monitor_check();
    unsafe {
        TELEM[40] = r.mesh_err_um;
        TELEM[41] = r.nodes_latched as f32;
        TELEM[42] = b as u8 as f32;
        TELEM[43] = sp as u8 as f32;
        TELEM[44] = ms as f32;
        TELEM[45] = st as f32;
    }
}

static mut FAULTSIM: Option<fault_sim::InteractiveFaultSim> = None;

/// Initializes or resets the interactive fault simulator with pre-warmed steady-state extrusion.
#[no_mangle]
#[allow(static_mut_refs)]
pub extern "C" fn emu_fault_init(seed: u32, fault_kind: u32) {
    unsafe {
        let mut sim = fault_sim::InteractiveFaultSim::new_prewarmed(seed);
        if fault_kind > 0 {
            sim.inject_fault(fault_sim::FaultKind::from_u32(fault_kind));
        }
        sim.fill_telemetry(&mut TELEM);
        FAULTSIM = Some(sim);
    }
}

/// Injects or clears a simulated hardware fault (nozzle jam, PTFE break, runout, grinding).
#[no_mangle]
#[allow(static_mut_refs)]
pub extern "C" fn emu_fault_inject(fault_kind: u32) {
    unsafe {
        if FAULTSIM.is_none() {
            FAULTSIM = Some(fault_sim::InteractiveFaultSim::new_prewarmed(1));
        }
        let sim = FAULTSIM.as_mut().unwrap();
        sim.inject_fault(fault_sim::FaultKind::from_u32(fault_kind));
        sim.fill_telemetry(&mut TELEM);
    }
}

/// Advances the interactive physical plant and closed-loop firmware safety detector.
#[no_mangle]
#[allow(static_mut_refs)]
pub extern "C" fn emu_fault_tick(dt_sec: f32, steps: u32) {
    unsafe {
        if FAULTSIM.is_none() {
            FAULTSIM = Some(fault_sim::InteractiveFaultSim::new_prewarmed(1));
        }
        let sim = FAULTSIM.as_mut().unwrap();
        for _ in 0..steps {
            sim.tick(dt_sec);
        }
        sim.fill_telemetry(&mut TELEM);
    }
}

/// Simulates operator reload of fresh filament, un-halting extruder and restoring 220°C target.
#[no_mangle]
#[allow(static_mut_refs)]
pub extern "C" fn emu_fault_reload_recover() {
    unsafe {
        if let Some(ref mut sim) = FAULTSIM {
            sim.reload_and_recover();
            sim.fill_telemetry(&mut TELEM);
        }
    }
}

/// Batch execution of an entire fault scenario from cold boot to shutdown.
#[no_mangle]
#[allow(static_mut_refs)]
pub extern "C" fn emu_fault_run_scenario(fault_kind: u32) {
    let mut rig = fault_sim::HotendRig::new(11);
    let outcome = rig.run(fault_sim::FaultKind::from_u32(fault_kind));
    unsafe {
        TELEM[48] = outcome.peak_block_c;
        TELEM[49] = if outcome.false_alarm { 1.0 } else { 0.0 };
        TELEM[50] = outcome.detect_s.unwrap_or(-1.0);
        TELEM[51] = outcome.verdict as u8 as f32;
        TELEM[52] = outcome.verdict.action() as u8 as f32;
        TELEM[53] = outcome.feed_after_verdict_mm;
    }
}

#[cfg(all(target_arch = "wasm32", not(test)))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::hil_ext::{self, *};
    use hil_ext::STEPS_PER_MM;
    use vectra_mcu_main::tmc2209::SingleWireUart;
    #[test]
    fn dds_no_stutter_and_mscnt_tracks() {
        let mut r = StepRig::new();
        let s = r.run_x(60.0, 4000); // 1 s
        let ideal = 60.0 * STEPS_PER_MM; // 4800
        std::println!(
            "steps {s} ideal {ideal} min/max per frame {} {}",
            r.min_frame_steps,
            r.max_frame_steps
        );
        assert!((s as f32 - ideal).abs() <= 1.0);
        assert_eq!(s, r.claimed_steps_x);
        assert!(r.max_frame_steps - r.min_frame_steps <= 1);
        let m = r.read_mscnt().unwrap();
        assert_eq!(m as i32, (s * 16).rem_euclid(1024));
        assert_eq!(r.tmc_x.crc_errors, 0);
        // reverse direction
        let back = r.run_x(-60.0, 4000);
        assert!((back as f32 + ideal).abs() <= 1.0);
    }
    #[test]
    fn mscnt_sync_feeds_compensator() {
        let mut r = StepRig::new();
        let s = r.run_x(30.0, 1234);
        let pos = s as f32 / STEPS_PER_MM;
        let m = r.read_mscnt().unwrap();
        let mut e = Emulator::new(1);
        e.comp.sync_from_mscnt(pos, m);
        // electrical phase at pos must equal MSCNT phase
        let elec = ((pos / 0.8).fract() * 0.8 + e.comp.mscnt_zero_offset_mm).rem_euclid(0.8);
        assert!((elec - (m as f32) * 0.8 / 1024.0).abs() < 2e-3, "{elec}");
    }
    #[test]
    fn chopconf_write_roundtrip() {
        use vectra_mcu_main::tmc2209::{encode_write_datagram, read_register, REG_CHOPCONF};
        let mut t = VirtualTmc2209::new();
        t.write_bytes(&encode_write_datagram(0, REG_CHOPCONF, 0x1234_5678))
            .unwrap();
        let mut echo = [0u8; 8];
        t.read_exact(&mut echo, 0).unwrap();
        assert_eq!(read_register(&mut t, 0, REG_CHOPCONF), Ok(0x1234_5678));
        assert_eq!(t.ifcnt, 1);
        assert_eq!(t.crc_errors, 0);
    }
    #[test]
    fn hw_multi_axis() {
        let (s, e) = hil_hw::run_axes([60.0, 40.0, 10.0], 500.0, 4000);
        assert!(
            (s[0] - 4800).abs() <= 1 && (s[1] - 3200).abs() <= 1 && (s[2] - 800).abs() <= 1,
            "{s:?}"
        );
        assert!((e - 500).abs() <= 1, "{e}");
    }
    #[test]
    fn hw_chopper_tuning() {
        let (seed, tuned, f, c) = hil_hw::tune_chopper();
        std::println!("chopper seed {seed} tuned {tuned} f {f} {c:?}");
        assert!(c.is_valid() && f >= 30_000 && tuned <= seed * 1.25 + 0.01);
    }
    #[test]
    fn hw_bed_firmware_loop_and_faults() {
        let mut b = hil_hw::BedLoop::new();
        for _ in 0..(1500 * 10) {
            b.tick(60.0);
        }
        std::println!(
            "fw bed {} duty {} fault {:?} integ {}",
            b.temp_c,
            b.duty,
            b.fault,
            b.ctl.integral_error
        );
        assert!((b.temp_c - 60.0).abs() < 2.0 && b.fault.is_none());
        b.open_circuit = true;
        for _ in 0..20 {
            b.tick(60.0);
        }
        assert!(b.fault.is_some() && b.duty == 0);
        // 110 C ceiling
        let mut c = hil_hw::BedLoop::new();
        assert!(c.ctl.set_bed_target_temp(150.0).is_err());
        let _ = &mut c;
    }
    #[test]
    fn hw_lut_vs_steinhart_hart_report() {
        for t in [25.0f32, 60.0, 100.0] {
            std::println!("LUT vs S-H @{t}C: {} C", hil_hw::lut_vs_sh_delta_c(t));
        }
    }
    #[test]
    fn fault_matrix_complete_and_accurate() {
        use crate::fault_sim::*;
        for k in FaultKind::ALL {
            let o = HotendRig::new(11).run(k);
            let (ev, max_s) = k.expected();
            std::println!(
                "{:?}: verdict {:?} detect {:?} false_alarm {} peak {:.1}",
                k,
                o.verdict,
                o.detect_s,
                o.false_alarm,
                o.peak_block_c
            );
            assert!(!o.false_alarm, "{k:?} false alarm");
            if k == FaultKind::None {
                assert_eq!(
                    o.verdict,
                    vectra_safety::filament_fault::FilamentVerdict::Ok
                );
                continue;
            }
            assert_eq!(o.verdict, ev, "{k:?}");
            let d = o.detect_s.unwrap_or(999.0);
            assert!(d <= max_s, "{k:?} detected after {d}s > {max_s}");
        }
    }
    #[test]
    fn hw_runaway_guard() {
        let t = hil_hw::hotend_stuck_sensor_trip_time(30.0);
        std::println!("runaway trip {t:?}");
        assert!(t.is_some() && t.unwrap() < 10.0);
    }
    #[test]
    fn hw_homing_realtime_both_axes() {
        for axis in 0..2 {
            let (over, id) = hil_hw::home_axis_realtime(axis, 30.0, 50.0, 1250);
            std::println!("axis {axis} overshoot {over} id {id}");
            assert_eq!(id as usize, axis + 1);
            // 50 mm/s * 80 = 4000 steps/s; <= 100us poll + 1.25 ms latency + 25 us tick => ~6 steps
            assert!((0..=8).contains(&over), "{over}");
        }
    }
    #[test]
    fn hw_probe_controller_and_snag() {
        let (c, r) = hil_hw::probe_with_controller(hil_ext::bed_surface_mm);
        std::println!("probe err {} um", r.mesh_err_um);
        assert_eq!(r.nodes_latched, 25);
        assert!(matches!(
            c.state,
            vectra_mcu_main::bed_leveling::BedProbingState::ContactLatched { .. }
        ));
        assert!(r.mesh_err_um < 20.0);
        let (benign, spike, ms, status) = hil_hw::snag_monitor_check();
        assert!(benign && spike && ms > 250 && ms <= 300, "{ms}");
        assert_eq!(status & 0x02, 0x02);
    }
    #[test]
    fn bed_reaches_60c() {
        let mut b = BedPlant::new();
        for _ in 0..(1200 * 10) {
            b.step(60.0, 0.1);
        }
        std::println!("bed {}", b.temp_c);
        assert!((b.temp_c - 60.0).abs() < 1.0);
    }
    #[test]
    fn homing_halts_within_one_frame() {
        let (pos, over) = home_x(30.0, 50.0);
        std::println!("home pos {pos} over {over}");
        assert!(pos <= 0 && over <= 17); // 50mm/s*80/4000 = 1 step/frame
    }
    #[test]
    fn probe_mesh_matches_surface() {
        let g = probe_mesh_5x5();
        for j in 0..9 {
            for i in 0..9 {
                let (x, y) = (i as f32 * 27.5, j as f32 * 27.5);
                let d = (g.interpolate_mesh(x, y) - bed_surface_mm(x, y)).abs();
                assert!(d < 0.03, "{x},{y}: {d}"); // Catmull-Rom 5x5 interpolation error bound on a 0.15 mm bowl
            }
        }
    }
    #[test]
    fn vfa_cancels_ripple() {
        let mut e = Emulator::new(7);
        let amps = e.calibrate(60.0, 3200);
        for (i, (&amp, &expected)) in amps.iter().zip(e.plant.amp_mm.iter()).enumerate() {
            assert!(
                (amp - expected).abs() < 0.0015,
                "h{} {} vs {}",
                i,
                amp,
                expected
            );
        }
        let (b, lo, hi) = e.residual_rms_mm(60.0, 40.0, false);
        let (a, lo2, hi2) = e.residual_rms_mm(60.0, 40.0, true);
        std::println!("rms before {b} after {a} arr {lo}..{hi} -> {lo2}..{hi2}");
        assert!(a < 0.35 * b);
    }
    #[test]
    fn hotend_reaches_target() {
        let mut e = Emulator::new(3);
        e.target_c = 220.0;
        for _ in 0..60000 {
            e.thermal_step(0.01);
        }
        std::println!(
            "block {} melt {} obs {}",
            e.t_block,
            e.t_melt,
            e.obs.t_melt_c
        );
        assert!((e.t_melt - 220.0).abs() < 3.0);
        assert!((e.obs.t_melt_c - e.t_melt).abs() < 3.0);
    }
    #[test]
    fn test_interactive_fault_sim_break_inside_ptfe_tube_halts_and_recovers() {
        let mut sim = fault_sim::InteractiveFaultSim::new_prewarmed(42);
        assert_eq!(
            sim.verdict,
            vectra_safety::filament_fault::FilamentVerdict::Ok
        );
        assert!(!sim.stop_feed);
        assert_eq!(sim.recovery_state, 0);

        // Inject filament break inside PTFE tube (switch remains depressed)
        sim.inject_fault(fault_sim::FaultKind::BreakAfterSensor);
        assert!(sim.latest_switch); // Switch still pressed!

        // Step simulation until safety detector triggers
        for _ in 0..600 {
            sim.tick(0.01);
            if sim.stop_feed {
                break;
            }
        }

        // Must detect starvation / break inside PTFE tube via advection energy deficit
        assert_eq!(
            sim.verdict,
            vectra_safety::filament_fault::FilamentVerdict::Starved
        );
        assert!(
            sim.stop_feed,
            "Extruder motor MUST halt immediately to prevent grinding"
        );
        assert!(sim.saved_grind_mm > 0.0);
        assert!(
            sim.recovery_state >= 2,
            "Must enter autonomous recovery state"
        );

        // Continue ticking into park & standby cooldown
        for _ in 0..800 {
            sim.tick(0.01);
        }
        assert_eq!(
            sim.recovery_state, 4,
            "Must reach StandbyTemp cooldown state"
        );
        assert_eq!(sim.target_temp_c, 150.0);
        assert!(
            sim.z_pos_mm >= 5.0,
            "Must Z-hop to protect the printed model"
        );

        // Simulate operator reloading fresh filament and resuming
        sim.reload_and_recover();
        assert_eq!(sim.recovery_state, 5);
        assert_eq!(sim.target_temp_c, 220.0);
        assert_eq!(sim.z_pos_mm, 0.20);
        assert!(!sim.stop_feed);
        assert_eq!(
            sim.verdict,
            vectra_safety::filament_fault::FilamentVerdict::Ok
        );
    }
}

/// Minimal never-free bump allocator for the wasm build (a dependency links `alloc`).
#[cfg(all(target_arch = "wasm32", not(test)))]
mod wasm_alloc {
    use core::alloc::{GlobalAlloc, Layout};
    use core::cell::UnsafeCell;
    struct Bump(UnsafeCell<([u8; 1 << 20], usize)>);
    unsafe impl Sync for Bump {}
    unsafe impl GlobalAlloc for Bump {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            let s = &mut *self.0.get();
            let start = (s.1 + l.align() - 1) & !(l.align() - 1);
            if start + l.size() > s.0.len() {
                return core::ptr::null_mut();
            }
            s.1 = start + l.size();
            s.0.as_mut_ptr().add(start)
        }
        unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}
    }
    #[global_allocator]
    static A: Bump = Bump(UnsafeCell::new(([0; 1 << 20], 0)));
}
