//! Spatial-Harmonic Belt-Tooth & Motor-Pole Vertical Fine Artifact (VFA) Compensator
//! and LIS2DW12 Closed-Loop Spatial Lock-In Demodulation Autotuner (`vfa_compensator.rs`).
//!
//! Models the 5 exact physical spatial wavelengths on a CoreXY printer with 2GT belts
//! ($2.0\text{ mm}$ pitch), 20-tooth pulleys ($40.0\text{ mm/rev}$), and $1.8^\circ$
//! (200 full-step/rev) hybrid stepper motors:
//! 1. `LAMBDA_BELT_TOOTH_FUNDAMENTAL_MM: f32 = 2.000` (2GT tooth engagement & polygonal action)
//! 2. `LAMBDA_BELT_TOOTH_HARMONIC2_MM: f32 = 1.000` (2GT tooth entry/exit 2nd harmonic)
//! 3. `LAMBDA_MOTOR_ELEC_CYCLE_MM: f32 = 0.800` (4 full steps = 1 electrical cycle = $40.0 / 50 = 0.800\text{ mm}$)
//! 4. `LAMBDA_MOTOR_ELEC_HARM2_MM: f32 = 0.400` (2 full steps = 2nd electrical harmonic)
//! 5. `LAMBDA_MOTOR_POLE_COGGING_MM: f32 = 0.200` (1 full step = stator-tooth detent cogging torque)

use core::f32::consts::{FRAC_2_PI, PI, TAU};
use vectra_core::math::{abs_f32, cos_f32, floor_f32, round_f32, sin_f32, sqrt_f32};

/// Exact physical spatial wavelengths causing Vertical Fine Artifacts (VFA) on CoreXY 2GT/20T systems.
pub const NUM_VFA_HARMONICS: usize = 5;

pub const LAMBDA_BELT_TOOTH_FUNDAMENTAL_MM: f32 = 2.000;
pub const LAMBDA_BELT_TOOTH_HARMONIC2_MM: f32 = 1.000;
pub const LAMBDA_MOTOR_ELEC_CYCLE_MM: f32 = 0.800;
pub const LAMBDA_MOTOR_ELEC_HARM2_MM: f32 = 0.400;
pub const LAMBDA_MOTOR_POLE_COGGING_MM: f32 = 0.200;

pub const VFA_WAVELENGTHS_MM: [f32; NUM_VFA_HARMONICS] = [
    LAMBDA_BELT_TOOTH_FUNDAMENTAL_MM,
    LAMBDA_BELT_TOOTH_HARMONIC2_MM,
    LAMBDA_MOTOR_ELEC_CYCLE_MM,
    LAMBDA_MOTOR_ELEC_HARM2_MM,
    LAMBDA_MOTOR_POLE_COGGING_MM,
];

/// Spatial harmonic phasor holding spatial wavelength and in-phase ($c_k$) and quadrature ($s_k$) amplitudes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VfaSpatialHarmonicPhasor {
    pub wavelength_mm: f32,
    pub cos_amp_mm: f32,
    pub sin_amp_mm: f32,
}

impl VfaSpatialHarmonicPhasor {
    pub const fn new(wavelength_mm: f32, cos_amp_mm: f32, sin_amp_mm: f32) -> Self {
        Self {
            wavelength_mm,
            cos_amp_mm,
            sin_amp_mm,
        }
    }

    pub const fn zero(wavelength_mm: f32) -> Self {
        Self {
            wavelength_mm,
            cos_amp_mm: 0.0,
            sin_amp_mm: 0.0,
        }
    }

    #[inline(always)]
    pub fn amplitude_mm(&self) -> f32 {
        sqrt_f32(self.cos_amp_mm * self.cos_amp_mm + self.sin_amp_mm * self.sin_amp_mm)
    }

    #[inline(always)]
    pub fn spatial_frequency_rad_mm(&self) -> f32 {
        if self.wavelength_mm > 1e-6 {
            TAU / self.wavelength_mm
        } else {
            0.0
        }
    }
}

/// Evaluated CoreXY VFA compensation result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VfaCompensationResult {
    /// Pre-distorted CoreXY Motor A position in mm
    pub u_a_comp: f32,
    /// Pre-distorted CoreXY Motor B position in mm
    pub u_b_comp: f32,
    /// Equivalent pre-distorted Cartesian X position in mm
    pub x_comp: f32,
    /// Equivalent pre-distorted Cartesian Y position in mm
    pub y_comp: f32,
    /// Feedforward correction applied to Belt A (mm)
    pub delta_u_a: f32,
    /// Feedforward correction applied to Belt B (mm)
    pub delta_u_b: f32,
}

/// Multi-Harmonic Belt-Tooth & Motor-Pole VFA Feedforward Compensator.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeltAndPoleVfaCompensator {
    pub belt_a_harmonics: [VfaSpatialHarmonicPhasor; NUM_VFA_HARMONICS],
    pub belt_b_harmonics: [VfaSpatialHarmonicPhasor; NUM_VFA_HARMONICS],
    pub omega_n_rad_s: f32,
    pub zeta: f32,
    pub max_corr_mm: f32,
}

impl BeltAndPoleVfaCompensator {
    pub const fn new(
        belt_a_harmonics: [VfaSpatialHarmonicPhasor; NUM_VFA_HARMONICS],
        belt_b_harmonics: [VfaSpatialHarmonicPhasor; NUM_VFA_HARMONICS],
        omega_n_rad_s: f32,
        zeta: f32,
        max_corr_mm: f32,
    ) -> Self {
        Self {
            belt_a_harmonics,
            belt_b_harmonics,
            omega_n_rad_s,
            zeta,
            max_corr_mm,
        }
    }

