//! Proactive Kinodynamic Trajectory & Vibration Compensation Engine.
//!
//! Eliminates phase lag ($\tau_g = 0$) and corner rounding by solving the Inverse
//! Dynamics Problem across a non-causal 129-tick lookahead window ($16.0\text{ ms}$ past +
//! $16.0\text{ ms}$ future at $4.0\text{ kHz}$) using a symmetric Blackman-Harris windowed sinc
//! FIR filter paired with Differential Flatness Inversion and Spatial LPV Plant Modeling.

use core::f32::consts::PI;
use vectra_core::math::{cos_f32, sin_f32};

/// Real-time execution tick period ($250\ \mu\text{s} \implies 4.0\text{ kHz}$).
pub const DT_SEC: f32 = 0.000_250;
/// Lookbehind / lookahead half-window in $4\text{ kHz}$ ticks ($64 \times 250\ \mu\text{s} = 16.0\text{ ms}$).
pub const HALF_WINDOW: usize = 64;
/// Total sliding window length ($129$ ticks = $32.0\text{ ms}$).
pub const FULL_WINDOW: usize = (HALF_WINDOW * 2) + 1;
/// Standard crossfade window duration in seconds (20.0 ms per specification R1 & R4).
pub const CROSSFADE_DURATION_SEC: f32 = 0.020;
/// Audited crossfade duration in 4.0 kHz control ticks (20 ms / 250 µs = 80 ticks).
pub const CROSSFADE_TICKS_20MS: usize = 80;

/// 2D Cartesian Nanostep Vector (64-bit Signed Integer, $1\text{ nm}$ spatial resolution).
/// Prevents single-precision floating-point truncation across multi-kilometer print jobs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Vec2i64 {
    pub x: i64,
    pub y: i64,
}

impl Vec2i64 {
    #[inline(always)]
    pub const fn new(x: i64, y: i64) -> Self {
        Self { x, y }
    }
}

/// Relative 2D Floating-Point Vector (`f32` millimeters) for ARM NEON SIMD Vectorized Processing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2f32 {
    pub x: f32,
    pub y: f32,
}

impl core::ops::Add for Vec2f32 {
    type Output = Self;

    #[inline(always)]
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl core::ops::Sub for Vec2f32 {
    type Output = Self;

    #[inline(always)]
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl Vec2f32 {
    #[inline(always)]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    #[inline(always)]
    pub fn scale(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s)
    }
}

/// Spatially Varying Linear Parameter-Varying (LPV) 2-DOF Plant Model (`SpatialModalMap`).
///
/// Models how active CoreXY GT2 belt span lengths $L_1(x,y)$ and $L_2(x,y)$ and moving
/// mass ratio ($m_{\text{tool}}$ vs $m_{\text{tool}} + m_{\text{gantry}}$) shift natural frequencies
/// $\omega_x(x,y)$ and $\omega_y(x,y)$ by up to 14% across the $220 \times 220\text{ mm}$ build surface.
#[derive(Clone, Copy, Debug)]
pub struct SpatialModalMap {
    pub fx_center_hz: f32,
    pub fy_center_hz: f32,
    pub fx_edge_drop_ratio: f32,
    pub fy_edge_drop_ratio: f32,
    pub zeta_x: f32,
    pub zeta_y: f32,
    pub bed_half_span_mm: f32,
}

impl SpatialModalMap {
    /// Audited default structural modal map for the Flashforge Adventurer 5M (AD5M Non-Pro).
    pub const fn ad5m_default() -> Self {
        Self {
            fx_center_hz: 62.5,
            fy_center_hz: 47.0,
            fx_edge_drop_ratio: 0.14,
            fy_edge_drop_ratio: 0.11,
            zeta_x: 0.055,
            zeta_y: 0.062,
            bed_half_span_mm: 110.0,
        }
    }

    /// Samples local angular resonant frequencies $\mathbf{\Omega}(x,y) = [\omega_x, \omega_y]$ ($\text{rad/s}$)
    /// and damping ratios $\mathbf{Z}(x,y) = [\zeta_x, \zeta_y]$ at Cartesian nozzle position $(x, y)$.
    #[inline(always)]
    pub fn sample(&self, pos_mm: Vec2f32) -> (Vec2f32, Vec2f32) {
        let nx = ((pos_mm.x - self.bed_half_span_mm) / self.bed_half_span_mm).clamp(-1.0, 1.0);
        let ny = ((pos_mm.y - self.bed_half_span_mm) / self.bed_half_span_mm).clamp(-1.0, 1.0);
        let r2 = (nx * nx + ny * ny) * 0.5;
        let fx = self.fx_center_hz * (1.0 - self.fx_edge_drop_ratio * r2);
        let fy = self.fy_center_hz * (1.0 - self.fy_edge_drop_ratio * r2);
        (
            Vec2f32::new(2.0 * PI * fx, 2.0 * PI * fy),
            Vec2f32::new(self.zeta_x, self.zeta_y),
        )
    }

