//! Automated Input Shaper Calibration, Modal Selection & Glitch-Free FIR Hot-Swap.
//!
//! Evaluates analytical input shapers (ZV, ZVD, MZV, EI, 2HUMP_EI, 3HUMP_EI) against
//! accelerometer-measured resonance modes $(f_n, \zeta)$ by computing:
//! 1. Exact analytical residual vibration $V(f)$ across the resonance mode:
//!    $$V(f) = e^{-\zeta \omega t_N} \sqrt{\left(\sum_{i} A_i e^{\zeta \omega t_i} \cos(\omega_d t_i)\right)^2 + \left(\sum_{i} A_i e^{\zeta \omega t_i} \sin(\omega_d t_i)\right)^2}$$
//! 2. Kinodynamic smoothing metric (shaper duration $t_N \implies$ maximum acceleration before $0.1\text{ mm}$ corner rounding).
//! 3. Combined cost function to select the optimal vibration/smoothing trade-off.
//! 4. Glitch-free linear crossfading FIR hot-swap for real-time 4 kHz motion controllers.

use crate::input_shaper_bank::{
    compute_shaper_impulses, synthesize_62tap_fir_from_shaper, ShaperAlgorithm, ShaperImpulseSet,
    CENTER_TAP, FIR_TAP_COUNT,
};
use crate::proactive_controller::{ProactiveKinodynamicController, HALF_WINDOW};
use vectra_core::math::{abs_f32, cos_f32, exp_f32, sin_f32, sqrt_f32, TAU};

/// Number of candidate algorithms in the input shaper bank.
pub const CANDIDATE_ALGO_COUNT: usize = 6;

/// Candidate algorithms evaluated during auto-tuning.
pub const ALL_SHAPER_ALGORITHMS: [ShaperAlgorithm; CANDIDATE_ALGO_COUNT] = [
    ShaperAlgorithm::ZeroVibration,
    ShaperAlgorithm::ZeroVibrationDerivative,
    ShaperAlgorithm::ModifiedZV,
    ShaperAlgorithm::ExtraInsensitive,
    ShaperAlgorithm::TwoHumpEI,
    ShaperAlgorithm::ThreeHumpEI,
];

/// Detailed evaluation report for a single candidate input shaper algorithm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShaperCandidate {
    pub algorithm: ShaperAlgorithm,
    /// Mode-integrated residual vibration (fraction of unshaped vibration, e.g. 0.02 = 2%).
    pub residual_vibration: f32,
    /// Residual vibration evaluated strictly at the center natural frequency $f_n$.
    pub residual_vibration_at_fn: f32,
    /// Total shaper duration $t_N$ in seconds.
    pub duration_sec: f32,
    /// Estimated corner smoothing in millimeters at the machine's configured `max_accel`.
    pub smoothing_mm: f32,
    /// Maximum allowable acceleration in $\text{mm/s}^2$ before corner smoothing exceeds $0.10\text{ mm}$.
    pub max_accel_for_01mm: f32,
    /// Recommended acceleration limit: $\min(\text{max\_accel\_for\_01mm}, \text{configured\_max\_accel})$.
    pub recommended_max_accel: f32,
    /// Combined optimization cost score (lower is better).
    pub score: f32,
}

/// Result of automated shaper selection, including the best algorithm, recommended kinematics,
/// synthesized 62-tap zero-phase FIR kernel, and symmetric half-window kernel for kinodynamic hot-swapping.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShaperSelection {
    pub best_algorithm: ShaperAlgorithm,
    pub best_score: f32,
    pub recommended_max_accel: f32,
    pub residual_vibration: f32,
    pub shaper_duration_sec: f32,
    pub smoothing_mm: f32,
    pub fir_kernel_62: [f32; FIR_TAP_COUNT],
    pub sym_kernel: [f32; HALF_WINDOW + 1],
    pub candidates: [ShaperCandidate; CANDIDATE_ALGO_COUNT],
}

impl ShaperSelection {
    /// Applies this selected shaper kernel to a proactive kinodynamic controller via glitch-free
    /// linear crossfading over `crossfade_ticks` (at $4.0\text{ kHz}$, $64\text{ ticks} = 16.0\text{ ms}$).
    pub fn apply_to_controller(
        &self,
        ctrl: &mut ProactiveKinodynamicController,
        crossfade_ticks: usize,
    ) {
        ctrl.start_kernel_crossfade(self.sym_kernel, crossfade_ticks);
    }
}