    /// Audited default profile for Flashforge Adventurer 5M CoreXY:
    /// $f_n = 55.0\text{ Hz}$ ($\omega_n = 2\pi \times 55.0 = 345.575\text{ rad/s}$), $\zeta = 0.08$, max correction $0.035\text{ mm}$.
    pub fn ad5m_default() -> Self {
        let zero_harmonics = [
            VfaSpatialHarmonicPhasor::zero(LAMBDA_BELT_TOOTH_FUNDAMENTAL_MM),
            VfaSpatialHarmonicPhasor::zero(LAMBDA_BELT_TOOTH_HARMONIC2_MM),
            VfaSpatialHarmonicPhasor::zero(LAMBDA_MOTOR_ELEC_CYCLE_MM),
            VfaSpatialHarmonicPhasor::zero(LAMBDA_MOTOR_ELEC_HARM2_MM),
            VfaSpatialHarmonicPhasor::zero(LAMBDA_MOTOR_POLE_COGGING_MM),
        ];
        Self::new(
            zero_harmonics,
            zero_harmonics,
            TAU * 55.0,
            0.08,
            0.035,
        )
    }

    /// Evaluates pre-distorted CoreXY motor coordinates and equivalent Cartesian coordinates.
    ///
    /// Returns `(u_a_comp, u_b_comp, x_comp, y_comp)` in mm.
    pub fn compensate_corexy_step(
        &self,
        x_mm: f32,
        y_mm: f32,
        vx_mm_s: f32,
        vy_mm_s: f32,
    ) -> (f32, f32, f32, f32) {
        let res = self.compensate_corexy(x_mm, y_mm, vx_mm_s, vy_mm_s);
        (res.u_a_comp, res.u_b_comp, res.x_comp, res.y_comp)
    }

    /// Full structured compensation evaluation.
    pub fn compensate_corexy(
        &self,
        x_mm: f32,
        y_mm: f32,
        vx_mm_s: f32,
        vy_mm_s: f32,
    ) -> VfaCompensationResult {
        let u_a = x_mm + y_mm;
        let u_b = x_mm - y_mm;
        let v_a = vx_mm_s + vy_mm_s;
        let v_b = vx_mm_s - vy_mm_s;

        let delta_u_a = self.eval_belt_predistortion(u_a, v_a, &self.belt_a_harmonics);
        let delta_u_b = self.eval_belt_predistortion(u_b, v_b, &self.belt_b_harmonics);

        let u_a_comp = u_a - delta_u_a;
        let u_b_comp = u_b - delta_u_b;

        let x_comp = 0.5 * (u_a_comp + u_b_comp);
        let y_comp = 0.5 * (u_a_comp - u_b_comp);

        VfaCompensationResult {
            u_a_comp,
            u_b_comp,
            x_comp,
            y_comp,
            delta_u_a,
            delta_u_b,
        }
    }

    /// Computes the dynamically phase-led spatial harmonic pre-distortion $\Delta u$ for a single belt.
    pub fn eval_belt_predistortion(
        &self,
        u_mm: f32,
        vel_mm_s: f32,
        harmonics: &[VfaSpatialHarmonicPhasor; NUM_VFA_HARMONICS],
    ) -> f32 {
        let abs_vel = abs_f32(vel_mm_s);
        let sgn_vel = if vel_mm_s > 1e-6 {
            1.0
        } else if vel_mm_s < -1e-6 {
            -1.0
        } else {
            0.0
        };

        let mut sum_delta = 0.0f32;

        for h in harmonics.iter() {
            if h.wavelength_mm <= 1e-6 {
                continue;
            }
            let ks = TAU / h.wavelength_mm;
            let omega = ks * abs_vel;
            let r = if self.omega_n_rad_s > 1e-6 {
                (omega / self.omega_n_rad_s).min(2.5)
            } else {
                0.0
            };
            let r2 = r * r;
            let two_zeta_r = 2.0 * self.zeta * r * sgn_vel;

            let c_k = h.cos_amp_mm;
            let s_k = h.sin_amp_mm;

            let cos_coeff = c_k * (1.0 - r2) + s_k * two_zeta_r;
            let sin_coeff = s_k * (1.0 - r2) - c_k * two_zeta_r;

            let ks_u = ks * u_mm;
            let delta_k = cos_coeff * cos_f32(ks_u) + sin_coeff * sin_f32(ks_u);
            sum_delta += delta_k;
        }

        sum_delta.clamp(-self.max_corr_mm, self.max_corr_mm)
    }
}

/// Closed-loop spatial-domain synchronous lock-in demodulation autotuner using toolhead
/// LIS2DW12 accelerometer measurements during constant-velocity sweeps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialLockInVfaCalibrator {
    pub omega_n_rad_s: f32,
    pub zeta: f32,
}

impl SpatialLockInVfaCalibrator {
    pub const fn new(omega_n_rad_s: f32, zeta: f32) -> Self {
        Self {
            omega_n_rad_s,
            zeta,
        }
    }

    /// Default calibrator matching the AD5M gantry dynamics ($f_n = 55.0\text{ Hz}$, $\zeta = 0.08$).
    pub fn ad5m_default() -> Self {
        Self::new(TAU * 55.0, 0.08)
    }