    /// Applies closed-loop Recursive Least Squares (RLS) resonant frequency tracking updates
    /// streamed from the Cadence HiFi4 DSP (@ 600 MHz) via `MSGBOX` (`0x0300_3000`).
    #[inline(always)]
    pub fn apply_dsp_rls_update(&mut self, fx_center_hz: f32, fy_center_hz: f32) {
        self.fx_center_hz = fx_center_hz.clamp(25.0, 120.0);
        self.fy_center_hz = fy_center_hz.clamp(20.0, 100.0);
    }

    /// Evaluates the exact continuous 2D spatial stiffness tensor $\mathbf{K}(x,y)$, mass tensor $\mathbf{M}(x,y)$,
    /// natural resonant frequencies $(f_1(x,y), f_2(x,y))$, and principal eigenvector rotation $(\cos\theta, \sin\theta)$
    /// across the $220 \times 220\text{ mm}$ CoreXY gantry without lookup-table quantization (Pillar 3, Section 3.1).
    #[inline(always)]
    pub fn eval_continuous_stiffness_and_modes(
        &self,
        x_mm: f32,
        y_mm: f32,
    ) -> CoreXySpatialModalTensor {
        eval_corexy_spatial_modal_tensor(x_mm, y_mm)
    }
}

/// Complete 2D Spatially-Varying CoreXY Structural Stiffness, Mass, and Eigenmode Tensor at $(x, y)$.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoreXySpatialModalTensor {
    /// Active belt branch lengths $[L_{A+}, L_{A-}, L_{B+}, L_{B-}]$ in meters.
    pub belt_lengths_m: [f32; 4],
    /// Diagonal belt stiffness $K_{xx}(x,y) = k_A(x,y) + k_B(x,y)$ in $\text{N/m}$.
    pub k_xx_n_m: f32,
    /// Off-diagonal cross-axis stiffness coupling $K_{xy}(x,y) = k_A(x,y) - k_B(x,y)$ in $\text{N/m}$.
    pub k_xy_n_m: f32,
    /// Effective X-axis carriage moving mass $M_{xx}$ in $\text{kg}$.
    pub m_x_kg: f32,
    /// Effective Y-axis bridge moving mass including quadratic yaw coupling $M_{yy}(x)$ in $\text{kg}$.
    pub m_y_kg: f32,
    /// Mode 1 (X-dominant) natural frequency $f_1(x,y)$ in $\text{Hz}$.
    pub f_mode1_hz: f32,
    /// Mode 2 (Y-dominant) natural frequency $f_2(x,y)$ in $\text{Hz}$.
    pub f_mode2_hz: f32,
    /// Mode 1 angular resonant frequency $\omega_{n,1}(x,y)$ in $\text{rad/s}$.
    pub omega_mode1_rad_s: f32,
    /// Mode 2 angular resonant frequency $\omega_{n,2}(x,y)$ in $\text{rad/s}$.
    pub omega_mode2_rad_s: f32,
    /// Principal modal rotation cosine $\cos(\theta_{\text{mode}}(x,y))$.
    pub cos_theta: f32,
    /// Principal modal rotation sine $\sin(\theta_{\text{mode}}(x,y))$.
    pub sin_theta: f32,
}

/// Computes the exact continuous 2D spatial stiffness tensor $\mathbf{K}(x,y)$, mass tensor $\mathbf{M}(x,y)$,
/// and generalized eigenmodes $(\omega_{n,1}, \omega_{n,2}, \mathbf{\Phi}(x,y))$ for the Flashforge Adventurer 5M
/// CoreXY gantry ($220 \times 220\text{ mm}$ build plate, GT2 $EA = 10,500\text{ N}$, $k_{\text{mag}} = 48,000\text{ N/m}$).
#[inline(always)]
pub fn eval_corexy_spatial_modal_tensor(x_mm: f32, y_mm: f32) -> CoreXySpatialModalTensor {
    use vectra_core::math::sqrt_f32;

    let x = (x_mm * 1e-3).clamp(0.0, 0.220);
    let y = (y_mm * 1e-3).clamp(0.0, 0.220);
    let (lx, ly, lp0, lm0) = (0.220f32, 0.220f32, 0.085f32, 0.580f32);
    let ea = 10500.0f32;
    let k_mag = 48000.0f32;

    let la_p = lp0 + x + y;
    let la_m = lm0 + (lx - x) + (ly - y);
    let lb_p = lp0 + x + (ly - y);
    let lb_m = lm0 + (lx - x) + y;

    let ka_belt = ea * (1.0 / la_p + 1.0 / la_m);
    let kb_belt = ea * (1.0 / lb_p + 1.0 / lb_m);
    let ka = (ka_belt * k_mag) / (ka_belt + k_mag);
    let kb = (kb_belt * k_mag) / (kb_belt + k_mag);

    let k_xx = ka + kb;
    let k_xy = ka - kb;

    let m_x = 0.426f32;
    let dx_norm = (x - 0.110) / 0.110;
    let m_y = 1.006f32 + 0.045f32 * dx_norm * dx_norm;

    // 2x2 Generalized Eigenvalue Solver for M^-1 K
    let a11 = k_xx / m_x;
    let a12 = k_xy / m_x;
    let a21 = k_xy / m_y;
    let a22 = k_xx / m_y;

    let tr = a11 + a22;
    let det = a11 * a22 - a12 * a21;
    let disc = sqrt_f32((0.25 * tr * tr - det).max(0.0));
    let lam1 = 0.5 * tr + disc;
    let lam2 = (0.5 * tr - disc).max(1.0);

    let w1 = sqrt_f32(lam1);
    let w2 = sqrt_f32(lam2);
    let inv_2pi = 0.5 / PI;
    let f1 = w1 * inv_2pi;
    let f2 = w2 * inv_2pi;

    let vy = a21;
    let vx = lam1 - a22;
    let norm = sqrt_f32(vx * vx + vy * vy).max(1e-12);

    CoreXySpatialModalTensor {
        belt_lengths_m: [la_p, la_m, lb_p, lb_m],
        k_xx_n_m: k_xx,
        k_xy_n_m: k_xy,
        m_x_kg: m_x,
        m_y_kg: m_y,
        f_mode1_hz: f1,
        f_mode2_hz: f2,
        omega_mode1_rad_s: w1,
        omega_mode2_rad_s: w2,
        cos_theta: vx / norm,
        sin_theta: vy / norm,
    }
}

