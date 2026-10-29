//! Automated LIS2DW12 MEMS Accelerometer Input Shaper Resonance Sweep & Modal Analyzer.
//!
//! Provides bare-metal `#![no_std]` automated resonance characterization for the
//! Flashforge Adventurer 5M CoreXY toolhead carriage:
//! - Linear sine-chirp excitation generation ($1.0\text{ Hz}$ to $133.0\text{ Hz}$ at $1.0\text{ Hz/s}$)
//!   using `vectra_core::math::sin_f32`.
//! - Discrete Goertzel spectral power evaluation across `LIS2DW12` $3.2\text{ kHz}$ ODR acceleration buffers
//!   using `vectra_core::math::cos_f32`.
//! - Peak natural frequency ($f_n$) and modal damping ratio ($\zeta = \frac{\Delta f_{-3\text{dB}}}{2 f_n}$)
//!   extraction from the half-power bandwidth.

use core::f32::consts::PI;
use vectra_core::math::{cos_f32, sin_f32};

/// Starting frequency of the automated resonance sweep in Hertz ($1.0\text{ Hz}$).
pub const CHIRP_START_FREQ_HZ: f32 = 1.0;
/// Ending frequency of the automated resonance sweep in Hertz ($133.0\text{ Hz}$).
pub const CHIRP_END_FREQ_HZ: f32 = 133.0;
/// Rate of frequency increase in Hertz per second ($1.0\text{ Hz/s}$).
pub const CHIRP_RATE_HZ_PER_SEC: f32 = 1.0;
/// Total sweep duration in seconds ($132.0\text{ s}$).
pub const CHIRP_DURATION_SEC: f32 =
    (CHIRP_END_FREQ_HZ - CHIRP_START_FREQ_HZ) / CHIRP_RATE_HZ_PER_SEC;

/// Default peak excitation acceleration amplitude ($1500.0\text{ mm/s}^2$).
pub const DEFAULT_EXCITATION_ACCEL_MMS2: f32 = 1500.0;
/// Nominal sampling rate of the `LIS2DW12` accelerometer ($3200\text{ Hz}$).
pub const LIS2DW12_ODR_HZ: f32 = 3200.0;
/// Maximum number of 1 Hz frequency bins in an analysis window.
pub const MAX_SWEEP_FREQ_BINS: usize = 256;

/// Motion axis under resonance excitation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SweepAxis {
    /// Toolhead X-Axis (CoreXY A+B in-phase).
    X,
    /// Toolhead Y-Axis (CoreXY A-B differential).
    Y,
}

/// Automated Input Shaper Calibration & Resonance Sweep Analyzer.
#[derive(Clone, Copy, Debug)]
pub struct ResonanceSweepAnalyzer {
    pub start_freq_hz: f32,
    pub end_freq_hz: f32,
    pub chirp_rate_hz_s: f32,
    pub amplitude_mms2: f32,
    pub sweep_axis: SweepAxis,
}

impl ResonanceSweepAnalyzer {
    /// Creates a new resonance sweep analyzer configured for the $1.0\text{ Hz} .. 133.0\text{ Hz}$ sweep.
    pub const fn new() -> Self {
        Self {
            start_freq_hz: CHIRP_START_FREQ_HZ,
            end_freq_hz: CHIRP_END_FREQ_HZ,
            chirp_rate_hz_s: CHIRP_RATE_HZ_PER_SEC,
            amplitude_mms2: DEFAULT_EXCITATION_ACCEL_MMS2,
            sweep_axis: SweepAxis::X,
        }
    }

    /// Sets the motion sweep axis (X or Y).
    pub fn with_axis(mut self, axis: SweepAxis) -> Self {
        self.sweep_axis = axis;
        self
    }

    /// Sets the peak excitation acceleration amplitude in $\text{mm/s}^2$.
    pub fn with_amplitude(mut self, amp_mms2: f32) -> Self {
        self.amplitude_mms2 = amp_mms2;
        self
    }

    /// Generates the instantaneous chirp excitation sample `(accel_mms2, current_freq_hz)`
    /// at `elapsed_sec` seconds from sweep start.
    ///
    /// Frequency ramps linearly: $f(t) = f_0 + k \cdot t$.
    /// Phase integral: $\phi(t) = 2\pi (f_0 \cdot t + \frac{1}{2} k \cdot t^2)$.
    /// Acceleration: $a(t) = A \cdot \sin(\phi(t))$.
    pub fn sample_chirp_excitation_accel_mms2(&self, elapsed_sec: f32) -> (f32, f32) {
        let t = if elapsed_sec <= 0.0 {
            0.0
        } else if elapsed_sec >= CHIRP_DURATION_SEC {
            CHIRP_DURATION_SEC
        } else {
            elapsed_sec
        };

        let current_freq = self.start_freq_hz + self.chirp_rate_hz_s * t;
        // Phase phi(t) = 2*PI*(f0*t + 0.5*k*t^2)
        let phase = 2.0 * PI * (self.start_freq_hz * t + 0.5 * self.chirp_rate_hz_s * t * t);
        let accel = self.amplitude_mms2 * sin_f32(phase);

        (accel, current_freq)
    }

    /// Generates 2D planar toolhead excitation accelerations `(accel_x, accel_y)` along
    /// the configured `sweep_axis`.
    pub fn sample_chirp_2d_accel_mms2(&self, elapsed_sec: f32) -> (f32, f32) {
        let (accel, _) = self.sample_chirp_excitation_accel_mms2(elapsed_sec);
        match self.sweep_axis {
            SweepAxis::X => (accel, 0.0),
            SweepAxis::Y => (0.0, accel),
        }
    }