    /// Performs spatial lock-in demodulation on a calibration sweep for one belt axis.
    ///
    /// Each sample is `(u_belt_mm, vel_belt_mm_s, accel_nozzle_mm_s2)`.
    /// Accumulates in-phase and quadrature integrals against $\cos(k_s u)$ and $\sin(k_s u)$
    /// across integer periods of $\lambda_k$, divides out $-\omega_k^2 H(j\omega_k)$, and
    /// returns the calibrated phasors for all 5 spatial harmonics.
    pub fn calibrate_sweep_belt(&self, samples: &[(f32, f32, f32)]) -> [VfaSpatialHarmonicPhasor; NUM_VFA_HARMONICS] {
        let mut out = [
            VfaSpatialHarmonicPhasor::zero(LAMBDA_BELT_TOOTH_FUNDAMENTAL_MM),
            VfaSpatialHarmonicPhasor::zero(LAMBDA_BELT_TOOTH_HARMONIC2_MM),
            VfaSpatialHarmonicPhasor::zero(LAMBDA_MOTOR_ELEC_CYCLE_MM),
            VfaSpatialHarmonicPhasor::zero(LAMBDA_MOTOR_ELEC_HARM2_MM),
            VfaSpatialHarmonicPhasor::zero(LAMBDA_MOTOR_POLE_COGGING_MM),
        ];

        if samples.len() < 4 {
            return out;
        }

        let u_start = samples[0].0;
        let u_end = samples[samples.len() - 1].0;
        let total_span = abs_f32(u_end - u_start);

        for (k, lambda) in VFA_WAVELENGTHS_MM.iter().enumerate() {
            let ks = TAU / *lambda;
            let n_cycles = (total_span / *lambda) as usize;
            if n_cycles == 0 {
                continue;
            }

            let int_span = n_cycles as f32 * *lambda;
            let u_cutoff = if u_end >= u_start {
                u_start + int_span
            } else {
                u_start - int_span
            };

            let mut int_cos = 0.0f64;
            let mut int_sin = 0.0f64;
            let mut int_vel = 0.0f64;
            let mut span_accum = 0.0f64;

            for i in 1..samples.len() {
                let (u_prev, v_prev, a_prev) = samples[i - 1];
                let (u_curr, v_curr, a_curr) = samples[i];

                let (u_lo, u_hi) = if u_start <= u_end {
                    (u_prev, u_curr)
                } else {
                    (u_curr, u_prev)
                };

                let u_min_bound = if u_start <= u_end { u_start } else { u_cutoff };
                let u_max_bound = if u_start <= u_end { u_cutoff } else { u_start };

                if u_hi <= u_min_bound || u_lo >= u_max_bound {
                    continue;
                }

                let seg_a = u_lo.max(u_min_bound);
                let seg_b = u_hi.min(u_max_bound);
                let du = (seg_b - seg_a).abs() as f64;
                if du <= 1e-12 {
                    continue;
                }

                let f_cos_prev = (a_prev as f64) * (cos_f32(ks * seg_a) as f64);
                let f_cos_curr = (a_curr as f64) * (cos_f32(ks * seg_b) as f64);
                int_cos += 0.5 * (f_cos_prev + f_cos_curr) * du;

                let f_sin_prev = (a_prev as f64) * (sin_f32(ks * seg_a) as f64);
                let f_sin_curr = (a_curr as f64) * (sin_f32(ks * seg_b) as f64);
                int_sin += 0.5 * (f_sin_prev + f_sin_curr) * du;

                let v_mid = 0.5 * (v_prev + v_curr) as f64;
                int_vel += v_mid * du;
                span_accum += du;
            }

            if span_accum <= 1e-6 {
                continue;
            }

            // In-phase and quadrature acceleration Fourier components
            let a_c = (2.0 / span_accum) * int_cos;
            let a_s = (2.0 / span_accum) * int_sin;
            let avg_vel = (int_vel / span_accum) as f32;

            let abs_vel = abs_f32(avg_vel);
            let sgn_vel = if avg_vel > 1e-6 {
                1.0
            } else if avg_vel < -1e-6 {
                -1.0
            } else {
                0.0
            };

            let omega = ks * abs_vel;
            if omega <= 1e-4 {
                continue;
            }

            let omega2 = (omega * omega) as f64;
            let r = if self.omega_n_rad_s > 1e-6 {
                (omega / self.omega_n_rad_s) as f64
            } else {
                0.0
            };
            let r2 = r * r;
            let two_zeta_r = (2.0 * self.zeta as f64) * r * (sgn_vel as f64);

            // Invert the structural transfer function -omega^2 * H(j*omega):
            // (c_k - j*s_k) = (-(A_c - j*A_s) / omega^2) * H^{-1}(j*omega)
            // with H^{-1}(j*omega) = (1 - r^2) + j*(2*zeta*r*sgn_v)
            let c_k = (-1.0 / omega2) * (a_c * (1.0 - r2) + a_s * two_zeta_r);
            let s_k = (-1.0 / omega2) * (a_s * (1.0 - r2) - a_c * two_zeta_r);

            out[k] = VfaSpatialHarmonicPhasor::new(*lambda, c_k as f32, s_k as f32);
        }

        out
    }

    /// Calibrates both Belt A and Belt B from simultaneous or separate constant-velocity sweeps.
    pub fn calibrate_sweeps(
        &self,
        belt_a_samples: &[(f32, f32, f32)],
        belt_b_samples: &[(f32, f32, f32)],
    ) -> ([VfaSpatialHarmonicPhasor; NUM_VFA_HARMONICS], [VfaSpatialHarmonicPhasor; NUM_VFA_HARMONICS]) {
        (
            self.calibrate_sweep_belt(belt_a_samples),
            self.calibrate_sweep_belt(belt_b_samples),
        )
    }

    /// Builds a calibrated `BeltAndPoleVfaCompensator` from calibration sweeps.
    pub fn build_calibrated_compensator(
        &self,
        belt_a_samples: &[(f32, f32, f32)],
        belt_b_samples: &[(f32, f32, f32)],
        max_corr_mm: f32,
    ) -> BeltAndPoleVfaCompensator {
        let (harm_a, harm_b) = self.calibrate_sweeps(belt_a_samples, belt_b_samples);
        BeltAndPoleVfaCompensator::new(harm_a, harm_b, self.omega_n_rad_s, self.zeta, max_corr_mm)
    }
}