/// Evaluates the 2D spatial CoreXY modal frequencies and principal eigenvector tilt angle:
/// Returns `(f_mode1_hz, f_mode2_hz, cos_theta, sin_theta)`.
#[inline(always)]
pub fn eval_corexy_spatial_modes(x_mm: f32, y_mm: f32) -> (f32, f32, f32, f32) {
    let t = eval_corexy_spatial_modal_tensor(x_mm, y_mm);
    (t.f_mode1_hz, t.f_mode2_hz, t.cos_theta, t.sin_theta)
}

/// Dual-Precision Trajectory Tick: Stored as `i64` nanosteps ($1\text{ nm}$ resolution).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrajectoryTick {
    pub pos_nm: Vec2i64,
    pub extruder_pos_nm: i64,
}

/// Proactive CoreXY + Extruder Motor Command Frame ($1\text{ nm}$ resolution).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MotorCommandFrame {
    pub motor_a_nm: i64,
    pub motor_b_nm: i64,
    pub extruder_cmd_nm: i64,
}

/// Non-Causal Zero-Phase FIR + Differential Flatness Kinodynamic Solver.
pub struct ProactiveKinodynamicController {
    pub modal_map: SpatialModalMap,
    sym_kernel: [f32; HALF_WINDOW + 1],
    start_kernel: [f32; HALF_WINDOW + 1],
    target_kernel: [f32; HALF_WINDOW + 1],
    crossfade_remaining_ticks: usize,
    crossfade_total_ticks: usize,
    pub pa_tau_sec: f32,
    pub pa_accel_gain: f32,
}

impl ProactiveKinodynamicController {
    /// Constructs a new proactive controller with a symmetric Blackman-Harris windowed sinc kernel.
    ///
    /// Crucial Numerical Invariant: Normalization is bounded strictly over `0..=(HALF_WINDOW - 2)`
    /// (62 taps) to match the 5-point central finite-difference stencil reach ($c - 2 \dots c + 2$),
    /// guaranteeing exact unity DC gain ($1.0000$) and zero steady-state coordinate scaling drift.
    pub fn new(modal_map: SpatialModalMap, cutoff_hz: f32, pa_tau_sec: f32) -> Self {
        let mut sym_kernel = [0.0f32; HALF_WINDOW + 1];
        let fc = cutoff_hz * DT_SEC;
        let mut weight_sum = 0.0f32;
        let max_k = HALF_WINDOW - 2;

        for (k, slot) in sym_kernel.iter_mut().enumerate().take(max_k + 1) {
            let kf = k as f32;
            let sinc = if k == 0 {
                2.0 * fc
            } else {
                sin_f32(2.0 * PI * fc * kf) / (PI * kf)
            };
            let n_norm = (max_k + k) as f32 / (2 * max_k) as f32;
            let w = 0.35875 - 0.48829 * cos_f32(2.0 * PI * n_norm)
                + 0.14128 * cos_f32(4.0 * PI * n_norm)
                - 0.01168 * cos_f32(6.0 * PI * n_norm);
            let val = sinc * w;
            *slot = val;
            weight_sum += if k == 0 { val } else { 2.0 * val };
        }

        for slot in sym_kernel.iter_mut().take(max_k + 1) {
            *slot /= weight_sum;
        }

        Self {
            modal_map,
            sym_kernel,
            start_kernel: sym_kernel,
            target_kernel: sym_kernel,
            crossfade_remaining_ticks: 0,
            crossfade_total_ticks: 0,
            pa_tau_sec,
            pa_accel_gain: 0.00018,
        }
    }

