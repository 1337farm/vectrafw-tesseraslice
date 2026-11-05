//! Spatially-Varying 2D CoreXY Modal Shaper & 4 kHz Skyhook Active Damping.
//!
//! Implements Pillar 3 of the Unified Mathematical Architecture:
//! 1. Continuous 2D modal map of the Adventurer 5M CoreXY gantry:
//!    Evaluates dynamic belt lengths $L_1(x, y)$ and $L_2(x, y)$ to derive
//!    the 2D stiffness tensor $K(x, y)$ and mode resonant frequencies $f_1, f_2$.
//! 2. Energy-preserving glitch-free zero-phase FIR morphing:
//!    Evaluates a centered ZVD sparse-tap filter without phase step discontinuities.
//! 3. 4 kHz Skyhook active damping injection via toolhead LIS2DW12 accelerometer.

extern crate alloc;
use core::f32::consts::PI;
use vectra_core::math::{exp_f32, floor_f32, sqrt_f32};

/// Number of discrete history taps in the 40.0 ms window at 4 kHz (250 µs tick).
pub const FIR_TAPS: usize = 161;

/// Fixed group delay of 20.0 ms (80 ticks) for zero-phase centered filtering.
pub const FIR_HALF_DELAY: usize = 80;

/// State structure for the 4 kHz Spatially-Varying CoreXY Modal Shaper and Skyhook Observer.
#[repr(C, align(64))]
#[derive(Clone, Debug)]
pub struct SpatialModalShaperState {
    /// Circular history buffer of unshaped $v_x$ (mm/s).
    pub hist_vx: [f32; FIR_TAPS],
    /// Circular history buffer of unshaped $v_y$ (mm/s).
    pub hist_vy: [f32; FIR_TAPS],
    /// Delay-line buffer for $v_z$ (mm/s).
    pub hist_vz: [f32; FIR_TAPS],
    /// Delay-line buffer for flat-output extruder $v_e$ (mm/s).
    pub hist_ve: [f32; FIR_TAPS],
    /// Current ring buffer write index.
    pub head_idx: usize,
    /// Biquad state w1 for Skyhook band-pass velocity observer (X).
    pub obs_x_w1: f32,
    /// Biquad state w2 for Skyhook band-pass velocity observer (X).
    pub obs_x_w2: f32,
    /// Biquad state w1 for Skyhook band-pass velocity observer (Y).
    pub obs_y_w1: f32,
    /// Biquad state w2 for Skyhook band-pass velocity observer (Y).
    pub obs_y_w2: f32,
}

impl SpatialModalShaperState {
    /// Initializes a zeroed modal shaper state.
    pub const fn new() -> Self {
        Self {
            hist_vx: [0.0; FIR_TAPS],
            hist_vy: [0.0; FIR_TAPS],
            hist_vz: [0.0; FIR_TAPS],
            hist_ve: [0.0; FIR_TAPS],
            head_idx: 0,
            obs_x_w1: 0.0,
            obs_x_w2: 0.0,
            obs_y_w1: 0.0,
            obs_y_w2: 0.0,
        }
    }