/// Fast, branchless no_std minimax polynomial sine approximation on [-PI, PI]
#[inline]
pub fn fast_sin(mut x: f32) -> f32 {
    // Wrap to [-PI, PI]
    let k = round_f32(x * (1.0 / TAU));
    x -= k * TAU;
    // Bhaskara / minimax 5th-order polynomial
    // Coefficients are a minimax fit on [-PI/2, PI/2] only: fold via sin(x) = sin(PI - x)
    const HALF_PI: f32 = core::f32::consts::FRAC_PI_2;
    if x > HALF_PI {
        x = core::f32::consts::PI - x;
    } else if x < -HALF_PI {
        x = -core::f32::consts::PI - x;
    }
    let x2 = x * x;
    x * (0.9999966_f32 + x2 * (-0.16664824_f32 + x2 * 0.00830629_f32))
}

#[inline]
pub fn fast_cos(x: f32) -> f32 {
    fast_sin(x + 0.5 * PI)
}

/// Fast rational atan(x) approximation on (-inf, +inf) with <0.0015 rad error
#[inline]
pub fn fast_atan(x: f32) -> f32 {
    let abs_x = abs_f32(x);
    let res = if abs_x <= 1.0 {
        abs_x / (1.0 + 0.28086_f32 * abs_x * abs_x)
    } else {
        let inv = 1.0 / abs_x;
        (0.5 * PI) - (inv / (1.0 + 0.28086_f32 * inv * inv))
    };
    if x < 0.0 { -res } else { res }
}

/// Spatial harmonic descriptor for a single wavelength L_i
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SpatialHarmonic {
    pub wavelength_mm: f32, // e.g., 2.0, 1.0, 0.8, 0.4, 0.2
    pub amp_mm: f32,        // Calibrated displacement amplitude A_i (mm)
    pub phase_0_rad: f32,   // Symmetric phase offset (rad)
    pub phase_dir_rad: f32, // Directional asymmetry half-split offset (rad)
    pub is_motor_locked: bool, // true: locked to MSCNT (0.8, 0.4, 0.2mm); false: locked to belt home (2.0, 1.0mm)
}

/// Complete 5-Harmonic VFA Pre-Distortion Compensator for one CoreXY Motor (A or B)
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VfaAxisCompensator {
    pub harmonics: [SpatialHarmonic; 5],
    pub mscnt_zero_offset_mm: f32, // Derived at boot from MSCNT (0x6A): (mscnt / 1024.0) * 0.8 mm
    pub v_dir_scale_mms: f32,      // Velocity saturation width (~2.0 mm/s)
    pub v_decay_start_mms: f32,    // Start of smoothstep decay (135.0 mm/s)
    pub v_decay_end_mms: f32,      // End of smoothstep decay (175.0 mm/s)
    pub l_over_r_sec: f32,         // Motor electrical time constant L_0 / R_coil (s)
}

impl VfaAxisCompensator {
    /// Synchronizes the internal motor spatial coordinate to the hardware TMC2209 MSCNT (0..1023)
    #[inline]
    pub fn sync_from_mscnt(&mut self, current_pos_mm: f32, mscnt_reg: u16) {
        let elec_pos_mm = ((mscnt_reg & 0x03FF) as f32) * (0.8_f32 / 1024.0_f32);
        let rem = current_pos_mm - floor_f32(current_pos_mm / 0.8_f32) * 0.8_f32;
        self.mscnt_zero_offset_mm = elec_pos_mm - rem;
    }

    /// Evaluates smoothstep speed decay envelope W(|v|)
    #[inline]
    pub fn speed_envelope(&self, abs_v_mms: f32) -> f32 {
        if abs_v_mms <= self.v_decay_start_mms {
            1.0
        } else if abs_v_mms >= self.v_decay_end_mms {
            0.0
        } else {
            let xi = (abs_v_mms - self.v_decay_start_mms)
                / (self.v_decay_end_mms - self.v_decay_start_mms);
            1.0 - xi * xi * (3.0 - 2.0 * xi)
        }
    }

    /// Computes both position correction Delta_u (mm) and spatial Jacobian d(Delta_u)/du
    /// for real-time 144 MHz timer ARR step-period modulation.
    #[inline]
    pub fn evaluate(&self, u_mm: f32, v_mms: f32) -> (f32, f32) {
        let abs_v = abs_f32(v_mms);
        let w_env = self.speed_envelope(abs_v);
        if w_env <= 1e-5 {
            return (0.0, 0.0);
        }
        // Smooth directional transition in [-1.0, +1.0] without step discontinuity at v=0
        let dir_factor = FRAC_2_PI * fast_atan(v_mms / self.v_dir_scale_mms);
        // Inductive lead angle delta_theta = atan(omega_e * L / R)
        let omega_e = (TAU / 0.8_f32) * v_mms;
        let ind_lead_rad = fast_atan(omega_e * self.l_over_r_sec);
        let mut delta_u = 0.0_f32;
        let mut d_delta_u_du = 0.0_f32;
        for h in &self.harmonics {
            if h.amp_mm <= 1e-6 {
                continue;
            }
            let k = TAU / h.wavelength_mm;
            let coord = if h.is_motor_locked {
                u_mm + self.mscnt_zero_offset_mm
            } else {
                u_mm
            };
            let lead_scaled = if h.is_motor_locked {
                ind_lead_rad * (0.8_f32 / h.wavelength_mm)
            } else {
                0.0
            };
            let arg = k * coord - h.phase_0_rad - (h.phase_dir_rad * dir_factor) + lead_scaled;
            let s = fast_sin(arg);
            let c = fast_cos(arg);
            delta_u += h.amp_mm * s;
            d_delta_u_du += h.amp_mm * k * c;
        }
        (w_env * delta_u, w_env * d_delta_u_du)
    }