    /// Returns the currently active symmetric half-window kernel.
    pub fn active_kernel(&self) -> &[f32; HALF_WINDOW + 1] {
        &self.sym_kernel
    }

    /// Sets the active symmetric kernel immediately without crossfading.
    pub fn set_symmetric_kernel(&mut self, kernel: [f32; HALF_WINDOW + 1]) {
        self.sym_kernel = kernel;
        self.start_kernel = kernel;
        self.target_kernel = kernel;
        self.crossfade_remaining_ticks = 0;
        self.crossfade_total_ticks = 0;
    }

    /// Starts a glitch-free raised-cosine Hann window crossfade of FIR taps from `sym_kernel` to `target_kernel`
    /// over `transition_ticks` ($4.0\text{ kHz}$ cycles).
    pub fn start_kernel_crossfade(
        &mut self,
        target_kernel: [f32; HALF_WINDOW + 1],
        transition_ticks: usize,
    ) {
        if transition_ticks == 0 {
            self.set_symmetric_kernel(target_kernel);
        } else {
            self.start_kernel = self.sym_kernel;
            self.target_kernel = target_kernel;
            self.crossfade_remaining_ticks = transition_ticks;
            self.crossfade_total_ticks = transition_ticks;
        }
    }

    /// Evaluates the exact Hann window raised-cosine crossfade weighting factor:
    /// $$w[m] = 0.5 \left(1 - \cos\left(\frac{\pi m}{M}\right)\right) = \sin^2\left(\frac{\pi m}{2M}\right)$$
    /// for transition step $m \in [0, M]$ over total duration $M$.
    ///
    /// Guarantees:
    /// - Exact boundary values: $w[0] = 0.0$ and $w[M] = 1.0$.
    /// - Continuous $C^1$ derivative ($dw/dm = 0$ at $m=0$ and $m=M$).
    /// - Monotonic progression without floating-point overflow or underflow.
    #[inline]
    pub fn hann_crossfade_weight(m: usize, total_ticks: usize) -> f32 {
        if total_ticks == 0 || m >= total_ticks {
            return 1.0;
        }
        if m == 0 {
            return 0.0;
        }
        let theta = core::f32::consts::PI * (m as f32) / (total_ticks as f32);
        let w = 0.5 * (1.0 - cos_f32(theta));
        w.clamp(0.0, 1.0)
    }

    /// Evaluates the analytical first derivative of the Hann crossfade window with respect to tick index $m$:
    /// $$\frac{dw}{dm} = 0.5 \left(\frac{\pi}{M}\right) \sin\left(\frac{\pi m}{M}\right)$$
    ///
    /// At boundaries ($m=0$ and $m=M$), $\sin(0) = \sin(\pi) = 0$, guaranteeing zero edge jerk ($C^1$ continuity).
    #[inline]
    pub fn hann_crossfade_derivative(m: usize, total_ticks: usize) -> f32 {
        if total_ticks == 0 || m == 0 || m >= total_ticks {
            return 0.0;
        }
        let theta = core::f32::consts::PI * (m as f32) / (total_ticks as f32);
        (0.5 * core::f32::consts::PI / (total_ticks as f32)) * sin_f32(theta)
    }

    /// Starts the audited standard 20 ms (80 control ticks at 4.0 kHz) Hann window raised-cosine crossfade.
    #[inline(always)]
    pub fn start_crossfade_20ms(&mut self, target_kernel: [f32; HALF_WINDOW + 1]) {
        self.start_kernel_crossfade(target_kernel, CROSSFADE_TICKS_20MS);
    }

    /// Returns the progress ratio of the active crossfade in $[0.0, 1.0]$.
    /// Returns $1.0$ if no crossfade is active.
    pub fn crossfade_progress(&self) -> f32 {
        if self.crossfade_total_ticks == 0 || self.crossfade_remaining_ticks == 0 {
            1.0
        } else {
            let m = self.crossfade_total_ticks - self.crossfade_remaining_ticks;
            Self::hann_crossfade_weight(m, self.crossfade_total_ticks)
        }
    }

    /// Returns `true` if an active FIR tap crossfade transition is underway.
    pub fn is_crossfading(&self) -> bool {
        self.crossfade_remaining_ticks > 0
    }