/// Automated resonance modal analyzer and input shaper tuner.
pub struct ShaperAutotuner;

impl ShaperAutotuner {
    /// Evaluates all shaper algorithms for a measured resonance mode $(f_n, \zeta)$ and returns
    /// the optimal shaper configuration with synthesized FIR filter taps.
    ///
    /// - `fn_hz`: Measured natural frequency in Hertz (typically $20\text{ Hz} .. 120\text{ Hz}$).
    /// - `zeta`: Measured modal damping ratio (typically $0.02 .. 0.15$).
    /// - `max_accel`: Configured machine maximum acceleration in $\text{mm/s}^2$ (e.g. $10000.0\text{ mm/s}^2$).
    pub fn select(fn_hz: f32, zeta: f32, max_accel: f32) -> ShaperSelection {
        let fn_safe = fn_hz.clamp(5.0, 300.0);
        let zeta_safe = zeta.clamp(0.001, 0.50);
        let max_accel_safe = max_accel.max(100.0);

        let mut candidate_reports = [ShaperCandidate {
            algorithm: ShaperAlgorithm::ZeroVibration,
            residual_vibration: 0.0,
            residual_vibration_at_fn: 0.0,
            duration_sec: 0.0,
            smoothing_mm: 0.0,
            max_accel_for_01mm: 0.0,
            recommended_max_accel: 0.0,
            score: f32::MAX,
        }; CANDIDATE_ALGO_COUNT];

        let mut best_idx = 0usize;
        let mut best_score = f32::MAX;

        for (idx, &algo) in ALL_SHAPER_ALGORITHMS.iter().enumerate() {
            let impulses = compute_shaper_impulses(algo, fn_safe, zeta_safe);
            let duration_sec = impulses.impulses[impulses.count - 1].time_sec;

            // 1. Exact residual vibration at center frequency fn
            let v_fn = compute_residual_vibration(&impulses, fn_safe, zeta_safe);

            // 2. Mode-integrated residual vibration over the modal half-power bandwidth
            let v_mode = evaluate_mode_residual_vibration(&impulses, fn_safe, zeta_safe);

            // 3. Smoothing metric: S ~= 1/8 * a * t_N^2
            // Acceleration before smoothing reaches 0.10 mm: a_01 = 0.8 / t_N^2
            let dur_sq = duration_sec * duration_sec;
            let max_accel_for_01mm = if dur_sq > 1e-8 {
                0.8 / dur_sq
            } else {
                max_accel_safe
            };
            let recommended_max_accel = max_accel_for_01mm.min(max_accel_safe);
            let smoothing_mm = 0.125 * max_accel_safe * dur_sq;

            // 4. Combined optimization score:
            // Favors low residual vibration (primary) and low corner smoothing (secondary).
            // Normalizes smoothing penalty relative to the 0.10 mm threshold.
            let smoothing_penalty = (smoothing_mm / 0.10).max(0.0);
            // Residual vibration weight is dominant; shaper duration/smoothing acts as regularizer
            let score = v_mode * 100.0 + smoothing_penalty * 0.8;

            candidate_reports[idx] = ShaperCandidate {
                algorithm: algo,
                residual_vibration: v_mode,
                residual_vibration_at_fn: v_fn,
                duration_sec,
                smoothing_mm,
                max_accel_for_01mm,
                recommended_max_accel,
                score,
            };

            if score < best_score {
                best_score = score;
                best_idx = idx;
            }
        }

        let best_candidate = candidate_reports[best_idx];
        let fir_kernel_62 = synthesize_62tap_fir_from_shaper(
            best_candidate.algorithm,
            fn_safe,
            zeta_safe,
        );
        let sym_kernel = fir_62_to_symmetric_kernel(&fir_kernel_62);

        ShaperSelection {
            best_algorithm: best_candidate.algorithm,
            best_score: best_candidate.score,
            recommended_max_accel: best_candidate.recommended_max_accel,
            residual_vibration: best_candidate.residual_vibration,
            shaper_duration_sec: best_candidate.duration_sec,
            smoothing_mm: best_candidate.smoothing_mm,
            fir_kernel_62,
            sym_kernel,
            candidates: candidate_reports,
        }
    }
}

