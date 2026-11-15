//! Multi-Axis Vibration Control, Belt-Tension Asymmetry, Notch Filter & VFA Harmonic Canceller.
//!
//! Provides bare-metal deterministic vibration mitigation primitives for the CoreXY gantry:
//! 1. Direct-Form II Transposed 2nd-Order IIR Biquad Notch Filter ($> 30\text{ dB}$ attenuation).
//! 2. CoreXY Belt-Tension Asymmetry Skew Matrix Compensator.
//! 3. Vertical Fine Artifact (VFA) Full-Step Harmonic Torque-Ripple Canceller.
//! 4. Skyhook Active Vibration Damper using real-time accelerometer feedback.

use vectra_core::math::{cos_f32, sin_f32, PI, TAU};

/// Direct-Form II Transposed 2nd-order digital IIR notch filter.
///
/// Attenuates secondary toolhead and gantry frame resonance modes by $> 30\text{ dB}$
/// with exact unity ($1.0000$) DC passband gain:
/// $$H(z) = \frac{b_0 + b_1 z^{-1} + b_2 z^{-2}}{1 + a_1 z^{-1} + a_2 z^{-2}}$$
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BiquadNotchFilter {
    pub b0: f32,
    pub b1: f32,
    pub b2: f32,
    pub a1: f32,
    pub a2: f32,
    // Direct-Form II Transposed delay states
    pub s1: f32,
    pub s2: f32,
    pub f0_hz: f32,
    pub q_factor: f32,
}