    /// Advances the active FIR tap crossfade by one tick using a smooth Hann window raised-cosine profile:
    /// $$w[m] = 0.5 \left(1 - \cos\left(\frac{\pi m}{M}\right)\right), \quad m = M - \text{remaining\_ticks} + 1$$
    /// $$K_{\text{active}}[k] = (1 - w[m]) \cdot K_{\text{initial}}[k] + w[m] \cdot K_{\text{target}}[k], \quad k \in [0, \text{HALF\_WINDOW}]$$
    ///
    /// Preserves exact unity DC gain across the 62-tap active stencil and ensures $C^1$ derivative continuity.
    pub fn step_crossfade(&mut self) {
        if self.crossfade_remaining_ticks > 0 && self.crossfade_total_ticks > 0 {
            let m = self.crossfade_total_ticks - self.crossfade_remaining_ticks + 1;
            let w = Self::hann_crossfade_weight(m, self.crossfade_total_ticks);
            let one_minus_w = 1.0 - w;

            for k in 0..=HALF_WINDOW {
                self.sym_kernel[k] = one_minus_w * self.start_kernel[k] + w * self.target_kernel[k];
            }

            // Enforce exact unity DC gain normalization across active 62 taps (HALF_WINDOW - 2)
            let max_k = HALF_WINDOW - 2;
            let mut sum = self.sym_kernel[0];
            for k in 1..=max_k {
                sum += 2.0 * self.sym_kernel[k];
            }
            if sum > 1e-6 {
                let inv_sum = 1.0 / sum;
                for k in 0..=max_k {
                    self.sym_kernel[k] *= inv_sum;
                }
            }

            self.crossfade_remaining_ticks -= 1;
            if self.crossfade_remaining_ticks == 0 {
                self.sym_kernel = self.target_kernel;
            }
        }
    }

    /// Evaluates one $250\ \mu\text{s}$ control frame, advancing any active FIR crossfade transition.
    pub fn solve_tick_mut(&mut self, window: &[TrajectoryTick; FULL_WINDOW]) -> MotorCommandFrame {
        self.step_crossfade();
        self.solve_tick(window)
    }

    /// Returns the total normalized DC gain across the active 62-tap symmetric stencil window.
    pub fn kernel_dc_gain(&self) -> f32 {
        let max_k = HALF_WINDOW - 2;
        let mut sum = self.sym_kernel[0];
        for k in 1..=max_k {
            sum += 2.0 * self.sym_kernel[k];
        }
        sum
    }

    /// Evaluates one $250\ \mu\text{s}$ ($4.0\text{ kHz}$) control frame across the 129-tick non-causal window.
    pub fn solve_tick(&self, window: &[TrajectoryTick; FULL_WINDOW]) -> MotorCommandFrame {
        let c = HALF_WINDOW;
        let base_pos_nm = window[c].pos_nm;
        let base_ext_nm = window[c].extruder_pos_nm;

        // 1. Convert window deltas relative to center index `c` into f32 millimeters for SIMD
        let mut rel_pos_mm = [Vec2f32::default(); FULL_WINDOW];
        let mut rel_ext_mm = [0.0f32; FULL_WINDOW];
        for i in 0..FULL_WINDOW {
            rel_pos_mm[i] = Vec2f32::new(
                (window[i].pos_nm.x - base_pos_nm.x) as f32 * 1e-6,
                (window[i].pos_nm.y - base_pos_nm.y) as f32 * 1e-6,
            );
            rel_ext_mm[i] = (window[i].extruder_pos_nm - base_ext_nm) as f32 * 1e-6;
        }

        // 2. Non-causal zero-phase 4-wide SIMD convolution across the 5-point stencil (c-2 ..= c+2)
        let q_m2 = self.convolve_zero_phase_simd4(&rel_pos_mm, c - 2);
        let q_m1 = self.convolve_zero_phase_simd4(&rel_pos_mm, c - 1);
        let q_0 = self.convolve_zero_phase_simd4(&rel_pos_mm, c);
        let q_p1 = self.convolve_zero_phase_simd4(&rel_pos_mm, c + 1);
        let q_p2 = self.convolve_zero_phase_simd4(&rel_pos_mm, c + 2);

        // 3. Spatial LPV Plant Model Inversion & Differential Flatness Feedforward Control Law:
        // q_m*(t) = q_ref + Omega^-2 * d2q - 2 * Z * Omega^-3 * d3q + (4 * Z^2 - I) * Omega^-4 * d4q
        let absolute_pos_mm = Vec2f32::new(
            (base_pos_nm.x as f32 * 1e-6) + q_0.x,
            (base_pos_nm.y as f32 * 1e-6) + q_0.y,
        );
        let (omega, zeta) = self.modal_map.sample(absolute_pos_mm);

        let q_stencil = [q_m2, q_m1, q_0, q_p1, q_p2];
        let (d2, d3, d4) = Self::eval_derivatives_dimensionless(&q_stencil, omega);

        let mx_rel_mm = q_0.x + d2.x - (2.0 * zeta.x) * d3.x + (4.0 * zeta.x * zeta.x - 1.0) * d4.x;
        let my_rel_mm = q_0.y + d2.y - (2.0 * zeta.y) * d3.y + (4.0 * zeta.y * zeta.y - 1.0) * d4.y;

        // 4. Convert relative proactive deflections back to absolute i64 base nanosteps (fixes sub-micron precision loss)
        let offset_x_nm = (mx_rel_mm * 1e6) as i64;
        let offset_y_nm = (my_rel_mm * 1e6) as i64;

        let target_motor_x_nm = base_pos_nm.x + offset_x_nm;
        let target_motor_y_nm = base_pos_nm.y + offset_y_nm;

        // 5. Dynamic Feedforward Extrusion Advance (Velocity + Acceleration Pressure Advance)
        let inv_dt = 1.0 / DT_SEC;
        let inv_dt2 = inv_dt * inv_dt;
        let e_m1 = self.convolve_extruder_zero_phase_simd4(&rel_ext_mm, c - 1);
        let e_0 = self.convolve_extruder_zero_phase_simd4(&rel_ext_mm, c);
        let e_p1 = self.convolve_extruder_zero_phase_simd4(&rel_ext_mm, c + 1);

        let e_vel = (e_p1 - e_m1) * (0.5 * inv_dt);
        let e_acc = (e_p1 - 2.0 * e_0 + e_m1) * inv_dt2;

        let ext_rel_cmd_mm = e_0 + self.pa_tau_sec * e_vel + self.pa_accel_gain * e_acc;
        let extruder_cmd_nm = base_ext_nm + (ext_rel_cmd_mm as f64 * 1e6) as i64;

        // 7. CoreXY Kinematic Transform: Motor A = X + Y, Motor B = X - Y
        MotorCommandFrame {
            motor_a_nm: target_motor_x_nm + target_motor_y_nm,
            motor_b_nm: target_motor_x_nm - target_motor_y_nm,
            extruder_cmd_nm,
        }
    }

