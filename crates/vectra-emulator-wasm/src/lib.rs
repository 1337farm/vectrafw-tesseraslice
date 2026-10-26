//! Closed-loop virtual AD5M plant. The *firmware* algorithms (`SpatialLockInDemodulator`,
//! `VfaAxisCompensator`, `HotendLuenbergerObserver`) run unmodified; only the physical plant
//! (belt/tooth ripple, ADXL345 sampling, hotend thermal) is modelled here.
//! Plant constants are emulator assumptions (not from vfa.md) and are labelled as such.
#![no_std]

pub mod hil_ext;
use vectra_mcu_tool::{HotendLuenbergerObserver, SpatialLockInDemodulator};
use vectra_motion::{fast_cos, fast_sin, SpatialHarmonic, VfaAxisCompensator};

pub const ODR_HZ: f32 = 3200.0; // vfa.md: ADXL345 3200 Hz
pub const WAVELENGTHS_MM: [f32; 5] = [2.0, 1.0, 0.8, 0.4, 0.2]; // vfa.md harmonics
const TAU: f32 = 6.283_185_5;
const STEPS_PER_MM: f32 = 80.0; // emulator assumption: 0.0125 mm/step

struct Lcg(u32);
impl Lcg {
    fn next_unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        ((self.0 >> 8) as f32) / 8388608.0 - 1.0 // [-1,1)
    }
}

fn atan2(y: f32, x: f32) -> f32 {
    let pi = TAU / 2.0;
    if x.abs() < 1e-12 {
        return if y >= 0.0 { pi / 2.0 } else { -pi / 2.0 };
    }
    let a = vectra_motion::fast_atan(y / x);
    if x > 0.0 { a } else if y >= 0.0 { a + pi } else { a - pi }
}

fn wrap_pi(mut a: f32) -> f32 {
    let pi = TAU / 2.0;
    while a > pi { a -= TAU; }
    while a < -pi { a += TAU; }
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
        Self { amp_mm: [0.012, 0.006, 0.009, 0.004, 0.002], phase_rad: [0.7, -1.9, 2.4, 0.3, -0.8] }
    }
    pub fn error_mm(&self, u: f32) -> f32 {
        let mut e = 0.0;
        for i in 0..5 {
            e += self.amp_mm[i] * fast_sin(TAU / WAVELENGTHS_MM[i] * u - self.phase_rad[i]);
        }
        e
    }
}

pub struct Emulator {
    pub plant: BeltPlant,
    pub comp: VfaAxisCompensator,
    rng: Lcg,
    pub accel_noise_mms2: f32,
    // thermal plant (true values differ from observer defaults)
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
        let h = |w: f32| SpatialHarmonic { wavelength_mm: w, amp_mm: 0.0, phase_0_rad: 0.0, phase_dir_rad: 0.0, is_motor_locked: false };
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
            accel_noise_mms2: 20.0, // ~2 mg RMS-ish emulator assumption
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
            for i in 0..5 {
                let w = TAU / WAVELENGTHS_MM[i] * v;
                a -= self.plant.amp_mm[i] * w * w * fast_sin(TAU / WAVELENGTHS_MM[i] * u - self.plant.phase_rad[i]);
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
            let (d, _) = if compensated { self.comp.evaluate(u, v) } else { (0.0, 0.0) };
            // firmware commands u - d; plant adds its true ripple at the commanded position
            let net = self.plant.error_mm(u - d) - d;
            acc += net * net;
            let arr = if compensated { self.comp.modulate_timer_arr(nominal, u, v) } else { nominal };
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
        self.power_w = self.obs.update(self.thermistor_c, self.target_c, self.power_w, self.flow_mm3s, self.fan_duty, amb, dt);
    }
}

fn sqrt(x: f32) -> f32 {
    if x <= 0.0 { return 0.0; }
    let mut g = x;
    let mut i = 0;
    while i < 24 { g = 0.5 * (g + x / g); i += 1; }
    g
}

#[allow(dead_code)]
fn _use(_: f32) -> f32 { fast_cos(0.0) + wrap_pi(0.0) }

// ---------- WASM C ABI ----------
static mut EMU: Option<Emulator> = None;
static mut TELEM: [f32; 48] = [0.0; 48];

#[allow(static_mut_refs)]
fn emu() -> &'static mut Emulator {
    unsafe {
        if EMU.is_none() { EMU = Some(Emulator::new(1)); }
        EMU.as_mut().unwrap()
    }
}

#[no_mangle]
pub extern "C" fn emu_reset(seed: u32) { unsafe { EMU = Some(Emulator::new(seed)); } }

/// Runs calibration, fills telemetry: [0..5]=est amp um, [5]=rms before um, [6]=rms after um,
/// [7]=ARR min, [8]=ARR max.
#[no_mangle]
pub extern "C" fn emu_calibrate(v: f32, n: u32) {
    let e = emu();
    let amps = e.calibrate(v, n);
    let (b, _, _) = e.residual_rms_mm(v, 40.0, false);
    let (a, lo, hi) = e.residual_rms_mm(v, 40.0, true);
    unsafe {
        for i in 0..5 { TELEM[i] = amps[i] * 1000.0; }
        TELEM[5] = b * 1000.0; TELEM[6] = a * 1000.0; TELEM[7] = lo as f32; TELEM[8] = hi as f32;
    }
}

#[no_mangle]
pub extern "C" fn emu_thermal(target: f32, flow: f32, fan: f32, dt: f32, steps: u32) {
    let e = emu();
    e.target_c = target; e.flow_mm3s = flow; e.fan_duty = fan;
    for _ in 0..steps { e.thermal_step(dt); }
    unsafe { TELEM[9] = e.t_block; TELEM[10] = e.t_melt; TELEM[11] = e.obs.t_block_c; TELEM[12] = e.obs.t_melt_c; TELEM[13] = e.power_w; }
}