impl BiquadNotchFilter {
    /// Constructs a Direct-Form II Transposed notch filter for center frequency $f_0 \in [20, 400]\text{ Hz}$
    /// and quality factor $Q \in [1.0, 20.0]$ at sample rate $f_s\text{ (Hz)}$ (typically $4000\text{ Hz}$).
    pub fn new(f0_hz: f32, q_factor: f32, fs_hz: f32) -> Self {
        let f0_safe = f0_hz.clamp(20.0, 400.0);
        let q_safe = q_factor.clamp(1.0, 20.0);
        let fs_safe = fs_hz.max(100.0);

        let w0 = TAU * (f0_safe / fs_safe);
        let cos_w0 = cos_f32(w0);
        let sin_w0 = sin_f32(w0);
        let alpha = sin_w0 / (2.0 * q_safe);

        let a0 = 1.0 + alpha;
        let inv_a0 = 1.0 / a0;

        let b0 = inv_a0;
        let b1 = (-2.0 * cos_w0) * inv_a0;
        let b2 = inv_a0;
        let a1 = (-2.0 * cos_w0) * inv_a0;
        let a2 = (1.0 - alpha) * inv_a0;

        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            s1: 0.0,
            s2: 0.0,
            f0_hz: f0_safe,
            q_factor: q_safe,
        }
    }

    /// Default notch filter tuned for the Flashforge AD5M secondary frame resonance at 165 Hz (Q = 4.0).
    pub fn ad5m_secondary_resonance_default() -> Self {
        Self::new(165.0, 4.0, 4000.0)
    }

    /// Resets the internal transposed delay state registers.
    pub fn reset(&mut self) {
        self.s1 = 0.0;
        self.s2 = 0.0;
    }

    /// Filters a single input sample through the transposed Direct-Form II structure.
    #[inline(always)]
    pub fn filter_sample(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.s1;
        self.s1 = self.b1 * x - self.a1 * y + self.s2;
        self.s2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// CoreXY Belt-Tension Asymmetry Skew Matrix Compensator.
///
/// Compensates for unequal belt tension ($\tau_A \ne \tau_B$ or resonant frequency split $\omega_A \ne \omega_B$)
/// to eliminate diagonal circle ovality and corner racking on the CoreXY gantry:
/// $$\begin{bmatrix} x_{\text{comp}} \\ y_{\text{comp}} \end{bmatrix} = \mathbf{K}_{\text{skew}} \begin{bmatrix} x \\ y \end{bmatrix}$$
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoreXyBeltTensionCompensator {
    pub tension_a_n: f32,
    pub tension_b_n: f32,
    pub gantry_compliance: f32,
    pub skew_factor: f32,
}

impl CoreXyBeltTensionCompensator {
    /// Creates a compensator from measured belt tensions in Newtons ($\tau_A, \tau_B$).
    pub fn new(tension_a_n: f32, tension_b_n: f32, gantry_compliance: f32) -> Self {
        let sum = tension_a_n + tension_b_n;
        let diff = tension_a_n - tension_b_n;
        let asymmetry_ratio = if sum > 1e-3 { diff / sum } else { 0.0 };
        let skew_factor = gantry_compliance * asymmetry_ratio;

        Self {
            tension_a_n,
            tension_b_n,
            gantry_compliance,
            skew_factor,
        }
    }

    /// Computes compensator from measured belt natural frequencies $\omega_A, \omega_B$ (Hz).
    /// Since frequency $\omega \propto \sqrt{\tau}$, tension ratio $\tau_A / \tau_B = (\omega_A / \omega_B)^2$.
    pub fn from_resonant_frequencies(
        omega_a_hz: f32,
        omega_b_hz: f32,
        gantry_compliance: f32,
    ) -> Self {
        let wa2 = omega_a_hz * omega_a_hz;
        let wb2 = omega_b_hz * omega_b_hz;
        Self::new(wa2, wb2, gantry_compliance)
    }

    /// Default baseline for the Flashforge AD5M with standard 55N nominal GT2 belt tension.
    pub fn ad5m_default() -> Self {
        Self::new(55.0, 52.0, 0.008)
    }

    /// Returns the $2 \times 2$ Cartesian cross-axis gantry skew matrix $\mathbf{K}_{\text{skew}}$.
    pub fn skew_matrix(&self) -> [[f32; 2]; 2] {
        [[1.0, -self.skew_factor], [-self.skew_factor, 1.0]]
    }

    /// Returns the normalized tension asymmetry ratio $\frac{\tau_A - \tau_B}{\tau_A + \tau_B}$.
    pub fn asymmetry_ratio(&self) -> f32 {
        let sum = self.tension_a_n + self.tension_b_n;
        if sum > 1e-3 {
            (self.tension_a_n - self.tension_b_n) / sum
        } else {
            0.0
        }
    }

    /// Pre-compensates Cartesian $(x, y)$ coordinates in mm to cancel gantry deflection.
    #[inline(always)]
    pub fn compensate_xy(&self, x_mm: f32, y_mm: f32) -> (f32, f32) {
        let x_comp = x_mm - self.skew_factor * y_mm;
        let y_comp = y_mm - self.skew_factor * x_mm;
        (x_comp, y_comp)
    }
}

/// Vertical Fine Artifact (VFA) Full-Step Harmonic Torque-Ripple Canceller.
///
/// Injects phase-locked sinusoidal nanostep corrections to negate 1.8° stepper motor
/// detent torque harmonics ($0.20\text{ mm}$ spatial pitch on 20T GT2 pulleys):
/// $$\Delta q_{\text{vfa}} = A_1 \sin\left(\frac{2\pi q}{L_{\text{step}}} + \phi_1\right) + A_2 \sin\left(\frac{4\pi q}{L_{\text{step}}} + \phi_2\right)$$
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VfaStepperHarmonicCanceller {
    /// Spatial pitch of full motor step in mm ($0.20\text{ mm}$ for 20T GT2 pulley on 1.8° stepper).
    pub step_pitch_mm: f32,
    /// Fundamental harmonic compensation amplitude in mm.
    pub amplitude1_mm: f32,
    /// Fundamental phase offset in radians.
    pub phase1_rad: f32,
    /// Second harmonic compensation amplitude in mm.
    pub amplitude2_mm: f32,
    /// Second harmonic phase offset in radians.
    pub phase2_rad: f32,
}

impl VfaStepperHarmonicCanceller {
    pub fn new(
        step_pitch_mm: f32,
        amplitude1_mm: f32,
        phase1_rad: f32,
        amplitude2_mm: f32,
        phase2_rad: f32,
    ) -> Self {
        Self {
            step_pitch_mm: step_pitch_mm.max(1e-4),
            amplitude1_mm,
            phase1_rad,
            amplitude2_mm,
            phase2_rad,
        }
    }

    /// Default profile for Flashforge AD5M: 20-tooth GT2 pulley (2.0 mm pitch, 40 mm/rev / 200 = 0.20 mm).
    pub fn ad5m_gt2_default() -> Self {
        Self::new(0.20, 0.0015, 0.0, 0.0005, PI * 0.5)
    }

    /// Computes spatial position compensation in millimeters.
    #[inline(always)]
    pub fn compute_compensation_mm(&self, position_mm: f32) -> f32 {
        let theta = (TAU * position_mm) / self.step_pitch_mm;
        let harm1 = self.amplitude1_mm * sin_f32(theta + self.phase1_rad);
        let harm2 = self.amplitude2_mm * sin_f32(2.0 * theta + self.phase2_rad);
        harm1 + harm2
    }

    /// Computes spatial position compensation in nanometers ($1\text{ mm} = 10^6\text{ nm}$).
    #[inline(always)]
    pub fn compute_compensation_nm(&self, position_nm: i64) -> i64 {
        let pos_mm = position_nm as f32 * 1e-6;
        let comp_mm = self.compute_compensation_mm(pos_mm);
        (comp_mm * 1e6) as i64
    }

    /// Injects VFA compensation into nanometer motor coordinates.
    #[inline(always)]
    pub fn apply_compensation_xy_nm(&self, x_nm: i64, y_nm: i64) -> (i64, i64) {
        let dx = self.compute_compensation_nm(x_nm);
        let dy = self.compute_compensation_nm(y_nm);
        (x_nm.saturating_add(dx), y_nm.saturating_add(dy))
    }
}

/// Skyhook Active Vibration Damper.
///
/// Fuses real-time `LIS2DW12` toolhead accelerometer readings with commanded acceleration
/// to generate an active skyhook damping velocity correction:
/// $$\Delta \mathbf{v}_{\text{damp}} = -C_{\text{skyhook}} \cdot \int (\mathbf{a}_{\text{meas}} - \mathbf{a}_{\text{cmd}}) dt$$
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClosedLoopActiveVibrationDamper {
    pub skyhook_gain: f32,
    pub washout_decay: f32,
    pub max_correction_mm_s: f32,
    // Leaky integrated structural vibration velocity states
    pub vib_vel_x_mm_s: f32,
    pub vib_vel_y_mm_s: f32,
}

impl ClosedLoopActiveVibrationDamper {
    pub fn new(skyhook_gain: f32, washout_decay: f32, max_correction_mm_s: f32) -> Self {
        Self {
            skyhook_gain,
            washout_decay: washout_decay.clamp(0.90, 0.999),
            max_correction_mm_s: max_correction_mm_s.max(0.1),
            vib_vel_x_mm_s: 0.0,
            vib_vel_y_mm_s: 0.0,
        }
    }

    /// Tuned default parameters for Flashforge AD5M toolhead carriage damping.
    pub fn ad5m_default() -> Self {
        Self::new(0.35, 0.995, 12.0)
    }

    pub fn reset(&mut self) {
        self.vib_vel_x_mm_s = 0.0;
        self.vib_vel_y_mm_s = 0.0;
    }

    /// Updates active damper state given measured toolhead acceleration and commanded acceleration
    /// in $\text{mm/s}^2$ over sample interval $dt$ seconds.
    ///
    /// Returns the active damping velocity adjustment $[\Delta v_x, \Delta v_y]$ in $\text{mm/s}$.
    #[inline]
    pub fn update_damping(
        &mut self,
        a_meas_mm_s2: [f32; 2],
        a_cmd_mm_s2: [f32; 2],
        dt_sec: f32,
    ) -> [f32; 2] {
        let err_ax = a_meas_mm_s2[0] - a_cmd_mm_s2[0];
        let err_ay = a_meas_mm_s2[1] - a_cmd_mm_s2[1];

        // Leaky integrator with high-pass washout filter to eliminate sensor DC bias drift
        self.vib_vel_x_mm_s = self.vib_vel_x_mm_s * self.washout_decay + err_ax * dt_sec;
        self.vib_vel_y_mm_s = self.vib_vel_y_mm_s * self.washout_decay + err_ay * dt_sec;

        // Skyhook opposing velocity correction
        let vx_raw = -self.skyhook_gain * self.vib_vel_x_mm_s;
        let vy_raw = -self.skyhook_gain * self.vib_vel_y_mm_s;

        let max_v = self.max_correction_mm_s;
        let vx_clamped = if vx_raw > max_v {
            max_v
        } else if vx_raw < -max_v {
            -max_v
        } else {
            vx_raw
        };

        let vy_clamped = if vy_raw > max_v {
            max_v
        } else if vy_raw < -max_v {
            -max_v
        } else {
            vy_raw
        };

        [vx_clamped, vy_clamped]
    }
}

/// Spatially-Varying 2D CoreXY Modal Shaper & 4 kHz Skyhook Active Damper State (Pillar 3, Section 3.4).
///
/// Combines:
/// - 161-tap ($40.0\text{ ms}$) circular delay-line buffers for $v_x, v_y, v_z, v_e$ with globally invariant
///   $20.0\text{ ms}$ ($80$-tick) group delay.
/// - Principal modal coordinate projection $\mathbf{\Phi}(x,y)^T$, independent Mode 1 and Mode 2 sparse
///   12-tap Cubic Lagrange ZVD gather convolution, and rotation back to Cartesian coordinates $\mathbf{\Phi}(x,y)$.
/// - 4 kHz Tustin Biquad Band-Pass Leaky Modal Velocity Observer ($f_{\text{hp}} = 12\text{ Hz}$) paired with
///   1D scalar Kalman filter state estimation for accelerometer innovation residuals.
#[repr(C, align(64))]
#[derive(Clone, Copy, Debug)]
pub struct SpatialModalShaperState {
    /// Circular history buffer of unshaped $v_x$ [$\text{mm/s}$].
    pub hist_vx: [f32; crate::input_shaper_bank::SPATIAL_FIR_TAPS],
    /// Circular history buffer of unshaped $v_y$ [$\text{mm/s}$].
    pub hist_vy: [f32; crate::input_shaper_bank::SPATIAL_FIR_TAPS],
    /// Delay-line buffer for $v_z$ [$\text{mm/s}$].
    pub hist_vz: [f32; crate::input_shaper_bank::SPATIAL_FIR_TAPS],
    /// Delay-line buffer for flat-output extruder velocity $v_e$ [$\text{mm/s}$].
    pub hist_ve: [f32; crate::input_shaper_bank::SPATIAL_FIR_TAPS],
    /// Current ring buffer write index.
    pub head_idx: usize,
    /// Biquad delay states for 4 kHz Tustin Skyhook Band-Pass Velocity Observer (X and Y).
    pub obs_x_w1: f32,
    pub obs_x_w2: f32,
    pub obs_y_w1: f32,
    pub obs_y_w2: f32,
    /// Kalman filter state estimates $[\hat{a}_x, \hat{a}_y]$ and error covariances $[p_x, p_y]$ for LIS2DW12 fusion.
    pub kalman_accel_xy: [f32; 2],
    pub kalman_cov_xy: [f32; 2],
}

impl SpatialModalShaperState {
    pub const fn new() -> Self {
        Self {
            hist_vx: [0.0; crate::input_shaper_bank::SPATIAL_FIR_TAPS],
            hist_vy: [0.0; crate::input_shaper_bank::SPATIAL_FIR_TAPS],
            hist_vz: [0.0; crate::input_shaper_bank::SPATIAL_FIR_TAPS],
            hist_ve: [0.0; crate::input_shaper_bank::SPATIAL_FIR_TAPS],
            head_idx: 0,
            obs_x_w1: 0.0,
            obs_x_w2: 0.0,
            obs_y_w1: 0.0,
            obs_y_w2: 0.0,
            kalman_accel_xy: [0.0, 0.0],
            kalman_cov_xy: [1.0, 1.0],
        }
    }

    /// Resets all circular history buffers, biquad observer states, and Kalman states to zero.
    pub fn reset(&mut self) {
        self.hist_vx = [0.0; crate::input_shaper_bank::SPATIAL_FIR_TAPS];
        self.hist_vy = [0.0; crate::input_shaper_bank::SPATIAL_FIR_TAPS];
        self.hist_vz = [0.0; crate::input_shaper_bank::SPATIAL_FIR_TAPS];
        self.hist_ve = [0.0; crate::input_shaper_bank::SPATIAL_FIR_TAPS];
        self.head_idx = 0;
        self.obs_x_w1 = 0.0;
        self.obs_x_w2 = 0.0;
        self.obs_y_w1 = 0.0;
        self.obs_y_w2 = 0.0;
        self.kalman_accel_xy = [0.0, 0.0];
        self.kalman_cov_xy = [1.0, 1.0];
    }

    /// Fuses raw LIS2DW12 accelerometer residual innovation with a 1D Kalman filter per axis
    /// ($Q = 0.05$, $R = 0.25$) before feeding the Tustin Band-Pass Skyhook Velocity Observer.
    #[inline(always)]
    pub fn fuse_kalman_accel_residual(&mut self, raw_residual_xy: [f32; 2]) -> [f32; 2] {
        let q_proc = 0.05f32;
        let r_meas = 0.25f32;
        for ((est, cov), &residual) in self
            .kalman_accel_xy
            .iter_mut()
            .zip(self.kalman_cov_xy.iter_mut())
            .zip(raw_residual_xy.iter())
        {
            let p_pred = *cov + q_proc;
            let k_gain = p_pred / (p_pred + r_meas);
            *est += k_gain * (residual - *est);
            *cov = (1.0 - k_gain) * p_pred;
        }
        self.kalman_accel_xy
    }
}

impl Default for SpatialModalShaperState {
    fn default() -> Self {
        Self::new()
    }
}

/// Executes one deterministic $250\ \mu\text{s}$ ($4.0\text{ kHz}$) tick of the spatially-varying 2D CoreXY
/// modal shaper and Tustin Biquad Skyhook active vibration damper (Pillar 3, Section 3.4).
///
/// - Projects unshaped velocity $\mathbf{v}_{\text{ref}}$ into principal modal coordinates $\mathbf{\Phi}(x,y)^T$.
/// - Performs sparse $\mathcal{O}(1)$ 12-tap gather evaluation of the 161-tap centered ZVD filter for Mode 1 and Mode 2.
/// - Rotates shaped modal velocities back into Cartesian $(X, Y)$ via $\mathbf{\Phi}(x,y)$.
/// - Synchronizes $Z$ and Extruder $E$ commands through the exact 80-tick ($20.0\text{ ms}$) center delay line.
/// - Applies the 4 kHz Tustin Biquad Band-Pass Velocity Observer ($f_{\text{hp}} = 12\text{ Hz}$) and subtracts
///   Skyhook active damping velocity corrections.
pub fn step_spatial_modal_shaper_and_skyhook(
    st: &mut SpatialModalShaperState,
    x_mm: f32,
    y_mm: f32,
    v_ref_xyze: [f32; 4],
    accel_residual_xy: [f32; 2],
    skyhook_gain: f32,
) -> [f32; 4] {
    use crate::input_shaper_bank::{
        compute_centered_zvd_sparse_taps, SPATIAL_FIR_HALF_DELAY, SPATIAL_FIR_TAPS,
    };
    use crate::proactive_controller::eval_corexy_spatial_modes;

    let idx = st.head_idx;
    st.hist_vx[idx] = v_ref_xyze[0];
    st.hist_vy[idx] = v_ref_xyze[1];
    st.hist_vz[idx] = v_ref_xyze[2];
    st.hist_ve[idx] = v_ref_xyze[3];

    let (f1, f2, c_th, s_th) = eval_corexy_spatial_modes(x_mm, y_mm);
    let (kern1, amp1) = compute_centered_zvd_sparse_taps(f1, 0.045);
    let (kern2, amp2) = compute_centered_zvd_sparse_taps(f2, 0.045);

    // Sparse O(1) 12-tap gather evaluation of the 161-tap centered ZVD filter
    let mut vm1 = 0.0f32;
    let mut vm2 = 0.0f32;
    for i in 0..3 {
        let (k0_1, w_1) = kern1[i];
        let (k0_2, w_2) = kern2[i];
        let mut s_m1 = 0.0f32;
        let mut s_m2 = 0.0f32;
        for m in 0..4 {
            let r1 = (idx + SPATIAL_FIR_TAPS - (k0_1 + m)) % SPATIAL_FIR_TAPS;
            let r2 = (idx + SPATIAL_FIR_TAPS - (k0_2 + m)) % SPATIAL_FIR_TAPS;
            let v_rot1 = c_th * st.hist_vx[r1] + s_th * st.hist_vy[r1];
            let v_rot2 = -s_th * st.hist_vx[r2] + c_th * st.hist_vy[r2];
            s_m1 += w_1[m] * v_rot1;
            s_m2 += w_2[m] * v_rot2;
        }
        vm1 += amp1[i] * s_m1;
        vm2 += amp2[i] * s_m2;
    }

    // Rotate shaped modal velocities back to Cartesian (X, Y)
    let vx_shaped = c_th * vm1 - s_th * vm2;
    let vy_shaped = s_th * vm1 + c_th * vm2;

    // Synchronized 20.0 ms delay line for Z and E
    let delay_idx = (idx + SPATIAL_FIR_TAPS - SPATIAL_FIR_HALF_DELAY) % SPATIAL_FIR_TAPS;
    let vz_sync = st.hist_vz[delay_idx];
    let ve_sync = st.hist_ve[delay_idx];
    st.head_idx = if idx + 1 == SPATIAL_FIR_TAPS {
        0
    } else {
        idx + 1
    };

    // 4 kHz Tustin Biquad Skyhook Band-Pass Velocity Observer (f_hp = 12 Hz)
    // H(z) coefficients for s / (s^2 + 2*zeta*w_hp*s + w_hp^2) at Fs = 4000 Hz:
    let (b0, a1, a2) = (1.2332e-4f32, -1.97334f32, 0.97369f32);
    let wx0 = accel_residual_xy[0] - a1 * st.obs_x_w1 - a2 * st.obs_x_w2;
    let vx_vib = b0 * (wx0 - st.obs_x_w2);
    st.obs_x_w2 = st.obs_x_w1;
    st.obs_x_w1 = wx0;

    let wy0 = accel_residual_xy[1] - a1 * st.obs_y_w1 - a2 * st.obs_y_w2;
    let vy_vib = b0 * (wy0 - st.obs_y_w2);
    st.obs_y_w2 = st.obs_y_w1;
    st.obs_y_w1 = wy0;

    [
        vx_shaped - skyhook_gain * vx_vib,
        vy_shaped - skyhook_gain * vy_vib,
        vz_sync,
        ve_sync,
    ]
}

/// Computes dynamic TMC2209 `IHOLD_IRUN` register current command adjustments from Skyhook
/// active damping velocity corrections, allowing damping compensation forces to be injected
/// directly into motor current command registers before TMC2209 DMA pulse train generation.
#[inline(always)]
pub fn compute_skyhook_tmc2209_irun_command(
    base_irun: u8,
    base_ihold: u8,
    iholddelay: u8,
    damping_vel_xy_mms: [f32; 2],
) -> (u32, u32) {
    use vectra_core::math::abs_f32;
    // Project Cartesian damping velocity onto CoreXY Motor A (X+Y) and Motor B (X-Y)
    let dv_a = abs_f32(damping_vel_xy_mms[0] + damping_vel_xy_mms[1]);
    let dv_b = abs_f32(damping_vel_xy_mms[0] - damping_vel_xy_mms[1]);

    // Scale damping demand into +0..=8 CS (current scale) boost steps, capped at 31
    let boost_a = ((dv_a * 0.5) as u8).min(8);
    let boost_b = ((dv_b * 0.5) as u8).min(8);

    let irun_a = (base_irun.saturating_add(boost_a)).min(31) as u32;
    let irun_b = (base_irun.saturating_add(boost_b)).min(31) as u32;
    let ihold = (base_ihold.min(31)) as u32;
    let delay = (iholddelay.min(15)) as u32;

    let reg_a = (delay << 16) | (irun_a << 8) | ihold;
    let reg_b = (delay << 16) | (irun_b << 8) | ihold;
    (reg_a, reg_b)
}