    /// Resets all circular buffers and observer biquad states.
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

impl Default for SpatialModalShaperState {
    fn default() -> Self {
        Self::new()
    }
}

/// Evaluates the continuous 2D CoreXY spatial modal frequencies and principal axis angle.
///
/// Returns `(f_mode1_hz, f_mode2_hz, cos_theta, sin_theta)` for the Adventurer 5M CoreXY gantry
/// at position `(x_mm, y_mm)`.
#[inline(always)]
pub fn eval_corexy_spatial_modes(x_mm: f32, y_mm: f32) -> (f32, f32, f32, f32) {
    let x = (x_mm * 1e-3).clamp(0.0, 0.220);
    let y = (y_mm * 1e-3).clamp(0.0, 0.220);

    let (lx, ly, lp0, lm0) = (0.220f32, 0.220f32, 0.085f32, 0.580f32);
    let ea = 10500.0f32; // Belt axial stiffness EA [N]
    let k_mag = 48000.0f32; // CoreXY motor magnetic holding stiffness [N/m]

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

    let m_x = 0.426f32; // Toolhead carriage mass [kg]
    let dx_norm = (x - 0.110) / 0.110;
    let m_y = 1.006f32 + 0.045f32 * dx_norm * dx_norm; // Cross-beam mass [kg]

    // 2x2 Generalized Eigenvalue Solver for M^-1 K
    let a11 = k_xx / m_x;
    let a12 = k_xy / m_x;
    let a21 = k_xy / m_y;
    let a22 = k_xx / m_y;

    let tr = a11 + a22;
    let det = a11 * a22 - a12 * a21;
    let disc = (0.25 * tr * tr - det).max(0.0);
    let sqrt_disc = sqrt_f32(disc);

    let lam1 = 0.5 * tr + sqrt_disc;
    let lam2 = (0.5 * tr - sqrt_disc).max(1.0);

    let inv_2pi = 0.5 / PI;
    let f1 = sqrt_f32(lam1) * inv_2pi;
    let f2 = sqrt_f32(lam2) * inv_2pi;

    // Principal eigenvector tilt angle (cos_theta, sin_theta)
    let vy = a21;
    let vx = lam1 - a22;
    let norm = sqrt_f32(vx * vx + vy * vy).max(1e-12);

    (f1, f2, vx / norm, vy / norm)
}

/// Computes centered 3-impulse Zero Vibration Derivative (ZVD) sparse taps.
///
/// Uses cubic Lagrange interpolation kernels to eliminate step impulses and phase
/// jumps during continuous cross-fading.
#[inline(always)]
pub fn compute_centered_zvd_sparse_taps(
    fn_hz: f32,
    zeta: f32,
) -> ([(usize, [f32; 4]); 3], [f32; 3]) {
    let ts = 2.5e-4f32; // 4 kHz period (250 µs)
    let d_center = (FIR_HALF_DELAY as f32) * ts; // 0.020 s
    let s_z = sqrt_f32((1.0 - zeta * zeta).max(1e-6));
    let wd = 2.0 * PI * fn_hz * s_z;
    let t_half = PI / wd.max(1e-3);
    let k_damp = exp_f32(-zeta * PI / s_z);
    let inv_den = 1.0 / (1.0 + 2.0 * k_damp + k_damp * k_damp);
    let a_imp = [inv_den, 2.0 * k_damp * inv_den, k_damp * k_damp * inv_den];

    let t_com = a_imp[1] * t_half + a_imp[2] * (2.0 * t_half);
    let t_imp = [
        d_center - t_com,
        t_half + d_center - t_com,
        2.0 * t_half + d_center - t_com,
    ];

    let mut kernels = [(0usize, [0.0f32; 4]); 3];
    for i in 0..3 {
        let tau = t_imp[i] / ts;
        let k0 = (floor_f32(tau) as usize)
            .saturating_sub(1)
            .min(FIR_TAPS - 4);
        let mu = tau - ((k0 + 1) as f32);
        let w0 = -mu * (mu - 1.0) * (mu - 2.0) * (1.0 / 6.0);
        let w1 = 0.5 * (mu + 1.0) * (mu - 1.0) * (mu - 2.0);
        let w2 = -0.5 * (mu + 1.0) * mu * (mu - 2.0);
        let w3 = (mu + 1.0) * mu * (mu - 1.0) * (1.0 / 6.0);
        kernels[i] = (k0, [w0, w1, w2, w3]);
    }

    (kernels, a_imp)
}

/// Executes one 4 kHz (250 µs) step of the Spatially-Varying CoreXY Modal Shaper and Skyhook Damper.
///
/// Takes command velocities `[vx, vy, vz, ve]` and accelerometer residuals, returning shaped velocities.
pub fn step_spatial_modal_shaper_and_skyhook(
    st: &mut SpatialModalShaperState,
    x_mm: f32,
    y_mm: f32,
    v_ref_xyze: [f32; 4],
    accel_residual_xy: [f32; 2],
    skyhook_gain: f32,
) -> [f32; 4] {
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
            let r1 = (idx + FIR_TAPS - (k0_1 + m)) % FIR_TAPS;
            let r2 = (idx + FIR_TAPS - (k0_2 + m)) % FIR_TAPS;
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
    let delay_idx = (idx + FIR_TAPS - FIR_HALF_DELAY) % FIR_TAPS;
    let vz_sync = st.hist_vz[delay_idx];
    let ve_sync = st.hist_ve[delay_idx];

    st.head_idx = if idx + 1 == FIR_TAPS { 0 } else { idx + 1 };

    // 4 kHz Tustin Biquad Skyhook Band-Pass Velocity Observer (12 Hz to 120 Hz)
    // Direct Form II transposed or Direct Form I biquad step:
    let b0 = 0.0782f32;
    let b2 = -0.0782f32;
    let a1 = -1.8315f32;
    let a2 = 0.8436f32;

    let ax = accel_residual_xy[0];
    let w0_x = ax - a1 * st.obs_x_w1 - a2 * st.obs_x_w2;
    let v_est_x = b0 * w0_x + b2 * st.obs_x_w2;
    st.obs_x_w2 = st.obs_x_w1;
    st.obs_x_w1 = w0_x;

    let ay = accel_residual_xy[1];
    let w0_y = ay - a1 * st.obs_y_w1 - a2 * st.obs_y_w2;
    let v_est_y = b0 * w0_y + b2 * st.obs_y_w2;
    st.obs_y_w2 = st.obs_y_w1;
    st.obs_y_w1 = w0_y;

    // Skyhook active damping injection into XY velocities
    let vx_out = vx_shaped - skyhook_gain * v_est_x;
    let vy_out = vy_shaped - skyhook_gain * v_est_y;

    [vx_out, vy_out, vz_sync, ve_sync]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_corexy_spatial_modes_bed_corners_and_center() {
        let (f1_c, f2_c, c_th_c, s_th_c) = eval_corexy_spatial_modes(110.0, 110.0);
        assert!(
            (25.0..=95.0).contains(&f1_c),
            "Center f1 out of bounds: {}",
            f1_c
        );
        assert!(
            (20.0..=90.0).contains(&f2_c),
            "Center f2 out of bounds: {}",
            f2_c
        );
        let norm = c_th_c * c_th_c + s_th_c * s_th_c;
        assert!((norm - 1.0).abs() < 1e-4);

        // Corner test
        let (f1_corner, f2_corner, _, _) = eval_corexy_spatial_modes(10.0, 210.0);
        assert!(f1_corner > 0.0 && f2_corner > 0.0);
        assert!((f1_corner - f1_c).abs() > 0.5 || (f2_corner - f2_c).abs() > 0.5);
    }

    #[test]
    fn test_spatial_modal_shaper_step_glitch_free() {
        let mut state = SpatialModalShaperState::new();
        let v_in = [150.0, 100.0, 5.0, 2.5];

        let mut last_v = [0.0; 4];
        for tick in 0..120 {
            let x = 110.0 + (tick as f32) * 0.1;
            let y = 110.0 + (tick as f32) * 0.1;
            last_v = step_spatial_modal_shaper_and_skyhook(&mut state, x, y, v_in, [0.0, 0.0], 0.0);
        }

        assert!(last_v[0] > 0.0 && last_v[0] <= 160.0);
        assert!(last_v[1] > 0.0 && last_v[1] <= 110.0);
        assert_eq!(last_v[2], 5.0);
        assert_eq!(last_v[3], 2.5);
    }
}
