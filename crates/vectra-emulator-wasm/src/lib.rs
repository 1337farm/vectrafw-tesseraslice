//! Closed-loop virtual AD5M plant. The *firmware* algorithms (`SpatialLockInDemodulator`,
//! `VfaAxisCompensator`, `HotendLuenbergerObserver`) run unmodified; only the physical plant
//! (belt/tooth ripple, ADXL345 sampling, hotend thermal) is modelled here.
//! Plant constants are emulator assumptions (not from vfa.md) and are labelled as such.
#![no_std]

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
static mut TELEM: [f32; 16] = [0.0; 16];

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

#[cfg(all(target_arch = "wasm32", not(test)))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { core::arch::wasm32::unreachable() }

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests {
    use super::*;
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