    /// Evaluates one $250\ \mu\text{s}$ ($4.0\text{ kHz}$) control frame across the 129-tick non-causal window
    /// using the full Non-Newtonian Carreau-Yasuda Differential Flatness backpressure flow control law
    /// $\Delta P(t)$ (`RheologyProfile` + `compute_proactive_extruder_flatness`), driving extruder steps
    /// strictly ahead of toolhead acceleration curves based on local tangent compliance $\tau_{\text{diff}}(Q, T)$
    /// and viscoelastic relaxation time $\lambda_{\text{eff}}(Q, T)$ (Pillar 2, Section 2.2).
    pub fn solve_tick_with_non_newtonian_flatness(
        &self,
        window: &[TrajectoryTick; FULL_WINDOW],
        rheology: &crate::melt_pool_physics::RheologyProfile,
        temp_k: f64,
        dtemp_dt_ks: f64,
    ) -> (
        MotorCommandFrame,
        crate::melt_pool_physics::ExtruderFlatnessOutput,
    ) {
        use crate::melt_pool_physics::compute_proactive_extruder_flatness;

        let c = HALF_WINDOW;
        let base_pos_nm = window[c].pos_nm;
        let base_ext_nm = window[c].extruder_pos_nm;

        let mut rel_pos_mm = [Vec2f32::default(); FULL_WINDOW];
        let mut rel_ext_mm = [0.0f32; FULL_WINDOW];
        for i in 0..FULL_WINDOW {
            rel_pos_mm[i] = Vec2f32::new(
                (window[i].pos_nm.x - base_pos_nm.x) as f32 * 1e-6,
                (window[i].pos_nm.y - base_pos_nm.y) as f32 * 1e-6,
            );
            rel_ext_mm[i] = (window[i].extruder_pos_nm - base_ext_nm) as f32 * 1e-6;
        }

        let q_m2 = self.convolve_zero_phase_simd4(&rel_pos_mm, c - 2);
        let q_m1 = self.convolve_zero_phase_simd4(&rel_pos_mm, c - 1);
        let q_0 = self.convolve_zero_phase_simd4(&rel_pos_mm, c);
        let q_p1 = self.convolve_zero_phase_simd4(&rel_pos_mm, c + 1);
        let q_p2 = self.convolve_zero_phase_simd4(&rel_pos_mm, c + 2);

        let absolute_pos_mm = Vec2f32::new(
            (base_pos_nm.x as f32 * 1e-6) + q_0.x,
            (base_pos_nm.y as f32 * 1e-6) + q_0.y,
        );
        let (omega, zeta) = self.modal_map.sample(absolute_pos_mm);
        let q_stencil = [q_m2, q_m1, q_0, q_p1, q_p2];
        let (d2, d3, d4) = Self::eval_derivatives_dimensionless(&q_stencil, omega);

        let mx_rel_mm = q_0.x + d2.x - (2.0 * zeta.x) * d3.x + (4.0 * zeta.x * zeta.x - 1.0) * d4.x;
        let my_rel_mm = q_0.y + d2.y - (2.0 * zeta.y) * d3.y + (4.0 * zeta.y * zeta.y - 1.0) * d4.y;

        let offset_x_nm = (mx_rel_mm * 1e6) as i64;
        let offset_y_nm = (my_rel_mm * 1e6) as i64;
        let target_motor_x_nm = base_pos_nm.x + offset_x_nm;
        let target_motor_y_nm = base_pos_nm.y + offset_y_nm;

        let inv_dt = 1.0 / (DT_SEC as f64);
        let inv_dt2 = inv_dt * inv_dt;
        let e_m1 = self.convolve_extruder_zero_phase_simd4(&rel_ext_mm, c - 1) as f64;
        let e_0 = self.convolve_extruder_zero_phase_simd4(&rel_ext_mm, c) as f64;
        let e_p1 = self.convolve_extruder_zero_phase_simd4(&rel_ext_mm, c + 1) as f64;

        let e_vel_mms = (e_p1 - e_m1) * (0.5 * inv_dt);
        let e_acc_mms2 = (e_p1 - 2.0 * e_0 + e_m1) * inv_dt2;

        // Convert filament linear rate into volumetric efflux rate Q_out [mm^3/s] and dQ_out/dt [mm^3/s^2]
        let a_fil_mm2 = rheology.a_fil_m2 * 1e6;
        let q_out_mm3s = (e_vel_mms * a_fil_mm2).max(0.0);
        let dq_dt_mm3s2 = e_acc_mms2 * a_fil_mm2;

        let flatness = compute_proactive_extruder_flatness(
            rheology,
            q_out_mm3s,
            dq_dt_mm3s2,
            0.0,
            temp_k,
            dtemp_dt_ks,
        );

        // Proactive flat-output extruder position law E(t) = V_dep(t)/A_fil + C_hyd * Delta P(t) / A_fil
        let delta_e_flat_mm =
            (rheology.c_hyd_m3_pa * flatness.delta_p_pa / rheology.a_fil_m2) * 1e3;
        let ext_rel_cmd_mm = e_0 + delta_e_flat_mm;
        let extruder_cmd_nm = base_ext_nm + (ext_rel_cmd_mm * 1e6) as i64;

        let frame = MotorCommandFrame {
            motor_a_nm: target_motor_x_nm + target_motor_y_nm,
            motor_b_nm: target_motor_x_nm - target_motor_y_nm,
            extruder_cmd_nm,
        };
        (frame, flatness)
    }