#[no_mangle]
pub extern "C" fn emu_telemetry_ptr() -> *const f32 { core::ptr::addr_of!(TELEM) as *const f32 }

static mut RIG: Option<hil_ext::StepRig> = None;
static mut BED: hil_ext::BedPlant = hil_ext::BedPlant::new();

/// Step rig: runs X at v mm/s for n frames; [16]=pin steps, [17]=MSCNT via UART, [18]=min/frame, [19]=max/frame, [20]=ideal steps.
#[no_mangle]
#[allow(static_mut_refs)]
pub extern "C" fn emu_steps(v: f32, n: u32) {
    unsafe {
        if RIG.is_none() { RIG = Some(hil_ext::StepRig::new()); }
        let r = RIG.as_mut().unwrap();
        let s = r.run_x(v, n);
        TELEM[16] = s as f32;
        TELEM[17] = r.read_mscnt().map(|m| m as f32).unwrap_or(-1.0);
        TELEM[18] = r.min_frame_steps as f32; TELEM[19] = r.max_frame_steps as f32;
        TELEM[20] = v * hil_ext::STEPS_PER_MM * 250.0e-6 * n as f32;
    }
}

/// Bed heater: [21]=temp, [22]=power W.
#[no_mangle]
#[allow(static_mut_refs)]
pub extern "C" fn emu_bed(target: f32, dt: f32, steps: u32) {
    unsafe { for _ in 0..steps { BED.step(target, dt); } TELEM[21] = BED.temp_c; TELEM[22] = BED.power_w; }
}

/// Homing X from start_mm: [23]=final steps, [24]=overshoot steps.
#[no_mangle]
pub extern "C" fn emu_home(start_mm: f32, v: f32) {
    let (p, o) = hil_ext::home_x(start_mm, v);
    unsafe { TELEM[23] = p as f32; TELEM[24] = o as f32; }
}

/// 5x5 probe: [25]=max |interp - truth| in um over a 9x9 check grid, [26..51) unused.
#[no_mangle]
pub extern "C" fn emu_probe() {
    let g = hil_ext::probe_mesh_5x5();
    let mut worst = 0.0f32;
    for j in 0..9 { for i in 0..9 {
        let (x, y) = (i as f32 * 27.5, j as f32 * 27.5);
        let d = (g.interpolate_mesh(x, y) - hil_ext::bed_surface_mm(x, y)).abs();
        if d > worst { worst = d; }
    } }
    unsafe { TELEM[25] = worst * 1000.0; }
}

#[cfg(all(target_arch = "wasm32", not(test)))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { core::arch::wasm32::unreachable() }

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::hil_ext::{self, *};
    use vectra_mcu_main::tmc2209::SingleWireUart;
    use hil_ext::STEPS_PER_MM;
    #[test]
    fn dds_no_stutter_and_mscnt_tracks() {
        let mut r = StepRig::new();
        let s = r.run_x(60.0, 4000); // 1 s
        let ideal = 60.0 * STEPS_PER_MM; // 4800
        std::println!("steps {s} ideal {ideal} min/max per frame {} {}", r.min_frame_steps, r.max_frame_steps);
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
        t.write_bytes(&encode_write_datagram(0, REG_CHOPCONF, 0x1234_5678)).unwrap();
        let mut echo = [0u8; 8];
        t.read_exact(&mut echo, 0).unwrap();
        assert_eq!(read_register(&mut t, 0, REG_CHOPCONF), Ok(0x1234_5678));
        assert_eq!(t.ifcnt, 1);
        assert_eq!(t.crc_errors, 0);
    }
    #[test]
    fn bed_reaches_60c() {
        let mut b = BedPlant::new();
        for _ in 0..(1200 * 10) { b.step(60.0, 0.1); }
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
        for j in 0..9 { for i in 0..9 {
            let (x, y) = (i as f32 * 27.5, j as f32 * 27.5);
            let d = (g.interpolate_mesh(x, y) - bed_surface_mm(x, y)).abs();
            assert!(d < 0.03, "{x},{y}: {d}"); // Catmull-Rom 5x5 interpolation error bound on a 0.15 mm bowl
        } }
    }
    #[test]
    fn vfa_cancels_ripple() {
        let mut e = Emulator::new(7);
        let amps = e.calibrate(60.0, 3200);
        for i in 0..5 { assert!((amps[i] - e.plant.amp_mm[i]).abs() < 0.0015, "h{} {} vs {}", i, amps[i], e.plant.amp_mm[i]); }
        let (b, lo, hi) = e.residual_rms_mm(60.0, 40.0, false);
        let (a, lo2, hi2) = e.residual_rms_mm(60.0, 40.0, true);
        std::println!("rms before {b} after {a} arr {lo}..{hi} -> {lo2}..{hi2}");
        assert!(a < 0.35 * b);
    }
    #[test]
    fn hotend_reaches_target() {
        let mut e = Emulator::new(3);
        e.target_c = 220.0;
        for _ in 0..60000 { e.thermal_step(0.01); }
        std::println!("block {} melt {} obs {}", e.t_block, e.t_melt, e.obs.t_melt_c);
        assert!((e.t_melt - 220.0).abs() < 3.0);
        assert!((e.obs.t_melt_c - e.t_melt).abs() < 3.0);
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
            if start + l.size() > s.0.len() { return core::ptr::null_mut(); }
            s.1 = start + l.size();
            s.0.as_mut_ptr().add(start)
        }
        unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}
    }
    #[global_allocator]
    static A: Bump = Bump(UnsafeCell::new(([0; 1 << 20], 0)));
}
