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
        [
            [1.0, -self.skew_factor],
            [-self.skew_factor, 1.0],
        ]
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