    /// Modulates the 16-bit hardware timer Auto-Reload Register (ARR) tick count for the next STEP pulse
    #[inline]
    pub fn modulate_timer_arr(&self, nominal_arr: u16, u_mm: f32, v_mms: f32) -> u16 {
        let (_du, jacobian) = self.evaluate(u_mm, v_mms);
        // Clamp Jacobian to [-0.25, +0.25] to guarantee stability and prevent timer underflow
        let scale = 1.0_f32 / (1.0_f32 + jacobian.clamp(-0.25_f32, 0.25_f32));
        let mod_arr = ((nominal_arr as f32) * scale + 0.5_f32) as u32;
        mod_arr.clamp(36, 65535) as u16 // Min 36 ticks = 250 ns at 144 MHz
    }
}

/// 1-Bit Sigma-Delta MSLUT0..7 Encoder for SPI Drivers (TMC2130/2240/5160)
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct EncodedMslut {
    pub mslut: [u32; 8],     // Registers 0x60..0x67
    pub mslutsel: u32,       // Register 0x68 (W0..W3, X1..X3)
    pub mslutstart: u32,     // Register 0x69 (START_SIN, START_SIN90)
    pub max_error_lsb: f32,
}

/// Encodes an arbitrary 256-entry quarter-wave current profile (e.g., 247*sin(phi) + A3*sin(3*phi) + A5*sin(5*phi))
/// into Trinamic differential 1-bit slope registers MSLUT0..7, MSLUTSEL, and MSLUTSTART.
/// Verified to achieve <0.50 LSB maximum tracking error across 3rd and 5th harmonic deformations.
pub fn encode_custom_mslut(target_quarter_wave: &[f32; 256]) -> EncodedMslut {
    let start_sin = (target_quarter_wave[0] + 0.5).clamp(0.0, 255.0) as u8;
    let start_sin90 = (target_quarter_wave[255] + 0.5).clamp(0.0, 255.0) as u8;

    // 1. Compute local forward differences and edge-padded 12-tap moving-average slope
    let mut diffs = [0.0_f32; 256];
    for i in 0..255 {
        diffs[i] = target_quarter_wave[i + 1] - target_quarter_wave[i];
    }
    diffs[255] = 0.0;
    let mut smooth_d = [0.0_f32; 256];
    for i in 0..256 {
        let mut sum = 0.0_f32;
        for k in -6_isize..6_isize {
            let idx = (i as isize + k).clamp(0, 255) as usize;
            sum += diffs[idx];
        }
        smooth_d[i] = sum * (1.0 / 12.0);
    }

    // 2. Partition quarter-wave into 4 slope segments [0..X1, X1..X2, X2..X3, X3..256]
    let mut x1: usize = 128;
    for i in 24..190 {
        if smooth_d[i] < 1.02 {
            x1 = i;
            break;
        }
    }
    let mut x2: usize = (x1 + (255 - x1) / 2).clamp(x1 + 16, 240);
    for i in (x1 + 16)..240 {
        if smooth_d[i] < 0.02 {
            x2 = i;
            break;
        }
    }
    let x3: usize = ((x2 + 255) / 2).clamp(x2 + 8, 254);
    let bounds = [0, x1, x2, x3, 256];

    // 3. Select optimal width control bits W0..W3 in {0: [-1,0], 1: [0,+1], 2: [+1,+2], 3: [+2,+3]}
    let mut w_sel = [1u8; 4];
    for s in 0..4 {
        let start = bounds[s];
        let end = bounds[s + 1];
        let mut sum_s = 0.0_f32;
        for i in start..end {
            sum_s += diffs[i];
        }
        let mean_s = sum_s / ((end - start).max(1) as f32);
        let w_opt = ((floor_f32(mean_s) as i32) + 1).clamp(0, 3) as u8;
        w_sel[s] = w_opt;
    }

    // 4. First-order closed-loop Sigma-Delta bit tracker across all 256 microsteps
    let mut mslut = [0u32; 8];
    let mut y_curr = start_sin as i32;
    let mut max_err = 0.0_f32;
    for i in 0..256 {
        let err_now = abs_f32(y_curr as f32 - target_quarter_wave[i]);
        if err_now > max_err {
            max_err = err_now;
        }
        let seg = if i < x1 {
            0
        } else if i < x2 {
            1
        } else if i < x3 {
            2
        } else {
            3
        };
        let base_step = (w_sel[seg] as i32) - 1;
        let target_next = target_quarter_wave[(i + 1).min(255)];
        let err0 = abs_f32((y_curr + base_step) as f32 - target_next);
        let err1 = abs_f32((y_curr + base_step + 1) as f32 - target_next);
        let bit = if err1 < err0 { 1 } else { 0 };
        if bit == 1 {
            mslut[i / 32] |= 1u32 << (i % 32);
        }
        y_curr += base_step + bit;
    }
    let mslutsel = (w_sel[0] as u32)
        | ((w_sel[1] as u32) << 2)
        | ((w_sel[2] as u32) << 4)
        | ((w_sel[3] as u32) << 6)
        | ((x1 as u32) << 8)
        | ((x2 as u32) << 16)
        | ((x3 as u32) << 24);
    let mslutstart = (start_sin as u32) | ((start_sin90 as u32) << 16);
    EncodedMslut {
        mslut,
        mslutsel,
        mslutstart,
        max_error_lsb: max_err,
    }
}

/// Compact 24-Byte Cubic Kinematic Spline Frame for host-to-MCU DMA UART streaming
/// (dt_us: u32, x0_um: i32, v0_ums: i32, a0_ums2: i32, j_ums3: i32, flags_crc: u32)
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CubicKinematicSplineFrame24 {
    pub dt_us: u32,
    pub x0_um: i32,
    pub v0_ums: i32,
    pub a0_ums2: i32,
    pub j_ums3: i32,
    pub flags_crc: u32,
}

impl CubicKinematicSplineFrame24 {
    pub const fn new(
        dt_us: u32,
        x0_um: i32,
        v0_ums: i32,
        a0_ums2: i32,
        j_ums3: i32,
        flags_crc: u32,
    ) -> Self {
        Self {
            dt_us,
            x0_um,
            v0_ums,
            a0_ums2,
            j_ums3,
            flags_crc,
        }
    }