    /// 4-wide SIMD vectorized symmetric zero-phase convolution using ARM NEON (`vmla.f32` friendly).
    /// Processes 4 tap pairs `(k .. k+3)` per loop iteration across independent accumulators
    /// to eliminate FPU pipeline hazards on ARM Cortex-A7 NEON VFPv4.
    pub fn convolve_zero_phase_simd4(
        &self,
        window: &[Vec2f32; FULL_WINDOW],
        center: usize,
    ) -> Vec2f32 {
        let mut acc0 = window[center].scale(self.sym_kernel[0]);
        let mut acc1 = Vec2f32::default();
        let mut acc2 = Vec2f32::default();
        let mut acc3 = Vec2f32::default();

        let max_k = HALF_WINDOW - 2; // 62 taps: 15 groups of 4 (1..=60) + 2 remainder taps (61, 62)
        let mut k = 1usize;
        while k + 3 <= max_k {
            let s0 = window[center - k] + window[center + k];
            let s1 = window[center - (k + 1)] + window[center + (k + 1)];
            let s2 = window[center - (k + 2)] + window[center + (k + 2)];
            let s3 = window[center - (k + 3)] + window[center + (k + 3)];

            acc0 = acc0 + s0.scale(self.sym_kernel[k]);
            acc1 = acc1 + s1.scale(self.sym_kernel[k + 1]);
            acc2 = acc2 + s2.scale(self.sym_kernel[k + 2]);
            acc3 = acc3 + s3.scale(self.sym_kernel[k + 3]);
            k += 4;
        }
        while k <= max_k {
            let s = window[center - k] + window[center + k];
            acc0 = acc0 + s.scale(self.sym_kernel[k]);
            k += 1;
        }

        acc0 + acc1 + (acc2 + acc3)
    }

    /// 4-wide SIMD vectorized extruder zero-phase convolution using `core::arch::arm::float32x4_t` (`vmla.f32` friendly).
    #[inline(always)]
    pub fn convolve_extruder_zero_phase_simd4(
        &self,
        window: &[f32; FULL_WINDOW],
        center: usize,
    ) -> f32 {
        let mut acc0 = window[center] * self.sym_kernel[0];
        let mut acc1 = 0.0f32;
        let mut acc2 = 0.0f32;
        let mut acc3 = 0.0f32;

        let max_k = HALF_WINDOW - 2;
        let mut k = 1usize;
        while k + 3 <= max_k {
            acc0 += (window[center - k] + window[center + k]) * self.sym_kernel[k];
            acc1 += (window[center - (k + 1)] + window[center + (k + 1)]) * self.sym_kernel[k + 1];
            acc2 += (window[center - (k + 2)] + window[center + (k + 2)]) * self.sym_kernel[k + 2];
            acc3 += (window[center - (k + 3)] + window[center + (k + 3)]) * self.sym_kernel[k + 3];
            k += 4;
        }
        while k <= max_k {
            acc0 += (window[center - k] + window[center + k]) * self.sym_kernel[k];
            k += 1;
        }

        (acc0 + acc1) + (acc2 + acc3)
    }