    /// Computes the discrete spectral power at `target_freq_hz` across a buffer of
    /// accelerometer samples (`samples_mg` in milli-g) using the second-order Goertzel algorithm.
    pub fn evaluate_goertzel_power(
        samples_mg: &[i16],
        sample_rate_hz: f32,
        target_freq_hz: f32,
    ) -> f32 {
        if samples_mg.is_empty() || sample_rate_hz <= 0.0 || target_freq_hz <= 0.0 {
            return 0.0;
        }

        let omega = 2.0 * PI * target_freq_hz / sample_rate_hz;
        let coeff = 2.0 * cos_f32(omega);
        let mut s_prev = 0.0f32;
        let mut s_prev2 = 0.0f32;

        for &x in samples_mg {
            let s = (x as f32) + coeff * s_prev - s_prev2;
            s_prev2 = s_prev;
            s_prev = s;
        }

        let power = s_prev2 * s_prev2 + s_prev * s_prev - coeff * s_prev * s_prev2;
        if power > 0.0 {
            power
        } else {
            0.0
        }
    }

    /// Scans frequencies from `min_freq_hz` to `max_freq_hz` in $1.0\text{ Hz}$ steps to identify
    /// the dominant resonant modal peak $f_n$ and estimates the damping ratio $\zeta = \frac{\Delta f_{-3\text{dB}}}{2 f_n}$
    /// from the half-power ($-3\text{ dB}$) bandwidth.
    ///
    /// Returns `(peak_fn_hz, damping_ratio_zeta)`.
    pub fn identify_modal_peak_and_damping(
        samples_mg: &[i16],
        sample_rate_hz: f32,
        min_freq_hz: f32,
        max_freq_hz: f32,
    ) -> (f32, f32) {
        if samples_mg.is_empty() || sample_rate_hz <= 0.0 || min_freq_hz >= max_freq_hz {
            return (0.0, 0.0);
        }

        let start_f = (min_freq_hz.max(1.0) as i32).max(1);
        let end_f = (max_freq_hz as i32).min(start_f + (MAX_SWEEP_FREQ_BINS as i32) - 1);
        let num_bins = (end_f - start_f + 1) as usize;

        if num_bins == 0 {
            return (0.0, 0.0);
        }

        // 1. Evaluate Goertzel power across each 1.0 Hz bin
        let mut powers = [0.0f32; MAX_SWEEP_FREQ_BINS];
        let mut max_power = -1.0f32;
        let mut peak_idx = 0usize;

        for i in 0..num_bins {
            let freq = (start_f + i as i32) as f32;
            let p = Self::evaluate_goertzel_power(samples_mg, sample_rate_hz, freq);
            powers[i] = p;
            if p > max_power {
                max_power = p;
                peak_idx = i;
            }
        }

        let mut fn_peak = (start_f + peak_idx as i32) as f32;
        if peak_idx > 0 && peak_idx + 1 < num_bins {
            let p_left = powers[peak_idx - 1];
            let p_center = powers[peak_idx];
            let p_right = powers[peak_idx + 1];
            let denom = 2.0 * (2.0 * p_center - p_left - p_right);
            if denom > 1e-6 {
                let delta = (p_right - p_left) / denom;
                fn_peak += delta.clamp(-0.5, 0.5);
            }
        }

        if max_power <= 0.0 || fn_peak <= 0.0 {
            return (fn_peak, 0.0);
        }

        // 2. Identify half-power (-3 dB) bandwidth: P_half = 0.5 * P_max
        let half_power = 0.5 * max_power;

        // Search downwards from peak_idx for lower -3dB crossing
        let mut f_low = (start_f + peak_idx as i32) as f32;
        let mut found_low = false;
        if peak_idx > 0 {
            for i in (0..peak_idx).rev() {
                if powers[i] <= half_power {
                    let p0 = powers[i];
                    let p1 = powers[i + 1];
                    let f0 = (start_f + i as i32) as f32;
                    let f1 = (start_f + (i + 1) as i32) as f32;
                    let frac = if (p1 - p0).abs() > 1e-6 {
                        (half_power - p0) / (p1 - p0)
                    } else {
                        0.5
                    };
                    f_low = f0 + frac * (f1 - f0);
                    found_low = true;
                    break;
                }
            }
        }
        if !found_low {
            f_low = start_f as f32;
        }

        // Search upwards from peak_idx for upper -3dB crossing
        let mut f_high = (start_f + peak_idx as i32) as f32;
        let mut found_high = false;
        if peak_idx + 1 < num_bins {
            for i in (peak_idx + 1)..num_bins {
                if powers[i] <= half_power {
                    let p0 = powers[i - 1];
                    let p1 = powers[i];
                    let f0 = (start_f + (i - 1) as i32) as f32;
                    let f1 = (start_f + i as i32) as f32;
                    let frac = if (p1 - p0).abs() > 1e-6 {
                        (half_power - p0) / (p1 - p0)
                    } else {
                        0.5
                    };
                    f_high = f0 + frac * (f1 - f0);
                    found_high = true;
                    break;
                }
            }
        }
        if !found_high {
            f_high = end_f as f32;
        }

        // 3. Compute half-power bandwidth delta_f and damping ratio zeta
        let delta_f = (f_high - f_low).max(0.0);
        let zeta = delta_f / (2.0 * fn_peak);

        (fn_peak, zeta)
    }
}

impl Default for ResonanceSweepAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}