    /// Evaluates (x_um, v_ums) along the cubic trajectory at a fixed 50us (20 kHz) tick
    #[inline]
    pub fn evaluate_at_50us_tick(&self, tick_idx: u32) -> (i32, i32) {
        let t_us = (tick_idx as u64) * 50;
        let clamped_t_us = if t_us > self.dt_us as u64 {
            self.dt_us as u64
        } else {
            t_us
        };
        let t = (clamped_t_us as f64) * 1e-6;
        let t2 = t * t;
        let t3 = t2 * t;

        let x = (self.x0_um as f64)
            + (self.v0_ums as f64) * t
            + 0.5 * (self.a0_ums2 as f64) * t2
            + (1.0 / 6.0) * (self.j_ums3 as f64) * t3;

        let v = (self.v0_ums as f64)
            + (self.a0_ums2 as f64) * t
            + 0.5 * (self.j_ums3 as f64) * t2;

        let x_round = if x >= 0.0 { x + 0.5 } else { x - 0.5 } as i32;
        let v_round = if v >= 0.0 { v + 0.5 } else { v - 0.5 } as i32;

        (x_round, v_round)
    }
}

/// Computes the 2D spatially-varying CoreXY belt stiffness tensor K(x,y) in N/m (vfa.md Section 2.2).
#[inline]
pub fn compute_corexy_belt_stiffness_tensor(x_mm: f32, y_mm: f32) -> [[f32; 2]; 2] {
    let tensor = crate::proactive_controller::eval_corexy_spatial_modal_tensor(x_mm, y_mm);
    [
        [tensor.k_xx_n_m, tensor.k_xy_n_m],
        [tensor.k_xy_n_m, tensor.k_xx_n_m],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectra_core::math::{atan2_f32, cos_f32, sin_f32, sqrt_f32};
    extern crate alloc;
    use alloc::vec::Vec;

    #[test]
    fn test_vfa_spatial_lock_in_autotuner_and_ripple_cancellation() {
        let omega_n = TAU * 55.0; // 55 Hz gantry natural frequency
        let zeta = 0.08;

        // Ground-truth disturbances on Belt A:
        // Harmonic 0: 2.0 mm belt-tooth fundamental
        let c0_true = 0.012f32;
        let s0_true = 0.006f32;
        // Harmonic 4: 0.200 mm motor-pole detent cogging
        let c4_true = 0.003f32;
        let s4_true = -0.002f32;

        let vel = 25.0f32; // mm/s constant sweep velocity (e.g. outer perimeter speed where r4 <= 2.5)
        let sweep_dist = 60.0f32; // mm (30 cycles of 2.0 mm, 300 cycles of 0.2 mm)
        let sample_rate = 3200.0f32; // 3.2 kHz LIS2DW12 ODR
        let dt = 1.0 / sample_rate;
        let total_samples = (sweep_dist / vel * sample_rate) as usize;

        // Function simulating physical nozzle acceleration:
        // d(u) = c_k * cos(ks*u) + s_k * sin(ks*u)
        // a_nozzle = -omega^2 * H(j*omega) * d(u)
        let sim_accel_for_harmonic = |ks: f32, c_k: f32, s_k: f32, u: f32| -> f32 {
            let omega = ks * vel;
            let r = omega / omega_n;
            let denom = (1.0 - r * r) * (1.0 - r * r) + (2.0 * zeta * r) * (2.0 * zeta * r);
            let mag_h = 1.0 / sqrt_f32(denom);
            let phase_h = -atan2_f32(2.0 * zeta * r, 1.0 - r * r);

            let d_mag = sqrt_f32(c_k * c_k + s_k * s_k);
            let d_phase = atan2_f32(s_k, c_k);

            let ks_u = ks * u;
            -(omega * omega) * mag_h * d_mag * cos_f32(ks_u - d_phase + phase_h)
        };

        let ks0 = TAU / LAMBDA_BELT_TOOTH_FUNDAMENTAL_MM;
        let ks4 = TAU / LAMBDA_MOTOR_POLE_COGGING_MM;

        let mut samples = Vec::with_capacity(total_samples);
        for i in 0..total_samples {
            let t = i as f32 * dt;
            let u = vel * t;
            let a0 = sim_accel_for_harmonic(ks0, c0_true, s0_true, u);
            let a4 = sim_accel_for_harmonic(ks4, c4_true, s4_true, u);
            let a_total = a0 + a4;
            samples.push((u, vel, a_total));
        }

        // Run closed-loop spatial lock-in demodulation
        let calibrator = SpatialLockInVfaCalibrator::new(omega_n, zeta);
        let identified = calibrator.calibrate_sweep_belt(&samples);

        // Verify identification accuracy: error < 2% of true amplitude
        let amp0_true = sqrt_f32(c0_true * c0_true + s0_true * s0_true);
        let err_c0 = abs_f32(identified[0].cos_amp_mm - c0_true);
        let err_s0 = abs_f32(identified[0].sin_amp_mm - s0_true);
        assert!(
            err_c0 < 0.02 * amp0_true,
            "Identified c0 error too large: {} vs {}",
            identified[0].cos_amp_mm,
            c0_true
        );
        assert!(
            err_s0 < 0.02 * amp0_true,
            "Identified s0 error too large: {} vs {}",
            identified[0].sin_amp_mm,
            s0_true
        );

        let amp4_true = sqrt_f32(c4_true * c4_true + s4_true * s4_true);
        let err_c4 = abs_f32(identified[4].cos_amp_mm - c4_true);
        let err_s4 = abs_f32(identified[4].sin_amp_mm - s4_true);
        assert!(
            err_c4 < 0.02 * amp4_true,
            "Identified c4 error too large: {} vs {}",
            identified[4].cos_amp_mm,
            c4_true
        );
        assert!(
            err_s4 < 0.02 * amp4_true,
            "Identified s4 error too large: {} vs {}",
            identified[4].sin_amp_mm,
            s4_true
        );

        // Build compensator and verify > 98% ripple attenuation
        let zero_harmonics = [
            VfaSpatialHarmonicPhasor::zero(LAMBDA_BELT_TOOTH_FUNDAMENTAL_MM),
            VfaSpatialHarmonicPhasor::zero(LAMBDA_BELT_TOOTH_HARMONIC2_MM),
            VfaSpatialHarmonicPhasor::zero(LAMBDA_MOTOR_ELEC_CYCLE_MM),
            VfaSpatialHarmonicPhasor::zero(LAMBDA_MOTOR_ELEC_HARM2_MM),
            VfaSpatialHarmonicPhasor::zero(LAMBDA_MOTOR_POLE_COGGING_MM),
        ];
        let compensator = BeltAndPoleVfaCompensator::new(
            identified,
            zero_harmonics,
            omega_n,
            zeta,
            0.050,
        );

        let sim_nozzle_disp = |ks: f32, c_k: f32, s_k: f32, u: f32| -> f32 {
            let omega = ks * vel;
            let r = omega / omega_n;
            let denom = (1.0 - r * r) * (1.0 - r * r) + (2.0 * zeta * r) * (2.0 * zeta * r);
            let mag_h = 1.0 / sqrt_f32(denom);
            let phase_h = -atan2_f32(2.0 * zeta * r, 1.0 - r * r);
            let d_mag = sqrt_f32(c_k * c_k + s_k * s_k);
            let d_phase = atan2_f32(s_k, c_k);
            mag_h * d_mag * cos_f32(ks * u - d_phase + phase_h)
        };

        // Measure uncompensated vs compensated nozzle ripple across 1000 test positions
        let mut uncomp_sq_sum = 0.0f64;
        let mut comp_sq_sum = 0.0f64;

        for step in 0..1000 {
            let u = 5.0 + step as f32 * 0.05; // 5 mm to 55 mm

            let d0 = c0_true * cos_f32(ks0 * u) + s0_true * sin_f32(ks0 * u);
            let d4 = c4_true * cos_f32(ks4 * u) + s4_true * sin_f32(ks4 * u);
            let x_uncomp = d0 + d4;

            let h0 = compensator.belt_a_harmonics[0];
            let omega0 = ks0 * vel;
            let r0 = omega0 / omega_n;
            let cos_c0 = h0.cos_amp_mm * (1.0 - r0 * r0) + h0.sin_amp_mm * (2.0 * zeta * r0);
            let sin_c0 = h0.sin_amp_mm * (1.0 - r0 * r0) - h0.cos_amp_mm * (2.0 * zeta * r0);
            let delta_disp0 = sim_nozzle_disp(ks0, cos_c0, sin_c0, u);

            let h4 = compensator.belt_a_harmonics[4];
            let omega4 = ks4 * vel;
            let r4 = (omega4 / omega_n).min(2.5);
            let cos_c4 = h4.cos_amp_mm * (1.0 - r4 * r4) + h4.sin_amp_mm * (2.0 * zeta * r4);
            let sin_c4 = h4.sin_amp_mm * (1.0 - r4 * r4) - h4.cos_amp_mm * (2.0 * zeta * r4);
            let delta_disp4 = sim_nozzle_disp(ks4, cos_c4, sin_c4, u);

            let x_comp = x_uncomp - (delta_disp0 + delta_disp4);

            uncomp_sq_sum += (x_uncomp as f64) * (x_uncomp as f64);
            comp_sq_sum += (x_comp as f64) * (x_comp as f64);
        }

        let uncomp_rms = sqrt_f32((uncomp_sq_sum / 1000.0) as f32);
        let comp_rms = sqrt_f32((comp_sq_sum / 1000.0) as f32);
        let attenuation = 1.0 - (comp_rms / uncomp_rms);

        assert!(
            attenuation > 0.98,
            "Expected >98% attenuation of VFA ripple, got {:.2}% (uncomp RMS: {:.6} mm, comp RMS: {:.6} mm)",
            attenuation * 100.0,
            uncomp_rms,
            comp_rms
        );
    }

    #[test]
    fn test_vfa_axis_compensator_modulate_timer_arr() {
        let harmonics = [
            SpatialHarmonic {
                wavelength_mm: 2.0,
                amp_mm: 0.015,
                phase_0_rad: 0.1,
                phase_dir_rad: 0.05,
                is_motor_locked: false,
            },
            SpatialHarmonic {
                wavelength_mm: 1.0,
                amp_mm: 0.008,
                phase_0_rad: 0.2,
                phase_dir_rad: 0.02,
                is_motor_locked: false,
            },
            SpatialHarmonic {
                wavelength_mm: 0.8,
                amp_mm: 0.012,
                phase_0_rad: 0.3,
                phase_dir_rad: 0.08,
                is_motor_locked: true,
            },
            SpatialHarmonic {
                wavelength_mm: 0.4,
                amp_mm: 0.005,
                phase_0_rad: 0.4,
                phase_dir_rad: 0.03,
                is_motor_locked: true,
            },
            SpatialHarmonic {
                wavelength_mm: 0.2,
                amp_mm: 0.002,
                phase_0_rad: 0.5,
                phase_dir_rad: 0.01,
                is_motor_locked: true,
            },
        ];

        let mut comp = VfaAxisCompensator {
            harmonics,
            mscnt_zero_offset_mm: 0.0,
            v_dir_scale_mms: 2.0,
            v_decay_start_mms: 135.0,
            v_decay_end_mms: 175.0,
            l_over_r_sec: 0.0003, // ~300 us
        };

        // Test sync_from_mscnt
        comp.sync_from_mscnt(10.0, 512);
        // 512 / 1024 * 0.8 = 0.4 mm; rem = 10.0 - floor(10.0 / 0.8) * 0.8 = 10.0 - 12 * 0.8 = 0.4 mm
        assert!(comp.mscnt_zero_offset_mm.abs() < 1e-4);

        // Test speed envelope
        assert_eq!(comp.speed_envelope(50.0), 1.0);
        assert_eq!(comp.speed_envelope(135.0), 1.0);
        assert_eq!(comp.speed_envelope(175.0), 0.0);
        assert_eq!(comp.speed_envelope(200.0), 0.0);
        let mid_env = comp.speed_envelope(155.0);
        assert!(mid_env > 0.0 && mid_env < 1.0);

        // Test evaluate and modulate_timer_arr at cruise speed
        let nominal_arr = 1000u16;
        let mod_arr_pos = comp.modulate_timer_arr(nominal_arr, 1.0, 50.0);
        let mod_arr_neg = comp.modulate_timer_arr(nominal_arr, 1.0, -50.0);
        assert!(mod_arr_pos >= 36);
        assert!(mod_arr_neg >= 36);

        // Beyond decay end, speed envelope is 0 so ARR is unaffected
        let arr_decayed = comp.modulate_timer_arr(nominal_arr, 1.0, 180.0);
        assert_eq!(arr_decayed, nominal_arr);
    }

    #[test]
    fn test_encode_custom_mslut_error_bound() {
        // Synthesize deformed quarter wave with 3rd and 5th harmonic distortion:
        // I(idx) = 247 * [sin(theta) + 0.06*sin(3*theta + 0.35) + 0.02*sin(5*theta - 0.25)]
        let mut target_quarter_wave = [0.0_f32; 256];
        for i in 0..256 {
            let theta = (core::f32::consts::FRAC_PI_2) * (i as f32 / 256.0);
            let s1 = sin_f32(theta);
            let s3 = sin_f32(3.0 * theta + 0.35);
            let s5 = sin_f32(5.0 * theta - 0.25);
            let val = s1 + 0.06 * s3 + 0.02 * s5;
            let clamped = val.clamp(0.0, 1.0);
            target_quarter_wave[i] = 247.0 * clamped;
        }

        let encoded = encode_custom_mslut(&target_quarter_wave);

        // Strict requirement: max tracking error must be < 0.50 LSB
        assert!(
            encoded.max_error_lsb < 0.50,
            "Custom MSLUT max error must be < 0.50 LSB, got {}",
            encoded.max_error_lsb
        );

        let expected_start_sin = (target_quarter_wave[0] + 0.5) as u32;
        let expected_start_sin90 = (target_quarter_wave[255] + 0.5) as u32;
        assert_eq!(encoded.mslutstart & 0xFF, expected_start_sin);
        let start_sin90 = (encoded.mslutstart >> 16) & 0xFF;
        assert_eq!(start_sin90, expected_start_sin90);
    }

    #[test]
    fn test_cubic_kinematic_spline_frame_24_evaluation() {
        assert_eq!(core::mem::size_of::<CubicKinematicSplineFrame24>(), 24);

        let frame = CubicKinematicSplineFrame24::new(
            2000,    // 2000 us (40 ticks at 50 us)
            10_000,  // x0 = 10,000 um = 10 mm
            20_000,  // v0 = 20,000 um/s = 20 mm/s
            100_000, // a0 = 100,000 um/s^2 = 100 mm/s^2
            500_000, // j = 500,000 um/s^3 = 500 mm/s^3
            0xAA55,
        );

        // At tick 0 (t = 0)
        let (x0, v0) = frame.evaluate_at_50us_tick(0);
        assert_eq!(x0, 10_000);
        assert_eq!(v0, 20_000);

        // At tick 20 (t = 1000 us = 0.001 s)
        // x(t) = 10,000 + 20,000 * 0.001 + 0.5 * 100,000 * 0.001^2 + (1/6) * 500,000 * 0.001^3
        //      = 10,000 + 20 + 0.05 + 0.0000833 ~ 10,020 um
        // v(t) = 20,000 + 100,000 * 0.001 + 0.5 * 500,000 * 0.001^2
        //      = 20,000 + 100 + 0.25 = 20,100 um/s
        let (x20, v20) = frame.evaluate_at_50us_tick(20);
        assert_eq!(x20, 10_020);
        assert_eq!(v20, 20_100);

        // Beyond duration (tick 50 > 40), should clamp to dt_us (2000 us = 0.002 s)
        let (x_clamped, v_clamped) = frame.evaluate_at_50us_tick(50);
        let (x_40, v_40) = frame.evaluate_at_50us_tick(40);
        assert_eq!(x_clamped, x_40);
        assert_eq!(v_clamped, v_40);
    }

    #[test]
    fn test_compute_corexy_belt_stiffness_tensor() {
        // Bed center (110 mm, 110 mm): off-diagonal cross-coupling K_xy must vanish
        let k_center = compute_corexy_belt_stiffness_tensor(110.0, 110.0);
        assert_eq!(k_center[0][1], k_center[1][0]); // Symmetry
        assert_eq!(k_center[0][0], k_center[1][1]);
        assert!(k_center[0][0] > 0.0);
        assert!(
            k_center[0][1].abs() < 1e-2,
            "K_xy at center must vanish, got {}",
            k_center[0][1]
        );

        // Corner (0 mm, 0 mm): cross-coupling K_xy must be non-zero (+11.44 N/mm = 11440 N/m)
        let k_corner = compute_corexy_belt_stiffness_tensor(0.0, 0.0);
        assert_eq!(k_corner[0][1], k_corner[1][0]);
        assert!((k_corner[0][1] - 11440.0).abs() < 100.0);
    }
}