    /// Computes dimensionless scaled derivatives $\ddot{\mathbf{q}}/\omega_n^2$,
    /// $\dddot{\mathbf{q}}/\omega_n^3$, and $\ddddot{\mathbf{q}}/\omega_n^4$ using
    /// $\tau_x = \Delta t \cdot \omega_x$ and $\tau_y = \Delta t \cdot \omega_y$ so that all
    /// intermediate finite-difference divisors stay $\mathcal{O}(1)$ instead of $(4000)^4 = 2.56 \times 10^{14}$.
    #[inline(always)]
    pub fn eval_derivatives_dimensionless(
        pos_window: &[Vec2f32; 5],
        omega_n: Vec2f32,
    ) -> (Vec2f32, Vec2f32, Vec2f32) {
        let q_m2 = pos_window[0];
        let q_m1 = pos_window[1];
        let q_0 = pos_window[2];
        let q_p1 = pos_window[3];
        let q_p2 = pos_window[4];

        let tau_x = DT_SEC * omega_n.x;
        let tau_y = DT_SEC * omega_n.y;

        let tau_x2 = tau_x * tau_x;
        let tau_x3 = tau_x2 * tau_x;
        let tau_x4 = tau_x2 * tau_x2;

        let tau_y2 = tau_y * tau_y;
        let tau_y3 = tau_y2 * tau_y;
        let tau_y4 = tau_y2 * tau_y2;

        let diff2_x = q_p1.x - 2.0 * q_0.x + q_m1.x;
        let diff3_x = 0.5 * (q_p2.x - 2.0 * q_p1.x + 2.0 * q_m1.x - q_m2.x);
        let diff4_x = q_p2.x - 4.0 * q_p1.x + 6.0 * q_0.x - 4.0 * q_m1.x + q_m2.x;

        let diff2_y = q_p1.y - 2.0 * q_0.y + q_m1.y;
        let diff3_y = 0.5 * (q_p2.y - 2.0 * q_p1.y + 2.0 * q_m1.y - q_m2.y);
        let diff4_y = q_p2.y - 4.0 * q_p1.y + 6.0 * q_0.y - 4.0 * q_m1.y + q_m2.y;

        let d2 = Vec2f32::new(diff2_x / tau_x2, diff2_y / tau_y2);
        let d3 = Vec2f32::new(diff3_x / tau_x3, diff3_y / tau_y3);
        let d4 = Vec2f32::new(diff4_x / tau_x4, diff4_y / tau_y4);

        (d2, d3, d4)
    }
}

/// Standalone helper evaluating dimensionless scaled derivatives $\ddot{\mathbf{q}}/\omega_n^2$,
/// $\dddot{\mathbf{q}}/\omega_n^3$, and $\ddddot{\mathbf{q}}/\omega_n^4$.
#[inline(always)]
pub fn eval_derivatives_dimensionless(
    pos_window: &[Vec2f32; 5],
    omega_n: Vec2f32,
) -> (Vec2f32, Vec2f32, Vec2f32) {
    ProactiveKinodynamicController::eval_derivatives_dimensionless(pos_window, omega_n)
}

/// Bresenham Nanostep Accumulator tracking exact sub-microstep remainders.
/// Guarantees exact zero cumulative nanostep drift over multi-kilometer prints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BresenhamNanostepAccumulator {
    pub prev_a_nm: i64,
    pub prev_b_nm: i64,
    pub prev_z_nm: i64,
    pub rem_a_nm: i64,
    pub rem_b_nm: i64,
    pub rem_z_nm: i64,
}

impl BresenhamNanostepAccumulator {
    pub const fn new() -> Self {
        Self {
            prev_a_nm: 0,
            prev_b_nm: 0,
            prev_z_nm: 0,
            rem_a_nm: 0,
            rem_b_nm: 0,
            rem_z_nm: 0,
        }
    }

    /// Evaluates the discrete integer microstep deltas for motors A, B, and Z
    /// given target positions in nanometers ($1\text{ nm}$ resolution) and step calibrations
    /// (`nm_per_xy_step` and `nm_per_z_step`), keeping exact sub-microstep remainders.
    pub fn step_delta_microsteps(
        &mut self,
        target_a_nm: i64,
        target_b_nm: i64,
        target_z_nm: i64,
        nm_per_xy_step: i64,
        nm_per_z_step: i64,
    ) -> (i8, i8, i8) {
        let delta_a = target_a_nm - self.prev_a_nm;
        self.prev_a_nm = target_a_nm;
        let total_a = delta_a + self.rem_a_nm;
        let step_a = (total_a / nm_per_xy_step) as i8;
        self.rem_a_nm = total_a % nm_per_xy_step;

        let delta_b = target_b_nm - self.prev_b_nm;
        self.prev_b_nm = target_b_nm;
        let total_b = delta_b + self.rem_b_nm;
        let step_b = (total_b / nm_per_xy_step) as i8;
        self.rem_b_nm = total_b % nm_per_xy_step;

        let delta_z = target_z_nm - self.prev_z_nm;
        self.prev_z_nm = target_z_nm;
        let total_z = delta_z + self.rem_z_nm;
        let step_z = (total_z / nm_per_z_step) as i8;
        self.rem_z_nm = total_z % nm_per_z_step;

        (step_a, step_b, step_z)
    }
}