/// Computes the exact analytical residual vibration $V(f)$ of an impulse sequence
/// against a mode $(f, \zeta)$:
/// $$V(f) = e^{-\zeta \omega t_N} \sqrt{\left(\sum_{i} A_i e^{\zeta \omega t_i} \cos(\omega_d t_i)\right)^2 + \left(\sum_{i} A_i e^{\zeta \omega t_i} \sin(\omega_d t_i)\right)^2}$$
pub fn compute_residual_vibration(
    impulses: &ShaperImpulseSet,
    eval_freq_hz: f32,
    mode_zeta: f32,
) -> f32 {
    if impulses.count == 0 || eval_freq_hz <= 0.0 {
        return 1.0;
    }

    let w = TAU * eval_freq_hz;
    let zeta_safe = mode_zeta.clamp(0.0, 0.99);
    let wd = w * sqrt_f32((1.0 - zeta_safe * zeta_safe).max(1e-4));
    let tn = impulses.impulses[impulses.count - 1].time_sec;

    let mut sum_c = 0.0f32;
    let mut sum_s = 0.0f32;

    for i in 0..impulses.count {
        let a_i = impulses.impulses[i].amplitude;
        let t_i = impulses.impulses[i].time_sec;
        let exp_term = exp_f32(zeta_safe * w * t_i);
        let phase = wd * t_i;
        sum_c += a_i * exp_term * cos_f32(phase);
        sum_s += a_i * exp_term * sin_f32(phase);
    }

    let decay = exp_f32(-zeta_safe * w * tn);
    decay * sqrt_f32(sum_c * sum_c + sum_s * sum_s)
}

/// Evaluates mode-weighted residual vibration across the resonance half-power bandwidth
/// $[f_n(1 - 1.5\zeta), f_n(1 + 1.5\zeta)]$ using a 7-point Gaussian-like quadrature.
pub fn evaluate_mode_residual_vibration(
    impulses: &ShaperImpulseSet,
    fn_hz: f32,
    zeta: f32,
) -> f32 {
    let offsets: [f32; 7] = [-1.5, -1.0, -0.5, 0.0, 0.5, 1.0, 1.5];
    let weights: [f32; 7] = [0.08, 0.14, 0.20, 0.24, 0.20, 0.14, 0.08];

    let mut total_v = 0.0f32;
    let mut total_weight = 0.0f32;

    for i in 0..7 {
        let f_eval = fn_hz * (1.0 + offsets[i] * zeta);
        if f_eval > 1.0 {
            let v = compute_residual_vibration(impulses, f_eval, zeta);
            total_v += v * weights[i];
            total_weight += weights[i];
        }
    }

    if total_weight > 1e-5 {
        total_v / total_weight
    } else {
        compute_residual_vibration(impulses, fn_hz, zeta)
    }
}

/// Converts a 62-tap centered zero-phase FIR kernel (taps 0..61, center 31) into the
/// 65-element symmetric half-window kernel `[f32; HALF_WINDOW + 1]` used by
/// `ProactiveKinodynamicController`, guaranteeing exact unity DC gain.
pub fn fir_62_to_symmetric_kernel(fir: &[f32; FIR_TAP_COUNT]) -> [f32; HALF_WINDOW + 1] {
    let mut sym = [0.0f32; HALF_WINDOW + 1];
    sym[0] = fir[CENTER_TAP];

    for k in 1..=30 {
        sym[k] = 0.5 * (fir[CENTER_TAP - k] + fir[CENTER_TAP + k]);
    }
    sym[31] = fir[0]; // tap 0 is 31 samples away from center tap 31

    let max_k = HALF_WINDOW - 2; // 62
    let mut sum = sym[0];
    for k in 1..=max_k {
        sum += 2.0 * sym[k];
    }

    if abs_f32(sum) > 1e-6 {
        let inv = 1.0 / sum;
        for k in 0..=max_k {
            sym[k] *= inv;
        }
    }

    sym
}
